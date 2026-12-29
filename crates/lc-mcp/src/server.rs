use crate::bash_ast::classify_bash_command;
use crate::jobs::{McpJobStore, StartJobRequest};
use crate::tools::{
    GrepOptions, MAX_STDIN_BYTES, check_catastrophic_command, download_remote_file,
    edit_remote_file, grep_remote_files, list_remote_dir_formatted, read_remote_file_window,
    upload_remote_file, write_remote_file,
};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::{ExecOptions, SessionRegistry};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::info;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub running: bool,
    pub url: String,
    pub port: u16,
    pub token: String,
}

/// Optional host-level bridge implemented by the desktop app to expose saved connections
/// and connect-by-id/name over MCP without coupling `lc-mcp` to `lc-store`.
pub trait McpHostBridge: Send + Sync + std::fmt::Debug + 'static {
    fn list_connections(&self) -> LcResult<Value>;
    fn list_groups(&self) -> LcResult<Value>;
    fn connect(
        &self,
        connection_id: Option<String>,
        name: Option<String>,
    ) -> Pin<Box<dyn Future<Output = LcResult<Value>> + Send + '_>>;
}

#[derive(Clone)]
struct McpState {
    token: Arc<String>,
    ssh_registry: SessionRegistry,
    jobs: McpJobStore,
    host_bridge: Option<Arc<dyn McpHostBridge>>,
}

/// Running handle to the embedded loopback Axum MCP HTTP server.
#[derive(Debug)]
pub struct McpServerHandle {
    pub addr: SocketAddr,
    pub token: String,
    cancel: CancellationToken,
}

impl McpServerHandle {
    pub fn status(&self) -> McpServerStatus {
        McpServerStatus {
            running: !self.cancel.is_cancelled(),
            url: format!("http://{}/mcp", self.addr),
            port: self.addr.port(),
            token: self.token.clone(),
        }
    }

    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Starts the embedded loopback HTTP MCP JSON-RPC 2.0 server (`127.0.0.1:<port>`).
/// Passing `port = 0` binds an ephemeral OS port (ideal for tests).
pub async fn start_mcp_server(
    port: u16,
    token: Option<String>,
    ssh_registry: SessionRegistry,
) -> LcResult<McpServerHandle> {
    start_mcp_server_with_context(port, token, ssh_registry, McpJobStore::new(), None).await
}

/// Starts the MCP HTTP server sharing an application-wide `McpJobStore` and optional `McpHostBridge`.
pub async fn start_mcp_server_with_context(
    port: u16,
    token: Option<String>,
    ssh_registry: SessionRegistry,
    jobs: McpJobStore,
    host_bridge: Option<Arc<dyn McpHostBridge>>,
) -> LcResult<McpServerHandle> {
    let bearer = token
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|err| LcError::Internal(format!("failed to bind MCP HTTP port {port}: {err}")))?;
    let addr = listener
        .local_addr()
        .map_err(|err| LcError::Internal(format!("failed to read MCP listener address: {err}")))?;

    let cancel = CancellationToken::new();
    let shutdown_token = cancel.clone();
    let state = McpState {
        token: Arc::new(bearer.clone()),
        ssh_registry,
        jobs,
        host_bridge,
    };

    let router = Router::new()
        .route("/health", get(handle_health))
        .route("/mcp", post(handle_rpc))
        .with_state(state);

    tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            shutdown_token.cancelled().await;
        });
        if let Err(err) = server.await {
            tracing::warn!(error = %err, "MCP HTTP server exited with error");
        }
    });

    info!(%addr, "embedded Rust MCP HTTP server started");
    Ok(McpServerHandle {
        addr,
        token: bearer,
        cancel,
    })
}

