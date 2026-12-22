#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cfrd_client::app::CfrdApp;
use cfrd_client::init_tls_provider;
use eframe::egui;
use tracing_subscriber::EnvFilter;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    init_tls_provider();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CFRD — Cloudflare Remote Desktop Client")
            .with_inner_size([1180.0, 740.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "CFRD Remote Desktop",
        native_options,
        Box::new(|cc| Ok(Box::new(CfrdApp::new(cc)))),
    )
}
