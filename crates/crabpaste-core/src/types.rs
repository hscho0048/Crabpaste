use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCard {
    pub device_id: String,
    pub device_name: String,
    pub listen_port: u16,
    pub supports_images: bool,
    pub protocol_version: u32,
    pub advertised_address: Option<String>,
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
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsEnvelope {
    Hello { device: DeviceCard },
    Clipboard { message: ClipboardMessage },
    Ping { ts: u64 },
    Pong { ts: u64 },
    Unpair,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAgentInfo {
    pub device: DeviceCard,
    pub bind_addr: String,
    pub poll_interval_ms: u64,
}