#[allow(clippy::too_many_lines)]
pub fn builtin_tools_for(has_host_bridge: bool) -> Vec<McpToolDefinition> {
    let mut tools = Vec::new();
    if has_host_bridge {
        tools.push(McpToolDefinition {
            name: "list_connections".to_owned(),
            description: "List saved SSH connections (id, name, host, port, username, group). Never exposes passwords or private keys.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        });
        tools.push(McpToolDefinition {
            name: "list_groups".to_owned(),
            description: "List saved connection groups and member connection ids.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        });
        tools.push(McpToolDefinition {
            name: "connect".to_owned(),
            description: "Open an SSH session for a saved host by connectionId or exact saved name; reuses an existing open session if already connected.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "connectionId": { "type": "string", "description": "Saved connection id from list_connections." },
                    "name": { "type": "string", "description": "Exact saved connection name when connectionId is omitted." }
                },
                "additionalProperties": false
            }),
        });
    }

    tools.extend([
        McpToolDefinition {
            name: "list_sessions".to_owned(),
            description: "List active SSH sessions managed by LiteConnect.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "disconnect".to_owned(),
            description: "Close an open SSH session by sessionId.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" }
                },
                "required": ["sessionId"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "exec".to_owned(),
            description: "Run a non-interactive command on an open SSH session. Supports optional stdin and background=true (returns jobId immediately; inspect via get_job/list_jobs, stop via cancel_job).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Open SSH session id from list_sessions or connect." },
                    "command": { "type": "string", "description": "Remote shell command." },
                    "stdin": { "type": "string", "description": "Optional one-shot stdin bytes followed by EOF (max 64 KiB)." },
                    "timeoutMs": { "type": "integer", "description": "Foreground timeout in milliseconds (1000..600000, default 30000)." },
                    "background": { "type": "boolean", "description": "Run asynchronously and return jobId immediately." },
                    "jobTimeoutMs": { "type": "integer", "description": "Background job timeout in ms (1000..7200000, default 1800000)." }
                },
                "required": ["sessionId", "command"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "list_jobs".to_owned(),
            description: "List recent background and scheduled SSH exec jobs.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "get_job".to_owned(),
            description: "Get status and captured stdout/stderr for a background SSH exec job.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "jobId": { "type": "string" }
                },
                "required": ["jobId"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "cancel_job".to_owned(),
            description: "Cancel a running or scheduled background SSH exec job.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "jobId": { "type": "string" }
                },
                "required": ["jobId"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a line-numbered slice of a remote text file over SFTP (default first 200 lines, capped at 50 KiB).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "path": { "type": "string" },
                    "startLine": { "type": "integer", "description": "1-based starting line (default 1)." },
                    "limit": { "type": "integer", "description": "Max lines to return (1..500, default 200)." },
                    "maxBytes": { "type": "integer", "description": "Max bytes to read (default 51200, max 262144)." },
                    "lineNumbers": { "type": "boolean", "description": "Prefix lines with line number + tab (default true)." }
                },
                "required": ["sessionId", "path"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "write_file".to_owned(),
            description: "Create or overwrite a UTF-8 remote file over SFTP (max 256 KiB).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["sessionId", "path", "content"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "edit_file".to_owned(),
            description: "Replace an exact string in an existing remote text file over SFTP.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "path": { "type": "string" },
                    "oldString": { "type": "string" },
                    "newString": { "type": "string" },
                    "replaceAll": { "type": "boolean" }
                },
                "required": ["sessionId", "path", "oldString", "newString"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "list_dir".to_owned(),
            description: "List directory entries on an active SSH session via multiplexed SFTP (capped at 400 entries).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "path": { "type": "string" }
                },
                "required": ["sessionId", "path"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "grep".to_owned(),
            description: "Search remote files with rg (fallback grep). Supports contextLines (-C) and tailBytes (search last N bytes of large logs with true line numbers).".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "path": { "type": "string" },
                    "pattern": { "type": "string" },
                    "include": { "type": "string", "description": "Optional filename glob such as *.log or *.conf." },
                    "caseInsensitive": { "type": "boolean" },
                    "contextLines": { "type": "integer", "description": "Lines of context around each match (0..10)." },
                    "tailBytes": { "type": "integer", "description": "Search only the last N bytes of each file (max 8 MiB)." },
                    "maxResults": { "type": "integer", "description": "Max output lines (default 100, max 500)." }
                },
                "required": ["sessionId", "path", "pattern"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "download_file".to_owned(),
            description: "Download a remote file over SFTP to the operator PC. Omit localPath to save into the default Downloads folder.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "remotePath": { "type": "string" },
                    "localPath": { "type": "string" }
                },
                "required": ["sessionId", "remotePath"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "upload_file".to_owned(),
            description: "Upload a local file from the operator PC to a remote path over SFTP.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "localPath": { "type": "string" },
                    "remotePath": { "type": "string" }
                },
                "required": ["sessionId", "localPath", "remotePath"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "classify_bash_command".to_owned(),
            description: "Parse and classify a bash command using native tree-sitter-bash AST.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        },
    ]);
    tools
}

