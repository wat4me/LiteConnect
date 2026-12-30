use super::store::{load_knowledge_state_in_db, save_knowledge_doc_in_db};
use super::{
    AiKnowledgeMode, AiProviderProfile, AiTargetHost, AiToolApproval, AiToolPermission,
    AiToolRunItem, AiToolRunStatus, GpuiBackend, UiEvent,
};
use lc_ai::{AiEventSink, AiMessage, AiStreamEvent, AiStreamRequest, AiToolCall, AiToolDefinition};
use lc_mcp::tools::{
    GrepOptions, MAX_STDIN_BYTES, check_catastrophic_command, download_remote_file,
    edit_remote_file, grep_remote_files, list_remote_dir_formatted, parse_schedule_due_ms,
    read_remote_file_window, upload_remote_file, write_remote_file,
};
use lc_mcp::{
    BashRiskLevel, McpHostBridge, McpJobDetail, McpJobStore, McpServerStatus, StartJobRequest,
};
use lc_protocol::{LcError, LcResult, SessionId, SshConnectRequest, TerminalEvent};
use lc_ssh::{ExecOptions, HostKeyStore, SessionRegistry, TerminalEventSink};
use lc_store::{AppDatabase, SecretProtector};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MAX_AGENT_ROUNDS: usize = 12;
const MAX_TOOL_OUTPUT_CHARS: usize = 16_000;

#[derive(Debug)]
struct NoopTerminalSink;

impl TerminalEventSink for NoopTerminalSink {
    fn send(&self, _event: TerminalEvent) -> bool {
        true
    }
}

/// Forwards streaming deltas/reasoning/usage/errors while suppressing intermediate `Done`
/// events so the UI stays in streaming state across multi-round tool calls.
#[derive(Debug)]
struct RoundAiSink {
    tx: async_channel::Sender<UiEvent>,
    emitted_error: Arc<AtomicBool>,
}

impl AiEventSink for RoundAiSink {
    fn send(&self, event: AiStreamEvent) {
        if matches!(event, AiStreamEvent::Done { .. }) {
            return;
        }
        if matches!(event, AiStreamEvent::Error { .. }) {
            self.emitted_error.store(true, Ordering::SeqCst);
        }
        let _ = self.tx.try_send(UiEvent::AiStream(event));
    }
}

struct GpuiMcpHostBridge {
    db: Arc<Mutex<AppDatabase>>,
    secrets: Arc<dyn SecretProtector>,
    host_keys: Arc<dyn HostKeyStore>,
    ssh: SessionRegistry,
    ai_ssh_sessions: Arc<Mutex<HashMap<String, SessionId>>>,
    tx: async_channel::Sender<UiEvent>,
}

impl std::fmt::Debug for GpuiMcpHostBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuiMcpHostBridge").finish_non_exhaustive()
    }
}

impl McpHostBridge for GpuiMcpHostBridge {
    fn list_connections(&self) -> LcResult<Value> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        let conns = db.list_connections_redacted()?;
        let items: Vec<Value> = conns
            .into_iter()
            .map(|c| {
                json!({
                    "id": c.profile.id,
                    "name": c.profile.name,
                    "host": c.profile.host,
                    "port": c.profile.port,
                    "username": c.profile.username,
                    "groupId": c.group,
                    "note": c.note,
                })
            })
            .collect();
        Ok(json!(items))
    }

    fn list_groups(&self) -> LcResult<Value> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        let groups = db.list_groups()?;
        let conns = db.list_connections_redacted()?;
        let items: Vec<Value> = groups
            .into_iter()
            .map(|g| {
                let members: Vec<&str> = conns
                    .iter()
                    .filter(|c| c.group.as_deref() == Some(g.id.as_str()))
                    .map(|c| c.profile.id.as_str())
                    .collect();
                json!({
                    "id": g.id,
                    "name": g.name,
                    "connectionIds": members,
                })
            })
            .collect();
        Ok(json!(items))
    }

    fn connect(
        &self,
        connection_id: Option<String>,
        name: Option<String>,
    ) -> Pin<Box<dyn Future<Output = LcResult<Value>> + Send + '_>> {
        Box::pin(async move {
            let target_id = {
                let db = self
                    .db
                    .lock()
                    .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
                let conns = db.list_connections_redacted()?;
                if let Some(cid) = connection_id {
                    conns
                        .into_iter()
                        .find(|c| c.profile.id == cid)
                        .map(|c| (c.profile.id, c.profile.name))
                } else if let Some(n) = name {
                    conns
                        .into_iter()
                        .find(|c| c.profile.name == n)
                        .map(|c| (c.profile.id, c.profile.name))
                } else {
                    return Err(LcError::InvalidInput(
                        "connectionId or name is required".to_owned(),
                    ));
                }
            }
            .ok_or_else(|| LcError::NotFound("saved SSH connection not found".to_owned()))?;

            // Reuse any already-open session for this connectionId first.
            let snapshots = self.ssh.list_snapshots().await?;
            if let Some(existing) = snapshots.iter().find(|s| s.connection_id == target_id.0) {
                return Ok(json!({
                    "sessionId": existing.session_id.to_string(),
                    "connectionId": target_id.0,
                    "name": target_id.1,
                    "reused": true,
                }));
            }

            let empty_map = HashMap::new();
            let sid = ensure_host_session(
                &target_id.0,
                &self.db,
                &self.secrets,
                &self.host_keys,
                &self.ssh,
                &self.ai_ssh_sessions,
                &empty_map,
                &self.tx,
            )
            .await
            .map_err(LcError::Ssh)?;
            Ok(json!({
                "sessionId": sid.to_string(),
                "connectionId": target_id.0,
                "name": target_id.1,
                "reused": false,
            }))
        })
    }
}

async fn is_session_alive(ssh: &SessionRegistry, sid: &SessionId) -> bool {
    ssh.list_snapshots()
        .await
        .is_ok_and(|list| list.iter().any(|s| &s.session_id == sid))
}

