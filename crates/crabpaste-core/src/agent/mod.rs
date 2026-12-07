use crate::clipboard::{
    fingerprint_item, ClipboardCommand, ClipboardObserved, ClipboardWorkerHandle,
};
use crate::config::{save_state, AppPaths, PersistedState};
use crate::file_transfer::{self, IncomingTransfer, OutboundFile};
use crate::input::{
    any_input_enabled, keyboard_enabled, mouse_enabled, CapturedInput, MousePosition,
};
use crate::types::{
    ClipItem, ClipboardMessage, ControlState, ControlStatus, DeviceCard, DiscoveredPeer,
    FileTransferChunk, FileTransferComplete, FileTransferFile, FileTransferStart,
    GeneratePairCodeRequest, InputDebugCounters, InputDebugEntry, InputDebugSnapshot, InputEvent,
    InputPacket, InputShareMode, LocalAgentInfo, OperationStatus, OutboundPairRequest,
    PairCodeResponse, PairRequest, PairResponse, PeerPreferenceUpdate, PreferenceUpdate,
    ScreenLayout, ScreenPosition, SecureInputPacket, ShareSettings, TransferActivity,
    TransferDirection, TransferStatus, TrustedPeer, WsEnvelope, PROTOCOL_VERSION,
};
use crate::util::{
    choose_primary_address, host_for_url, is_reachable_lan_ip, local_lan_address, now_epoch_s,
    parse_host_port, random_pair_code, random_token, ranked_reachable_addresses,
};
use anyhow::{anyhow, bail, Context, Result};
use base64::prelude::*;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use rand::RngCore;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{mpsc::Sender as StdSender, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex, RwLock};

const MOUSE_BOUNDARY_PX: i32 = 2;
const MOUSE_MOVE_THROTTLE_MS: u64 = 4;
const RETURN_CURSOR_INSET_PX: i32 = 8;
const INPUT_DEBUG_RECENT_LIMIT: usize = 80;
const INPUT_RECOVERY_COOLDOWN_MS: u64 = 2_500;
const CONTROL_HANDOFF_ACK_TIMEOUT_MS: u64 = 1_200;
/// Upper bound on how often a moving local mouse re-broadcasts the keyboard
/// destination claim. A destination *change* bypasses it and goes out at once.
const KEYBOARD_CLAIM_THROTTLE_MS: u64 = 300;
// Claim intent thresholds. Tune on real hardware: a palm brushing the
// trackpad or a jittery mouse must not steal the keyboard mid-word.
/// Accumulated local motion (|dx|+|dy|) needed inside one window to claim.
const CLAIM_MOTION_THRESHOLD_PX: u32 = 24;
const CLAIM_MOTION_WINDOW_MS: u64 = 400;
/// After a local physical key, motion alone does not claim for this long.
/// Clicks and wheel still claim immediately.
const CLAIM_TYPING_GUARD_MS: u64 = 500;
const DISCOVERED_PEER_TTL_SECS: u64 = 180;
pub(crate) const PEER_MESSAGE_QUEUE_CAPACITY: usize = 512;
const FILE_DRAG_MIN_DISTANCE_PX: u32 = 8;
const FILE_DROP_DESTINATION_TTL_MS: u64 = 5_000;
const TRANSFER_ACTIVITY_LIMIT: usize = 20;

#[derive(Debug, Clone)]
pub struct ClipboardNotification {
    pub from_device_name: String,
    pub is_image: bool,
}

#[derive(Debug, Clone)]
struct ActivePairCode {
    code: String,
    expires_at_epoch_s: u64,
}

#[derive(Debug, Clone)]
pub struct OutboundPlan {
    pub peer_id: String,
    pub address: String,
    pub port: u16,
    pub outbound_token: String,
}

