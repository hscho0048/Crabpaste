mod commands;
mod elevation;

use crabpaste_core::{AppRuntime, RunningAgent};
use std::sync::Arc;
use tokio::runtime::Runtime;

pub struct AppState {
    pub runtime: AppRuntime,
    pub _agent: RunningAgent,
    pub _tokio: Arc<Runtime>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    elevation::ensure_admin_or_exit();

    let tokio_rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("failed to build tokio runtime"),
    );

    let agent = tokio_rt
        .block_on(crabpaste_core::launch_embedded_agent(Default::default()))
        .expect("failed to start crabpaste agent");

    let app_runtime = agent.runtime();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(AppState {
            runtime: app_runtime,
            _agent: agent,
            _tokio: tokio_rt.clone(),
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_info,
            commands::get_peers,
            commands::get_discovered,
            commands::generate_pair_code,
            commands::pair_outbound,
            commands::remove_peer,
            commands::update_preferences,
            commands::get_control_status,
            commands::get_input_debug,
            commands::return_control_to_local,
            commands::set_control_target,
            commands::update_screen_layouts,
            commands::update_peer_preferences,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
