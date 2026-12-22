mod commands;

use lc_protocol::{LcError, LcResult};
use lc_ssh::{HostKeyStore, SessionRegistry};
use lc_store::{AppDatabase, DB_FILE_NAME};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{Manager, RunEvent};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug)]
pub struct AppState {
    pub db_path: PathBuf,
    pub db: Arc<Mutex<AppDatabase>>,
    pub host_keys: Arc<dyn HostKeyStore>,
    pub ssh_registry: SessionRegistry,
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
        EnvFilter::new("info,lc_store=debug,lc_ssh=debug,liteconnect_tauri=debug")
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();

    let app = tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let db_path = data_dir.join(DB_FILE_NAME);
            let db = Arc::new(Mutex::new(AppDatabase::open(&db_path)?));
            let host_keys: Arc<dyn HostKeyStore> = Arc::new(SqliteHostKeyStore {
                db: Arc::clone(&db),
            });
            let ssh_registry = tauri::async_runtime::block_on(async { SessionRegistry::spawn() });

            info!(path = %db_path.display(), "LiteConnect Rust core initialized");
            app.manage(AppState {
                db_path,
                db,
                host_keys,
                ssh_registry,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_health,
            commands::list_connections,
            commands::list_groups,
            commands::save_connection,
            commands::delete_connection,
            commands::list_known_hosts,
            commands::trust_host_key,
            commands::remove_known_host,
            commands::list_sessions,
            commands::ssh_connect,
            commands::ssh_write,
            commands::ssh_resize,
            commands::ssh_close,
        ])
        .build(tauri::generate_context!())?;

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            let registry = app_handle.state::<AppState>().ssh_registry.clone();
            let closed = tauri::async_runtime::block_on(async move {
                registry.shutdown_all().await.unwrap_or(0)
            });
            info!(closed, "LiteConnect Rust shutdown complete");
        }
    });

    Ok(())
}