struct InnerState {
    paths: AppPaths,
    persisted: RwLock<PersistedState>,
    discovered: RwLock<HashMap<String, DiscoveredPeer>>,
    active_pair_code: Mutex<Option<ActivePairCode>>,
    active_connections: RwLock<HashMap<String, mpsc::Sender<WsEnvelope>>>,
    connecting: Mutex<HashSet<String>>,
    pending_control_handoffs: Mutex<HashMap<String, oneshot::Sender<ScreenPosition>>>,
    recent_message_ids: Mutex<HashMap<String, u64>>,
    recent_input_packets: Mutex<HashMap<String, u64>>,
    control_state: RwLock<ControlState>,
    keyboard_focus: RwLock<Option<String>>,
    last_claim_sent_ms: Mutex<u64>,
    /// Lamport `(epoch, owner_device_id)` of the latest keyboard destination
    /// decision seen. A claim is applied only if its tuple is >= this one,
    /// so concurrent claims converge on one destination regardless of
    /// latency.
    keyboard_epoch: Mutex<(u64, String)>,
    /// `(window_start_ms, accumulated_px)` of local motion toward a claim.
    claim_motion: Mutex<(u64, u32)>,
    last_local_key_ms: Mutex<u64>,
    /// Keys the hook swallowed but that were re-injected here because there
    /// was no remote destination; their KeyUp must land here too.
    locally_reinjected_keys: Mutex<HashSet<String>>,
    /// peer_id -> held key/button -> release event, for input injected here
    /// on that peer's behalf. Lets late releases bypass routing gates and
    /// lets a disconnect/cancel release whatever the peer left pressed.
    injected_held_by_peer: Mutex<HashMap<String, HashMap<String, InputEvent>>>,
    input_sequence: Mutex<u64>,
    last_mouse_sent_at_ms: Mutex<u64>,
    pending_mouse_delta: Mutex<(i32, i32)>,
    mouse_flush_scheduled: Mutex<bool>,
    held_input_releases: Mutex<HashMap<String, InputEvent>>,
    incoming_control_boundaries: Mutex<HashMap<String, ScreenPosition>>,
    file_drag_state: Mutex<FileDragState>,
    incoming_file_transfers: Mutex<HashMap<String, IncomingTransfer>>,
    file_drop_destinations: Mutex<HashMap<String, PendingDropDestination>>,
    /// peer_id -> expires_at_ms. A short-lived grant recorded when a verified
    /// drop (injected left-mouse-up during an active incoming handoff) lands
    /// here, so a FileTransferStart delayed by the sender's slow Explorer
    /// selection query is still accepted after the boundary has returned.
    recent_drop_grants: Mutex<HashMap<String, u64>>,
    transfer_activity: Mutex<VecDeque<TransferActivity>>,
    input_recovery_until_ms: Mutex<u64>,
    input_debug: Mutex<InputDebugState>,
    clipboard_tx: StdSender<ClipboardCommand>,
    clip_notify_tx: broadcast::Sender<ClipboardNotification>,
}

#[derive(Default)]
struct InputDebugState {
    counters: InputDebugCounters,
    recent: VecDeque<InputDebugEntry>,
}

#[derive(Default)]
struct FileDragState {
    left_button_down: bool,
    drag_distance_px: u32,
    query_in_flight: bool,
    /// Monotonic generation, bumped on every new drag. A selection query
    /// spawned for gesture N latches this value; a late result whose id no
    /// longer matches is ignored so it cannot corrupt a newer gesture.
    gesture_id: u64,
    target_peer_id: Option<String>,
    /// Set when the drop was released while the selection query was still
    /// resolving: completion sends the transfer to this peer (FinishPending).
    finish_requested_peer_id: Option<String>,
    files: Vec<OutboundFile>,
}

struct PendingDropDestination {
    directory: PathBuf,
    expires_at_ms: u64,
}

#[derive(Clone)]
pub struct AppRuntime {
    inner: Arc<InnerState>,
}

#[derive(Debug, Clone)]
struct TargetEndpoint {
    address: String,
    port: u16,
}

mod control_handoff;
mod debug;
mod file_drag;
mod input_control;
#[cfg(test)]
mod tests;
mod transfer;

use control_handoff::*;

impl AppRuntime {
    pub fn new(
        paths: AppPaths,
        persisted: PersistedState,
        clipboard: ClipboardWorkerHandle,
    ) -> Self {
        let (clip_notify_tx, _) = broadcast::channel(16);
        Self {
            inner: Arc::new(InnerState {
                paths,
                persisted: RwLock::new(persisted),
                discovered: RwLock::new(HashMap::new()),
                active_pair_code: Mutex::new(None),
                active_connections: RwLock::new(HashMap::new()),
                connecting: Mutex::new(HashSet::new()),
                pending_control_handoffs: Mutex::new(HashMap::new()),
                recent_message_ids: Mutex::new(HashMap::new()),
                recent_input_packets: Mutex::new(HashMap::new()),
                control_state: RwLock::new(ControlState::Local),
                keyboard_focus: RwLock::new(None),
                last_claim_sent_ms: Mutex::new(0),
                keyboard_epoch: Mutex::new((0, String::new())),
                claim_motion: Mutex::new((0, 0)),
                last_local_key_ms: Mutex::new(0),
                locally_reinjected_keys: Mutex::new(HashSet::new()),
                injected_held_by_peer: Mutex::new(HashMap::new()),
                input_sequence: Mutex::new(0),
                last_mouse_sent_at_ms: Mutex::new(0),
                pending_mouse_delta: Mutex::new((0, 0)),
                mouse_flush_scheduled: Mutex::new(false),
                held_input_releases: Mutex::new(HashMap::new()),
                incoming_control_boundaries: Mutex::new(HashMap::new()),
                file_drag_state: Mutex::new(FileDragState::default()),
                incoming_file_transfers: Mutex::new(HashMap::new()),
                file_drop_destinations: Mutex::new(HashMap::new()),
                recent_drop_grants: Mutex::new(HashMap::new()),
                transfer_activity: Mutex::new(VecDeque::new()),
                input_recovery_until_ms: Mutex::new(0),
                input_debug: Mutex::new(InputDebugState::default()),
                clipboard_tx: clipboard.apply_tx,
                clip_notify_tx,
            }),
        }
    }

    pub fn subscribe_clipboard_events(&self) -> broadcast::Receiver<ClipboardNotification> {
        self.inner.clip_notify_tx.subscribe()
    }

