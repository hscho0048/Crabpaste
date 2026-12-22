mod commands;
mod single_instance;
mod tray;

use crabpaste_core::{AppRuntime, RunningAgent};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tokio::runtime::Runtime;

/// Started with Windows: stay in the tray until the user asks for the window.
const MINIMIZED_ARG: &str = "--minimized";
/// Told to the page when anything it shows may have changed.
const STATE_CHANGED_EVENT: &str = "state-changed";
/// Changes come in bursts; one refresh covers them.
const CHANGE_DEBOUNCE: Duration = Duration::from_millis(30);

pub struct AppState {
    pub runtime: Option<AppRuntime>,
    pub startup_error: Option<String>,
    pub listen_port: u16,
    pub discovery_active: bool,
    pub agent: Mutex<Option<RunningAgent>>,
    pub tokio_rt: Option<Arc<Runtime>>,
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
        agent: Mutex::new(None),
        tokio_rt: None,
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
                    state.agent = Mutex::new(Some(agent));
                    state.tokio_rt = Some(tokio_rt);
                }
                Err(err) => {
                    eprintln!("failed to start crabpaste agent: {err:#}");
                    state.startup_error = Some(format!("{err:#}"));
                    state.tokio_rt = Some(tokio_rt);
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
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![MINIMIZED_ARG]),
        ))
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::get_runtime_health,
            commands::get_input_debug,
            commands::generate_pair_code,
            commands::pair_outbound,
            commands::remove_peer,
            commands::update_preferences,
            commands::set_control_target,
            commands::return_control_to_local,
            commands::preview_placement,
            commands::place_device,
            commands::unplace_device,
            commands::cancel_transfer,
            commands::open_transfer_folder,
            commands::set_tray_labels,
            commands::get_autostart,
            commands::set_autostart,
        ])
        .setup(|app| {
            let has_tray = match tray::create(app.handle()) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("tray icon is unavailable: {err}");
                    false
                }
            };
            forward_changes(app.handle());
            if !has_tray || !std::env::args().any(|arg| arg == MINIMIZED_ARG) {
                show_main_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if stays_in_tray(window.app_handle()) {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .build(tauri::generate_context!());
    match result {
        Ok(app) => {
            app.run(|app_handle, event| {
                if let tauri::RunEvent::Exit = event {
                    let state = app_handle.state::<AppState>();
                    let agent = state.agent.lock().ok().and_then(|mut guard| guard.take());
                    if let (Some(mut agent), Some(rt)) = (agent, state.tokio_rt.as_ref()) {
                        rt.block_on(agent.shutdown());
                    }
                }
            });
        }
        Err(err) => {
            eprintln!("error while running tauri application: {err}");
        }
    }
}

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Closing the window only hides it, unless the user turned that off or there
/// is no tray icon to come back through.
fn stays_in_tray(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let (Some(runtime), Some(rt)) = (&state.runtime, &state.tokio_rt) else {
        return false;
    };
    tray::exists(app) && rt.block_on(runtime.closes_to_tray())
}

fn forward_changes(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (Some(runtime), Some(rt)) = (state.runtime.clone(), &state.tokio_rt) else {
        return;
    };
    let app = app.clone();
    rt.spawn(async move {
        let mut changes = runtime.subscribe_changes();
        loop {
            tray::show_state(&app, &runtime.snapshot().await);
            if changes.changed().await.is_err() {
                break;
            }
            tokio::time::sleep(CHANGE_DEBOUNCE).await;
            changes.mark_unchanged();
            let _ = app.emit(STATE_CHANGED_EVENT, ());
        }
    });
}
