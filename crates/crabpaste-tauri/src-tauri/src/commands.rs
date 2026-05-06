use crate::AppState;
use crabpaste_core::types::{
    ControlStatus, DiscoveredPeer, GeneratePairCodeRequest, InputDebugSnapshot, LocalAgentInfo,
    OutboundPairRequest, PairCodeResponse, PeerPreferenceUpdate, PreferenceUpdate, ScreenLayout,
    TrustedPeer,
};
use tauri::State;

#[tauri::command]
pub async fn get_info(state: State<'_, AppState>) -> Result<LocalAgentInfo, String> {
    Ok(state.runtime.local_info().await)
}

#[tauri::command]
pub async fn get_peers(state: State<'_, AppState>) -> Result<Vec<TrustedPeer>, String> {
    Ok(state.runtime.trusted_peers().await)
}

#[tauri::command]
pub async fn get_discovered(state: State<'_, AppState>) -> Result<Vec<DiscoveredPeer>, String> {
    Ok(state.runtime.discovered_list().await)
}

#[tauri::command]
pub async fn generate_pair_code(
    state: State<'_, AppState>,
    ttl_secs: Option<u64>,
) -> Result<PairCodeResponse, String> {
    Ok(state
        .runtime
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
        .runtime
        .pair_outbound(OutboundPairRequest { target, code })
        .await
        .map_err(|e| e.to_string())?;
    Ok(response.responder_card.device_name)
}

#[tauri::command]
pub async fn remove_peer(state: State<'_, AppState>, device_id: String) -> Result<String, String> {
    let status = state
        .runtime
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
        .runtime
        .update_local_preferences(update)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn get_control_status(state: State<'_, AppState>) -> Result<ControlStatus, String> {
    Ok(state.runtime.control_status().await)
}

#[tauri::command]
pub async fn get_input_debug(state: State<'_, AppState>) -> Result<InputDebugSnapshot, String> {
    Ok(state.runtime.input_debug_snapshot().await)
}

#[tauri::command]
pub async fn return_control_to_local(state: State<'_, AppState>) -> Result<String, String> {
    let status = state
        .runtime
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
        .runtime
        .set_control_target(&device_id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn update_screen_layouts(
    state: State<'_, AppState>,
    layouts: Vec<ScreenLayout>,
) -> Result<String, String> {
    let status = state
        .runtime
        .update_screen_layouts(layouts)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}

#[tauri::command]
pub async fn update_peer_preferences(
    state: State<'_, AppState>,
    update: PeerPreferenceUpdate,
) -> Result<String, String> {
    let status = state
        .runtime
        .update_peer_preferences(update)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}
