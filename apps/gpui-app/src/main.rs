#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
pub(crate) use lc_backend as backend;
pub(crate) use lc_ui::{
    host_tabs, pwd_tracker, shell_suggest, terminal, terminal_highlight, theme, ui,
};
mod ai_settings;
mod ai_state;
mod conn_state;
mod data_migration;
mod docker_state;
mod edit_dismiss;
mod group_state;
mod inputs;
mod paste_guard;
mod quick_connect;
mod sftp_events;
mod sftp_state;
mod shell_suggest_ui;
mod split_state;
mod term_output;
mod term_state;
mod views_ai;
mod views_batch_mcp;
mod views_connections;
mod views_db;
mod views_docker_monitor;
mod views_modals;
mod views_settings;
mod views_sftp;
mod views_snippets;

use crate::app::LiteConnectGpuiApp;
use crate::assets::EmbeddedAssets;
use crate::backend::GpuiBackend;
use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("info,lc_store=debug,lc_ssh=debug,lc_docker=debug,liteconnect_gpui=debug")
    });
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();
}

fn main() {
    init_tracing();

    let (backend, ui_rx) = match GpuiBackend::new() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("Failed to initialize LiteConnect: {err}");
            std::process::exit(1);
        }
    };

    let shutdown_backend = Arc::clone(&backend);

    application()
        .with_assets(EmbeddedAssets)
        .run(move |cx: &mut App| {
            if let Err(err) = cx.text_system().add_fonts(crate::assets::embedded_fonts()) {
                tracing::warn!("failed to register embedded fonts: {err}");
            }
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            let backend_for_win = Arc::clone(&backend);
            let rx_for_win = ui_rx.clone();

            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("LiteConnect".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..WindowOptions::default()
                },
                move |window, cx| {
                    cx.new(|cx| LiteConnectGpuiApp::new(backend_for_win, rx_for_win, window, cx))
                },
            )
            .detach_and_log_err(cx);

            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            cx.activate(true);
        });

    shutdown_backend.shutdown();
}
