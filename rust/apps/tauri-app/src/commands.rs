// `#[tauri::command]` requires owned/by-value `State<'_, T>` and deserialized arguments.
#![allow(clippy::needless_pass_by_value)]

use crate::AppState;
use crate::resources::AppResourceStats;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_ai::{
    AiChatSummary, AiDiscoveredModel, AiEventSink, AiProtocol, AiStreamEvent, AiStreamRequest,
};
use lc_db::{
    DbBrowseOptions, DbCancelResult, DbColumnInfo, DbConnectionConfig, DbDropReply, DbDropTarget,
    DbIndexInfo, DbQueryOptions, DbQueryReply, DbSessionInfo, DbTableBrowseResult, DbTableInfo,
    DbTestConnectionResult,
};
use lc_docker::{
    DockerAvailability, DockerContainerAction, DockerContainerActionIpcResponse,
    DockerContainerInspectResult, DockerContainerSummary, DockerExecEvent, DockerExecShell,
    DockerExecSink, DockerLogEvent, DockerLogSink, DockerStartExecResult, DockerStartLogsResult,
};
use lc_mcp::{
    BashClassification, McpServerStatus, McpToolDefinition, classify_bash_command, server,
};
use lc_protocol::{
    Connection, Group, KnownHostEntry, LcError, SessionId, SessionSnapshot, SftpEntry,
    SshConnectRequest, TerminalEvent, TerminalSize, TransferEvent, TransferOptions,
    TransferSummary, WireError,
};
use lc_ssh::{
    MonitorData, MonitorEventSink, SftpEditorSaveResult, SftpEditorSnapshot, SftpFileStat,
    SshDiagnoseResult, TerminalEventSink, TransferEventSink, diagnose_connection,
    measure_ssh_latency,
};
use lc_store::{CURRENT_SCHEMA_VERSION, Singletons};
use serde::Serialize;
use serde_json::Value;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppHealth {
    pub app_version: &'static str,
    pub runtime: &'static str,
    pub db_path: String,
    pub schema_version: i64,
    pub encryption_available: bool,
    pub connection_count: usize,
    pub active_session_count: usize,
    pub sftp_session_count: usize,
    pub db_session_count: usize,
}

struct TauriChannelSink {
    channel: Channel<TerminalEvent>,
}

impl fmt::Debug for TauriChannelSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriChannelSink").finish_non_exhaustive()
    }
}

impl TerminalEventSink for TauriChannelSink {
    fn send(&self, event: TerminalEvent) -> bool {
        self.channel.send(event).is_ok()
    }
}

struct TauriTransferSink {
    channel: Channel<TransferEvent>,
}

impl fmt::Debug for TauriTransferSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriTransferSink").finish_non_exhaustive()
    }
}

impl TransferEventSink for TauriTransferSink {
    fn send(&self, event: TransferEvent) {
        let _ = self.channel.send(event);
    }
}

struct TauriAiSink {
    channel: Channel<AiStreamEvent>,
}

impl fmt::Debug for TauriAiSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriAiSink").finish_non_exhaustive()
    }
}

impl AiEventSink for TauriAiSink {
    fn send(&self, event: AiStreamEvent) {
        let _ = self.channel.send(event);
    }
}

struct TauriDockerLogSink {
    channel: Channel<DockerLogEvent>,
}

impl fmt::Debug for TauriDockerLogSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriDockerLogSink").finish_non_exhaustive()
    }
}

impl DockerLogSink for TauriDockerLogSink {
    fn send(&self, event: DockerLogEvent) -> bool {
        self.channel.send(event).is_ok()
    }
}

struct TauriDockerExecSink {
    channel: Channel<DockerExecEvent>,
}

impl fmt::Debug for TauriDockerExecSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriDockerExecSink")
            .finish_non_exhaustive()
    }
}

impl DockerExecSink for TauriDockerExecSink {
    fn send(&self, event: DockerExecEvent) -> bool {
        self.channel.send(event).is_ok()
    }
}

struct TauriMonitorSink {
    channel: Channel<MonitorData>,
}

