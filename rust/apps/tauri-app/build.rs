use std::fs;
use std::path::Path;

fn main() {
    // Ensure `dist-vue/index.html` exists so `cargo test` / `cargo clippy` work
    // cleanly in a fresh checkout even before `vite build --config vite.tauri.config.ts`.
    let dist_vue = Path::new("dist-vue");
    let dist_vue_index = dist_vue.join("index.html");
    if !dist_vue_index.exists() {
        let _ = fs::create_dir_all(dist_vue);
        let fallback = Path::new("dist/index.html");
        if fallback.exists() {
            let _ = fs::copy(fallback, &dist_vue_index);
        } else {
            let _ = fs::write(
                &dist_vue_index,
                "<!doctype html><html><body>LiteConnect Rust placeholder</body></html>",
            );
        }
    }

    tauri_build::build();
}
