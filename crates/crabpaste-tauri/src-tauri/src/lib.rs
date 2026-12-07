mod commands;
mod single_instance;

use crabpaste_core::{AppRuntime, RunningAgent};
use std::sync::Arc;
use tokio::runtime::Runtime;

pub struct AppState {
    pub runtime: Option<AppRuntime>,
    pub startup_error: Option<String>,
    pub listen_port: u16,
    pub discovery_active: bool,
    pub _agent: Option<RunningAgent>,
    pub _tokio: Option<Arc<Runtime>>,
    pub _single_instance: single_instance::SingleInstanceGuard,
}

impl AppState {
    pub fn runtime(&self) -> Result<&AppRuntime, String> {
        self.runtime.as_ref().ok_or_else(|| {
            self.startup_error
                .clone()
                .unwrap_or_else(|| "agent is not running".to_string())
        })
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let Some(single_instance) = single_instance::acquire_or_focus_existing() else {
        return;
    };

    // Agent startup must never prevent the window from opening; failures are
    // surfaced in the UI via get_runtime_health instead.
    let mut state = AppState {
        runtime: None,
        startup_error: None,
        listen_port: 0,
        discovery_active: false,
        _agent: None,
        _tokio: None,
        _single_instance: single_instance,
    };

    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(tokio_rt) => {
            let tokio_rt = Arc::new(tokio_rt);
            match tokio_rt.block_on(crabpaste_core::launch_embedded_agent(Default::default())) {
                Ok(agent) => {
                    state.runtime = Some(agent.runtime());
                    state.listen_port = agent.listen_port();
                    state.discovery_active = agent.discovery_active();
                    state._agent = Some(agent);
                    state._tokio = Some(tokio_rt);
                }
                Err(err) => {
                    eprintln!("failed to start crabpaste agent: {err:#}");
                    state.startup_error = Some(format!("{err:#}"));
                    state._tokio = Some(tokio_rt);
                }
            }
        }
        Err(err) => {
            eprintln!("failed to build tokio runtime: {err}");
            state.startup_error = Some(format!("failed to build async runtime: {err}"));
        }
    }

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::get_info,
            commands::get_peers,
            commands::get_discovered,
            commands::generate_pair_code,
            commands::pair_outbound,
            commands::remove_peer,
            commands::update_preferences,
            commands::get_input_debug,
            commands::get_runtime_health,
            commands::get_transfer_activity,
            commands::return_control_to_local,
            commands::set_control_target,
            commands::update_screen_layouts,
        ])
        .run(tauri::generate_context!());
    if let Err(err) = result {
        eprintln!("error while running tauri application: {err}");
    }
}
