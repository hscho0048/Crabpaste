#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod icon;
mod lang;
mod tray;

use anyhow::{Context, Result};
use crabpaste_core::{launch_embedded_agent, LaunchOptions};
use eframe::egui;
use std::sync::Arc;
use tokio::runtime::Runtime;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("crabpaste=info,crabpaste_core=info")
            }),
        )
        .with_target(false)
        .compact()
        .init();

    let runtime = Arc::new(Runtime::new().context("failed to create tokio runtime")?);
    let agent = runtime
        .block_on(launch_embedded_agent(LaunchOptions::default()))
        .context("failed to launch embedded crabpaste agent")?;

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Crabpaste")
            .with_inner_size([920.0, 700.0])
            .with_min_inner_size([760.0, 560.0])
            .with_icon(icon::window_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "Crabpaste",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(app::CrabpasteGuiApp::new(
                cc,
                runtime.clone(),
                agent,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!(err.to_string()))
}
