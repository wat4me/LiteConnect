// `#[tauri::command]` requires owned/by-value `State<'_, T>` and deserialized arguments.
#![allow(clippy::needless_pass_by_value)]

use crate::AppState;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use lc_protocol::{
    Connection, Group, KnownHostEntry, LcError, SessionId, SessionSnapshot, SshConnectRequest,
    TerminalEvent, TerminalSize, WireError,
};
use lc_ssh::TerminalEventSink;
use lc_store::CURRENT_SCHEMA_VERSION;
use serde::Serialize;
use std::fmt;
use std::sync::Arc;
use tauri::State;
use tauri::ipc::Channel;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppHealth {
    pub app_version: &'static str,
    pub runtime: &'static str,
    pub db_path: String,
    pub schema_version: i64,
    pub connection_count: usize,
    pub active_session_count: usize,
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

    let active_session_count = state.ssh_registry.list_snapshots().await?.len();

    Ok(AppHealth {
        app_version: env!("CARGO_PKG_VERSION"),
        runtime: "rust+tauri-v2",
        db_path: state.db_path.display().to_string(),
        schema_version: schema_version.max(CURRENT_SCHEMA_VERSION),
        connection_count,
        active_session_count,
    })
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
pub fn save_connection(
    state: State<'_, AppState>,
    connection: Connection,
) -> Result<(), WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.save_connection(&connection).map_err(WireError::from)
}

#[tauri::command]
pub fn delete_connection(state: State<'_, AppState>, id: String) -> Result<bool, WireError> {
    let db = state
        .db
        .lock()
        .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
    db.delete_connection(&id).map_err(WireError::from)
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
