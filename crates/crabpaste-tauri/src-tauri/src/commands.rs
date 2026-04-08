use crate::AppState;
use crabpaste_core::types::{
    GeneratePairCodeRequest, LocalAgentInfo, OutboundPairRequest, PairCodeResponse,
    TrustedPeer, DiscoveredPeer,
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
pub async fn remove_peer(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<String, String> {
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
    device_name: Option<String>,
    poll_interval_ms: Option<u64>,
    allow_images: Option<bool>,
) -> Result<String, String> {
    let status = state
        .runtime
        .update_local_preferences(device_name, poll_interval_ms, allow_images)
        .await
        .map_err(|e| e.to_string())?;
    Ok(status.message)
}
