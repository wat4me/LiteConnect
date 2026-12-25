use super::{
    AiProviderProfile, AiTargetHost, AiToolPermission, AiToolRunItem, AiToolRunStatus,
    GpuiBackend, UiEvent,
};
use lc_ai::{
    AiEventSink, AiMessage, AiStreamEvent, AiStreamRequest, AiToolCall, AiToolDefinition,
};
use lc_mcp::McpServerStatus;
use lc_protocol::{SessionId, SshConnectRequest, TerminalEvent};
use lc_ssh::{HostKeyStore, SessionRegistry, TerminalEventSink};
use lc_store::{AppDatabase, SecretProtector};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
}

impl AiEventSink for RoundAiSink {
    fn send(&self, event: AiStreamEvent) {
        if matches!(event, AiStreamEvent::Done { .. }) {
            return;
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

fn build_ssh_tools(permission: AiToolPermission, multi_host: bool) -> Vec<AiToolDefinition> {
    let conn_id_prop = json!({
        "type": "string",
        "description": "Target server connectionId from the system prompt."
    });
    let mut exec_props = json!({
        "command": { "type": "string", "description": "Shell command to execute on the target SSH server." },
        "timeoutSec": { "type": "integer", "description": "Timeout in seconds (5..120, default 30)." }
    });
    let mut exec_req = vec!["command"];
    if multi_host {
        exec_props["connectionId"] = conn_id_prop.clone();
        exec_req.push("connectionId");
    }

    let mut read_props = json!({
        "path": { "type": "string", "description": "Remote file path to read." },
        "maxBytes": { "type": "integer", "description": "Maximum bytes to read (default 65536, max 262144)." }
    });
    let mut read_req = vec!["path"];
    if multi_host {
        read_props["connectionId"] = conn_id_prop.clone();
        read_req.push("connectionId");
    }

    let mut ls_props = json!({
        "path": { "type": "string", "description": "Remote directory path to list (default '/')." }
    });
    let mut ls_req: Vec<&str> = Vec::new();
    if multi_host {
        ls_props["connectionId"] = conn_id_prop.clone();
        ls_req.push("connectionId");
    }

    let mut tools = vec![
        AiToolDefinition {
            name: "exec".to_owned(),
            description: "Execute a shell command over SSH on a connected target server and return exit code, stdout, and stderr.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": exec_props,
                "required": exec_req
            }),
        },
        AiToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a UTF-8 text file over SFTP from a connected target server.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": read_props,
                "required": read_req
            }),
        },
        AiToolDefinition {
            name: "list_dir".to_owned(),
            description: "List entries in a remote directory over SFTP on a connected target server.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": ls_props,
                "required": ls_req
            }),
        },
    ];

    if permission == AiToolPermission::AutoExec {
        let mut write_props = json!({
            "path": { "type": "string", "description": "Remote file path to write." },
            "content": { "type": "string", "description": "Full UTF-8 file content to write." }
        });
        let mut write_req = vec!["path", "content"];
        if multi_host {
            write_props["connectionId"] = conn_id_prop;
            write_req.push("connectionId");
        }
        tools.push(AiToolDefinition {
            name: "write_file".to_owned(),
            description: "Write UTF-8 text content to a remote file over SFTP on a connected target server.".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": write_props,
                "required": write_req
            }),
        });
    }
    tools
}

