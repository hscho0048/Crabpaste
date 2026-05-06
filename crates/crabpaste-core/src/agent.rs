use crate::clipboard::{
    fingerprint_item, ClipboardCommand, ClipboardObserved, ClipboardWorkerHandle,
};
use crate::config::{save_state, AppPaths, PersistedState};
use crate::input::{CapturedInput, MousePosition};
use crate::types::{
    ClipItem, ClipboardMessage, ControlState, ControlStatus, DeviceCard, DiscoveredPeer,
    GeneratePairCodeRequest, InputEvent, InputPacket, LocalAgentInfo, OperationStatus,
    OutboundPairRequest, PairCodeResponse, PairRequest, PairResponse, PeerPreferenceUpdate,
    PreferenceUpdate, ScreenLayout, ScreenPosition, SecureInputPacket, ShareSettings, TrustedPeer,
    WsEnvelope, PROTOCOL_VERSION,
};
use crate::util::{
    choose_primary_address, host_for_url, now_epoch_s, parse_host_port, random_pair_code,
    random_token,
};
use anyhow::{anyhow, bail, Context, Result};
use base64::prelude::*;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use rand::RngCore;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{mpsc::Sender as StdSender, Arc};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};

const MOUSE_BOUNDARY_PX: i32 = 2;
const MOUSE_MOVE_THROTTLE_MS: u64 = 8;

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
    active_connections: RwLock<HashMap<String, mpsc::UnboundedSender<WsEnvelope>>>,
    connecting: Mutex<HashSet<String>>,
    recent_message_ids: Mutex<HashMap<String, u64>>,
    recent_input_packets: Mutex<HashMap<String, u64>>,
    control_state: RwLock<ControlState>,
    input_sequence: Mutex<u64>,
    last_mouse_sent_at_ms: Mutex<u64>,
    clipboard_tx: StdSender<ClipboardCommand>,
    clip_notify_tx: broadcast::Sender<ClipboardNotification>,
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
                recent_message_ids: Mutex::new(HashMap::new()),
                recent_input_packets: Mutex::new(HashMap::new()),
                control_state: RwLock::new(ControlState::Local),
                input_sequence: Mutex::new(0),
                last_mouse_sent_at_ms: Mutex::new(0),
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
        let mut peers: Vec<DiscoveredPeer> = self
            .inner
            .discovered
            .read()
            .await
            .values()
            .cloned()
            .collect();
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

    pub async fn control_status(&self) -> ControlStatus {
        let state = self.inner.control_state.read().await.clone();
        let active_client_name = match &state {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(self.peer_name_for_id(client_id).await),
        };
        ControlStatus {
            state,
            active_client_name,
        }
    }

    pub async fn return_control_to_local(&self) -> Result<OperationStatus> {
        self.set_control_state(ControlState::Local).await;
        Ok(OperationStatus {
            ok: true,
            message: "control returned to local device".to_string(),
        })
    }

    pub async fn set_control_target(&self, device_id: &str) -> Result<OperationStatus> {
        let local_settings = self.share_settings().await;
        if local_settings.pause_all
            || (!local_settings.share_keyboard && !local_settings.share_mouse)
        {
            bail!("local input sharing is disabled");
        }

        let can_control = {
            let state = self.inner.persisted.read().await;
            state
                .trusted_peers
                .iter()
                .find(|peer| peer.device_id == device_id)
                .map(|peer| {
                    !peer.share_settings.pause_all
                        && (peer.share_settings.share_keyboard || peer.share_settings.share_mouse)
                })
                .ok_or_else(|| anyhow!("peer {device_id} is not paired"))?
        };

        if !can_control {
            bail!("input sharing is disabled for peer {device_id}");
        }

        if !self.has_active_connection(device_id).await {
            bail!("peer {device_id} is not connected");
        }

        self.set_control_state(ControlState::Remote {
            client_id: device_id.to_string(),
        })
        .await;

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "control target set to {}",
                self.peer_name_for_id(device_id).await
            ),
        })
    }

    pub async fn update_screen_layouts(
        &self,
        layouts: Vec<ScreenLayout>,
    ) -> Result<OperationStatus> {
        {
            let mut state = self.inner.persisted.write().await;
            state.config.screen_layouts = layouts;
            state.updated_at_epoch_s = now_epoch_s();
        }
        self.save_snapshot().await?;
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
        if current_remote.as_deref() == Some(update.device_id.as_str()) {
            if pause_all_requested == Some(true) {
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
            update_share_setting(
                &mut state.config.share_settings.pause_all,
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
                message: "no settings changed".to_string(),
            });
        }

        self.save_snapshot().await?;
        if pause_all_requested == Some(true) {
            self.set_control_state(ControlState::Local).await;
        } else {
            self.refresh_input_blocking().await;
        }

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "updated {}; restart the agent to fully apply polling, image, and discovery settings",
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
        let endpoint = self.resolve_target_endpoint(&request.target).await?;
        let requester_inbound_token = random_token(32);
        let body = PairRequest {
            pairing_code: request.code,
            requester_card: self.local_card().await,
            requester_inbound_token: requester_inbound_token.clone(),
        };

        let url = format!(
            "http://{}:{}/api/pair/request",
            host_for_url(&endpoint.address),
            endpoint.port
        );

        let client = reqwest::Client::new();
        let response = client
            .post(url)
            .json(&body)
            .send()
            .await
            .context("failed to reach remote agent")?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            bail!("remote agent rejected pairing: {status} {text}");
        }

        let paired: PairResponse = response
            .json()
            .await
            .context("failed to parse remote pair response")?;

        if !paired.accepted {
            bail!("remote agent did not accept pairing");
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

        Ok(paired)
    }

    async fn resolve_target_endpoint(&self, target: &str) -> Result<TargetEndpoint> {
        let discovered = self.inner.discovered.read().await;
        if let Some(peer) = discovered.values().find(|peer| {
            peer.device_id.eq_ignore_ascii_case(target)
                || peer.device_name.eq_ignore_ascii_case(target)
                || peer.service_fullname.eq_ignore_ascii_case(target)
        }) {
            let address = choose_primary_address(&peer.addresses)
                .ok_or_else(|| anyhow!("target was discovered but has no usable address"))?;
            return Ok(TargetEndpoint {
                address,
                port: peer.port,
            });
        }
        drop(discovered);

        let (address, port) = parse_host_port(target)?;
        Ok(TargetEndpoint { address, port })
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

    pub async fn register_connection(
        &self,
        peer_id: String,
        tx: mpsc::UnboundedSender<WsEnvelope>,
    ) {
        self.inner
            .active_connections
            .write()
            .await
            .insert(peer_id, tx);
    }

    pub async fn unregister_connection(&self, peer_id: &str) {
        self.inner.active_connections.write().await.remove(peer_id);
        self.clear_connecting(peer_id).await;
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
    }

    pub async fn has_active_connection(&self, peer_id: &str) -> bool {
        self.inner
            .active_connections
            .read()
            .await
            .contains_key(peer_id)
    }

    async fn current_remote_client(&self) -> Option<String> {
        match self.inner.control_state.read().await.clone() {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(client_id),
        }
    }

    async fn set_control_state(&self, state: ControlState) {
        {
            let mut guard = self.inner.control_state.write().await;
            *guard = state;
        }
        self.refresh_input_blocking().await;
    }

    async fn refresh_input_blocking(&self) {
        let Some(peer_id) = self.current_remote_client().await else {
            crate::input::set_input_blocking(false, false);
            return;
        };

        let local_settings = self.share_settings().await;
        let peer_settings = self.peer_share_settings(&peer_id).await;
        let active = self.has_active_connection(&peer_id).await;

        let can_send_keyboard = local_settings.share_keyboard && peer_settings.share_keyboard;
        let can_send_mouse = local_settings.share_mouse && peer_settings.share_mouse;

        if !active
            || local_settings.pause_all
            || peer_settings.pause_all
            || (!can_send_keyboard && !can_send_mouse)
        {
            {
                let mut guard = self.inner.control_state.write().await;
                *guard = ControlState::Local;
            }
            crate::input::set_input_blocking(false, false);
            return;
        }

        crate::input::set_input_blocking(can_send_keyboard, can_send_mouse);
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
            let _ = sender.send(ping.clone());
        }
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

            let _ = sender.send(envelope.clone());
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

    pub async fn handle_received_input(
        &self,
        source_peer_id: &str,
        packet: InputPacket,
    ) -> Result<()> {
        if packet.source_device_id != source_peer_id {
            bail!("input packet source does not match websocket peer");
        }

        if !self
            .remember_input_sequence(source_peer_id, packet.sequence, packet.timestamp)
            .await
        {
            return Ok(());
        }

        if packet.target_device_id != self.local_id().await {
            return Ok(());
        }

        let settings = self.share_settings().await;
        if settings.pause_all
            || (packet.event.is_keyboard() && !settings.share_keyboard)
            || (packet.event.is_mouse() && !settings.share_mouse)
        {
            return Ok(());
        }

        let peer_settings = self.peer_share_settings(source_peer_id).await;
        if peer_settings.pause_all
            || (packet.event.is_keyboard() && !peer_settings.share_keyboard)
            || (packet.event.is_mouse() && !peer_settings.share_mouse)
        {
            return Ok(());
        }

        tracing::debug!(
            from = %source_peer_id,
            sequence = packet.sequence,
            "injecting remote input packet"
        );
        crate::input::inject_event(&packet.event)?;
        Ok(())
    }

    pub async fn handle_received_secure_input(
        &self,
        source_peer_id: &str,
        packet: SecureInputPacket,
    ) -> Result<()> {
        let packet = self.decrypt_input_packet(source_peer_id, packet).await?;
        self.handle_received_input(source_peer_id, packet).await
    }

    pub async fn handle_local_input_captured(&self, captured: CapturedInput) {
        if is_emergency_return(&captured) {
            tracing::info!("emergency hotkey pressed; returning control to local device");
            self.set_control_state(ControlState::Local).await;
            return;
        }

        let settings = self.share_settings().await;
        if settings.pause_all {
            self.set_control_state(ControlState::Local).await;
            return;
        }

        let current = self.inner.control_state.read().await.clone();
        match current {
            ControlState::Local => {
                if !settings.share_mouse || !captured.event.is_mouse() {
                    return;
                }

                if let Some(position) = captured.mouse_position {
                    if let Some(direction) = boundary_for_position(position) {
                        if let Some(target_id) = self.target_for_boundary(direction).await {
                            if let Err(err) = self.set_control_target(&target_id).await {
                                tracing::debug!(
                                    target = %target_id,
                                    "failed to move control to boundary target: {err:#}"
                                );
                            }
                        }
                    }
                }
            }
            ControlState::Remote { client_id } => {
                if !self.has_active_connection(&client_id).await {
                    self.set_control_state(ControlState::Local).await;
                    return;
                }

                if !self
                    .can_send_input_to_peer(&client_id, &captured.event)
                    .await
                {
                    self.refresh_input_blocking().await;
                    return;
                }

                if !self.should_send_input_now(&captured.event).await {
                    return;
                }

                let packet = InputPacket {
                    source_device_id: self.local_id().await,
                    target_device_id: client_id.clone(),
                    event: captured.event,
                    sequence: self.next_input_sequence().await,
                    timestamp: now_epoch_s(),
                };
                let envelope = match self.encrypt_input_packet(&client_id, &packet).await {
                    Ok(packet) => WsEnvelope::SecureInput { packet },
                    Err(err) => {
                        tracing::warn!(peer = %client_id, "failed to encrypt input packet: {err:#}");
                        self.set_control_state(ControlState::Local).await;
                        return;
                    }
                };

                if let Err(err) = self.send_to_peer(&client_id, envelope).await {
                    tracing::warn!(peer = %client_id, "failed to send input packet: {err:#}");
                    self.set_control_state(ControlState::Local).await;
                }
            }
        }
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

    async fn remember_input_sequence(&self, peer_id: &str, sequence: u64, timestamp: u64) -> bool {
        let now = now_epoch_s();
        if timestamp.abs_diff(now) > 30 {
            tracing::debug!(
                peer = %peer_id,
                sequence,
                timestamp,
                "dropped stale input packet"
            );
            return false;
        }

        let mut guard = self.inner.recent_input_packets.lock().await;
        guard.retain(|_, seen_at| now.saturating_sub(*seen_at) <= 600);

        let replay_key = format!("{peer_id}:{sequence}:{timestamp}");
        match guard.entry(replay_key) {
            Entry::Vacant(entry) => {
                entry.insert(now);
                true
            }
            Entry::Occupied(_) => false,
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

    async fn can_send_input_to_peer(&self, peer_id: &str, event: &InputEvent) -> bool {
        let local = self.share_settings().await;
        let peer = self.peer_share_settings(peer_id).await;
        if local.pause_all || peer.pause_all {
            return false;
        }

        match event {
            event if event.is_keyboard() => local.share_keyboard && peer.share_keyboard,
            event if event.is_mouse() => local.share_mouse && peer.share_mouse,
            _ => false,
        }
    }

    async fn should_send_input_now(&self, event: &InputEvent) -> bool {
        if !matches!(event, InputEvent::MouseMove { .. }) {
            return true;
        }

        let now = now_epoch_ms();
        let mut guard = self.inner.last_mouse_sent_at_ms.lock().await;
        if now.saturating_sub(*guard) < MOUSE_MOVE_THROTTLE_MS {
            return false;
        }
        *guard = now;
        true
    }

    async fn next_input_sequence(&self) -> u64 {
        let mut guard = self.inner.input_sequence.lock().await;
        *guard = guard.saturating_add(1);
        *guard
    }

    async fn encrypt_input_packet(
        &self,
        peer_id: &str,
        packet: &InputPacket,
    ) -> Result<SecureInputPacket> {
        let key = self.input_encryption_key(peer_id).await?;
        let cipher = ChaCha20Poly1305::new((&key).into());
        let mut nonce_bytes = [0_u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

        let plaintext =
            serde_json::to_vec(&packet.event).context("failed to serialize input event")?;
        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("failed to encrypt input event"))?;

        Ok(SecureInputPacket {
            source_device_id: packet.source_device_id.clone(),
            target_device_id: packet.target_device_id.clone(),
            sequence: packet.sequence,
            timestamp: packet.timestamp,
            nonce_base64: BASE64_STANDARD.encode(nonce_bytes),
            ciphertext_base64: BASE64_STANDARD.encode(ciphertext),
        })
    }

    async fn decrypt_input_packet(
        &self,
        peer_id: &str,
        packet: SecureInputPacket,
    ) -> Result<InputPacket> {
        let key = self.input_encryption_key(peer_id).await?;
        let cipher = ChaCha20Poly1305::new((&key).into());
        let nonce = BASE64_STANDARD
            .decode(packet.nonce_base64.as_bytes())
            .context("invalid input packet nonce")?;
        let ciphertext = BASE64_STANDARD
            .decode(packet.ciphertext_base64.as_bytes())
            .context("invalid input packet ciphertext")?;

        if nonce.len() != 12 {
            bail!("invalid input packet nonce length");
        }

        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("failed to decrypt input event"))?;
        let event: InputEvent =
            serde_json::from_slice(&plaintext).context("invalid decrypted input event")?;

        Ok(InputPacket {
            source_device_id: packet.source_device_id,
            target_device_id: packet.target_device_id,
            event,
            sequence: packet.sequence,
            timestamp: packet.timestamp,
        })
    }

    async fn input_encryption_key(&self, peer_id: &str) -> Result<[u8; 32]> {
        let local_id = self.local_id().await;
        let state = self.inner.persisted.read().await;
        let peer = state
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .ok_or_else(|| anyhow!("peer {peer_id} is not paired"))?;

        let mut ids = [local_id.as_str(), peer.device_id.as_str()];
        ids.sort_unstable();
        let mut tokens = [
            peer.expected_inbound_token.as_str(),
            peer.outbound_token.as_str(),
        ];
        tokens.sort_unstable();

        let mut hasher = blake3::Hasher::new();
        hasher.update(b"crabpaste-input-event-v1");
        hasher.update(ids[0].as_bytes());
        hasher.update(b"\0");
        hasher.update(ids[1].as_bytes());
        hasher.update(b"\0");
        hasher.update(tokens[0].as_bytes());
        hasher.update(b"\0");
        hasher.update(tokens[1].as_bytes());

        Ok(*hasher.finalize().as_bytes())
    }

    async fn target_for_boundary(&self, direction: ScreenPosition) -> Option<String> {
        let state = self.inner.persisted.read().await;
        let active = self.inner.active_connections.read().await;

        state
            .config
            .screen_layouts
            .iter()
            .find(|layout| {
                layout.position == direction
                    && active.contains_key(&layout.device_id)
                    && state
                        .trusted_peers
                        .iter()
                        .any(|peer| peer.device_id == layout.device_id)
            })
            .map(|layout| layout.device_id.clone())
            .or_else(|| {
                if direction == ScreenPosition::Right {
                    state
                        .trusted_peers
                        .iter()
                        .find(|peer| active.contains_key(&peer.device_id))
                        .map(|peer| peer.device_id.clone())
                } else {
                    None
                }
            })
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
                    share_settings: ShareSettings::default(),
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
                {
                    peer.device_name = device.device_name.clone();
                    peer.port = device.listen_port;
                    peer.supports_images = device.supports_images;
                    if device.advertised_address.is_some() {
                        peer.host_hint = device.advertised_address.clone();
                    }
                    state.updated_at_epoch_s = now_epoch_s();
                    changed = true;
                }
            }
        }
        if changed {
            self.save_snapshot().await?;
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
            if self.current_remote_client().await.as_deref() == Some(device_id) {
                self.set_control_state(ControlState::Local).await;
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

fn is_emergency_return(captured: &CapturedInput) -> bool {
    matches!(
        &captured.event,
        InputEvent::KeyDown { key } if key.eq_ignore_ascii_case("L")
    ) && captured.modifiers.ctrl
        && captured.modifiers.alt
}

fn boundary_for_position(position: MousePosition) -> Option<ScreenPosition> {
    let size = crate::input::primary_screen_size()?;
    if position.x <= MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Left)
    } else if position.x >= size.width.saturating_sub(MOUSE_BOUNDARY_PX + 1) {
        Some(ScreenPosition::Right)
    } else if position.y <= MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Top)
    } else if position.y >= size.height.saturating_sub(MOUSE_BOUNDARY_PX + 1) {
        Some(ScreenPosition::Bottom)
    } else {
        None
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

fn input_packet_aad(source: &str, target: &str, sequence: u64, timestamp: u64) -> String {
    format!("{source}\0{target}\0{sequence}\0{timestamp}")
}

fn device_card_from_config(config: crate::config::AppConfig) -> DeviceCard {
    DeviceCard {
        device_id: config.device_id,
        device_name: config.device_name,
        listen_port: config.listen_port,
        supports_images: config.allow_images,
        protocol_version: PROTOCOL_VERSION,
        advertised_address: local_ip_address::local_ip().ok().map(|ip| ip.to_string()),
    }
}