#[allow(clippy::too_many_arguments)]
async fn ensure_host_session(
    connection_id: &str,
    db: &Arc<Mutex<AppDatabase>>,
    secrets: &Arc<dyn SecretProtector>,
    host_keys: &Arc<dyn HostKeyStore>,
    ssh: &SessionRegistry,
    ai_ssh_sessions: &Arc<Mutex<HashMap<String, SessionId>>>,
    terminal_sessions: &HashMap<String, SessionId>,
    tx: &async_channel::Sender<UiEvent>,
) -> Result<SessionId, String> {
    if let Some(term_sid) = terminal_sessions.get(connection_id)
        && is_session_alive(ssh, term_sid).await
    {
        let _ = tx.try_send(UiEvent::AiHostStatus {
            connection_id: connection_id.to_owned(),
            connected: true,
            error: None,
        });
        return Ok(term_sid.clone());
    }

    let cached = ai_ssh_sessions
        .lock()
        .ok()
        .and_then(|map| map.get(connection_id).cloned());
    if let Some(sid) = cached {
        if is_session_alive(ssh, &sid).await {
            let _ = tx.try_send(UiEvent::AiHostStatus {
                connection_id: connection_id.to_owned(),
                connected: true,
                error: None,
            });
            return Ok(sid);
        }
        if let Ok(mut map) = ai_ssh_sessions.lock() {
            map.remove(connection_id);
        }
    }

    let conn = db
        .lock()
        .ok()
        .and_then(|d| {
            d.get_connection_unsealed(connection_id, secrets.as_ref())
                .ok()
                .flatten()
        })
        .ok_or_else(|| "无法加载连接配置或解密凭据失败".to_owned())?;

    let req = SshConnectRequest {
        connection_id: Some(conn.profile.id.clone()),
        host: conn.profile.host,
        port: conn.profile.port,
        username: conn.profile.username,
        password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
        private_key: conn.profile.private_key,
        passphrase: None,
        cols: 120,
        rows: 36,
        keepalive_interval_secs: Some(30),
        connect_timeout_secs: Some(15),
        x11_forwarding: None,
        x11_mode: None,
        x11_host: None,
        x11_display: None,
        x11_executable: None,
        x11_auto_start: None,
    };

    match ssh
        .open_ssh_session(req, Arc::clone(host_keys), Arc::new(NoopTerminalSink))
        .await
    {
        Ok(snapshot) => {
            if let Ok(mut map) = ai_ssh_sessions.lock() {
                map.insert(connection_id.to_owned(), snapshot.session_id.clone());
            }
            let _ = tx.try_send(UiEvent::AiHostStatus {
                connection_id: connection_id.to_owned(),
                connected: true,
                error: None,
            });
            Ok(snapshot.session_id)
        }
        Err(err) => {
            let msg = err.to_string();
            let _ = tx.try_send(UiEvent::AiHostStatus {
                connection_id: connection_id.to_owned(),
                connected: false,
                error: Some(msg.clone()),
            });
            Err(msg)
        }
    }
}

#[allow(clippy::too_many_lines)]
fn build_ssh_tools(
    permission: AiToolPermission,
    multi_host: bool,
    has_knowledge_read: bool,
    has_knowledge_write: bool,
) -> Vec<AiToolDefinition> {
    let conn_id_prop = json!({
        "type": "string",
        "description": "Target server connectionId from the system prompt."
    });
    let with_host = |mut props: Value, mut req: Vec<&'static str>| {
        if multi_host {
            props["connectionId"] = conn_id_prop.clone();
            req.push("connectionId");
        }
        json!({ "type": "object", "properties": props, "required": req })
    };

    let mut tools = vec![
        AiToolDefinition {
            name: "exec".to_owned(),
            description: "Execute a non-interactive shell command over SSH. Foreground timeout 1..600s (default 30s); use stdin for a one-shot answer. For long-running tasks set background=true (returns jobId immediately; completion status and output are delivered automatically — do not poll get_job/list_jobs or sleep). To run later, combine background=true with startAfterMs or startAt and note.".to_owned(),
            parameters: with_host(
                json!({
                    "command": { "type": "string", "description": "Shell command to execute on the target SSH server." },
                    "stdin": { "type": "string", "description": "Optional one-shot stdin text followed by EOF (max 64 KiB)." },
                    "timeoutSec": { "type": "integer", "description": "Foreground timeout in seconds (1..600, default 30)." },
                    "background": { "type": "boolean", "description": "Run asynchronously as a background job and return jobId immediately." },
                    "jobTimeoutSec": { "type": "integer", "description": "Background job timeout in seconds (1..7200, default 1800)." },
                    "startAfterMs": { "type": "integer", "description": "Schedule command to run later after delay in ms (10000..86400000). Implies background=true." },
                    "startAt": { "type": "string", "description": "Schedule command at ISO-8601 time with timezone offset (e.g. 2026-12-28T15:30:00+08:00). Implies background=true." },
                    "note": { "type": "string", "description": "Optional short note shown in the background tasks list." }
                }),
                vec!["command"],
            ),
        },
        AiToolDefinition {
            name: "get_job".to_owned(),
            description: "Inspect a background/scheduled exec job (status, stdout, stderr) when the user asks for progress or full output after truncation. Do not poll while waiting for completion.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "jobId": { "type": "string", "description": "Job ID returned by exec(background=true)." }
                },
                "required": ["jobId"]
            }),
        },
        AiToolDefinition {
            name: "cancel_job".to_owned(),
            description: "Cancel a running or scheduled background SSH exec job.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "jobId": { "type": "string", "description": "Job ID to cancel." }
                },
                "required": ["jobId"]
            }),
        },
        AiToolDefinition {
            name: "list_jobs".to_owned(),
            description: "List recent background and scheduled SSH exec jobs (running, scheduled, and recent finished). Do not poll while waiting.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        },
        AiToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a slice of a remote UTF-8 text file over SFTP. Defaults to first 200 lines (50 KiB cap) prefixed with `lineNumber<TAB>` (locator only; never copy prefixes into edit_file/write_file). Prefer grep first for large logs.".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote file path to read." },
                    "startLine": { "type": "integer", "description": "1-based start line number (default 1)." },
                    "limit": { "type": "integer", "description": "Max lines to return (1..500, default 200)." },
                    "maxBytes": { "type": "integer", "description": "Max bytes to read (default 51200, max 262144)." },
                    "lineNumbers": { "type": "boolean", "description": "Prefix each line with its 1-based line number and tab (default true)." }
                }),
                vec!["path"],
            ),
        },
        AiToolDefinition {
            name: "grep".to_owned(),
            description: "Search remote files using rg (fallback grep). Supports include glob, contextLines (-C), and tailBytes (search only the last N bytes of large logs while reporting true absolute line numbers).".to_owned(),
            parameters: with_host(
                json!({
                    "pattern": { "type": "string", "description": "Search pattern (extended regex)." },
                    "path": { "type": "string", "description": "Remote directory or file path (default '.')." },
                    "include": { "type": "string", "description": "Optional filename glob (e.g. '*.conf', '*.log')." },
                    "caseInsensitive": { "type": "boolean", "description": "Case-insensitive search." },
                    "contextLines": { "type": "integer", "description": "Lines of context before and after each match (0..10)." },
                    "tailBytes": { "type": "integer", "description": "Search only the last N bytes of each file (max 8 MiB) with true line numbers — best for recent log triage." },
                    "maxResults": { "type": "integer", "description": "Max output lines (default 100, max 500)." }
                }),
                vec!["pattern"],
            ),
        },
        AiToolDefinition {
            name: "list_dir".to_owned(),
            description: "List entries in a remote directory over SFTP (capped at 400 entries).".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote directory path to list (default '/')." }
                }),
                Vec::new(),
            ),
        },
        AiToolDefinition {
            name: "download_file".to_owned(),
            description: "Download a remote file over SFTP to the operator's PC. Omit localPath to save into the default Downloads folder (auto-renamed on conflict) and report the returned localPath.".to_owned(),
            parameters: with_host(
                json!({
                    "remotePath": { "type": "string", "description": "Remote source file path." },
                    "localPath": { "type": "string", "description": "Optional local destination file path; omit to use the default Downloads folder." }
                }),
                vec!["remotePath"],
            ),
        },
    ];

    if permission != AiToolPermission::ReadOnly {
        tools.push(AiToolDefinition {
            name: "write_file".to_owned(),
            description: "Create or overwrite a UTF-8 remote file over SFTP (max 256 KiB). Prefer edit_file for partial changes to existing files.".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote file path to write." },
                    "content": { "type": "string", "description": "Full UTF-8 file content to write." }
                }),
                vec!["path", "content"],
            ),
        });
        tools.push(AiToolDefinition {
            name: "edit_file".to_owned(),
            description: "Edit an existing remote UTF-8 text file over SFTP by exact literal string replacement (preferred over write_file for config/script edits).".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote file path to edit." },
                    "oldString": { "type": "string", "description": "Exact existing text to replace (verbatim, without read_file line-number prefixes)." },
                    "newString": { "type": "string", "description": "Replacement text." },
                    "replaceAll": { "type": "boolean", "description": "Replace all occurrences (default false; requires unique match)." }
                }),
                vec!["path", "oldString", "newString"],
            ),
        });
        tools.push(AiToolDefinition {
            name: "upload_file".to_owned(),
            description: "Upload a local file from the operator's PC to a remote path over SFTP.".to_owned(),
            parameters: with_host(
                json!({
                    "localPath": { "type": "string", "description": "Local source file path." },
                    "remotePath": { "type": "string", "description": "Remote destination file path." }
                }),
                vec!["localPath", "remotePath"],
            ),
        });
    }

    if has_knowledge_read {
        tools.push(AiToolDefinition {
            name: "knowledge_search".to_owned(),
            description: "Search or list server knowledge base documents saved for the target server (omit query to list all documents).".to_owned(),
            parameters: with_host(
                json!({
                    "query": { "type": "string", "description": "Optional case-insensitive substring to search across titles and content." }
                }),
                Vec::new(),
            ),
        });
        tools.push(AiToolDefinition {
            name: "knowledge_read".to_owned(),
            description: "Read a server knowledge base document by documentId.".to_owned(),
            parameters: with_host(
                json!({
                    "documentId": { "type": "string", "description": "Document ID from knowledge_search or the system prompt." }
                }),
                vec!["documentId"],
            ),
        });
    }
    if has_knowledge_write {
        tools.push(AiToolDefinition {
            name: "knowledge_save".to_owned(),
            description: "Create or update a server knowledge base Markdown document for the target server (requires read-write knowledge mode).".to_owned(),
            parameters: with_host(
                json!({
                    "documentId": { "type": "string", "description": "Existing document ID to update; omit to create a new document." },
                    "title": { "type": "string", "description": "Short document title." },
                    "content": { "type": "string", "description": "Markdown document body." },
                    "alwaysInclude": { "type": "boolean", "description": "Always include this document in the system prompt for future chats." }
                }),
                vec!["title", "content"],
            ),
        });
    }
    tools
}

