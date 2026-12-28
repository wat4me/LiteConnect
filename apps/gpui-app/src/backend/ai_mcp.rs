use super::store::{load_knowledge_state_in_db, save_knowledge_doc_in_db};
use super::{
    AiKnowledgeMode, AiProviderProfile, AiTargetHost, AiToolPermission, AiToolRunItem,
    AiToolRunStatus, GpuiBackend, UiEvent,
};
use lc_ai::{
    AiEventSink, AiMessage, AiStreamEvent, AiStreamRequest, AiToolCall, AiToolDefinition,
};
use lc_mcp::McpServerStatus;
use lc_protocol::{SessionId, SshConnectRequest, TerminalEvent, TransferOptions};
use lc_ssh::{HostKeyStore, NoopTransferSink, SessionRegistry, TerminalEventSink};
use lc_store::{AppDatabase, SecretProtector};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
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

fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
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
            description: "Execute a shell command over SSH on a connected target server and return exit code, stdout, and stderr.".to_owned(),
            parameters: with_host(
                json!({
                    "command": { "type": "string", "description": "Shell command to execute on the target SSH server." },
                    "timeoutSec": { "type": "integer", "description": "Timeout in seconds (5..120, default 30)." }
                }),
                vec!["command"],
            ),
        },
        AiToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a UTF-8 text file over SFTP from a connected target server (supports optional 1-based offset and limit line range).".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote file path to read." },
                    "offset": { "type": "integer", "description": "Optional 1-based start line number." },
                    "limit": { "type": "integer", "description": "Optional max lines to return." },
                    "maxBytes": { "type": "integer", "description": "Maximum bytes to read (default 65536, max 262144)." }
                }),
                vec!["path"],
            ),
        },
        AiToolDefinition {
            name: "grep".to_owned(),
            description: "Search for a text or regex pattern inside files on the target SSH server.".to_owned(),
            parameters: with_host(
                json!({
                    "pattern": { "type": "string", "description": "Search pattern (extended regex)." },
                    "path": { "type": "string", "description": "Remote directory or file path (default '.')." },
                    "glob": { "type": "string", "description": "Optional filename glob (e.g. '*.conf')." },
                    "caseInsensitive": { "type": "boolean", "description": "Case-insensitive search." },
                    "maxResults": { "type": "integer", "description": "Max matching lines (default 100, max 500)." }
                }),
                vec!["pattern"],
            ),
        },
        AiToolDefinition {
            name: "list_dir".to_owned(),
            description: "List entries in a remote directory over SFTP on a connected target server.".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote directory path to list (default '/')." }
                }),
                Vec::new(),
            ),
        },
    ];

    if permission == AiToolPermission::AutoExec {
        tools.push(AiToolDefinition {
            name: "download_file".to_owned(),
            description: "Download a remote file over SFTP to a local path on the operator's PC.".to_owned(),
            parameters: with_host(
                json!({
                    "remotePath": { "type": "string", "description": "Remote source file path." },
                    "localPath": { "type": "string", "description": "Local destination file path." }
                }),
                vec!["remotePath", "localPath"],
            ),
        });
        tools.push(AiToolDefinition {
            name: "write_file".to_owned(),
            description: "Write UTF-8 text content to a remote file over SFTP on a connected target server.".to_owned(),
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
            description: "Edit a remote UTF-8 text file over SFTP by replacing oldString with newString.".to_owned(),
            parameters: with_host(
                json!({
                    "path": { "type": "string", "description": "Remote file path to edit." },
                    "oldString": { "type": "string", "description": "Exact existing text to replace." },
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
            name: "knowledge_list".to_owned(),
            description: "List server knowledge base documents saved for the target server.".to_owned(),
            parameters: with_host(json!({}), Vec::new()),
        });
        tools.push(AiToolDefinition {
            name: "knowledge_read".to_owned(),
            description: "Read a server knowledge base document by documentId.".to_owned(),
            parameters: with_host(
                json!({
                    "documentId": { "type": "string", "description": "Document ID from knowledge_list or the system prompt." }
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
         Always use the provided tools to inspect actual server state before answering. Reply concisely in Markdown (Chinese by default).",
        lines.join("\n")
    );
    if !kb_sections.is_empty() {
        prompt.push_str(
            "\n\n## Server Knowledge Base\n\
             Use `knowledge_read` to open full documents listed below as needed.\n",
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
            .ok_or_else(|| format!("SCOPE_DENIED: connectionId `{cid}` is not attached to this conversation"));
    }
    if hosts.len() == 1 {
        return Ok(&hosts[0]);
    }
    Err("SCOPE_DENIED: specify connectionId when multiple hosts are attached".to_owned())
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn execute_ssh_tool(
    call: &AiToolCall,
    hosts: &[AiTargetHost],
    connected_map: &HashMap<String, Result<SessionId, String>>,
    ssh: &SessionRegistry,
    db: &Arc<Mutex<AppDatabase>>,
    tx: &async_channel::Sender<UiEvent>,
    permission: AiToolPermission,
    cancel: &CancellationToken,
) -> (String, String, bool) {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
    let target = match resolve_target_host(&args, hosts) {
        Ok(h) => h,
        Err(e) => return (String::new(), e, true),
    };
    let host_label = target.name.clone();

    // Knowledge base tools operate on local SQLite and do not require an open SSH session.
    match call.name.as_str() {
        "knowledge_list" => {
            if target.knowledge_mode == AiKnowledgeMode::Off {
                return (
                    host_label,
                    "KNOWLEDGE_DISABLED: enable knowledge base for this host first".to_owned(),
                    true,
                );
            }
            let Ok(guard) = db.lock() else {
                return (host_label, "KNOWLEDGE_UNAVAILABLE".to_owned(), true);
            };
            let (_, docs) = load_knowledge_state_in_db(&guard, &target.knowledge_scope);
            let list: Vec<Value> = docs
                .iter()
                .map(|d| {
                    json!({
                        "id": d.id,
                        "title": d.title,
                        "revision": d.revision,
                        "alwaysInclude": d.always_include,
                        "chars": d.content.chars().count(),
                    })
                })
                .collect();
            return (host_label, json!(list).to_string(), false);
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
            let Ok(guard) = db.lock() else {
                return (host_label, "KNOWLEDGE_UNAVAILABLE".to_owned(), true);
            };
            let (_, docs) = load_knowledge_state_in_db(&guard, &target.knowledge_scope);
            if let Some(doc) = docs.into_iter().find(|d| d.id == doc_id) {
                let out = format!("# {}\n(id={} rev={})\n\n{}", doc.title, doc.id, doc.revision, doc.content);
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
                    "KNOWLEDGE_READ_ONLY: switch AI knowledge usage to 读写 before saving".to_owned(),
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
                let Ok(guard) = db.lock() else {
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
                    let _ = tx.try_send(UiEvent::AiKnowledgeChanged);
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

    let sid = match connected_map.get(&target.connection_id) {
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
                return (host_label, "INVALID_ARGUMENTS: command is required".to_owned(), true);
            }
            if permission == AiToolPermission::ReadOnly {
                let classification = lc_mcp::classify_bash_command(cmd);
                if classification.risk != lc_mcp::BashRiskLevel::ReadOnly {
                    return (
                        host_label,
                        format!(
                            "READONLY_MODE: blocked command classified as {:?} ({})",
                            classification.risk, classification.reason
                        ),
                        true,
                    );
                }
            }
            let timeout_secs = args
                .get("timeoutSec")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .clamp(5, 120);
            match ssh
                .exec_command(sid, cmd, Duration::from_secs(timeout_secs))
                .await
            {
                Ok(res) => {
                    let stdout = String::from_utf8_lossy(&res.stdout);
                    let stderr = String::from_utf8_lossy(&res.stderr);
                    let exit = res.exit_code.unwrap_or(0);
                    let mut out = format!("exit_code: {exit}");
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
            let path = args.get("path").and_then(Value::as_str).unwrap_or("").trim();
            if path.is_empty() {
                return (host_label, "INVALID_ARGUMENTS: path is required".to_owned(), true);
            }
            let max_bytes = args
                .get("maxBytes")
                .and_then(Value::as_u64)
                .unwrap_or(65_536)
                .clamp(1, 262_144);
            let offset = args
                .get("offset")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp.read_file_bytes(path, max_bytes).await {
                    Ok(bytes) => {
                        let full = String::from_utf8_lossy(&bytes);
                        let sliced = if offset.is_some() || limit.is_some() {
                            let start = offset.unwrap_or(1).saturating_sub(1);
                            let lines: Vec<&str> = full.lines().collect();
                            let count = limit.unwrap_or(lines.len());
                            lines
                                .into_iter()
                                .skip(start)
                                .take(count)
                                .enumerate()
                                .map(|(i, l)| format!("{}: {l}", start + i + 1))
                                .collect::<Vec<_>>()
                                .join("\n")
                        } else {
                            full.into_owned()
                        };
                        (host_label, clamp_output(sliced), false)
                    }
                    Err(err) => (host_label, format!("READ_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "grep" => {
            let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
            if pattern.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: pattern is required".to_owned(),
                    true,
                );
            }
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(".");
            let max_results = args
                .get("maxResults")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 500);
            let ci = args
                .get("caseInsensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let include = args
                .get("glob")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|g| format!(" --include={}", shell_single_quote(g)))
                .unwrap_or_default();
            let flag_i = if ci { " -i" } else { "" };
            let cmd = format!(
                "grep -rnE{flag_i}{include} -- {} {} 2>/dev/null | head -n {max_results}",
                shell_single_quote(pattern),
                shell_single_quote(path)
            );
            match ssh.exec_command(sid, &cmd, Duration::from_secs(30)).await {
                Ok(res) => {
                    let stdout = String::from_utf8_lossy(&res.stdout).into_owned();
                    let out = if stdout.trim().is_empty() {
                        "(no matches)".to_owned()
                    } else {
                        clamp_output(stdout)
                    };
                    (host_label, out, false)
                }
                Err(err) => (host_label, format!("GREP_ERROR: {err}"), true),
            }
        }
        "list_dir" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("/");
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp.list_dir(path).await {
                    Ok(entries) => {
                        let lines: Vec<String> = entries
                            .into_iter()
                            .take(200)
                            .map(|e| {
                                let kind = if e.is_dir { "d" } else { "-" };
                                format!("{kind} {:>10} {}", e.size, e.name)
                            })
                            .collect();
                        (host_label, clamp_output(lines.join("\n")), false)
                    }
                    Err(err) => (host_label, format!("LIST_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "download_file" => {
            if permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: download_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let remote = args
                .get("remotePath")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let local = args
                .get("localPath")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if remote.is_empty() || local.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: remotePath and localPath are required".to_owned(),
                    true,
                );
            }
            let local_path = std::path::Path::new(local);
            let has_parent_dir = local_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
            if has_parent_dir {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: localPath must not contain '..' traversal".to_owned(),
                    true,
                );
            }
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp
                    .pipelined_download(
                        &uuid::Uuid::new_v4().to_string(),
                        remote,
                        local,
                        TransferOptions::default(),
                        cancel.child_token(),
                        Arc::new(NoopTransferSink),
                    )
                    .await
                {
                    Ok(summary) => (
                        host_label,
                        format!(
                            "Downloaded {remote} -> {local} ({} bytes)",
                            summary.total_bytes
                        ),
                        false,
                    ),
                    Err(err) => (host_label, format!("DOWNLOAD_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "write_file" => {
            if permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: write_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let path = args.get("path").and_then(Value::as_str).unwrap_or("").trim();
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                return (host_label, "INVALID_ARGUMENTS: path is required".to_owned(), true);
            }
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp.write_file_bytes(path, content.as_bytes()).await {
                    Ok(()) => (
                        host_label,
                        format!("Wrote {} bytes to {path}", content.len()),
                        false,
                    ),
                    Err(err) => (host_label, format!("WRITE_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "edit_file" => {
            if permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: edit_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let path = args.get("path").and_then(Value::as_str).unwrap_or("").trim();
            let old_s = args.get("oldString").and_then(Value::as_str).unwrap_or("");
            let new_s = args.get("newString").and_then(Value::as_str).unwrap_or("");
            let replace_all = args
                .get("replaceAll")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if path.is_empty() || old_s.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: path and oldString are required".to_owned(),
                    true,
                );
            }
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp.read_text_file(path).await {
                    Ok(existing) => {
                        let count = existing.matches(old_s).count();
                        if count == 0 {
                            return (
                                host_label,
                                format!("EDIT_NOT_FOUND: oldString not found in {path}"),
                                true,
                            );
                        }
                        if count > 1 && !replace_all {
                            return (
                                host_label,
                                format!(
                                    "EDIT_AMBIGUOUS: oldString matched {count} times in {path}; provide more context or set replaceAll=true"
                                ),
                                true,
                            );
                        }
                        let updated = if replace_all {
                            existing.replace(old_s, new_s)
                        } else {
                            existing.replacen(old_s, new_s, 1)
                        };
                        match sftp.write_text_file(path, &updated).await {
                            Ok(()) => (
                                host_label,
                                format!(
                                    "Edited {path} ({} replacement(s), {} -> {} bytes)",
                                    if replace_all { count } else { 1 },
                                    existing.len(),
                                    updated.len()
                                ),
                                false,
                            ),
                            Err(err) => (host_label, format!("EDIT_WRITE_ERROR: {err}"), true),
                        }
                    }
                    Err(err) => (host_label, format!("EDIT_READ_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        "upload_file" => {
            if permission == AiToolPermission::ReadOnly {
                return (
                    host_label,
                    "READONLY_MODE: upload_file is disabled in read-only mode".to_owned(),
                    true,
                );
            }
            let local = args
                .get("localPath")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let remote = args
                .get("remotePath")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if local.is_empty() || remote.is_empty() {
                return (
                    host_label,
                    "INVALID_ARGUMENTS: localPath and remotePath are required".to_owned(),
                    true,
                );
            }
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp
                    .pipelined_upload(
                        &uuid::Uuid::new_v4().to_string(),
                        local,
                        remote,
                        TransferOptions::default(),
                        cancel.child_token(),
                        Arc::new(NoopTransferSink),
                    )
                    .await
                {
                    Ok(summary) => (
                        host_label,
                        format!(
                            "Uploaded {local} -> {remote} ({} bytes)",
                            summary.total_bytes
                        ),
                        false,
                    ),
                    Err(err) => (host_label, format!("UPLOAD_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
            }
        }
        other => (host_label, format!("UNKNOWN_TOOL: {other}"), true),
    }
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

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn send_ai_agent_stream(
        &self,
        request_id: String,
        profile: AiProviderProfile,
        messages: Vec<AiMessage>,
        target_hosts: Vec<AiTargetHost>,
        terminal_sessions: HashMap<String, SessionId>,
        permission: AiToolPermission,
    ) {
        let client = self.ai_client.clone();
        let tracker = self.ai_streams.clone();
        let tx = self.ui_tx.clone();
        let db = Arc::clone(&self.db);
        let secrets = Arc::clone(&self.secrets);
        let host_keys = Arc::clone(&self.host_keys);
        let ssh = self.ssh.clone();
        let ai_ssh_sessions = Arc::clone(&self.ai_ssh_sessions);

        self.rt.spawn(async move {
            let (cancel, _guard) = tracker.register(request_id.clone());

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
                working_messages.push(AiMessage::assistant_with_tools(
                    summary.content,
                    summary.tool_calls.clone(),
                ));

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
                        res = execute_ssh_tool(
                            call,
                            &target_hosts,
                            &connected_map,
                            &ssh,
                            &db,
                            &tx,
                            permission,
                            &cancel,
                        ) => res,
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

    pub fn abort_ai_stream(&self, request_id: &str) {
        let _ = self.ai_streams.abort(request_id);
    }

    // --- MCP ---

    pub fn toggle_mcp(&self, enable: bool, port: u16) {
        static MCP_OP_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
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
            match lc_mcp::start_mcp_server(port, None, ssh).await {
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