impl fmt::Debug for TauriMonitorSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TauriMonitorSink").finish_non_exhaustive()
    }
}

impl MonitorEventSink for TauriMonitorSink {
    fn send(&self, data: MonitorData) -> bool {
        self.channel.send(data).is_ok()
    }
}

#[tauri::command]
pub async fn app_health(state: State<'_, AppState>) -> Result<AppHealth, WireError> {
    let (schema_version, connection_count) = {
        let db = state
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        let version = db.schema_version()?;
        let count = db.list_connections_redacted()?.len();
        (version, count)
    };

    let snapshots = state.ssh_registry.list_snapshots().await?;
    let active_session_count = snapshots.len();
    let sftp_session_count = snapshots.iter().filter(|s| s.has_sftp).count();
    let db_session_count = state.db_manager.list_session_count();

    Ok(AppHealth {
        app_version: env!("CARGO_PKG_VERSION"),
        runtime: "rust+tauri-v2",
        db_path: state.db_path.display().to_string(),
        schema_version: schema_version.max(CURRENT_SCHEMA_VERSION),
        encryption_available: state.secrets.is_available(),
        connection_count,
        active_session_count,
        sftp_session_count,
        db_session_count,
    })
}

#[tauri::command]
pub async fn get_app_resource_stats(
    state: State<'_, AppState>,
) -> Result<AppResourceStats, WireError> {
    let snapshots = state.ssh_registry.list_snapshots().await?;
    let ssh_count = snapshots.len();
    let sftp_count = snapshots.iter().filter(|s| s.has_sftp).count();
    let db_count = state.db_manager.list_session_count();
    Ok(state.resources.sample(ssh_count, sftp_count, db_count))
}

#[tauri::command]
pub fn is_encryption_available(state: State<'_, AppState>) -> bool {
    state.secrets.is_available()
}

#[tauri::command]
pub fn list_connections(state: State<'_, AppState>) -> Result<Vec<Connection>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.list_connections_redacted().map_err(WireError::from)
}

#[tauri::command]
pub fn list_groups(state: State<'_, AppState>) -> Result<Vec<Group>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.list_groups().map_err(WireError::from)
}

#[tauri::command]
pub fn save_group(state: State<'_, AppState>, group: Group) -> Result<Group, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_group(&group)?;
    Ok(group)
}

#[tauri::command]
pub fn delete_group(state: State<'_, AppState>, id: String) -> Result<bool, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.delete_group(&id).map_err(WireError::from)
}

#[tauri::command]
pub fn save_connection(
    state: State<'_, AppState>,
    connection: Connection,
) -> Result<Connection, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_connection_sealed(&connection, state.secrets.as_ref())?;
    Ok(connection.redacted_for_list())
}

#[tauri::command]
pub fn delete_connection(state: State<'_, AppState>, id: String) -> Result<bool, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.delete_connection(&id).map_err(WireError::from)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionSecrets {
    pub password: String,
    pub private_key: String,
    pub jump_password: String,
    pub jump_private_key: String,
}

#[tauri::command]
pub fn get_connection_secrets(
    state: State<'_, AppState>,
    id: String,
) -> Result<ConnectionSecrets, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    let conn = db
        .get_connection_unsealed(&id, state.secrets.as_ref())?
        .ok_or_else(|| LcError::NotFound(format!("connection `{id}`")))?;
    Ok(ConnectionSecrets {
        password: conn.profile.password,
        private_key: conn.profile.private_key.unwrap_or_default(),
        jump_password: conn.profile.jump_password.unwrap_or_default(),
        jump_private_key: conn.profile.jump_private_key.unwrap_or_default(),
    })
}

#[tauri::command]
pub fn get_settings_json(state: State<'_, AppState>) -> Result<Option<Value>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.get_singleton(Singletons::SETTINGS)
        .map_err(WireError::from)
}

#[tauri::command]
pub fn set_settings_json(state: State<'_, AppState>, settings: Value) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.set_singleton(Singletons::SETTINGS, &settings)
        .map_err(WireError::from)
}