fn build_agent_system_prompt(
    hosts: &[AiTargetHost],
    connected_map: &HashMap<String, Result<SessionId, String>>,
    permission: AiToolPermission,
    db: &Arc<Mutex<AppDatabase>>,
) -> String {
    if hosts.is_empty() {
        return "You are LiteConnect AI assistant. Reply concisely in Markdown.".to_owned();
    }
    let mut lines = Vec::new();
    let mut kb_sections = Vec::new();
    for h in hosts {
        let state = match connected_map.get(&h.connection_id) {
            Some(Ok(_)) => "connected",
            Some(Err(e)) => {
                lines.push(format!(
                    "- connectionId=\"{}\" | {} ({}@{}:{}) | status=disconnected ({e})",
                    h.connection_id, h.name, h.username, h.host, h.port
                ));
                continue;
            }
            None => "disconnected",
        };
        let mut entry = format!(
            "- connectionId=\"{}\" | {} ({}@{}:{}) | status={state} | knowledge={}",
            h.connection_id,
            h.name,
            h.username,
            h.host,
            h.port,
            h.knowledge_mode.as_str()
        );
        if let Some(note) = h.note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entry.push_str(" | note=");
            entry.push_str(note);
        }
        lines.push(entry);

        if h.knowledge_mode != AiKnowledgeMode::Off
            && !h.knowledge_scope.is_empty()
            && let Ok(guard) = db.lock()
        {
            let (_, docs) = load_knowledge_state_in_db(&guard, &h.knowledge_scope);
            if !docs.is_empty() {
                let mut sec = format!("### {} ({})", h.name, h.connection_id);
                for d in &docs {
                    let tag = if d.id == "memory" {
                        " [memory]"
                    } else if d.always_include {
                        " [always]"
                    } else {
                        ""
                    };
                    let _ = write!(sec, "\n- id=\"{}\" title=\"{}\"{tag}", d.id, d.title);
                    if d.always_include || d.id == "memory" {
                        let preview: String = d.content.chars().take(4000).collect();
                        sec.push('\n');
                        sec.push_str(&preview);
                    }
                }
                kb_sections.push(sec);
            }
        }
    }
    let mode_desc = match permission {
        AiToolPermission::Ask => {
            "Ask mode: you may run SSH commands and inspect/modify/transfer remote files carefully, but the user approves every command that may change the system and every file write or upload before it runs. If a call is rejected (USER_REJECTED), do not retry it; explain and ask the user how to proceed."
        }
        AiToolPermission::AutoExec => {
            "Auto-exec mode: you may run SSH commands and inspect/modify/transfer remote files carefully."
        }
        AiToolPermission::ReadOnly => {
            "Read-only mode: only run non-destructive inspection commands, read_file, grep, list_dir, and download_file. write_file, edit_file, and upload_file are disabled."
        }
    };
    let mut prompt = format!(
        "You are LiteConnect SSH & DevOps assistant with live SSH/SFTP tool access.\n\
         Target servers:\n{}\n\n\
         Permission mode: {mode_desc}\n\
         Tool guidance:\n\
         - Prefer grep (with tailBytes for large logs) before read_file; prefer edit_file over write_file for partial edits.\n\
         - For long-running commands (>1 min) use exec(background=true); for delayed checks use exec(background=true, startAfterMs/startAt). Background completions are delivered automatically — do not poll get_job/list_jobs or sleep.\n\
         - Always use the provided tools to inspect actual server state before answering. Reply concisely in Markdown (Chinese by default).",
        lines.join("\n")
    );
    if !kb_sections.is_empty() {
        prompt.push_str(
            "\n\n## Server Knowledge Base\n\
             Use `knowledge_search` / `knowledge_read` to inspect documents listed below as needed.\n",
        );
        prompt.push_str(&kb_sections.join("\n\n"));
    }
    prompt
}

fn clamp_output(text: String) -> String {
    if text.chars().count() <= MAX_TOOL_OUTPUT_CHARS {
        return text;
    }
    let head: String = text.chars().take(MAX_TOOL_OUTPUT_CHARS).collect();
    format!("{head}\n…[output truncated]")
}

