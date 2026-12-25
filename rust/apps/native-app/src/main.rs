#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backend;
mod icons;
mod terminal_view;
mod theme;

use crate::app::LiteConnectNativeApp;
use crate::backend::NativeBackend;
use eframe::egui;
use tracing_subscriber::EnvFilter;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("info,lc_store=debug,lc_ssh=debug,lc_docker=debug,liteconnect_native=debug")
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

fn main() {
    init_tracing();

    let backend = match NativeBackend::new() {
        Ok(b) => b,
        Err(err) => {
            eprintln!("Failed to initialize LiteConnect Native backend: {err}");
            std::process::exit(1);
        }
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("LiteConnect Native — Pure Rust GPU (Zero Chromium)")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([840.0, 560.0]),
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };

    if let Err(err) = eframe::run_native(
        "LiteConnect Native",
        options,
        Box::new(move |cc| {
            theme::configure_system_fonts(&cc.egui_ctx);
            theme::apply_clay_dark_theme(&cc.egui_ctx);
            Ok(Box::new(LiteConnectNativeApp::new(backend)))
        }),
    ) {
        eprintln!("LiteConnect Native exited with error: {err}");
        std::process::exit(1);
    }
}