fn build_agent_system_prompt(
    hosts: &[AiTargetHost],
    connected_map: &HashMap<String, Result<SessionId, String>>,
    permission: AiToolPermission,
) -> String {
    if hosts.is_empty() {
        return "You are LiteConnect AI assistant. Reply concisely in Markdown.".to_owned();
    }
    let mut lines = Vec::new();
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
            "- connectionId=\"{}\" | {} ({}@{}:{}) | status={state}",
            h.connection_id, h.name, h.username, h.host, h.port
        );
        if let Some(note) = h.note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entry.push_str(" | note=");
            entry.push_str(note);
        }
        lines.push(entry);
    }
    let mode_desc = match permission {
        AiToolPermission::AutoExec => {
            "Auto-exec mode: you may run SSH commands and inspect/modify remote files carefully."
        }
        AiToolPermission::ReadOnly => {
            "Read-only mode: only run non-destructive inspection commands, read_file, and list_dir. write_file is disabled."
        }
    };
    format!(
        "You are LiteConnect SSH & DevOps assistant with live SSH/SFTP tool access.\n\
         Target servers:\n{}\n\n\
         Permission mode: {mode_desc}\n\
         Always use the provided tools (`exec`, `read_file`, `list_dir`, `write_file`) to inspect actual server state before answering. Reply concisely in Markdown (Chinese by default).",
        lines.join("\n")
    )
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

#[allow(clippy::too_many_lines)]
async fn execute_ssh_tool(
    call: &AiToolCall,
    hosts: &[AiTargetHost],
    connected_map: &HashMap<String, Result<SessionId, String>>,
    ssh: &SessionRegistry,
    permission: AiToolPermission,
) -> (String, String, bool) {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
    let target = match resolve_target_host(&args, hosts) {
        Ok(h) => h,
        Err(e) => return (String::new(), e, true),
    };
    let host_label = target.name.clone();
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
            match ssh.open_sftp(sid).await {
                Ok(sftp) => match sftp.read_file_bytes(path, max_bytes).await {
                    Ok(bytes) => (
                        host_label,
                        clamp_output(String::from_utf8_lossy(&bytes).into_owned()),
                        false,
                    ),
                    Err(err) => (host_label, format!("READ_ERROR: {err}"), true),
                },
                Err(err) => (host_label, format!("SFTP_ERROR: {err}"), true),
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
                let res = ensure_host_session(
                    &h.connection_id,
                    &db,
                    &secrets,
                    &host_keys,
                    &ssh,
                    &ai_ssh_sessions,
                    &terminal_sessions,
                    &tx,
                )
                .await;
                connected_map.insert(h.connection_id.clone(), res);
            }

            let tools = if target_hosts.is_empty() {
                Vec::new()
            } else {
                build_ssh_tools(permission, target_hosts.len() > 1)
            };
            let system_prompt = build_agent_system_prompt(&target_hosts, &connected_map, permission);
            let mut working_messages = messages;
            let round_sink: Arc<dyn AiEventSink> = Arc::new(RoundAiSink { tx: tx.clone() });
            let mut finished_cleanly = false;

            for _round in 0..MAX_AGENT_ROUNDS {
                if cancel.is_cancelled() {
                    return;
                }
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
                let summary = match client
                    .stream_chat(&req, cancel.clone(), Arc::clone(&round_sink))
                    .await
                {
                    Ok(s) => s,
                    Err(err) => {
                        if !cancel.is_cancelled() {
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

                working_messages.push(AiMessage::assistant_with_tools(
                    summary.content,
                    summary.tool_calls.clone(),
                ));

                for call in &summary.tool_calls {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let mut run = AiToolRunItem {
                        id: if call.id.is_empty() {
                            format!("{request_id}-{}", call.name)
                        } else {
                            call.id.clone()
                        },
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

                    let (host_label, output, is_error) =
                        execute_ssh_tool(call, &target_hosts, &connected_map, &ssh, permission)
                            .await;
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

                    let call_id = if call.id.is_empty() {
                        format!("{request_id}-{}", call.name)
                    } else {
                        call.id.clone()
                    };
                    working_messages.push(AiMessage::tool(call_id, output));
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
        let holder = Arc::clone(&self.mcp_server);
        let ssh = self.ssh.clone();
        let tx = self.ui_tx.clone();
        self.rt.spawn(async move {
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
            match lc_mcp::start_mcp_server(port, None, ssh).await {
                Ok(handle) => {
                    let status = handle.status();
                    if let Ok(mut guard) = holder.lock() {
                        *guard = Some(handle);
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
