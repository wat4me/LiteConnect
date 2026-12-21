mod commands;

use lc_ssh::SessionRegistry;
use lc_store::{AppDatabase, DB_FILE_NAME};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::Manager;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug)]
pub struct AppState {
    pub db_path: PathBuf,
    pub db: Mutex<AppDatabase>,
    pub ssh_registry: SessionRegistry,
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

    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let db_path = data_dir.join(DB_FILE_NAME);
            let db = AppDatabase::open(&db_path)?;
            let ssh_registry = tauri::async_runtime::block_on(async { SessionRegistry::spawn() });

            info!(path = %db_path.display(), "LiteConnect Rust core initialized");
            app.manage(AppState {
                db_path,
                db: Mutex::new(db),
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
            commands::list_sessions,
        ])
        .run(tauri::generate_context!())?;

    Ok(())
}