fn resolve_target_host<'a>(
    args: &Value,
    hosts: &'a [AiTargetHost],
) -> Result<&'a AiTargetHost, String> {
    if let Some(cid) = args.get("connectionId").and_then(Value::as_str) {
        return hosts
            .iter()
            .find(|h| h.connection_id == cid)
            .ok_or_else(|| {
                format!("SCOPE_DENIED: connectionId `{cid}` is not attached to this conversation")
            });
    }
    if hosts.len() == 1 {
        return Ok(&hosts[0]);
    }
    Err("SCOPE_DENIED: specify connectionId when multiple hosts are attached".to_owned())
}

/// Whether a tool call must be approved in [`AiToolPermission::Ask`] mode: commands
/// not classified as read-only, and remote file writes and uploads.
fn tool_needs_approval(call: &AiToolCall) -> bool {
    match call.name.as_str() {
        "write_file" | "edit_file" | "upload_file" => true,
        "exec" => {
            let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            lc_mcp::classify_bash_command(cmd).risk != BashRiskLevel::ReadOnly
        }
        _ => false,
    }
}

/// Waits for the user's answer to `call_id`. `None` means the request was cancelled.
async fn wait_for_approval(
    approvals: &Mutex<HashMap<String, tokio::sync::oneshot::Sender<AiToolApproval>>>,
    call_id: &str,
    cancel: &CancellationToken,
) -> Option<AiToolApproval> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    if let Ok(mut map) = approvals.lock() {
        map.insert(call_id.to_owned(), tx);
    }
    let decision = tokio::select! {
        () = cancel.cancelled() => None,
        // A dropped sender (app shutting down) counts as a rejection.
        r = rx => Some(r.unwrap_or(AiToolApproval::Reject)),
    };
    if let Ok(mut map) = approvals.lock() {
        map.remove(call_id);
    }
    decision
}

struct ToolExecContext<'a> {
    hosts: &'a [AiTargetHost],
    connected_map: &'a HashMap<String, Result<SessionId, String>>,
    ssh: &'a SessionRegistry,
    db: &'a Arc<Mutex<AppDatabase>>,
    secrets: &'a Arc<dyn SecretProtector>,
    host_keys: &'a Arc<dyn HostKeyStore>,
    ai_ssh_sessions: &'a Arc<Mutex<HashMap<String, SessionId>>>,
    terminal_sessions: &'a HashMap<String, SessionId>,
    mcp_jobs: &'a McpJobStore,
    tx: &'a async_channel::Sender<UiEvent>,
    permission: AiToolPermission,
    ai_scope_id: Option<&'a str>,
    cancel: &'a CancellationToken,
}

