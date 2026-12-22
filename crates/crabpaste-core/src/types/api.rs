use super::{
    ControlStatus, DeviceCard, DiscoveredPeer, InputTuning, LayoutPlacement, MonitorInfo,
    ScreenLayout, ScreenPosition, ShareSettings,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairCodeResponse {
    pub code: String,
    pub expires_at_epoch_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneratePairCodeRequest {
    pub ttl_secs: Option<u64>,
}

/// First step of pairing over the network; see `secure::Pairing`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairStart {
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairStartReply {
    pub session_id: String,
    pub message: String,
}

/// Second step: the requester's device card, readable only with the code.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairFinish {
    pub session_id: String,
    pub sealed_card: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairFinishReply {
    pub sealed_card: String,
}

/// Outcome of pairing as reported to the UI and the CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairResponse {
    pub responder_card: DeviceCard,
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
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferActivity {
    pub id: String,
    pub at_epoch_ms: u64,
    pub direction: TransferDirection,
    pub peer_name: String,
    /// First dragged item, as shown to the user.
    pub label: String,
    /// Dragged items: a folder counts once.
    pub items: usize,
    pub files: usize,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    /// Where the files landed (incoming only).
    pub destination: Option<String>,
    pub status: TransferStatus,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAgentInfo {
    pub device: DeviceCard,
    pub bind_addr: String,
    pub poll_interval_ms: u64,
    pub mouse_speed_percent: u32,
    pub share_settings: ShareSettings,
    pub control_status: ControlStatus,
    pub screen_layouts: Vec<ScreenLayout>,
}

/// Where a device ended up on the arrangement canvas after snapping.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlacedDevice {
    pub placement: LayoutPlacement,
    pub position: ScreenPosition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerView {
    pub device_id: String,
    pub device_name: String,
    pub connected: bool,
    /// Saved by an older version, without an encryption key.
    pub needs_pairing: bool,
    pub monitors: Vec<MonitorInfo>,
    pub placed: Option<PlacedDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DragView {
    /// Device that owns the dragged files.
    pub source_device_id: String,
    pub items: usize,
    pub label: String,
}

/// Everything the main window shows, read in one call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSnapshot {
    pub device: DeviceCard,
    pub bind_addr: String,
    pub monitors: Vec<MonitorInfo>,
    pub peers: Vec<PeerView>,
    pub discovered: Vec<DiscoveredPeer>,
    /// Device whose screen the cursor is on.
    pub mouse_at: String,
    /// Device this machine's keyboard types on.
    pub keyboard_at: String,
    /// Peer whose mouse currently drives this machine.
    pub controlled_by: Option<String>,
    pub drag: Option<DragView>,
    pub share_settings: ShareSettings,
    pub tuning: InputTuning,
    pub mouse_speed_percent: u32,
    pub poll_interval_ms: u64,
    pub allow_images: bool,
    pub close_to_tray: bool,
    pub input_recovering: bool,
    pub capture_running: bool,
    pub secure_desktop: bool,
    pub transfers: Vec<TransferActivity>,
}
