mod commands;
mod resources;

use crate::resources::ResourceSampler;

use lc_ai::{AiStreamTracker, HttpAiClient};
use lc_db::DatabaseManager;
use lc_docker::DockerService;
use lc_mcp::McpServerHandle;
use lc_protocol::{LcError, LcResult};
use lc_ssh::{HostKeyStore, MonitorService, SessionRegistry, TransferTracker};
use lc_store::{AppDatabase, DB_FILE_NAME, ElectronCompatibleProtector, SecretProtector};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{Manager, RunEvent};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug)]
pub struct AppState {
    pub db_path: PathBuf,
    pub db: Arc<Mutex<AppDatabase>>,
    pub secrets: Arc<dyn SecretProtector>,
    pub host_keys: Arc<dyn HostKeyStore>,
    pub ssh_registry: SessionRegistry,
    pub docker: DockerService,
    pub db_manager: DatabaseManager,
    pub monitor: MonitorService,
    pub transfers: TransferTracker,
    pub ai_client: HttpAiClient,
    pub ai_streams: AiStreamTracker,
    pub mcp_server: Mutex<Option<McpServerHandle>>,
    pub resources: ResourceSampler,
}

/// Thin adapter connecting `lc-store`'s `SQLite` `known-hosts` table to `lc-ssh`'s `HostKeyStore`.
#[derive(Debug)]
struct SqliteHostKeyStore {
    db: Arc<Mutex<AppDatabase>>,
}

impl HostKeyStore for SqliteHostKeyStore {
    fn lookup_fingerprint(&self, host: &str, port: u16) -> LcResult<Option<String>> {
        let db = self
            .db
            .lock()
            .map_err(|_| LcError::Internal("database mutex poisoned".to_owned()))?;
        db.get_known_host_fingerprint(host, port)
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "info,lc_store=debug,lc_ssh=debug,lc_docker=debug,lc_db=debug,lc_ai=debug,lc_mcp=debug,liteconnect_tauri=debug",
        )
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

/// Builds the platform secret protector, probing Electron's default `Local State` path
/// when available so legacy `safeStorage` `v10` secrets can be decrypted transparently.
fn build_secret_protector() -> Arc<dyn SecretProtector> {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let electron_local_state = PathBuf::from(appdata)
            .join("lite-connect")
            .join("Local State");
        if electron_local_state.exists() {
            return Arc::new(ElectronCompatibleProtector::with_electron_local_state(
                electron_local_state,
            ));
        }
    }
    Arc::new(ElectronCompatibleProtector::new())
}

fn setup_app(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = app.path().app_data_dir()?;
    let db_path = data_dir.join(DB_FILE_NAME);
    let db = Arc::new(Mutex::new(AppDatabase::open(&db_path)?));
    let secrets = build_secret_protector();
    let host_keys: Arc<dyn HostKeyStore> = Arc::new(SqliteHostKeyStore {
        db: Arc::clone(&db),
    });
    let ssh_registry = tauri::async_runtime::block_on(async { SessionRegistry::spawn() });
    let docker = DockerService::new(ssh_registry.clone());
    let db_manager = DatabaseManager::new(ssh_registry.clone());
    let monitor = MonitorService::new(ssh_registry.clone());
    let transfers = TransferTracker::new();
    let ai_client = HttpAiClient::new()?;
    let ai_streams = AiStreamTracker::new();

    info!(
        path = %db_path.display(),
        encryption_available = secrets.is_available(),
        "LiteConnect Rust core initialized"
    );
    app.manage(AppState {
        db_path,
        db,
        secrets,
        host_keys,
        ssh_registry,
        docker,
        db_manager,
        monitor,
        transfers,
        ai_client,
        ai_streams,
        mcp_server: Mutex::new(None),
        resources: ResourceSampler::new(),
    });

    Ok(())
}

#[allow(clippy::too_many_lines)]
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();

    let app = tauri::Builder::default()
        .setup(setup_app)
        .invoke_handler(tauri::generate_handler![
            commands::app_health,
            commands::get_app_resource_stats,
            commands::is_encryption_available,
            commands::list_connections,
            commands::list_groups,
            commands::save_group,
            commands::delete_group,
            commands::save_connection,
            commands::delete_connection,
            commands::get_connection_secrets,
            commands::get_settings_json,
            commands::set_settings_json,
            commands::get_renderer_state,
            commands::set_renderer_state,
            commands::list_known_hosts,
            commands::trust_host_key,
            commands::remove_known_host,
            commands::list_sessions,
            commands::ssh_connect,
            commands::ssh_diagnose_connection,
            commands::connect_saved_connection,
            commands::ssh_write,
            commands::ssh_resize,
            commands::ssh_close,
            commands::ssh_exec,
            commands::ssh_measure_latency,
            commands::monitor_start,
            commands::monitor_stop,
            commands::sftp_list_dir,
            commands::sftp_realpath,
            commands::sftp_exists,
            commands::sftp_stat,
            commands::sftp_mkdir,
            commands::sftp_rename,
            commands::sftp_delete,
            commands::sftp_chmod,
            commands::sftp_read_file,
            commands::sftp_write_file,
            commands::sftp_editor_snapshot,
            commands::sftp_editor_save,
            commands::sftp_download,
            commands::sftp_upload,
            commands::sftp_cancel_transfer,
            commands::docker_probe,
            commands::docker_list_containers,
            commands::docker_inspect_container,
            commands::docker_container_action,
            commands::docker_start_container_logs,
            commands::docker_stop_container_logs,
            commands::docker_start_container_exec,
            commands::docker_write_container_exec,
            commands::docker_resize_container_exec,
            commands::docker_stop_container_exec,
            commands::db_list_connections,
            commands::db_save_connection,
            commands::db_delete_connection,
            commands::db_get_connection_password,
            commands::db_test_connection,
            commands::db_connect,
            commands::db_disconnect,
            commands::db_disconnect_by_connection_id,
            commands::db_get_session,
            commands::db_list_databases,
            commands::db_list_table_infos,
            commands::db_get_table_columns,
            commands::db_get_table_indexes,
            commands::db_get_create_table,
            commands::db_browse_table,
            commands::db_query,
            commands::db_cancel_query,
            commands::db_create_database,
            commands::db_drop_object,
            commands::db_list_query_history,
            commands::db_push_query_history,
            commands::ai_get_settings,
            commands::ai_set_settings,
            commands::ai_list_models,
            commands::ai_test_provider,
            commands::ai_get_session_store,
            commands::ai_set_session_store,
            commands::ai_stream_chat,
            commands::ai_abort_chat,
            commands::mcp_get_status,
            commands::mcp_set_enabled,
            commands::mcp_list_tools,
            commands::mcp_call_tool,
            commands::mcp_classify_bash,
        ])
        .build(tauri::generate_context!())?;

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            let state = app_handle.state::<AppState>();
            state.monitor.shutdown_all();
            state.docker.shutdown_all();
            if let Ok(mut mcp) = state.mcp_server.lock()
                && let Some(handle) = mcp.take()
            {
                handle.stop();
            }
            let db_mgr = state.db_manager.clone();
            let registry = state.ssh_registry.clone();
            let closed = tauri::async_runtime::block_on(async move {
                db_mgr.shutdown_all().await;
                registry.shutdown_all().await.unwrap_or(0)
            });
            info!(closed, "LiteConnect Rust shutdown complete");
        }
    });

    Ok(())
}