#[tauri::command]
pub fn get_renderer_state(
    state: State<'_, AppState>,
    key: String,
) -> Result<Option<String>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.get_renderer_state(&key).map_err(WireError::from)
}

#[tauri::command]
pub fn set_renderer_state(
    state: State<'_, AppState>,
    key: String,
    value: Option<String>,
) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.set_renderer_state(&key, value.as_deref())
        .map_err(WireError::from)
}

#[tauri::command]
pub fn list_known_hosts(state: State<'_, AppState>) -> Result<Vec<KnownHostEntry>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.list_known_hosts().map_err(WireError::from)
}

#[tauri::command]
pub fn trust_host_key(
    state: State<'_, AppState>,
    host: String,
    port: u16,
    fingerprint: String,
) -> Result<KnownHostEntry, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.trust_known_host(&host, port, &fingerprint)
        .map_err(WireError::from)
}

#[tauri::command]
pub fn remove_known_host(
    state: State<'_, AppState>,
    host: String,
    port: u16,
) -> Result<bool, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.remove_known_host(&host, port).map_err(WireError::from)
}

#[tauri::command]
pub async fn list_sessions(state: State<'_, AppState>) -> Result<Vec<SessionSnapshot>, WireError> {
    state
        .ssh_registry
        .list_snapshots()
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_connect(
    state: State<'_, AppState>,
    request: SshConnectRequest,
    on_event: Channel<TerminalEvent>,
) -> Result<SessionSnapshot, WireError> {
    let sink: Arc<dyn TerminalEventSink> = Arc::new(TauriChannelSink { channel: on_event });
    state
        .ssh_registry
        .open_ssh_session(request, Arc::clone(&state.host_keys), sink)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_diagnose_connection(
    state: State<'_, AppState>,
    mut request: SshConnectRequest,
) -> Result<SshDiagnoseResult, WireError> {
    // If testing an existing saved connection with blank credentials, fill from DPAPI-sealed DB.
    if let Some(conn_id) = request
        .connection_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        let stored = {
            let db = state
                .db
                .lock()
                .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
            db.get_connection_unsealed(conn_id, state.secrets.as_ref())?
        };
        if let Some(conn) = stored {
            if request.host.trim().is_empty() {
                request.host = conn.profile.host;
                request.port = conn.profile.port;
            }
            if request.username.trim().is_empty() {
                request.username = conn.profile.username;
            }
            if request.password.as_deref().is_none_or(str::is_empty)
                && !conn.profile.password.is_empty()
            {
                request.password = Some(conn.profile.password);
            }
            if request.private_key.as_deref().is_none_or(str::is_empty) {
                request.private_key = conn.profile.private_key;
            }
        }
    }

    Ok(diagnose_connection(&request, Arc::clone(&state.host_keys)).await)
}

/// Loads a saved connection from `SQLite`, decrypts its sealed secrets in Rust, and opens an SSH PTY.
/// Secret values never cross back into the `WebView`.
#[tauri::command]
pub async fn connect_saved_connection(
    state: State<'_, AppState>,
    connection_id: String,
    cols: u32,
    rows: u32,
    on_event: Channel<TerminalEvent>,
) -> Result<SessionSnapshot, WireError> {
    let conn = {
        let db = state
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        db.get_connection_unsealed(&connection_id, state.secrets.as_ref())?
            .ok_or_else(|| LcError::NotFound(format!("connection `{connection_id}`")))?
    };

    let request = SshConnectRequest {
        connection_id: Some(conn.profile.id),
        host: conn.profile.host,
        port: conn.profile.port,
        username: conn.profile.username,
        password: (!conn.profile.password.is_empty()).then_some(conn.profile.password),
        private_key: conn.profile.private_key,
        passphrase: None,
        cols,
        rows,
        keepalive_interval_secs: conn.profile.keepalive_interval.map(u64::from),
        connect_timeout_secs: None,
    };

    let sink: Arc<dyn TerminalEventSink> = Arc::new(TauriChannelSink { channel: on_event });
    state
        .ssh_registry
        .open_ssh_session(request, Arc::clone(&state.host_keys), sink)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_write(
    state: State<'_, AppState>,
    session_id: String,
    data_b64: String,
) -> Result<(), WireError> {
    let bytes = BASE64
        .decode(data_b64)
        .map_err(|err| LcError::InvalidInput(format!("invalid base64 payload: {err}")))?;
    state
        .ssh_registry
        .write_input(SessionId::from_raw(session_id), Bytes::from(bytes))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u32,
    rows: u32,
) -> Result<(), WireError> {
    state
        .ssh_registry
        .resize(SessionId::from_raw(session_id), TerminalSize { cols, rows })
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_close(state: State<'_, AppState>, session_id: String) -> Result<bool, WireError> {
    state
        .ssh_registry
        .close(SessionId::from_raw(session_id))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ssh_exec(
    state: State<'_, AppState>,
    session_id: String,
    command: String,
    timeout_ms: Option<u64>,
) -> Result<String, WireError> {
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(15_000).clamp(1_000, 120_000));
    let out = state
        .ssh_registry
        .exec_command(SessionId::from_raw(session_id), command, timeout)
        .await?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[tauri::command]
pub async fn ssh_measure_latency(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<u64, WireError> {
    measure_ssh_latency(&state.ssh_registry, &SessionId::from_raw(session_id))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub fn monitor_start(
    state: State<'_, AppState>,
    connection_id: String,
    session_id: String,
    interval_ms: Option<u64>,
    on_data: Channel<MonitorData>,
) {
    let sink: Arc<dyn MonitorEventSink> = Arc::new(TauriMonitorSink { channel: on_data });
    state.monitor.start(
        connection_id,
        SessionId::from_raw(session_id),
        interval_ms.unwrap_or(3000),
        sink,
    );
}

#[tauri::command]
pub fn monitor_stop(state: State<'_, AppState>, connection_id: String) {
    state.monitor.stop(&connection_id);
}

// --- Docker over SSH commands (`lc-docker`) ---

#[tauri::command]
pub async fn docker_probe(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<DockerAvailability, WireError> {
    Ok(state.docker.probe(&SessionId::from_raw(session_id)).await)
}

#[tauri::command]
pub async fn docker_list_containers(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<DockerContainerSummary>, WireError> {
    state
        .docker
        .list_containers(&SessionId::from_raw(session_id))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn docker_inspect_container(
    state: State<'_, AppState>,
    session_id: String,
    container_id: String,
) -> Result<DockerContainerInspectResult, WireError> {
    state
        .docker
        .inspect_container(&SessionId::from_raw(session_id), &container_id)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn docker_container_action(
    state: State<'_, AppState>,
    session_id: String,
    container_id: String,
    action: DockerContainerAction,
) -> Result<DockerContainerActionIpcResponse, WireError> {
    Ok(state
        .docker
        .container_action(&SessionId::from_raw(session_id), &container_id, action)
        .await)
}

#[tauri::command]
pub async fn docker_start_container_logs(
    state: State<'_, AppState>,
    session_id: String,
    container_id: String,
    tail: u32,
    follow: bool,
    request_id: String,
    on_event: Channel<DockerLogEvent>,
) -> Result<DockerStartLogsResult, WireError> {
    let sink: Arc<dyn DockerLogSink> = Arc::new(TauriDockerLogSink { channel: on_event });
    Ok(state
        .docker
        .start_container_logs(
            &SessionId::from_raw(session_id),
            &container_id,
            tail,
            follow,
            request_id,
            sink,
        )
        .await)
}

#[tauri::command]
pub fn docker_stop_container_logs(state: State<'_, AppState>, stream_id: String) -> Value {
    state.docker.stop_container_logs(&stream_id);
    serde_json::json!({ "ok": true })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn docker_start_container_exec(
    state: State<'_, AppState>,
    session_id: String,
    container_id: String,
    shell: DockerExecShell,
    request_id: String,
    cols: u32,
    rows: u32,
    on_event: Channel<DockerExecEvent>,
) -> Result<DockerStartExecResult, WireError> {
    let sink: Arc<dyn DockerExecSink> = Arc::new(TauriDockerExecSink { channel: on_event });
    Ok(state
        .docker
        .start_container_exec(
            &SessionId::from_raw(session_id),
            &container_id,
            shell,
            request_id,
            TerminalSize { cols, rows },
            sink,
        )
        .await)
}

#[tauri::command]
pub async fn docker_write_container_exec(
    state: State<'_, AppState>,
    terminal_id: String,
    data_b64: String,
) -> Result<Value, WireError> {
    let bytes = BASE64
        .decode(data_b64)
        .map_err(|err| LcError::InvalidInput(format!("invalid base64 payload: {err}")))?;
    let ok = state
        .docker
        .write_container_exec(&terminal_id, Bytes::from(bytes))
        .await;
    Ok(serde_json::json!({ "ok": ok }))
}

#[tauri::command]
pub async fn docker_resize_container_exec(
    state: State<'_, AppState>,
    terminal_id: String,
    cols: u32,
    rows: u32,
) -> Result<Value, WireError> {
    let ok = state
        .docker
        .resize_container_exec(&terminal_id, TerminalSize { cols, rows })
        .await;
    Ok(serde_json::json!({ "ok": ok }))
}

#[tauri::command]
pub fn docker_stop_container_exec(state: State<'_, AppState>, terminal_id: String) -> Value {
    state.docker.stop_container_exec(&terminal_id);
    serde_json::json!({ "ok": true })
}

// --- Phase 4C: Database commands (`lc-db`: MySQL + PostgreSQL + SSH Tunnel) ---

async fn resolve_ssh_tunnel_session(
    state: &AppState,
    ssh_connection_id: Option<&str>,
) -> Result<Option<SessionId>, LcError> {
    let Some(conn_id) = ssh_connection_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let snapshots = state.ssh_registry.list_snapshots().await?;
    if let Some(existing) = snapshots.into_iter().find(|s| s.connection_id == conn_id) {
        return Ok(Some(existing.session_id));
    }
    Err(LcError::NotFound(format!(
        "SSH tunnel requires an active SSH session for connection `{conn_id}` (please connect the SSH host first)"
    )))
}

#[tauri::command]
pub fn db_list_connections(state: State<'_, AppState>) -> Result<Vec<Value>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.list_db_connections_redacted().map_err(WireError::from)
}

#[tauri::command]
pub fn db_save_connection(
    state: State<'_, AppState>,
    connection: Value,
) -> Result<Value, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_db_connection_sealed(&connection, state.secrets.as_ref())
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_delete_connection(
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, WireError> {
    state.db_manager.disconnect_by_connection_id(&id).await;
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.delete_db_connection(&id).map_err(WireError::from)
}

#[tauri::command]
pub fn db_get_connection_password(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    let conn = db
        .get_db_connection_unsealed(&id, state.secrets.as_ref())?
        .ok_or_else(|| LcError::NotFound(format!("database connection `{id}`")))?;
    Ok(conn
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

#[tauri::command]
pub async fn db_test_connection(
    state: State<'_, AppState>,
    mut config: DbConnectionConfig,
) -> Result<DbTestConnectionResult, WireError> {
    if config.password.is_empty() && !config.id.trim().is_empty() {
        let stored = {
            let db = state
                .db
                .lock()
                .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
            db.get_db_connection_unsealed(&config.id, state.secrets.as_ref())?
        };
        if let Some(prev) = stored
            && let Some(pw) = prev.get("password").and_then(Value::as_str)
        {
            pw.clone_into(&mut config.password);
        }
    }

    let ssh_sid =
        match resolve_ssh_tunnel_session(&state, config.ssh_connection_id.as_deref()).await {
            Ok(sid) => sid,
            Err(err) => {
                return Ok(DbTestConnectionResult {
                    ok: false,
                    latency_ms: None,
                    server_version: None,
                    error: Some(err.to_string()),
                    via_tunnel: Some(true),
                });
            }
        };
    Ok(state.db_manager.test_connection(&config, ssh_sid).await)
}

#[tauri::command]
pub async fn db_connect(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<DbSessionInfo, WireError> {
    let raw = {
        let db = state
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        db.get_db_connection_unsealed(&connection_id, state.secrets.as_ref())?
            .ok_or_else(|| LcError::NotFound(format!("database connection `{connection_id}`")))?
    };
    let config: DbConnectionConfig = serde_json::from_value(raw)
        .map_err(|err| LcError::InvalidInput(format!("invalid database connection: {err}")))?;
    let ssh_sid = resolve_ssh_tunnel_session(&state, config.ssh_connection_id.as_deref()).await?;
    state
        .db_manager
        .connect(config, ssh_sid)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_disconnect(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), WireError> {
    state.db_manager.disconnect(&session_id).await;
    Ok(())
}

#[tauri::command]
pub async fn db_disconnect_by_connection_id(
    state: State<'_, AppState>,
    connection_id: String,
) -> Result<(), WireError> {
    state
        .db_manager
        .disconnect_by_connection_id(&connection_id)
        .await;
    Ok(())
}

#[tauri::command]
pub fn db_get_session(state: State<'_, AppState>, session_id: String) -> Option<DbSessionInfo> {
    state.db_manager.get_session(&session_id)
}

#[tauri::command]
pub async fn db_list_databases(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<String>, WireError> {
    state
        .db_manager
        .list_databases(&session_id)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_list_table_infos(
    state: State<'_, AppState>,
    session_id: String,
    database: Option<String>,
) -> Result<Vec<DbTableInfo>, WireError> {
    state
        .db_manager
        .list_table_infos(&session_id, database.as_deref())
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_get_table_columns(
    state: State<'_, AppState>,
    session_id: String,
    database: String,
    table: String,
) -> Result<Vec<DbColumnInfo>, WireError> {
    state
        .db_manager
        .get_table_columns(&session_id, &database, &table)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_get_table_indexes(
    state: State<'_, AppState>,
    session_id: String,
    database: String,
    table: String,
) -> Result<Vec<DbIndexInfo>, WireError> {
    state
        .db_manager
        .get_table_indexes(&session_id, &database, &table)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_get_create_table(
    state: State<'_, AppState>,
    session_id: String,
    database: String,
    table: String,
) -> Result<String, WireError> {
    state
        .db_manager
        .get_create_table(&session_id, &database, &table)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_browse_table(
    state: State<'_, AppState>,
    session_id: String,
    database: String,
    table: String,
    page: Option<u64>,
    page_size: Option<u64>,
    options: Option<DbBrowseOptions>,
) -> Result<DbTableBrowseResult, WireError> {
    state
        .db_manager
        .browse_table(
            &session_id,
            &database,
            &table,
            page.unwrap_or(1),
            page_size.unwrap_or(100),
            &options.unwrap_or_default(),
        )
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_query(
    state: State<'_, AppState>,
    session_id: String,
    sql: String,
    options: Option<DbQueryOptions>,
) -> Result<DbQueryReply, WireError> {
    Ok(state
        .db_manager
        .query(&session_id, &sql, &options.unwrap_or_default())
        .await)
}

#[tauri::command]
pub fn db_cancel_query(state: State<'_, AppState>, query_id: String) -> DbCancelResult {
    state.db_manager.cancel_query(&query_id)
}

#[tauri::command]
pub async fn db_create_database(
    state: State<'_, AppState>,
    session_id: String,
    name: String,
) -> Result<(), WireError> {
    state
        .db_manager
        .create_database(&session_id, &name)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn db_drop_object(
    state: State<'_, AppState>,
    session_id: String,
    target: DbDropTarget,
) -> Result<DbDropReply, WireError> {
    Ok(state.db_manager.drop_object(&session_id, &target).await)
}

#[tauri::command]
pub fn db_list_query_history(state: State<'_, AppState>) -> Result<Vec<Value>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.list_db_query_history().map_err(WireError::from)
}

#[tauri::command]
pub fn db_push_query_history(
    state: State<'_, AppState>,
    id: String,
    entry: Value,
) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.push_db_query_history(&id, &entry)
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_list_dir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<Vec<SftpEntry>, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    let target = if path.trim().is_empty() {
        sftp.realpath(".").await?
    } else {
        path
    };
    sftp.list_dir(&target).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_realpath(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<String, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    let target = if path.trim().is_empty() { "." } else { &path };
    sftp.realpath(target).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_exists(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    directory_only: Option<bool>,
) -> Result<bool, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.exists(&path, directory_only.unwrap_or(false))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_stat(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<SftpFileStat, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.stat_meta(&path).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_mkdir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<(), WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.mkdir(&path).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_rename(
    state: State<'_, AppState>,
    session_id: String,
    old_path: String,
    new_path: String,
) -> Result<(), WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.rename(&old_path, &new_path)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_delete(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    is_directory: Option<bool>,
) -> Result<(), WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.delete_path(&path, is_directory.unwrap_or(false))
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_chmod(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    mode: String,
) -> Result<(), WireError> {
    let parsed = u32::from_str_radix(mode.trim(), 8)
        .map_err(|_| LcError::InvalidInput(format!("invalid octal mode `{mode}`")))?;
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.chmod(&path, parsed).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_read_file(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<String, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.read_text_file(&path).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_write_file(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    content: String,
) -> Result<(), WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.write_text_file(&path, &content)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_editor_snapshot(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<SftpEditorSnapshot, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.editor_snapshot(&path).await.map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_editor_save(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    content: String,
    revision: String,
) -> Result<SftpEditorSaveResult, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    sftp.editor_save(&path, &content, &revision)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_download(
    app: AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    transfer_id: String,
    remote_path: String,
    local_path: Option<String>,
    on_event: Channel<TransferEvent>,
) -> Result<TransferSummary, WireError> {
    let dest = if let Some(path) = local_path.filter(|p| !p.trim().is_empty()) {
        PathBuf::from(path)
    } else {
        let download_dir = app
            .path()
            .download_dir()
            .map_err(|err| LcError::Storage(format!("cannot resolve download dir: {err}")))?;
        let filename = remote_path
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("download.bin");
        download_dir.join(filename)
    };

    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    let (cancel, _guard) = state.transfers.register(transfer_id.clone());
    let sink: Arc<dyn TransferEventSink> = Arc::new(TauriTransferSink { channel: on_event });

    sftp.pipelined_download(
        &transfer_id,
        &remote_path,
        dest,
        TransferOptions::default(),
        cancel,
        sink,
    )
    .await
    .map_err(WireError::from)
}

#[tauri::command]
pub async fn sftp_upload(
    state: State<'_, AppState>,
    session_id: String,
    transfer_id: String,
    local_path: String,
    remote_path: String,
    on_event: Channel<TransferEvent>,
) -> Result<TransferSummary, WireError> {
    let sftp = state
        .ssh_registry
        .open_sftp(SessionId::from_raw(session_id))
        .await?;
    let (cancel, _guard) = state.transfers.register(transfer_id.clone());
    let sink: Arc<dyn TransferEventSink> = Arc::new(TauriTransferSink { channel: on_event });

    sftp.pipelined_upload(
        &transfer_id,
        PathBuf::from(local_path),
        &remote_path,
        TransferOptions::default(),
        cancel,
        sink,
    )
    .await
    .map_err(WireError::from)
}

#[tauri::command]
pub fn sftp_cancel_transfer(state: State<'_, AppState>, transfer_id: String) -> bool {
    state.transfers.cancel(&transfer_id)
}

// --- Phase 3 & 4B: AI persistence, discovery, and multi-protocol streaming commands ---

#[tauri::command]
pub fn ai_get_settings(state: State<'_, AppState>) -> Result<Option<Value>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.get_ai_settings_unsealed(state.secrets.as_ref())
        .map_err(WireError::from)
}

#[tauri::command]
pub fn ai_set_settings(state: State<'_, AppState>, settings: Value) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_ai_settings_sealed(&settings, state.secrets.as_ref())
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ai_list_models(
    state: State<'_, AppState>,
    base_url: String,
    api_key: String,
    protocol: Option<AiProtocol>,
) -> Result<Vec<AiDiscoveredModel>, WireError> {
    state
        .ai_client
        .list_models(&base_url, &api_key, protocol.unwrap_or_default())
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ai_test_provider(
    state: State<'_, AppState>,
    base_url: String,
    api_key: String,
    protocol: Option<AiProtocol>,
    model: Option<String>,
) -> Result<Value, WireError> {
    state
        .ai_client
        .test_provider(
            &base_url,
            &api_key,
            protocol.unwrap_or_default(),
            model.as_deref(),
        )
        .await?;
    Ok(serde_json::json!({ "ok": true }))
}

#[tauri::command]
pub fn ai_get_session_store(
    state: State<'_, AppState>,
    scope_id: String,
) -> Result<Option<Value>, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.get_ai_session_store(&scope_id).map_err(WireError::from)
}

#[tauri::command]
pub fn ai_set_session_store(
    state: State<'_, AppState>,
    scope_id: String,
    store: Value,
) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_ai_session_store(&scope_id, &store)
        .map_err(WireError::from)
}

#[tauri::command]
pub async fn ai_stream_chat(
    state: State<'_, AppState>,
    request: AiStreamRequest,
    on_event: Channel<AiStreamEvent>,
) -> Result<AiChatSummary, WireError> {
    let (cancel, _guard) = state.ai_streams.register(request.request_id.clone());
    let sink: Arc<dyn AiEventSink> = Arc::new(TauriAiSink { channel: on_event });
    state
        .ai_client
        .stream_chat(&request, cancel, sink)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub fn ai_abort_chat(state: State<'_, AppState>, request_id: String) -> bool {
    state.ai_streams.abort(&request_id)
}

// --- Phase 3: Embedded Axum MCP HTTP server & native tree-sitter-bash ---

#[tauri::command]
pub fn mcp_get_status(state: State<'_, AppState>) -> Result<McpServerStatus, WireError> {
    let guard = state
        .mcp_server
        .lock()
        .map_err(|_| LcError::Internal("mcp mutex poisoned".to_owned()))?;
    Ok(guard.as_ref().map_or_else(
        || McpServerStatus {
            running: false,
            url: String::new(),
            port: 0,
            token: String::new(),
        },
        lc_mcp::McpServerHandle::status,
    ))
}

#[tauri::command]
pub async fn mcp_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
    port: Option<u16>,
) -> Result<McpServerStatus, WireError> {
    if !enabled {
        let mut guard = state
            .mcp_server
            .lock()
            .map_err(|_| LcError::Internal("mcp mutex poisoned".to_owned()))?;
        if let Some(handle) = guard.take() {
            handle.stop();
        }
        return Ok(McpServerStatus {
            running: false,
            url: String::new(),
            port: 0,
            token: String::new(),
        });
    }

    {
        let guard = state
            .mcp_server
            .lock()
            .map_err(|_| LcError::Internal("mcp mutex poisoned".to_owned()))?;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.status());
        }
    }

    let handle =
        lc_mcp::start_mcp_server(port.unwrap_or(18_921), None, state.ssh_registry.clone()).await?;
    let status = handle.status();
    let mut guard = state
        .mcp_server
        .lock()
        .map_err(|_| LcError::Internal("mcp mutex poisoned".to_owned()))?;
    *guard = Some(handle);
    Ok(status)
}

#[tauri::command]
pub fn mcp_list_tools() -> Vec<McpToolDefinition> {
    server::builtin_tools()
}

#[tauri::command]
pub async fn mcp_call_tool(
    state: State<'_, AppState>,
    name: String,
    args: Value,
) -> Result<Value, WireError> {
    server::dispatch_tool_call(&state.ssh_registry, &name, &args)
        .await
        .map_err(WireError::from)
}

#[tauri::command]
pub fn mcp_classify_bash(command: String) -> BashClassification {
    classify_bash_command(&command)
}