pub fn builtin_tools() -> Vec<McpToolDefinition> {
    builtin_tools_for(false)
}

#[allow(clippy::too_many_lines)]
pub async fn dispatch_tool_call_with_context(
    ssh_registry: &SessionRegistry,
    jobs: &McpJobStore,
    host_bridge: Option<&Arc<dyn McpHostBridge>>,
    name: &str,
    args: &Value,
) -> LcResult<Value> {
    match name {
        "list_connections" => {
            let bridge = host_bridge.ok_or_else(|| {
                LcError::NotFound(
                    "list_connections is unavailable in standalone MCP mode".to_owned(),
                )
            })?;
            bridge.list_connections()
        }
        "list_groups" => {
            let bridge = host_bridge.ok_or_else(|| {
                LcError::NotFound("list_groups is unavailable in standalone MCP mode".to_owned())
            })?;
            bridge.list_groups()
        }
        "connect" => {
            let bridge = host_bridge.ok_or_else(|| {
                LcError::NotFound("connect is unavailable in standalone MCP mode".to_owned())
            })?;
            let cid = args
                .get("connectionId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let conn_name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            bridge.connect(cid, conn_name).await
        }
        "list_sessions" => {
            let sessions = ssh_registry.list_snapshots().await?;
            serde_json::to_value(sessions)
                .map_err(|err| LcError::Internal(format!("serialize sessions failed: {err}")))
        }
        "disconnect" => {
            let session_id = req_str(args, "sessionId")?;
            jobs.cancel_for_session(session_id);
            let closed = ssh_registry.close(SessionId::from_raw(session_id)).await?;
            Ok(json!({ "sessionId": session_id, "closed": closed }))
        }
        "classify_bash_command" => {
            let cmd = req_str(args, "command")?;
            let result = classify_bash_command(cmd);
            serde_json::to_value(result)
                .map_err(|err| LcError::Internal(format!("serialize classification failed: {err}")))
        }
        "exec" => {
            let session_id = req_str(args, "sessionId")?;
            let cmd = req_str(args, "command")?;
            if let Some(reason) = check_catastrophic_command(cmd) {
                return Err(LcError::InvalidInput(format!(
                    "FORBIDDEN_COMMAND: {reason}"
                )));
            }
            let stdin = args
                .get("stdin")
                .and_then(Value::as_str)
                .map(|s| s.as_bytes().to_vec());
            if let Some(ref bytes) = stdin
                && bytes.len() > MAX_STDIN_BYTES
            {
                return Err(LcError::InvalidInput(format!(
                    "stdin exceeds max {MAX_STDIN_BYTES} bytes"
                )));
            }
            let background = args
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if background {
                let job_timeout_ms =
                    args.get("jobTimeoutMs")
                        .and_then(Value::as_u64)
                        .or_else(|| {
                            args.get("jobTimeoutSec")
                                .and_then(Value::as_u64)
                                .map(|s| s.saturating_mul(1000))
                        });
                let summary = jobs
                    .start_background_job(
                        ssh_registry.clone(),
                        StartJobRequest {
                            session_id: SessionId::from_raw(session_id),
                            connection_id: None,
                            connection_name: None,
                            command: cmd.to_owned(),
                            stdin,
                            timeout_ms: job_timeout_ms,
                            note: None,
                            ai_scope_id: None,
                        },
                    )
                    .map_err(LcError::Internal)?;
                return serde_json::to_value(summary)
                    .map_err(|err| LcError::Internal(err.to_string()));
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
            let out = ssh_registry
                .exec_command_with_options(
                    SessionId::from_raw(session_id),
                    cmd,
                    ExecOptions {
                        timeout: Duration::from_millis(timeout_ms),
                        stdin,
                        max_output_bytes: 256 * 1024,
                        cancel: None,
                    },
                )
                .await?;
            Ok(json!({
                "sessionId": session_id,
                "exitCode": out.exit_code,
                "signal": out.signal,
                "stdout": String::from_utf8_lossy(&out.stdout),
                "stderr": String::from_utf8_lossy(&out.stderr),
                "truncated": out.truncated,
            }))
        }
        "list_jobs" => {
            let summaries = jobs.list_summaries();
            serde_json::to_value(summaries).map_err(|err| LcError::Internal(err.to_string()))
        }
        "get_job" => {
            let job_id = req_str(args, "jobId")?;
            let detail = jobs
                .get_detail(job_id)
                .ok_or_else(|| LcError::NotFound(format!("job `{job_id}` not found")))?;
            serde_json::to_value(detail).map_err(|err| LcError::Internal(err.to_string()))
        }
        "cancel_job" => {
            let job_id = req_str(args, "jobId")?;
            let ok = jobs.cancel(job_id);
            if !ok {
                return Err(LcError::NotFound(format!("job `{job_id}` not found")));
            }
            Ok(json!({ "jobId": job_id, "cancelled": true }))
        }
        "read_file" => {
            let session_id = req_str(args, "sessionId")?;
            let path = req_str(args, "path")?;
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
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let res =
                read_remote_file_window(&sftp, path, start_line, limit, max_bytes, line_numbers)
                    .await
                    .map_err(LcError::InvalidInput)?;
            Ok(json!({
                "path": path,
                "startLine": res.start_line,
                "endLine": res.end_line,
                "totalLines": res.total_lines,
                "truncated": res.truncated,
                "content": res.text,
            }))
        }
        "write_file" => {
            let session_id = req_str(args, "sessionId")?;
            let path = req_str(args, "path")?;
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| LcError::InvalidInput("missing `content`".to_owned()))?;
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let bytes = write_remote_file(&sftp, path, content)
                .await
                .map_err(LcError::InvalidInput)?;
            Ok(json!({ "path": path, "bytesWritten": bytes }))
        }
        "edit_file" => {
            let session_id = req_str(args, "sessionId")?;
            let path = req_str(args, "path")?;
            let old_s = req_str(args, "oldString")?;
            let new_s = args
                .get("newString")
                .and_then(Value::as_str)
                .ok_or_else(|| LcError::InvalidInput("missing `newString`".to_owned()))?;
            let replace_all = args
                .get("replaceAll")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let (replacements, before_bytes, after_bytes) =
                edit_remote_file(&sftp, path, old_s, new_s, replace_all)
                    .await
                    .map_err(LcError::InvalidInput)?;
            Ok(json!({
                "path": path,
                "replacements": replacements,
                "beforeBytes": before_bytes,
                "afterBytes": after_bytes,
            }))
        }
        "list_dir" | "sftp_list_dir" => {
            let session_id = req_str(args, "sessionId")?;
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("/");
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            if name == "sftp_list_dir" {
                let entries = sftp.list_dir(path).await?;
                return serde_json::to_value(entries).map_err(|err| {
                    LcError::Internal(format!("serialize sftp entries failed: {err}"))
                });
            }
            let listing = list_remote_dir_formatted(&sftp, path)
                .await
                .map_err(LcError::InvalidInput)?;
            Ok(json!({ "path": path, "entries": listing }))
        }
        "grep" => {
            let session_id = req_str(args, "sessionId")?;
            let path = req_str(args, "path")?;
            let pattern = req_str(args, "pattern")?;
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
            let out = grep_remote_files(
                ssh_registry,
                SessionId::from_raw(session_id),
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
            .map_err(LcError::InvalidInput)?;
            Ok(json!({ "path": path, "matches": out }))
        }
        "download_file" => {
            let session_id = req_str(args, "sessionId")?;
            let remote = req_str(args, "remotePath")?;
            let local = args.get("localPath").and_then(Value::as_str);
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let (saved, bytes) =
                download_remote_file(&sftp, remote, local, CancellationToken::new())
                    .await
                    .map_err(LcError::InvalidInput)?;
            Ok(json!({
                "remotePath": remote,
                "localPath": saved.to_string_lossy(),
                "bytes": bytes,
            }))
        }
        "upload_file" => {
            let session_id = req_str(args, "sessionId")?;
            let local = req_str(args, "localPath")?;
            let remote = req_str(args, "remotePath")?;
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let bytes = upload_remote_file(&sftp, local, remote, CancellationToken::new())
                .await
                .map_err(LcError::InvalidInput)?;
            Ok(json!({
                "localPath": local,
                "remotePath": remote,
                "bytes": bytes,
            }))
        }
        other => Err(LcError::NotFound(format!("unknown MCP tool `{other}`"))),
    }
}

pub async fn dispatch_tool_call(
    ssh_registry: &SessionRegistry,
    name: &str,
    args: &Value,
) -> LcResult<Value> {
    dispatch_tool_call_with_context(ssh_registry, &McpJobStore::new(), None, name, args).await
}

fn req_str<'a>(args: &'a Value, field: &str) -> LcResult<&'a str> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LcError::InvalidInput(format!("missing `{field}` string")))
}

