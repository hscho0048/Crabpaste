use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareSettings {
    pub share_clipboard: bool,
    pub share_keyboard: bool,
    pub share_mouse: bool,
    #[serde(default)]
    pub input_mode: InputShareMode,
    pub pause_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputShareMode {
    Off,
    Full,
    KeyboardOnly,
    MouseOnly,
}

impl Default for InputShareMode {
    fn default() -> Self {
        Self::Full
    }
}

impl Default for ShareSettings {
    fn default() -> Self {
        Self {
            share_clipboard: true,
            share_keyboard: false,
            share_mouse: false,
            input_mode: InputShareMode::Full,
            pause_all: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceUpdate {
    pub device_name: Option<String>,
    pub poll_interval_ms: Option<u64>,
    pub allow_images: Option<bool>,
    pub share_clipboard: Option<bool>,
    pub share_keyboard: Option<bool>,
    pub share_mouse: Option<bool>,
    pub input_mode: Option<InputShareMode>,
    pub pause_all: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerPreferenceUpdate {
    pub device_id: String,
    pub share_clipboard: Option<bool>,
    pub share_keyboard: Option<bool>,
    pub share_mouse: Option<bool>,
    pub input_mode: Option<InputShareMode>,
    pub pause_all: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenPosition {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenLayout {
    pub device_id: String,
    pub device_name: String,
    pub position: ScreenPosition,
    pub width: u32,
    pub height: u32,
    pub dpi_scale: f32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ControlState {
    Local,
    Remote { client_id: String },
}

impl Default for ControlState {
    fn default() -> Self {
        Self::Local
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlStatus {
    pub state: ControlState,
    pub active_client_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetControlTargetRequest {
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScreenLayoutsRequest {
    pub layouts: Vec<ScreenLayout>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCard {
    pub device_id: String,
    pub device_name: String,
    pub listen_port: u16,
    pub supports_images: bool,
    pub protocol_version: u32,
    pub advertised_address: Option<String>,
    #[serde(default)]
    pub share_settings: ShareSettings,
    #[serde(default)]
    pub share_settings_updated_at_epoch_s: u64,
    #[serde(default)]
    pub screen_layouts: Vec<ScreenLayout>,
    #[serde(default)]
    pub screen_layouts_updated_at_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub device_id: String,
    pub device_name: String,
    pub port: u16,
    pub supports_images: bool,
    pub host_hint: Option<String>,
    pub outbound_token: String,
    pub expected_inbound_token: String,
    pub paired_at_epoch_s: u64,
    #[serde(default)]
    pub share_settings: ShareSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub device_id: String,
    pub device_name: String,
    pub service_fullname: String,
    pub host: String,
    pub addresses: Vec<String>,
    pub port: u16,
    pub supports_images: bool,
    pub last_seen_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairCodeResponse {
    pub code: String,
    pub expires_at_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneratePairCodeRequest {
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairRequest {
    pub pairing_code: String,
    pub requester_card: DeviceCard,
    pub requester_inbound_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub accepted: bool,
    pub responder_card: DeviceCard,
    pub responder_inbound_token: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundPairRequest {
    pub target: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemovePeerRequest {
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationStatus {
    pub ok: bool,
    pub message: String,
}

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
pub struct InputDebugMousePosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InputPlatformDebug {
    pub capture_thread_running: bool,
    pub block_keyboard: bool,
    pub block_mouse: bool,
    pub raw_mouse_available: bool,
    pub raw_keyboard_available: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugInjectKeyRequest {
    pub key: String,
    #[serde(default)]
    pub scan_code: Option<u16>,
    #[serde(default)]
    pub extended: bool,
    #[serde(default)]
    pub delay_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipItem {
    Text {
        text: String,
    },
    ImagePng {
        png_base64: String,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardMessage {
    pub message_id: String,
    pub origin_device_id: String,
    pub created_at_epoch_s: u64,
    pub item: ClipItem,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferFile {
    pub relative_path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferStart {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub created_at_epoch_s: u64,
    pub files: Vec<FileTransferFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferChunk {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub relative_path: String,
    pub offset: u64,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferComplete {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Extra1,
    Extra2,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputEvent {
    KeyDown {
        key: String,
        #[serde(default)]
        scan_code: Option<u16>,
        #[serde(default)]
        extended: bool,
    },
    KeyUp {
        key: String,
        #[serde(default)]
        scan_code: Option<u16>,
        #[serde(default)]
        extended: bool,
    },
    MouseMove {
        dx: i32,
        dy: i32,
    },
    MouseButtonDown {
        button: MouseButton,
    },
    MouseButtonUp {
        button: MouseButton,
    },
    MouseWheel {
        delta_x: i32,
        delta_y: i32,
    },
}

impl InputEvent {
    pub fn is_keyboard(&self) -> bool {
        matches!(self, Self::KeyDown { .. } | Self::KeyUp { .. })
    }

    pub fn is_mouse(&self) -> bool {
        !self.is_keyboard()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputPacket {
    pub source_device_id: String,
    pub target_device_id: String,
    pub event: InputEvent,
    pub sequence: u64,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecureInputPacket {
    pub source_device_id: String,
    pub target_device_id: String,
    pub sequence: u64,
    pub timestamp: u64,
    pub nonce_base64: String,
    pub ciphertext_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsEnvelope {
    Hello {
        device: DeviceCard,
        /// Sender's keyboard destination Lamport epoch, so a restarted peer
        /// (back at 0) catches up before its first claim.
        #[serde(default)]
        keyboard_epoch: u64,
    },
    Clipboard {
        message: ClipboardMessage,
    },
    FileTransferStart {
        transfer: FileTransferStart,
    },
    FileTransferChunk {
        chunk: FileTransferChunk,
    },
    FileTransferComplete {
        complete: FileTransferComplete,
    },
    Input {
        packet: InputPacket,
    },
    SecureInput {
        packet: SecureInputPacket,
    },
    ControlHandoff {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    },
    ControlHandoffAck {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    },
    ControlReturn {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
        /// Where the shared keyboard destination now lives: the sender's id
        /// ("focus stays with me") or the receiver's id ("the cursor came
        /// home to you"). Empty (legacy peers) is treated as the receiver.
        #[serde(default)]
        destination_device_id: String,
        /// Lamport epoch of the keyboard destination decision this message
        /// carries. A claim (destination == sender) is applied only if
        /// `(keyboard_epoch, sender)` is >= the receiver's latest, so
        /// concurrent claims converge. 0 (legacy peers) is always applied.
        #[serde(default)]
        keyboard_epoch: u64,
    },
    ControlCancel {
        source_device_id: String,
        reason: String,
    },
    Ping {
        ts: u64,
    },
    Pong {
        ts: u64,
    },
    Unpair,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Started,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferActivity {
    pub at_epoch_ms: u64,
    pub direction: TransferDirection,
    pub peer_name: String,
    pub files: usize,
    pub total_bytes: u64,
    pub status: TransferStatus,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAgentInfo {
    pub device: DeviceCard,
    pub bind_addr: String,
    pub poll_interval_ms: u64,
    pub share_settings: ShareSettings,
    pub control_status: ControlStatus,
    pub screen_layouts: Vec<ScreenLayout>,
}

#[cfg(test)]
mod tests {
    use super::{InputEvent, InputShareMode, PreferenceUpdate, ShareSettings};
    use serde_json::json;

    #[test]
    fn preference_update_accepts_camel_case_fields() {
        let update: PreferenceUpdate = serde_json::from_value(json!({
            "deviceName": "Desk",
            "pollIntervalMs": 250,
            "allowImages": false,
            "shareClipboard": false,
            "shareKeyboard": true,
            "shareMouse": true,
            "inputMode": "keyboard_only",
            "pauseAll": true
        }))
        .expect("preference update should deserialize");

        assert_eq!(update.device_name.as_deref(), Some("Desk"));
        assert_eq!(update.poll_interval_ms, Some(250));
        assert_eq!(update.allow_images, Some(false));
        assert_eq!(update.share_clipboard, Some(false));
        assert_eq!(update.share_keyboard, Some(true));
        assert_eq!(update.share_mouse, Some(true));
        assert_eq!(update.input_mode, Some(InputShareMode::KeyboardOnly));
        assert_eq!(update.pause_all, Some(true));
    }

    #[test]
    fn share_settings_defaults_missing_input_mode_to_full() {
        let settings: ShareSettings = serde_json::from_value(json!({
            "share_clipboard": true,
            "share_keyboard": true,
            "share_mouse": true,
            "pause_all": false
        }))
        .expect("share settings should keep old config compatibility");

        assert_eq!(settings.input_mode, InputShareMode::Full);
    }

    #[test]
    fn input_event_reports_keyboard_or_mouse_category() {
        assert!(InputEvent::KeyDown {
            key: "A".into(),
            scan_code: None,
            extended: false,
        }
        .is_keyboard());
        assert!(!InputEvent::MouseMove { dx: 1, dy: 0 }.is_keyboard());
        assert!(InputEvent::MouseWheel {
            delta_x: 0,
            delta_y: -1
        }
        .is_mouse());
    }
}
