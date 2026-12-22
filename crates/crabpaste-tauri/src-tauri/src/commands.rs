use crate::{tray, AppState};
use crabpaste_core::types::{
    AppSnapshot, GeneratePairCodeRequest, InputDebugSnapshot, OutboundPairRequest,
    PairCodeResponse, PlacedDevice, PreferenceUpdate,
};
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeHealth {
    pub agent_ok: bool,
    pub startup_error: Option<String>,
    pub listen_port: u16,
    pub discovery_active: bool,
}

#[tauri::command]
pub fn get_runtime_health(state: State<'_, AppState>) -> RuntimeHealth {
    RuntimeHealth {
        agent_ok: state.runtime.is_some(),
        startup_error: state.startup_error.clone(),
        listen_port: state.listen_port,
        discovery_active: state.discovery_active,
    }
}

#[tauri::command]
pub async fn get_snapshot(state: State<'_, AppState>) -> Result<AppSnapshot, String> {
    Ok(state.runtime()?.snapshot().await)
}

#[tauri::command]
pub async fn generate_pair_code(
    state: State<'_, AppState>,
    ttl_secs: Option<u64>,
) -> Result<PairCodeResponse, String> {
    Ok(state
        .runtime()?
        .generate_pair_code(GeneratePairCodeRequest { ttl_secs })
        .await)
}

#[tauri::command]
pub async fn pair_outbound(
    state: State<'_, AppState>,
    target: String,
    code: String,
) -> Result<String, String> {
    let response = state
        .runtime()?
        .pair_outbound(OutboundPairRequest { target, code })
        .await
        .map_err(|e| e.to_string())?;
    Ok(response.responder_card.device_name)
}

#[tauri::command]
pub async fn remove_peer(state: State<'_, AppState>, device_id: String) -> Result<String, String> {
    let status = state
        .runtime()?
        .remove_peer(&device_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn update_preferences(
    state: State<'_, AppState>,
    update: PreferenceUpdate,
) -> Result<String, String> {
    let status = state
        .runtime()?
        .update_local_preferences(update)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn get_input_debug(state: State<'_, AppState>) -> Result<InputDebugSnapshot, String> {
    Ok(state.runtime()?.input_debug_snapshot().await)
}

#[tauri::command]
pub async fn cancel_transfer(state: State<'_, AppState>, id: String) -> Result<String, String> {
    let status = state
        .runtime()?
        .cancel_transfer(&id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

/// Opens the folder received files are in. Only folders this machine chose
/// itself can be opened; the page passes no path.
#[tauri::command]
pub async fn open_transfer_folder(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let folder = state
        .runtime()?
        .transfer_destination(&id)
        .await
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| "folder not found".to_string())?;
    #[cfg(windows)]
    let opener = "explorer.exe";
    #[cfg(not(windows))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn return_control_to_local(state: State<'_, AppState>) -> Result<String, String> {
    let status = state
        .runtime()?
        .return_control_to_local()
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn set_control_target(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<String, String> {
    let status = state
        .runtime()?
        .set_control_target(&device_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn preview_placement(
    state: State<'_, AppState>,
    device_id: String,
    x: i32,
    y: i32,
    align: bool,
) -> Result<PlacedDevice, String> {
    state
        .runtime()?
        .preview_placement(&device_id, x, y, align)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn place_device(
    state: State<'_, AppState>,
    device_id: String,
    x: i32,
    y: i32,
    align: bool,
) -> Result<PlacedDevice, String> {
    state
        .runtime()?
        .place_device(&device_id, x, y, align)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn unplace_device(state: State<'_, AppState>, device_id: String) -> Result<(), String> {
    state
        .runtime()?
        .unplace_device(&device_id)
        .await
        .map_err(|e| e.to_string())
}

/// The page knows the chosen language; the tray menu follows it.
#[tauri::command]
pub fn set_tray_labels(app: AppHandle, labels: tray::TrayLabels) -> Result<(), String> {
    tray::set_labels(&app, &labels).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    let autostart = app.autolaunch();
    if enabled {
        autostart.enable()
    } else {
        autostart.disable()
    }
    .map_err(|e| e.to_string())
}
