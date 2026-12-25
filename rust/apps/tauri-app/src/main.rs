#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = liteconnect_tauri::run() {
        eprintln!("LiteConnect Tauri failed to start: {err}");
        std::process::exit(1);
    }
}
