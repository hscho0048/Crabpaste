use super::{ControlStatus, ShareSettings};
use serde::{Deserialize, Serialize};

pub type InputDebugMousePosition = crate::input::MousePosition;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InputDebugCounters {
    pub local_keyboard_captured: u64,
    pub local_mouse_captured: u64,
    pub local_keyboard_dropped: u64,
    pub local_mouse_dropped: u64,
    pub local_keyboard_sent: u64,
    pub local_mouse_sent: u64,
    pub local_send_failed: u64,
    pub remote_keyboard_received: u64,
    pub remote_mouse_received: u64,
    pub remote_keyboard_dropped: u64,
    pub remote_mouse_dropped: u64,
    pub remote_keyboard_injected: u64,
    pub remote_mouse_injected: u64,
    pub remote_keyboard_inject_failed: u64,
    pub remote_mouse_inject_failed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputDebugEntry {
    pub timestamp_ms: u64,
    pub stage: String,
    pub peer_id: Option<String>,
    pub event_kind: String,
    pub key: Option<String>,
    pub scan_code: Option<u16>,
    pub extended: Option<bool>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InputPlatformDebug {
    pub capture_thread_running: bool,
    pub block_keyboard: bool,
    pub block_mouse: bool,
    pub input_shield_visible: bool,
    pub ctrl_down: bool,
    pub alt_down: bool,
    pub shift_down: bool,
    pub win_down: bool,
    pub input_desktop_name: Option<String>,
    pub input_desktop_is_default: bool,
    pub current_mouse_position: Option<InputDebugMousePosition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputDebugSnapshot {
    pub now_epoch_ms: u64,
    pub control_status: ControlStatus,
    pub mouse_control_peer_id: Option<String>,
    pub keyboard_focus_peer_id: Option<String>,
    pub incoming_controller_ids: Vec<String>,
    pub input_recovery_active: bool,
    pub input_recovery_until_ms: Option<u64>,
    pub share_settings: ShareSettings,
    pub active_connection_ids: Vec<String>,
    pub platform: InputPlatformDebug,
    pub counters: InputDebugCounters,
    pub recent: Vec<InputDebugEntry>,
}