async fn handle_health() -> Json<Value> {
    Json(json!({ "ok": true, "engine": "liteconnect-rust-mcp" }))
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

async fn handle_rpc(
    State(state): State<McpState>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> (StatusCode, Json<Value>) {
    if !is_authorized(&headers, state.token.as_str()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": req.id,
                "error": { "code": -32001, "message": "Unauthorized" }
            })),
        );
    }

    let payload = match req.method.as_str() {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req.id,
            "result": {
                "protocolVersion": "2024-11-05",
                "serverInfo": { "name": "liteconnect-rust-mcp", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} }
            }
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req.id,
            "result": { "tools": builtin_tools_for(state.host_bridge.is_some()) }
        }),
        "tools/call" => {
            let name = req
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match dispatch_tool_call_with_context(
                &state.ssh_registry,
                &state.jobs,
                state.host_bridge.as_ref(),
                name,
                &args,
            )
            .await
            {
                Ok(data) => {
                    let text = serde_json::to_string_pretty(&data).unwrap_or_default();
                    json!({
                        "jsonrpc": "2.0",
                        "id": req.id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }
                    })
                }
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": req.id,
                    "result": {
                        "content": [{ "type": "text", "text": err.to_string() }],
                        "isError": true
                    }
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": req.id,
            "error": { "code": -32601, "message": format!("Method not found: {other}") }
        }),
    };

    (StatusCode::OK, Json(payload))
}

fn is_authorized(headers: &HeaderMap, expected_token: &str) -> bool {
    let Some(raw) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    provided.len() == expected_token.len()
        && bool::from(provided.as_bytes().ct_eq(expected_token.as_bytes()))
}