    pub async fn local_id(&self) -> String {
        self.inner.persisted.read().await.config.device_id.clone()
    }

    pub async fn local_card(&self) -> DeviceCard {
        let config = self.inner.persisted.read().await.config.clone();
        device_card_from_config(config)
    }

    /// Records the port the server actually bound, so hello/discovery
    /// advertisements match reality when the configured port was taken.
    pub async fn set_actual_listen_port(&self, port: u16) {
        let mut state = self.inner.persisted.write().await;
        state.config.listen_port = port;
    }

    pub async fn local_info(&self) -> LocalAgentInfo {
        let config = self.inner.persisted.read().await.config.clone();
        LocalAgentInfo {
            device: device_card_from_config(config.clone()),
            bind_addr: format!("{}:{}", config.listen_addr, config.listen_port),
            poll_interval_ms: config.poll_interval_ms,
            share_settings: config.share_settings,
            control_status: self.control_status().await,
            screen_layouts: config.screen_layouts,
        }
    }

    pub async fn discovered_list(&self) -> Vec<DiscoveredPeer> {
        let now = now_epoch_s();
        let mut discovered = self.inner.discovered.write().await;
        discovered.retain(|_, peer| {
            now.saturating_sub(peer.last_seen_epoch_s) <= DISCOVERED_PEER_TTL_SECS
        });

        let mut peers: Vec<DiscoveredPeer> = discovered.values().cloned().collect();
        peers.sort_by(|a, b| {
            a.device_name
                .cmp(&b.device_name)
                .then(a.device_id.cmp(&b.device_id))
        });
        peers
    }

    pub async fn trusted_peers(&self) -> Vec<TrustedPeer> {
        let mut peers = self.inner.persisted.read().await.trusted_peers.clone();
        peers.sort_by(|a, b| {
            a.device_name
                .cmp(&b.device_name)
                .then(a.device_id.cmp(&b.device_id))
        });
        peers
    }

    pub async fn update_screen_layouts(
        &self,
        layouts: Vec<ScreenLayout>,
    ) -> Result<OperationStatus> {
        {
            let mut state = self.inner.persisted.write().await;
            state.config.screen_layouts = layouts;
            state.config.screen_layouts_updated_at_epoch_s = now_epoch_s();
            state.updated_at_epoch_s = now_epoch_s();
        }
        self.save_snapshot().await?;
        self.broadcast_local_hello().await;
        Ok(OperationStatus {
            ok: true,
            message: "screen layouts updated".to_string(),
        })
    }

