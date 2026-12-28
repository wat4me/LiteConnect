use crate::bash_ast::classify_bash_command;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use lc_protocol::{LcError, LcResult, SessionId};
use lc_ssh::SessionRegistry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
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

#[derive(Clone)]
struct McpState {
    token: Arc<String>,
    ssh_registry: SessionRegistry,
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

pub fn builtin_tools() -> Vec<McpToolDefinition> {
    vec![
        McpToolDefinition {
            name: "list_sessions".to_owned(),
            description: "List active Rust SSH sessions managed by LiteConnect".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "classify_bash_command".to_owned(),
            description: "Parse and classify a bash command using native tree-sitter-bash AST"
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" }
                },
                "required": ["command"],
                "additionalProperties": false
            }),
        },
        McpToolDefinition {
            name: "sftp_list_dir".to_owned(),
            description: "List directory entries on an active SSH session via multiplexed SFTP"
                .to_owned(),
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
    ]
}

pub async fn dispatch_tool_call(
    ssh_registry: &SessionRegistry,
    name: &str,
    args: &Value,
) -> LcResult<Value> {
    match name {
        "list_sessions" => {
            let sessions = ssh_registry.list_snapshots().await?;
            serde_json::to_value(sessions)
                .map_err(|err| LcError::Internal(format!("serialize sessions failed: {err}")))
        }
        "classify_bash_command" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| LcError::InvalidInput("missing `command` string".to_owned()))?;
            let result = classify_bash_command(cmd);
            serde_json::to_value(result)
                .map_err(|err| LcError::Internal(format!("serialize classification failed: {err}")))
        }
        "sftp_list_dir" => {
            let session_id = args
                .get("sessionId")
                .and_then(Value::as_str)
                .ok_or_else(|| LcError::InvalidInput("missing `sessionId`".to_owned()))?;
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| LcError::InvalidInput("missing `path`".to_owned()))?;
            let sftp = ssh_registry
                .open_sftp(SessionId::from_raw(session_id))
                .await?;
            let entries = sftp.list_dir(path).await?;
            serde_json::to_value(entries)
                .map_err(|err| LcError::Internal(format!("serialize sftp entries failed: {err}")))
        }
        other => Err(LcError::NotFound(format!("unknown MCP tool `{other}`"))),
    }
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
            "result": { "tools": builtin_tools() }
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

            match dispatch_tool_call(&state.ssh_registry, name, &args).await {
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
