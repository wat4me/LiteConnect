// `#[tauri::command]` requires owned/by-value `State<'_, T>` and deserialized arguments.
#![allow(clippy::needless_pass_by_value)]

use crate::AppState;
use lc_protocol::{Connection, Group, LcError, SessionSnapshot, WireError};
use lc_store::CURRENT_SCHEMA_VERSION;
use serde::Serialize;
use tauri::State;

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
pub async fn list_sessions(state: State<'_, AppState>) -> Result<Vec<SessionSnapshot>, WireError> {
    state
        .ssh_registry
        .list_snapshots()
        .await
        .map_err(WireError::from)
}
