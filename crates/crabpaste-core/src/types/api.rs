use super::{ControlStatus, DeviceCard, ScreenLayout, ShareSettings};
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
    pub mouse_speed_percent: u32,
    pub share_settings: ShareSettings,
    pub control_status: ControlStatus,
    pub screen_layouts: Vec<ScreenLayout>,
}