#[allow(clippy::too_many_lines)]
async fn execute_ssh_tool(call: &AiToolCall, ctx: &ToolExecContext<'_>) -> (String, String, bool) {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));

    // Job inspection / cancellation tools operate by jobId across attached sessions.
    match call.name.as_str() {
        "list_jobs" => {
            let jobs = ctx.mcp_jobs.list_summaries();
            let filtered: Vec<_> = jobs
                .into_iter()
                .filter(|j| {
                    j.connection_id
                        .as_deref()
                        .is_none_or(|cid| ctx.hosts.iter().any(|h| h.connection_id == cid))
                })
                .collect();
            let out = serde_json::to_string_pretty(&filtered).unwrap_or_else(|_| "[]".to_owned());
            return (String::new(), clamp_output(out), false);
        }
        "get_job" => {
            let job_id = args
                .get("jobId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if job_id.is_empty() {
                return (
                    String::new(),
                    "INVALID_ARGUMENTS: jobId is required".to_owned(),
                    true,
                );
            }
            if let Some(detail) = ctx.mcp_jobs.get_detail(job_id) {
                let label = detail.summary.connection_name.clone().unwrap_or_default();
                let out = serde_json::to_string_pretty(&detail)
                    .unwrap_or_else(|_| format!("{{\"jobId\":\"{job_id}\"}}"));
                return (label, clamp_output(out), false);
            }
            return (
                String::new(),
                format!("JOB_NOT_FOUND: job `{job_id}` not found"),
                true,
            );
        }
        "cancel_job" => {
            let job_id = args
                .get("jobId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if job_id.is_empty() {
                return (
                    String::new(),
                    "INVALID_ARGUMENTS: jobId is required".to_owned(),
                    true,
                );
            }
            if ctx.mcp_jobs.cancel(job_id) {
                return (
                    String::new(),
                    json!({ "jobId": job_id, "cancelled": true }).to_string(),
                    false,
                );
            }
            return (
                String::new(),
                format!("JOB_NOT_FOUND: job `{job_id}` not found"),
                true,
            );
        }
        _ => {}
    }

    let target = match resolve_target_host(&args, ctx.hosts) {
        Ok(h) => h,
        Err(e) => return (String::new(), e, true),
    };
    let host_label = target.name.clone();

    // Knowledge base tools operate on local SQLite and do not require an open SSH session.
    match call.name.as_str() {
        "knowledge_search" | "knowledge_list" => {
            if target.knowledge_mode == AiKnowledgeMode::Off {
                return (
                    host_label,
                    "KNOWLEDGE_DISABLED: enable knowledge base for this host first".to_owned(),
                    true,
                );
            }
            let Ok(guard) = ctx.db.lock() else {
                return (host_label, "KNOWLEDGE_UNAVAILABLE".to_owned(), true);
            };
            let (_, docs) = load_knowledge_state_in_db(&guard, &target.knowledge_scope);
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase);
            let list: Vec<Value> = docs
                .iter()
                .filter_map(|d| {
                    if let Some(ref q) = query {
                        let hay = format!("{}\n{}", d.title, d.content).to_lowercase();
                        if !hay.contains(q) {
                            return None;
                        }
                        let excerpt = extract_excerpt(&d.content, q);
                        Some(json!({
                            "id": d.id,
                            "title": d.title,
                            "revision": d.revision,
                            "alwaysInclude": d.always_include,
                            "chars": d.content.chars().count(),
                            "excerpt": excerpt,
                        }))
                    } else {
                        Some(json!({
                            "id": d.id,
                            "title": d.title,
                            "revision": d.revision,
                            "alwaysInclude": d.always_include,
                            "chars": d.content.chars().count(),
                        }))
                    }
                })
                .collect();
            return (host_label, clamp_output(json!(list).to_string()), false);
        }
        "knowledge_read" => {
            if target.knowledge_mode == AiKnowledgeMode::Off {
                return (
                    host_label,
                    "KNOWLEDGE_DISABLED: enable knowledge base for this host first".to_owned(),
                    true,
                );
            }
            let doc_id = args
                .get("documentId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if doc_id.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: documentId is required".to_owned(),
                    true,
                );
            }
            let Ok(guard) = ctx.db.lock() else {
                return (host_label, "KNOWLEDGE_UNAVAILABLE".to_owned(), true);
            };
            let (_, docs) = load_knowledge_state_in_db(&guard, &target.knowledge_scope);
            if let Some(doc) = docs.into_iter().find(|d| d.id == doc_id) {
                let out = format!(
                    "# {}\n(id={} rev={})\n\n{}",
                    doc.title, doc.id, doc.revision, doc.content
                );
                return (host_label, clamp_output(out), false);
            }
            return (
                host_label,
                format!("KNOWLEDGE_NOT_FOUND: document `{doc_id}` not found"),
                true,
            );
        }
        "knowledge_save" => {
            if target.knowledge_mode != AiKnowledgeMode::ReadWrite {
                return (
                    host_label,
                    "KNOWLEDGE_READ_ONLY: switch AI knowledge usage to 读写 before saving"
                        .to_owned(),
                    true,
                );
            }
            let doc_id = args
                .get("documentId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let title = args.get("title").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let always_include = args
                .get("alwaysInclude")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let res = {
                let Ok(guard) = ctx.db.lock() else {
                    return (host_label, "KNOWLEDGE_UNAVAILABLE".to_owned(), true);
                };
                save_knowledge_doc_in_db(
                    &guard,
                    &target.knowledge_scope,
                    doc_id,
                    title,
                    content,
                    always_include,
                )
            };
            return match res {
                Ok(doc) => {
                    let _ = ctx.tx.try_send(UiEvent::AiKnowledgeChanged);
                    (
                        host_label,
                        json!({
                            "saved": true,
                            "id": doc.id,
                            "title": doc.title,
                            "revision": doc.revision,
                            "alwaysInclude": doc.always_include,
                        })
                        .to_string(),
                        false,
                    )
                }
                Err(err) => (host_label, err, true),
            };
        }
        _ => {}
    }

    let sid = match ctx.connected_map.get(&target.connection_id) {
        Some(Ok(id)) => id.clone(),
        Some(Err(e)) => {
            return (
                host_label,
                format!("SSH_DISCONNECTED: {} ({e})", target.name),
                true,
            );
        }
        None => {
            return (
                host_label,
                format!("SSH_DISCONNECTED: {} is not connected", target.name),
                true,
            );
        }
    };

    match call.name.as_str() {
        "exec" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if cmd.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: command is required".to_owned(),
                    true,
                );
            }
            if let Some(reason) = check_catastrophic_command(cmd) {
                return (host_label, format!("FORBIDDEN_COMMAND: {reason}"), true);
            }
            let classification = lc_mcp::classify_bash_command(cmd);
            if ctx.permission == AiToolPermission::ReadOnly
                && classification.risk != BashRiskLevel::ReadOnly
            {
                return (
                    host_label,
                    format!(
                        "READONLY_MODE: blocked command classified as {:?} ({})",
                        classification.risk, classification.reason
                    ),
                    true,
                );
            }
            let stdin = args
                .get("stdin")
                .and_then(Value::as_str)
                .map(|s| s.as_bytes().to_vec());
            if let Some(ref bytes) = stdin
                && bytes.len() > MAX_STDIN_BYTES
            {
                return (
                    host_label,
                    format!("INVALID_ARGUMENTS: stdin exceeds {MAX_STDIN_BYTES} bytes"),
                    true,
                );
            }

            let start_after_ms = args.get("startAfterMs").and_then(Value::as_u64);
            let start_at = args.get("startAt").and_then(Value::as_str);
            let due_at_ms = match parse_schedule_due_ms(start_after_ms, start_at) {
                Ok(v) => v,
                Err(e) => return (host_label, e, true),
            };
            let background = args
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || due_at_ms.is_some();

            if background {
                let job_timeout_ms =
                    args.get("jobTimeoutMs")
                        .and_then(Value::as_u64)
                        .or_else(|| {
                            args.get("jobTimeoutSec")
                                .and_then(Value::as_u64)
                                .map(|s| s.saturating_mul(1000))
                        });
                let note = args
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(200).collect::<String>());
                let req = StartJobRequest {
                    session_id: sid.clone(),
                    connection_id: Some(target.connection_id.clone()),
                    connection_name: Some(target.name.clone()),
                    command: cmd.to_owned(),
                    stdin,
                    timeout_ms: job_timeout_ms,
                    note,
                    ai_scope_id: ctx.ai_scope_id.map(str::to_owned),
                };
                let job_res = if let Some(due_ms) = due_at_ms {
                    let cid = target.connection_id.clone();
                    let db = Arc::clone(ctx.db);
                    let secrets = Arc::clone(ctx.secrets);
                    let host_keys = Arc::clone(ctx.host_keys);
                    let ssh_r = ctx.ssh.clone();
                    let ai_sessions = Arc::clone(ctx.ai_ssh_sessions);
                    let term_sessions = ctx.terminal_sessions.clone();
                    let tx_r = ctx.tx.clone();
                    let resolver: lc_mcp::jobs::SessionResolver = Arc::new(move || {
                        let cid = cid.clone();
                        let db = Arc::clone(&db);
                        let secrets = Arc::clone(&secrets);
                        let host_keys = Arc::clone(&host_keys);
                        let ssh_r = ssh_r.clone();
                        let ai_sessions = Arc::clone(&ai_sessions);
                        let term_sessions = term_sessions.clone();
                        let tx_r = tx_r.clone();
                        Box::pin(async move {
                            ensure_host_session(
                                &cid,
                                &db,
                                &secrets,
                                &host_keys,
                                &ssh_r,
                                &ai_sessions,
                                &term_sessions,
                                &tx_r,
                            )
                            .await
                        })
                    });
                    ctx.mcp_jobs
                        .schedule_job(ctx.ssh.clone(), req, due_ms, Some(resolver))
                } else {
                    ctx.mcp_jobs.start_background_job(ctx.ssh.clone(), req)
                };
                return match job_res {
                    Ok(summary) => (
                        host_label,
                        json!({
                            "jobId": summary.job_id,
                            "status": summary.status,
                            "dueAt": summary.due_at,
                            "note": summary.note,
                            "hint": "Background job started. Completion status and output will be delivered automatically; do not poll get_job/list_jobs."
                        })
                        .to_string(),
                        false,
                    ),
                    Err(e) => (host_label, format!("JOB_START_ERROR: {e}"), true),
                };
            }

            let timeout_ms = args
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .or_else(|| {
                    args.get("timeoutSec")
                        .and_then(Value::as_u64)
                        .map(|s| s.saturating_mul(1000))
                })
                .unwrap_or(30_000)
                .clamp(1_000, 600_000);
            match ctx
                .ssh
                .exec_command_with_options(
                    sid,
                    cmd,
                    ExecOptions {
                        timeout: Duration::from_millis(timeout_ms),
                        stdin,
                        max_output_bytes: 256 * 1024,
                        cancel: Some(ctx.cancel.child_token()),
                    },
                )
                .await
            {
                Ok(res) => {
                    let stdout = String::from_utf8_lossy(&res.stdout);
                    let stderr = String::from_utf8_lossy(&res.stderr);
                    let exit = res.exit_code.unwrap_or(0);
                    let mut out = format!("exit_code: {exit}");
                    if let Some(sig) = res.signal {
                        let _ = write!(out, "\nsignal: {sig}");
                    }
                    if res.truncated {
                        out.push_str("\ntruncated: true");
                    }
                    if !stdout.trim().is_empty() {
                        out.push_str("\nstdout:\n");
                        out.push_str(&stdout);
                    }
                    if !stderr.trim().is_empty() {
                        out.push_str("\nstderr:\n");
                        out.push_str(&stderr);
                    }
                    (host_label, clamp_output(out), exit != 0)
                }
                Err(err) => (host_label, format!("EXEC_ERROR: {err}"), true),
            }
        }
        "read_file" => {
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let start_line = args
                .get("startLine")
                .or_else(|| args.get("offset"))
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let max_bytes = args.get("maxBytes").and_then(Value::as_u64);
            let line_numbers = args
                .get("lineNumbers")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => {
                    match read_remote_file_window(
                        &sftp,
                        path,
                        start_line,
                        limit,
                        max_bytes,
                        line_numbers,
                    )
                    .await
                    {
                        Ok(res) => {
                            let mut out = res.text;
                            if res.truncated {
                                let _ = write!(
                                    out,
                                    "\n…[showing lines {}-{} of {}, pass startLine/limit to page]",
                                    res.start_line, res.end_line, res.total_lines
                                );
                            }
                            (host_label, clamp_output(out), false)
                        }
                        Err(err) => (host_label, err, true),
                    }
                }
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "grep" => {
            let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(".");
            let include = args
                .get("include")
                .or_else(|| args.get("glob"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let case_insensitive = args
                .get("caseInsensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let context_lines = args
                .get("contextLines")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0);
            let tail_bytes = args
                .get("tailBytes")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let max_results = args
                .get("maxResults")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(100);
            match grep_remote_files(
                ctx.ssh,
                sid,
                &GrepOptions {
                    path: path.to_owned(),
                    pattern: pattern.to_owned(),
                    include,
                    case_insensitive,
                    context_lines,
                    tail_bytes,
                    max_results,
                },
            )
            .await
            {
                Ok(out) => (host_label, clamp_output(out), false),
                Err(err) => (host_label, err, true),
            }
        }
        "list_dir" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("/");
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => match list_remote_dir_formatted(&sftp, path).await {
                    Ok(out) => (host_label, clamp_output(out), false),
                    Err(err) => (host_label, err, true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "download_file" => {
            let remote = args.get("remotePath").and_then(Value::as_str).unwrap_or("");
            let local = args.get("localPath").and_then(Value::as_str);
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => {
                    match download_remote_file(&sftp, remote, local, ctx.cancel.child_token()).await
                    {
                        Ok((saved_path, bytes)) => (
                            host_label,
                            json!({
                                "remotePath": remote,
                                "localPath": saved_path.to_string_lossy(),
                                "bytes": bytes,
                            })
                            .to_string(),
                            false,
                        ),
                        Err(err) => (host_label, err, true),
                    }
                }
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "write_file" => {
            if ctx.permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: write_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => match write_remote_file(&sftp, path, content).await {
                    Ok(bytes) => (host_label, format!("Wrote {bytes} bytes to {path}"), false),
                    Err(err) => (host_label, err, true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "edit_file" => {
            if ctx.permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: edit_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let path = args.get("path").and_then(Value::as_str).unwrap_or("");
            let old_s = args.get("oldString").and_then(Value::as_str).unwrap_or("");
            let new_s = args.get("newString").and_then(Value::as_str).unwrap_or("");
            let replace_all = args
                .get("replaceAll")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => match edit_remote_file(&sftp, path, old_s, new_s, replace_all).await {
                    Ok((reps, before, after)) => (
                        host_label,
                        format!("Edited {path} ({reps} replacement(s), {before} -> {after} bytes)"),
                        false,
                    ),
                    Err(err) => (host_label, err, true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "upload_file" => {
            if ctx.permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: upload_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let local = args.get("localPath").and_then(Value::as_str).unwrap_or("");
            let remote = args.get("remotePath").and_then(Value::as_str).unwrap_or("");
            match ctx.ssh.open_sftp(sid).await {
                Ok(sftp) => {
                    match upload_remote_file(&sftp, local, remote, ctx.cancel.child_token()).await {
                        Ok(bytes) => (
                            host_label,
                            format!("Uploaded {local} -> {remote} ({bytes} bytes)"),
                            false,
                        ),
                        Err(err) => (host_label, err, true),
                    }
                }
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        other => (host_label, format!("UNKNOWN_TOOL: {other}"), true),
    }
}

fn extract_excerpt(content: &str, query_lower: &str) -> String {
    let lower = content.to_lowercase();
    let Some(byte_idx) = lower.find(query_lower) else {
        return String::new();
    };
    let chars: Vec<char> = content.chars().collect();
    let char_idx = content[..byte_idx].chars().count();
    let start = char_idx.saturating_sub(40);
    let end = (char_idx + query_lower.chars().count() + 120).min(chars.len());
    chars[start..end].iter().collect()
}

impl GpuiBackend {
    // --- AI ---

    pub fn discover_ai_models(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .list_models(&profile.base_url, &profile.api_key, profile.protocol)
                .await
            {
                Ok(models) => {
                    let count = models.len();
                    let ids: Vec<String> = models.into_iter().take(24).map(|m| m.id).collect();
                    let _ = tx.try_send(UiEvent::AiModelsDiscovered(ids));
                    let _ =
                        tx.try_send(UiEvent::StatusNotice(format!("已拉取 {count} 个可用模型")));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("拉取模型失败: {err}")));
                }
            }
        });
    }

    pub fn test_ai_profile(&self, profile: AiProviderProfile) {
        let client = self.ai_client.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            match client
                .test_provider(
                    &profile.base_url,
                    &profile.api_key,
                    profile.protocol,
                    (!profile.model.trim().is_empty()).then_some(profile.model.as_str()),
                )
                .await
            {
                Ok(()) => {
                    let _ = tx.try_send(UiEvent::StatusNotice("AI 接口连通性测试通过".to_owned()));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("AI 接口测试失败: {err}")));
                }
            }
        });
    }

    /// Opens dedicated background SSH connections for the selected AI workspace hosts.
    pub fn ensure_ai_hosts_connected(
        &self,
        connection_ids: Vec<String>,
        terminal_sessions: HashMap<String, SessionId>,
    ) {
        if connection_ids.is_empty() {
            return;
        }
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let ssh = self.ssh.clone();
        let ai_ssh_sessions = Arc::clone(&self.ai_ssh_sessions);
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
            for cid in connection_ids {
                let _ = ensure_host_session(
                    &cid,
                    &db,
                    &secrets,
                    &host_keys,
                    &ssh,
                    &ai_ssh_sessions,
                    &terminal_sessions,
                    &tx,
                )
                .await;
            }
        });
    }

    pub fn cancel_bg_job(&self, job_id: &str) -> bool {
        self.mcp_jobs.cancel(job_id)
    }

    pub fn get_bg_job_detail(&self, job_id: &str) -> Option<McpJobDetail> {
        self.mcp_jobs.get_detail(job_id)
    }

    pub fn cancel_bg_jobs_for_session(&self, session_id: &str) {
        self.mcp_jobs.cancel_for_session(session_id);
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn send_ai_agent_stream(
        &self,
        request_id: String,
        profile: AiProviderProfile,
        messages: Vec<AiMessage>,
        target_hosts: Vec<AiTargetHost>,
        terminal_sessions: HashMap<String, SessionId>,
        permission: AiToolPermission,
        ai_scope_id: Option<String>,
    ) {
        let client = self.ai_client.clone();
        let tracker = self.ai_streams.clone();
        let tx = self.ui_tx.clone();
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let ssh = self.ssh.clone();
        let ai_ssh_sessions = Arc::clone(&self.ai_ssh_sessions);
        let mcp_jobs = self.mcp_jobs.clone();
        let approvals = Arc::clone(&self.ai_approvals);
        let live_permission = Arc::clone(&self.ai_live_permission);
        if let Ok(mut p) = live_permission.lock() {
            *p = permission;
        }

        self.rt.spawn(async move {
            let (cancel, _guard) = tracker.register(request_id.clone());
            let mut approve_all = false;

            // Ensure dedicated background SSH sessions are open for every attached host.
            let mut connected_map: HashMap<String, Result<SessionId, String>> = HashMap::new();
            for h in &target_hosts {
                if cancel.is_cancelled() {
                    return;
                }
                let res = tokio::select! {
                    () = cancel.cancelled() => return,
                    r = ensure_host_session(
                        &h.connection_id,
                        &db,
                        &secrets,
                        &host_keys,
                        &ssh,
                        &ai_ssh_sessions,
                        &terminal_sessions,
                        &tx,
                    ) => r,
                };
                connected_map.insert(h.connection_id.clone(), res);
            }

            let has_kb_read = target_hosts
                .iter()
                .any(|h| h.knowledge_mode != AiKnowledgeMode::Off);
            let has_kb_write = target_hosts
                .iter()
                .any(|h| h.knowledge_mode == AiKnowledgeMode::ReadWrite);
            let tools = if target_hosts.is_empty() {
                Vec::new()
            } else {
                build_ssh_tools(
                    permission,
                    target_hosts.len() > 1,
                    has_kb_read,
                    has_kb_write,
                )
            };
            let system_prompt =
                build_agent_system_prompt(&target_hosts, &connected_map, permission, &db);
            let mut working_messages = messages;
            let emitted_error = Arc::new(AtomicBool::new(false));
            let round_sink: Arc<dyn AiEventSink> = Arc::new(RoundAiSink {
                tx: tx.clone(),
                emitted_error: Arc::clone(&emitted_error),
            });
            let mut finished_cleanly = false;

            for round_idx in 0..MAX_AGENT_ROUNDS {
                if cancel.is_cancelled() {
                    return;
                }
                emitted_error.store(false, Ordering::SeqCst);
                let req = AiStreamRequest {
                    request_id: request_id.clone(),
                    protocol: profile.protocol,
                    base_url: profile.base_url.clone(),
                    api_key: profile.api_key.clone(),
                    model: profile.model.clone(),
                    messages: working_messages.clone(),
                    system_prompt: Some(system_prompt.clone()),
                    max_output_tokens: Some(4096),
                    reasoning_effort: None,
                    tools: tools.clone(),
                };
                let mut summary = match client
                    .stream_chat(&req, cancel.clone(), Arc::clone(&round_sink))
                    .await
                {
                    Ok(s) => s,
                    Err(err) => {
                        if !cancel.is_cancelled() && !emitted_error.load(Ordering::SeqCst) {
                            let _ = tx.try_send(UiEvent::AiStream(AiStreamEvent::Error {
                                request_id: request_id.clone(),
                                message: err.to_string(),
                            }));
                        }
                        return;
                    }
                };

                if summary.tool_calls.is_empty() {
                    let _ = tx.try_send(UiEvent::AiStream(AiStreamEvent::Done {
                        request_id: request_id.clone(),
                        finish_reason: summary.finish_reason,
                    }));
                    finished_cleanly = true;
                    break;
                }

                for (call_idx, tc) in summary.tool_calls.iter_mut().enumerate() {
                    if tc.id.trim().is_empty() {
                        tc.id = format!("{request_id}-{round_idx}-{call_idx}");
                    }
                }
                working_messages.push(
                    AiMessage::assistant_with_tools(summary.content, summary.tool_calls.clone())
                        .with_reasoning_content(summary.reasoning),
                );

                let tool_ctx = ToolExecContext {
                    hosts: &target_hosts,
                    connected_map: &connected_map,
                    ssh: &ssh,
                    db: &db,
                    secrets: &secrets,
                    host_keys: &host_keys,
                    ai_ssh_sessions: &ai_ssh_sessions,
                    terminal_sessions: &terminal_sessions,
                    mcp_jobs: &mcp_jobs,
                    tx: &tx,
                    permission,
                    ai_scope_id: ai_scope_id.as_deref(),
                    cancel: &cancel,
                };

                for call in &summary.tool_calls {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let mut run = AiToolRunItem {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        args: call.arguments.clone(),
                        host_label: String::new(),
                        output: String::new(),
                        status: AiToolRunStatus::Running,
                        is_error: false,
                    };
                    let live = live_permission.lock().map_or(permission, |p| *p);
                    if live == AiToolPermission::ReadOnly && tool_needs_approval(call) {
                        run.status = AiToolRunStatus::Error;
                        run.is_error = true;
                        "已切换为只读，未执行".clone_into(&mut run.output);
                        let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                            request_id: request_id.clone(),
                            run,
                        });
                        working_messages.push(AiMessage::tool(
                            call.id.clone(),
                            "READ_ONLY: the user switched to read-only mode; this call was not run. Only inspect from now on.".to_owned(),
                        ));
                        continue;
                    }
                    if live == AiToolPermission::Ask && !approve_all && tool_needs_approval(call) {
                        run.status = AiToolRunStatus::AwaitingApproval;
                        let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                            request_id: request_id.clone(),
                            run: run.clone(),
                        });
                        let decision = wait_for_approval(&approvals, &call.id, &cancel).await;
                        match decision {
                            None => return,
                            Some(AiToolApproval::Reject) => {
                                run.status = AiToolRunStatus::Error;
                                run.is_error = true;
                                "用户拒绝执行".clone_into(&mut run.output);
                                let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                                    request_id: request_id.clone(),
                                    run,
                                });
                                working_messages.push(AiMessage::tool(
                                    call.id.clone(),
                                    "USER_REJECTED: the user declined this tool call.".to_owned(),
                                ));
                                continue;
                            }
                            Some(AiToolApproval::AllowForRequest) => approve_all = true,
                            Some(AiToolApproval::Allow) => {}
                        }
                        run.status = AiToolRunStatus::Running;
                    }
                    let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                        request_id: request_id.clone(),
                        run: run.clone(),
                    });

                    let (host_label, output, is_error) = tokio::select! {
                        () = cancel.cancelled() => {
                            run.status = AiToolRunStatus::Error;
                            run.is_error = true;
                            "已取消".clone_into(&mut run.output);
                            let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                                request_id: request_id.clone(),
                                run,
                            });
                            return;
                        }
                        res = execute_ssh_tool(call, &tool_ctx) => res,
                    };
                    run.host_label = host_label;
                    run.output.clone_from(&output);
                    run.is_error = is_error;
                    run.status = if is_error {
                        AiToolRunStatus::Error
                    } else {
                        AiToolRunStatus::Done
                    };
                    let _ = tx.try_send(UiEvent::AiToolRunUpdate {
                        request_id: request_id.clone(),
                        run,
                    });

                    working_messages.push(AiMessage::tool(call.id.clone(), output));
                }
            }

            if !finished_cleanly && !cancel.is_cancelled() {
                let _ = tx.try_send(UiEvent::AiStream(AiStreamEvent::Done {
                    request_id,
                    finish_reason: Some("max_rounds".to_owned()),
                }));
            }
        });
    }

    /// Asks the next start to replace all data with a fresh copy of the Electron data
    /// (the current database is backed up first). Returns the Electron directory.
    pub fn request_electron_reimport(&self) -> LcResult<std::path::PathBuf> {
        let base = dirs::data_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        crate::data_dir::request_reimport(&base)
    }
    /// Whether Electron data exists that could be imported.
    pub fn electron_data_dir(&self) -> Option<std::path::PathBuf> {
        let base = dirs::data_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        crate::data_dir::electron_source(&base)
    }
    /// Records the permission picked in the UI for requests that are already running.
    pub fn set_ai_live_permission(&self, permission: AiToolPermission) {
        if let Ok(mut p) = self.ai_live_permission.lock() {
            *p = permission;
        }
    }
    /// Answers a tool call waiting for approval. Returns `false` if it is no longer waiting.
    pub fn resolve_ai_tool_approval(&self, call_id: &str, decision: AiToolApproval) -> bool {
        let sender = self
            .ai_approvals
            .lock()
            .ok()
            .and_then(|mut map| map.remove(call_id));
        sender.is_some_and(|s| s.send(decision).is_ok())
    }

    pub fn abort_ai_stream(&self, request_id: &str) {
        let _ = self.ai_streams.abort(request_id);
    }

    // --- MCP ---

    pub fn toggle_mcp(&self, enable: bool, port: u16) {
        static MCP_OP_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let jobs = self.mcp_jobs.clone();
        let tx = self.ui_tx.clone();
        let bridge: Arc<dyn McpHostBridge> = Arc::new(GpuiMcpHostBridge {
            db: Arc::clone(&self.db),
            secrets: Arc::clone(&self.secrets),
            host_keys: Arc::clone(&self.host_keys),
            ssh: self.ssh.clone(),
            ai_ssh_sessions: Arc::clone(&self.ai_ssh_sessions),
            tx: self.ui_tx.clone(),
        });
        self.rt.spawn(async move {
            let _op_guard = MCP_OP_LOCK
                .get_or_init(|| tokio::sync::Mutex::new(()))
                .lock()
                .await;
            if !enable {
                if let Ok(mut guard) = holder.lock()
                    && let Some(h) = guard.take()
                {
                    h.stop();
                }
                let _ = tx.try_send(UiEvent::McpStatusUpdated(McpServerStatus {
                    running: false,
                    url: String::new(),
                    port,
                    token: String::new(),
                }));
                return;
            }
            if let Ok(mut guard) = holder.lock()
                && let Some(prev) = guard.take()
            {
                prev.stop();
            }
            match lc_mcp::start_mcp_server_with_context(port, None, ssh, jobs, Some(bridge)).await {
                Ok(handle) => {
                    let status = handle.status();
                    if let Ok(mut guard) = holder.lock()
                        && let Some(prev) = guard.replace(handle)
                    {
                        prev.stop();
                    }
                    let _ = tx.try_send(UiEvent::McpStatusUpdated(status));
                }
                Err(err) => {
                    let _ = tx.try_send(UiEvent::StatusNotice(format!("启动 MCP 服务失败: {err}")));
                }
            }
        });
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;

    #[allow(clippy::needless_pass_by_value)]
    fn call(name: &str, args: Value) -> AiToolCall {
        AiToolCall {
            id: "c1".to_owned(),
            name: name.to_owned(),
            arguments: args.to_string(),
        }
    }

    #[test]
    fn read_only_inspection_runs_without_approval() {
        assert!(!tool_needs_approval(&call(
            "exec",
            json!({ "command": "ls -la /var/log" })
        )));
        assert!(!tool_needs_approval(&call(
            "read_file",
            json!({ "path": "/etc/hosts" })
        )));
        assert!(!tool_needs_approval(&call(
            "grep",
            json!({ "pattern": "x" })
        )));
        assert!(!tool_needs_approval(&call("list_jobs", json!({}))));
    }

    #[test]
    fn changes_and_writes_need_approval() {
        assert!(tool_needs_approval(&call(
            "exec",
            json!({ "command": "systemctl restart nginx" })
        )));
        assert!(tool_needs_approval(&call(
            "exec",
            json!({ "command": "rm /tmp/a" })
        )));
        assert!(tool_needs_approval(&call(
            "write_file",
            json!({ "path": "/a", "content": "" })
        )));
        assert!(tool_needs_approval(&call(
            "edit_file",
            json!({ "path": "/a" })
        )));
        assert!(tool_needs_approval(&call("upload_file", json!({}))));
    }

    #[tokio::test]
    async fn approval_waits_for_answer_and_cancel_returns_none() {
        let approvals = Arc::new(Mutex::new(HashMap::new()));
        let cancel = CancellationToken::new();
        let waiter = {
            let approvals = Arc::clone(&approvals);
            let cancel = cancel.clone();
            tokio::spawn(async move { wait_for_approval(&approvals, "c1", &cancel).await })
        };
        // Wait until the call is registered, then answer it.
        let sender = loop {
            if let Some(s) = approvals.lock().ok().and_then(|mut m| m.remove("c1")) {
                break s;
            }
            tokio::task::yield_now().await;
        };
        let _ = sender.send(AiToolApproval::AllowForRequest);
        assert_eq!(
            waiter.await.ok().flatten(),
            Some(AiToolApproval::AllowForRequest)
        );

        let waiter = {
            let approvals = Arc::clone(&approvals);
            let cancel = cancel.clone();
            tokio::spawn(async move { wait_for_approval(&approvals, "c2", &cancel).await })
        };
        tokio::task::yield_now().await;
        cancel.cancel();
        assert_eq!(waiter.await.ok().flatten(), None);
        assert!(approvals.lock().is_ok_and(|m| m.is_empty()));
    }
}
