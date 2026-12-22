use super::{MonitorInfo, ScreenLayout, ShareSettings};
use crate::secure::PeerKey;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ControlState {
    #[default]
    Local,
    Remote {
        client_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlStatus {
    pub state: ControlState,
    pub active_client_name: Option<String>,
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
    #[serde(default)]
    pub monitors: Vec<MonitorInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeer {
    pub device_id: String,
    pub device_name: String,
    pub port: u16,
    pub supports_images: bool,
    pub host_hint: Option<String>,
    /// Missing on devices saved before encryption; they must pair again.
    #[serde(default)]
    pub key: Option<PeerKey>,
    pub paired_at_epoch_s: u64,
    #[serde(default)]
    pub share_settings: ShareSettings,
    /// Last known displays, so the arrangement canvas also works offline.
    #[serde(default)]
    pub monitors: Vec<MonitorInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerSummary {
    pub device_id: String,
    pub device_name: String,
    pub port: u16,
    pub supports_images: bool,
    pub host_hint: Option<String>,
    pub paired_at_epoch_s: u64,
    #[serde(default)]
    pub share_settings: ShareSettings,
}

impl From<&TrustedPeer> for PeerSummary {
    fn from(peer: &TrustedPeer) -> Self {
        Self {
            device_id: peer.device_id.clone(),
            device_name: peer.device_name.clone(),
            port: peer.port,
            supports_images: peer.supports_images,
            host_hint: peer.host_hint.clone(),
            paired_at_epoch_s: peer.paired_at_epoch_s,
            share_settings: peer.share_settings.clone(),
        }
    }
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