    pub async fn update_peer_preferences(
        &self,
        update: PeerPreferenceUpdate,
    ) -> Result<OperationStatus> {
        let mut changed = Vec::new();
        let pause_all_requested = update.pause_all;

        {
            let mut state = self.inner.persisted.write().await;
            let peer = state
                .trusted_peers
                .iter_mut()
                .find(|peer| peer.device_id == update.device_id)
                .ok_or_else(|| anyhow!("peer {} is not paired", update.device_id))?;

            update_share_setting(
                &mut peer.share_settings.share_clipboard,
                update.share_clipboard,
                "share_clipboard",
                &mut changed,
            );
            update_share_setting(
                &mut peer.share_settings.share_keyboard,
                update.share_keyboard,
                "share_keyboard",
                &mut changed,
            );
            update_share_setting(
                &mut peer.share_settings.share_mouse,
                update.share_mouse,
                "share_mouse",
                &mut changed,
            );
            update_input_mode(
                &mut peer.share_settings.input_mode,
                update.input_mode,
                &mut changed,
            );
            update_share_setting(
                &mut peer.share_settings.pause_all,
                update.pause_all,
                "pause_all",
                &mut changed,
            );

            if !changed.is_empty() {
                state.updated_at_epoch_s = now_epoch_s();
            }
        }

        if changed.is_empty() {
            return Ok(OperationStatus {
                ok: true,
                message: "no peer settings changed".to_string(),
            });
        }

        self.save_snapshot().await?;
        let current_remote = match self.inner.control_state.read().await.clone() {
            ControlState::Remote { client_id } => Some(client_id),
            ControlState::Local => None,
        };
        let current_keyboard = self.current_keyboard_target().await;
        if current_remote.as_deref() == Some(update.device_id.as_str())
            || current_keyboard.as_deref() == Some(update.device_id.as_str())
        {
            if pause_all_requested == Some(true) {
                self.set_keyboard_focus(None).await;
                self.set_control_state(ControlState::Local).await;
            } else {
                self.refresh_input_blocking().await;
            }
        }

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "updated peer {}; changed {}",
                update.device_id,
                changed.join(", ")
            ),
        })
    }

    async fn save_snapshot(&self) -> Result<()> {
        let snapshot = self.inner.persisted.read().await.clone();
        save_state(&self.inner.paths, &snapshot)
    }

    pub async fn active_pair_code(&self) -> Option<PairCodeResponse> {
        let mut guard = self.inner.active_pair_code.lock().await;
        match guard.as_ref() {
            Some(active) if active.expires_at_epoch_s >= now_epoch_s() => Some(PairCodeResponse {
                code: active.code.clone(),
                expires_at_epoch_s: active.expires_at_epoch_s,
            }),
            Some(_) => {
                *guard = None;
                None
            }
            None => None,
        }
    }

    pub async fn update_local_preferences(
        &self,
        update: PreferenceUpdate,
    ) -> Result<OperationStatus> {
        let mut changed = Vec::new();
        let pause_all_requested = update.pause_all;

        {
            let mut state = self.inner.persisted.write().await;
            let share_changed_before = changed.len();

            if let Some(device_name) = update.device_name {
                let trimmed = device_name.trim();
                if !trimmed.is_empty() && state.config.device_name != trimmed {
                    state.config.device_name = trimmed.to_string();
                    changed.push("device_name");
                }
            }

            if let Some(poll_interval_ms) = update.poll_interval_ms {
                let bounded = poll_interval_ms.max(100);
                if state.config.poll_interval_ms != bounded {
                    state.config.poll_interval_ms = bounded;
                    changed.push("poll_interval_ms");
                }
            }

            if let Some(allow_images) = update.allow_images {
                if state.config.allow_images != allow_images {
                    state.config.allow_images = allow_images;
                    changed.push("allow_images");
                }
            }

            update_share_setting(
                &mut state.config.share_settings.share_clipboard,
                update.share_clipboard,
                "share_clipboard",
                &mut changed,
            );
            update_share_setting(
                &mut state.config.share_settings.share_keyboard,
                update.share_keyboard,
                "share_keyboard",
                &mut changed,
            );
            update_share_setting(
                &mut state.config.share_settings.share_mouse,
                update.share_mouse,
                "share_mouse",
                &mut changed,
            );
            update_input_mode(
                &mut state.config.share_settings.input_mode,
                update.input_mode,
                &mut changed,
            );
            update_share_setting(
                &mut state.config.share_settings.pause_all,
                update.pause_all,
                "pause_all",
                &mut changed,
            );

            if !changed.is_empty() {
                if changed.len() != share_changed_before
                    && changed[share_changed_before..].iter().any(|name| {
                        name.starts_with("share_") || matches!(*name, "input_mode" | "pause_all")
                    })
                {
                    state.config.share_settings_updated_at_epoch_s = now_epoch_s();
                }
                state.updated_at_epoch_s = now_epoch_s();
            }
        }

        if changed.is_empty() {
            return Ok(OperationStatus {
                ok: true,
                message: "no settings changed".to_string(),
            });
        }

        self.save_snapshot().await?;
        if pause_all_requested == Some(true) {
            self.set_keyboard_focus(None).await;
            self.set_control_state(ControlState::Local).await;
        } else {
            self.refresh_input_blocking().await;
        }
        self.broadcast_local_hello().await;

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "updated {}; active peers will receive the new sharing settings",
                changed.join(", ")
            ),
        })
    }

    pub async fn generate_pair_code(&self, request: GeneratePairCodeRequest) -> PairCodeResponse {
        let ttl = request.ttl_secs.unwrap_or(300).clamp(30, 900);
        let code = random_pair_code();
        let expires_at_epoch_s = now_epoch_s() + ttl;
        let mut guard = self.inner.active_pair_code.lock().await;
        *guard = Some(ActivePairCode {
            code: code.clone(),
            expires_at_epoch_s,
        });
        PairCodeResponse {
            code,
            expires_at_epoch_s,
        }
    }

    async fn consume_pair_code(&self, candidate: &str) -> bool {
        let mut guard = self.inner.active_pair_code.lock().await;
        match guard.as_ref() {
            Some(active)
                if active.code == candidate && active.expires_at_epoch_s >= now_epoch_s() =>
            {
                *guard = None;
                true
            }
            _ => false,
        }
    }

    pub async fn accept_pair_request(&self, req: PairRequest) -> Result<PairResponse> {
        if !self.consume_pair_code(&req.pairing_code).await {
            bail!("pairing code is invalid or expired");
        }

        let responder_inbound_token = random_token(32);
        self.upsert_peer(
            req.requester_card.clone(),
            req.requester_card.advertised_address.clone(),
            responder_inbound_token.clone(),
            req.requester_inbound_token.clone(),
        )
        .await?;

        Ok(PairResponse {
            accepted: true,
            responder_card: self.local_card().await,
            responder_inbound_token,
            message: "pairing complete".to_string(),
        })
    }

    pub async fn pair_outbound(&self, request: OutboundPairRequest) -> Result<PairResponse> {
        let endpoints = self.resolve_target_endpoints(&request.target).await?;
        let requester_inbound_token = random_token(32);
        let body = PairRequest {
            pairing_code: request.code,
            requester_card: self.local_card().await,
            requester_inbound_token: requester_inbound_token.clone(),
        };

        let client = reqwest::Client::new();
        let mut reach_errors = Vec::new();
        for endpoint in endpoints {
            let url = format!(
                "http://{}:{}/api/pair/request",
                host_for_url(&endpoint.address),
                endpoint.port
            );

            let response = match client
                .post(&url)
                .timeout(Duration::from_secs(3))
                .json(&body)
                .send()
                .await
            {
                Ok(response) => response,
                Err(err) => {
                    reach_errors.push(format!("{url}: {err}"));
                    continue;
                }
            };

            if !response.status().is_success() {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                bail!("remote agent rejected pairing at {url}: {status} {text}");
            }

            let paired: PairResponse = response
                .json()
                .await
                .with_context(|| format!("failed to parse remote pair response from {url}"))?;

            if !paired.accepted {
                bail!("remote agent did not accept pairing at {url}");
            }

            self.upsert_peer(
                paired.responder_card.clone(),
                paired
                    .responder_card
                    .advertised_address
                    .clone()
                    .or(Some(endpoint.address.clone())),
                requester_inbound_token,
                paired.responder_inbound_token.clone(),
            )
            .await?;

            return Ok(paired);
        }

        bail!(
            "failed to reach remote agent; tried {}",
            reach_errors.join("; ")
        )
    }

    async fn resolve_target_endpoints(&self, target: &str) -> Result<Vec<TargetEndpoint>> {
        let discovered = self.inner.discovered.read().await;
        if let Some(peer) = discovered.values().find(|peer| {
            peer.device_id.eq_ignore_ascii_case(target)
                || peer.device_name.eq_ignore_ascii_case(target)
                || peer.service_fullname.eq_ignore_ascii_case(target)
        }) {
            let endpoints = ranked_reachable_addresses(&peer.addresses)
                .into_iter()
                .map(|address| TargetEndpoint {
                    address,
                    port: peer.port,
                })
                .collect::<Vec<_>>();
            if endpoints.is_empty() {
                bail!("target was discovered but has no usable address");
            }
            return Ok(endpoints);
        }
        drop(discovered);

        let (address, port) = parse_host_port(target)?;
        if address == "0.0.0.0" || address == "::" {
            bail!("target {address}:{port} is a bind address, not a reachable LAN address; use the remote device's LAN IP such as 192.168.x.x:{port}");
        }
        if let Ok(ip) = address.parse::<std::net::IpAddr>() {
            if !is_reachable_lan_ip(&ip) {
                bail!("target {address}:{port} is not a reachable LAN address; use the remote device's IPv4 LAN address such as 192.168.x.x:{port}");
            }
        }
        Ok(vec![TargetEndpoint { address, port }])
    }

    pub async fn authorize_inbound(&self, device_id: &str, token: &str) -> Result<()> {
        if !self.expects_inbound_from(device_id).await {
            bail!(
                "this peer should use the existing outbound direction instead of opening inbound"
            );
        }

        let state = self.inner.persisted.read().await;
        let peer = state
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == device_id)
            .ok_or_else(|| anyhow!("device is not paired"))?;

        if peer.expected_inbound_token != token {
            bail!("invalid token for inbound peer")
        }

        Ok(())
    }

    pub async fn expects_inbound_from(&self, peer_id: &str) -> bool {
        let local_id = self.local_id().await;
        peer_id < local_id.as_str()
    }

    pub async fn should_initiate_outbound_to(&self, peer_id: &str) -> bool {
        let local_id = self.local_id().await;
        local_id.as_str() < peer_id
    }

    pub async fn register_connection(&self, peer_id: String, tx: mpsc::Sender<WsEnvelope>) {
        // A fresh connection restarts the peer's input sequence numbering.
        self.inner
            .recent_input_packets
            .lock()
            .await
            .remove(&peer_id);
        self.inner
            .active_connections
            .write()
            .await
            .insert(peer_id, tx);
    }

    pub async fn unregister_connection(&self, peer_id: &str) {
        self.inner.active_connections.write().await.remove(peer_id);
        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(peer_id);
        self.inner
            .pending_control_handoffs
            .lock()
            .await
            .remove(peer_id);
        let stale_transfers = {
            let mut transfers = self.inner.incoming_file_transfers.lock().await;
            let ids = transfers
                .iter()
                .filter(|(_, transfer)| transfer.source_peer_id == peer_id)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            ids.into_iter()
                .filter_map(|id| transfers.remove(&id))
                .collect::<Vec<_>>()
        };
        for transfer in stale_transfers {
            file_transfer::cleanup_transfer(transfer);
        }
        self.inner
            .file_drop_destinations
            .lock()
            .await
            .remove(peer_id);
        self.inner.recent_drop_grants.lock().await.remove(peer_id);
        self.release_injected_inputs_from(peer_id, "peer_disconnected")
            .await;
        self.clear_connecting(peer_id).await;
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
        // Dropping to "no destination" cannot be announced over a dead
        // connection; the next local mouse move re-claims unconditionally and
        // heals the routing on both machines.
        if self.current_keyboard_target().await.as_deref() == Some(peer_id) {
            self.set_keyboard_focus(None).await;
        }
    }

    pub async fn has_active_connection(&self, peer_id: &str) -> bool {
        self.inner
            .active_connections
            .read()
            .await
            .contains_key(peer_id)
    }

    pub async fn mark_connecting(&self, peer_id: &str) -> bool {
        let mut guard = self.inner.connecting.lock().await;
        if guard.contains(peer_id) {
            false
        } else {
            guard.insert(peer_id.to_string());
            true
        }
    }

    pub async fn clear_connecting(&self, peer_id: &str) {
        self.inner.connecting.lock().await.remove(peer_id);
    }

    pub async fn send_heartbeats(&self) {
        let peers = self.inner.active_connections.read().await.clone();
        let ping = WsEnvelope::Ping { ts: now_epoch_s() };
        for sender in peers.values() {
            let _ = sender.send(ping.clone()).await;
        }
    }

    pub async fn broadcast_local_hello(&self) {
        self.broadcast(
            WsEnvelope::Hello {
                device: self.local_card().await,
                keyboard_epoch: self.current_keyboard_epoch().await,
            },
            None,
        )
        .await;
    }

    pub async fn desired_outbound_plans(&self) -> Vec<OutboundPlan> {
        let state = self.inner.persisted.read().await;
        let discovered = self.inner.discovered.read().await;
        let active = self.inner.active_connections.read().await;
        let connecting = self.inner.connecting.lock().await;

        let local_id = state.config.device_id.clone();
        let mut plans = Vec::new();

        for peer in &state.trusted_peers {
            if local_id.as_str() >= peer.device_id.as_str() {
                continue;
            }
            if active.contains_key(&peer.device_id) || connecting.contains(&peer.device_id) {
                continue;
            }

            let address = discovered
                .get(&peer.device_id)
                .and_then(|d| choose_primary_address(&d.addresses))
                .or_else(|| peer.host_hint.clone());

            if let Some(address) = address {
                plans.push(OutboundPlan {
                    peer_id: peer.device_id.clone(),
                    address,
                    port: peer.port,
                    outbound_token: peer.outbound_token.clone(),
                });
            }
        }

        plans
    }

    pub async fn send_to_peer(&self, peer_id: &str, envelope: WsEnvelope) -> Result<()> {
        let sender = self
            .inner
            .active_connections
            .read()
            .await
            .get(peer_id)
            .cloned()
            .ok_or_else(|| anyhow!("peer is not connected"))?;
        sender
            .send(envelope)
            .await
            .map_err(|_| anyhow!("failed to queue websocket message"))
    }

    pub async fn broadcast(&self, envelope: WsEnvelope, exclude_peer_id: Option<&str>) {
        let trusted = self.inner.persisted.read().await.trusted_peers.clone();
        let peers = self.inner.active_connections.read().await.clone();

        for (peer_id, sender) in peers {
            if exclude_peer_id == Some(peer_id.as_str()) {
                continue;
            }

            if let WsEnvelope::Clipboard { message } = &envelope {
                let peer_settings = trusted
                    .iter()
                    .find(|peer| peer.device_id == peer_id)
                    .map(|peer| peer.share_settings.clone())
                    .unwrap_or_default();
                if peer_settings.pause_all || !peer_settings.share_clipboard {
                    continue;
                }

                if matches!(message.item, ClipItem::ImagePng { .. }) {
                    let peer_supports_images = trusted
                        .iter()
                        .find(|peer| peer.device_id == peer_id)
                        .map(|peer| peer.supports_images)
                        .unwrap_or(false);
                    if !peer_supports_images {
                        continue;
                    }
                }
            }

            let _ = sender.send(envelope.clone()).await;
        }
    }

    pub async fn handle_local_clipboard_observed(&self, event: ClipboardObserved) {
        tracing::debug!(fingerprint = %event.fingerprint, "observed local clipboard change");
        if !self.can_share_clipboard().await {
            return;
        }

        let message = ClipboardMessage {
            message_id: uuid::Uuid::new_v4().to_string(),
            origin_device_id: self.local_id().await,
            created_at_epoch_s: now_epoch_s(),
            item: event.item,
        };
        self.remember_message_id(&message.message_id).await;
        self.broadcast(WsEnvelope::Clipboard { message }, None)
            .await;
    }

    pub async fn handle_received_clipboard(
        &self,
        source_peer_id: &str,
        message: ClipboardMessage,
    ) -> Result<()> {
        if message.origin_device_id == self.local_id().await {
            return Ok(());
        }

        if !self.can_share_clipboard().await {
            return Ok(());
        }

        let peer_settings = self.peer_share_settings(source_peer_id).await;
        if peer_settings.pause_all || !peer_settings.share_clipboard {
            return Ok(());
        }

        if !self.remember_message_id(&message.message_id).await {
            return Ok(());
        }

        let fingerprint = fingerprint_item(&message.item);
        tracing::debug!(
            from = %source_peer_id,
            message_id = %message.message_id,
            fingerprint = %fingerprint,
            "received clipboard payload"
        );
        self.inner
            .clipboard_tx
            .send(ClipboardCommand::Apply {
                item: message.item.clone(),
            })
            .map_err(|_| anyhow!("clipboard worker is not running"))?;

        let from_device_name = self.peer_name_for_id(&message.origin_device_id).await;
        let is_image = matches!(message.item, ClipItem::ImagePng { .. });
        let _ = self.inner.clip_notify_tx.send(ClipboardNotification {
            from_device_name,
            is_image,
        });

        self.broadcast(WsEnvelope::Clipboard { message }, Some(source_peer_id))
            .await;
        Ok(())
    }

    async fn peer_name_for_id(&self, device_id: &str) -> String {
        self.inner
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .find(|p| p.device_id == device_id)
            .map(|p| p.device_name.clone())
            .unwrap_or_else(|| device_id.to_string())
    }

    async fn remember_message_id(&self, message_id: &str) -> bool {
        let now = now_epoch_s();
        let mut guard = self.inner.recent_message_ids.lock().await;
        guard.retain(|_, seen_at| now.saturating_sub(*seen_at) <= 600);
        if guard.contains_key(message_id) {
            false
        } else {
            guard.insert(message_id.to_string(), now);
            true
        }
    }

    async fn share_settings(&self) -> ShareSettings {
        self.inner
            .persisted
            .read()
            .await
            .config
            .share_settings
            .clone()
    }

    async fn peer_share_settings(&self, peer_id: &str) -> ShareSettings {
        self.inner
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .map(|peer| peer.share_settings.clone())
            .unwrap_or_default()
    }

    async fn can_share_clipboard(&self) -> bool {
        let settings = self.share_settings().await;
        !settings.pause_all && settings.share_clipboard
    }

    /// Best-effort, non-blocking send for control and release traffic on the
    /// input hot path; a full queue means that connection is already stalled.
    async fn try_send_to_peer(&self, peer_id: &str, envelope: WsEnvelope) -> bool {
        let sender = self
            .inner
            .active_connections
            .read()
            .await
            .get(peer_id)
            .cloned();
        match sender {
            Some(sender) => sender.try_send(envelope).is_ok(),
            None => false,
        }
    }

    pub async fn upsert_peer(
        &self,
        card: DeviceCard,
        host_hint: Option<String>,
        expected_inbound_token: String,
        outbound_token: String,
    ) -> Result<TrustedPeer> {
        let updated = {
            let mut state = self.inner.persisted.write().await;
            let updated = if let Some(peer) = state
                .trusted_peers
                .iter_mut()
                .find(|peer| peer.device_id == card.device_id)
            {
                peer.device_name = card.device_name.clone();
                peer.port = card.listen_port;
                peer.supports_images = card.supports_images;
                peer.host_hint = host_hint.clone().or_else(|| peer.host_hint.clone());
                peer.expected_inbound_token = expected_inbound_token.clone();
                peer.outbound_token = outbound_token.clone();
                peer.share_settings = card.share_settings.clone();
                peer.clone()
            } else {
                let peer = TrustedPeer {
                    device_id: card.device_id.clone(),
                    device_name: card.device_name.clone(),
                    port: card.listen_port,
                    supports_images: card.supports_images,
                    host_hint,
                    outbound_token,
                    expected_inbound_token,
                    paired_at_epoch_s: now_epoch_s(),
                    share_settings: card.share_settings.clone(),
                };
                state.trusted_peers.push(peer.clone());
                peer
            };
            state.updated_at_epoch_s = now_epoch_s();
            updated
        };
        self.save_snapshot().await?;
        Ok(updated)
    }

    pub async fn update_discovered(&self, peer: DiscoveredPeer) {
        self.inner
            .discovered
            .write()
            .await
            .insert(peer.device_id.clone(), peer);
    }

    pub async fn remove_discovered_by_fullname(&self, fullname: &str) {
        self.inner
            .discovered
            .write()
            .await
            .retain(|_, peer| peer.service_fullname != fullname);
    }

    pub async fn note_peer_hello(&self, device: DeviceCard) -> Result<()> {
        let mut changed = false;
        let mut local_share_changed = false;
        let mut local_layout_changed = false;
        {
            let mut state = self.inner.persisted.write().await;
            if let Some(peer) = state
                .trusted_peers
                .iter_mut()
                .find(|peer| peer.device_id == device.device_id)
            {
                if peer.device_name != device.device_name
                    || peer.port != device.listen_port
                    || peer.supports_images != device.supports_images
                    || peer.share_settings.share_clipboard != device.share_settings.share_clipboard
                    || peer.share_settings.share_keyboard != device.share_settings.share_keyboard
                    || peer.share_settings.share_mouse != device.share_settings.share_mouse
                    || peer.share_settings.input_mode != device.share_settings.input_mode
                    || peer.share_settings.pause_all != device.share_settings.pause_all
                {
                    peer.device_name = device.device_name.clone();
                    peer.port = device.listen_port;
                    peer.supports_images = device.supports_images;
                    peer.share_settings = device.share_settings.clone();
                    if device.advertised_address.is_some() {
                        peer.host_hint = device.advertised_address.clone();
                    }
                    state.updated_at_epoch_s = now_epoch_s();
                    changed = true;
                }
            }

            let remote_settings_are_newer = device.share_settings_updated_at_epoch_s
                > state.config.share_settings_updated_at_epoch_s;
            let local_settings_differ = state.config.share_settings.share_clipboard
                != device.share_settings.share_clipboard
                || state.config.share_settings.share_keyboard
                    != device.share_settings.share_keyboard
                || state.config.share_settings.share_mouse != device.share_settings.share_mouse
                || state.config.share_settings.input_mode != device.share_settings.input_mode
                || state.config.share_settings.pause_all != device.share_settings.pause_all;
            if remote_settings_are_newer && local_settings_differ {
                state.config.share_settings = device.share_settings.clone();
                state.config.share_settings_updated_at_epoch_s =
                    device.share_settings_updated_at_epoch_s;
                state.updated_at_epoch_s = now_epoch_s();
                local_share_changed = true;
                changed = true;
            }

            let remote_layout_is_newer = device.screen_layouts_updated_at_epoch_s
                > state.config.screen_layouts_updated_at_epoch_s;
            let local_id = state.config.device_id.clone();
            let remote_layout_targets_local = device.screen_layouts.iter().any(|layout| {
                layout.device_id == local_id && layout.position != ScreenPosition::Center
            });
            if (remote_layout_is_newer || remote_layout_targets_local)
                && apply_mirrored_layout(
                    &mut state.config.screen_layouts,
                    &device,
                    local_id.as_str(),
                )
            {
                state.config.screen_layouts_updated_at_epoch_s =
                    device.screen_layouts_updated_at_epoch_s;
                state.updated_at_epoch_s = now_epoch_s();
                local_layout_changed = true;
                changed = true;
            }
        }
        if changed {
            self.save_snapshot().await?;
            if local_share_changed && device.share_settings.pause_all {
                self.set_control_state(ControlState::Local).await;
            } else {
                self.refresh_input_blocking().await;
            }
            if local_share_changed || local_layout_changed {
                self.broadcast_local_hello().await;
            }
        }
        Ok(())
    }

    pub async fn remove_peer(&self, device_id: &str) -> Result<OperationStatus> {
        let before_len;
        let after_len;
        {
            let mut state = self.inner.persisted.write().await;
            before_len = state.trusted_peers.len();
            state
                .trusted_peers
                .retain(|peer| peer.device_id != device_id);
            after_len = state.trusted_peers.len();
            state.updated_at_epoch_s = now_epoch_s();
        }
        if after_len < before_len {
            let _ = self.send_to_peer(device_id, WsEnvelope::Unpair).await;
            self.inner
                .active_connections
                .write()
                .await
                .remove(device_id);
            self.inner
                .incoming_control_boundaries
                .lock()
                .await
                .remove(device_id);
            self.inner.recent_drop_grants.lock().await.remove(device_id);
            self.inner
                .pending_control_handoffs
                .lock()
                .await
                .remove(device_id);
            self.clear_connecting(device_id).await;
            if self.current_remote_client().await.as_deref() == Some(device_id) {
                self.set_control_state(ControlState::Local).await;
            }
            if self.current_keyboard_target().await.as_deref() == Some(device_id) {
                self.set_keyboard_focus(None).await;
            }
            self.save_snapshot().await?;
            Ok(OperationStatus {
                ok: true,
                message: format!("removed peer {device_id}"),
            })
        } else {
            Ok(OperationStatus {
                ok: false,
                message: format!("peer {device_id} was not found"),
            })
        }
    }
}

fn update_share_setting(
    current: &mut bool,
    next: Option<bool>,
    name: &'static str,
    changed: &mut Vec<&'static str>,
) {
    if let Some(next) = next {
        if *current != next {
            *current = next;
            changed.push(name);
        }
    }
}

fn apply_mirrored_layout(
    layouts: &mut Vec<ScreenLayout>,
    remote_device: &DeviceCard,
    local_id: &str,
) -> bool {
    let mirrored = remote_device
        .screen_layouts
        .iter()
        .find(|layout| layout.device_id == local_id && layout.position != ScreenPosition::Center)
        .map(|layout| ScreenLayout {
            device_id: remote_device.device_id.clone(),
            device_name: remote_device.device_name.clone(),
            position: opposite_boundary(layout.position),
            width: layout.width,
            height: layout.height,
            dpi_scale: layout.dpi_scale,
            is_primary: false,
        });

    let before = layouts.clone();
    if let Some(mirrored) = mirrored {
        layouts.retain(|layout| {
            layout.device_id != mirrored.device_id && layout.position != mirrored.position
        });
        layouts.push(mirrored);
    } else {
        layouts.retain(|layout| layout.device_id != remote_device.device_id);
    }
    *layouts != before
}

fn update_input_mode(
    current: &mut InputShareMode,
    next: Option<InputShareMode>,
    changed: &mut Vec<&'static str>,
) {
    if let Some(next) = next {
        if *current != next {
            *current = next;
            changed.push("input_mode");
        }
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn device_card_from_config(config: crate::config::AppConfig) -> DeviceCard {
    DeviceCard {
        device_id: config.device_id,
        device_name: config.device_name,
        listen_port: config.listen_port,
        supports_images: config.allow_images,
        protocol_version: PROTOCOL_VERSION,
        advertised_address: local_lan_address(),
        share_settings: config.share_settings,
        share_settings_updated_at_epoch_s: config.share_settings_updated_at_epoch_s,
        screen_layouts: config.screen_layouts,
        screen_layouts_updated_at_epoch_s: config.screen_layouts_updated_at_epoch_s,
    }
}
