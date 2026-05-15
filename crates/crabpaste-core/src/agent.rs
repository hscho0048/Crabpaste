use crate::clipboard::{
    fingerprint_item, ClipboardCommand, ClipboardObserved, ClipboardWorkerHandle,
};
use crate::config::{save_state, AppPaths, PersistedState};
use crate::input::{
    any_input_enabled, keyboard_enabled, mouse_enabled, CapturedInput, MousePosition,
};
use crate::types::{
    ClipItem, ClipboardMessage, ControlState, ControlStatus, DeviceCard, DiscoveredPeer,
    GeneratePairCodeRequest, InputDebugCounters, InputDebugEntry, InputDebugSnapshot, InputEvent,
    InputPacket, InputShareMode, LocalAgentInfo, OperationStatus, OutboundPairRequest,
    PairCodeResponse, PairRequest, PairResponse, PeerPreferenceUpdate, PreferenceUpdate,
    ScreenLayout, ScreenPosition, SecureInputPacket, ShareSettings, TrustedPeer, WsEnvelope,
    PROTOCOL_VERSION,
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
use std::sync::{mpsc::Sender as StdSender, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex, RwLock};

const MOUSE_BOUNDARY_PX: i32 = 2;
const MOUSE_MOVE_THROTTLE_MS: u64 = 4;
const RETURN_CURSOR_INSET_PX: i32 = 8;
const INPUT_DEBUG_RECENT_LIMIT: usize = 80;
const INPUT_RECOVERY_COOLDOWN_MS: u64 = 2_500;
const CONTROL_HANDOFF_ACK_TIMEOUT_MS: u64 = 1_200;
const DISCOVERED_PEER_TTL_SECS: u64 = 180;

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
    pending_control_handoffs: Mutex<HashMap<String, oneshot::Sender<ScreenPosition>>>,
    recent_message_ids: Mutex<HashMap<String, u64>>,
    recent_input_packets: Mutex<HashMap<String, u64>>,
    control_state: RwLock<ControlState>,
    keyboard_focus: RwLock<Option<String>>,
    input_sequence: Mutex<u64>,
    last_mouse_sent_at_ms: Mutex<u64>,
    pending_mouse_delta: Mutex<(i32, i32)>,
    held_input_releases: Mutex<HashMap<String, InputEvent>>,
    incoming_control_boundaries: Mutex<HashMap<String, ScreenPosition>>,
    incoming_keyboard_sources: Mutex<HashSet<String>>,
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
                pending_control_handoffs: Mutex::new(HashMap::new()),
                recent_message_ids: Mutex::new(HashMap::new()),
                recent_input_packets: Mutex::new(HashMap::new()),
                control_state: RwLock::new(ControlState::Local),
                keyboard_focus: RwLock::new(None),
                input_sequence: Mutex::new(0),
                last_mouse_sent_at_ms: Mutex::new(0),
                pending_mouse_delta: Mutex::new((0, 0)),
                held_input_releases: Mutex::new(HashMap::new()),
                incoming_control_boundaries: Mutex::new(HashMap::new()),
                incoming_keyboard_sources: Mutex::new(HashSet::new()),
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

    pub async fn input_debug_snapshot(&self) -> InputDebugSnapshot {
        let mut active_connection_ids = self
            .inner
            .active_connections
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        active_connection_ids.sort();

        let keyboard_focus_peer_id = self.current_keyboard_target().await;
        let mouse_control_peer_id = self.current_remote_client().await;
        let incoming_controller_ids = self.incoming_controller_ids().await;
        let input_recovery_until_ms = *self.inner.input_recovery_until_ms.lock().await;
        let now_ms = now_epoch_ms();
        let input_recovery_active = input_recovery_until_ms > now_ms;

        let debug = self.inner.input_debug.lock().await;
        InputDebugSnapshot {
            now_epoch_ms: now_ms,
            control_status: self.control_status().await,
            mouse_control_peer_id,
            keyboard_focus_peer_id,
            incoming_controller_ids,
            input_recovery_active,
            input_recovery_until_ms: input_recovery_active.then_some(input_recovery_until_ms),
            share_settings: self.share_settings().await,
            active_connection_ids,
            platform: crate::input::debug_snapshot(),
            counters: debug.counters.clone(),
            recent: debug.recent.iter().cloned().collect(),
        }
    }

    async fn record_input_debug(
        &self,
        stage: &'static str,
        peer_id: Option<&str>,
        event: &InputEvent,
        note: Option<String>,
    ) {
        let mut debug = self.inner.input_debug.lock().await;
        increment_input_debug_counter(&mut debug.counters, stage, event);

        let should_keep_recent =
            event.is_keyboard() || !matches!(event, InputEvent::MouseMove { .. });
        if !should_keep_recent {
            return;
        }

        let (event_kind, key, scan_code, extended) = input_event_debug_fields(event);
        debug.recent.push_back(InputDebugEntry {
            timestamp_ms: now_epoch_ms(),
            stage: stage.to_string(),
            peer_id: peer_id.map(ToString::to_string),
            event_kind,
            key,
            scan_code,
            extended,
            note,
        });

        while debug.recent.len() > INPUT_DEBUG_RECENT_LIMIT {
            debug.recent.pop_front();
        }
    }

    async fn record_input_system_debug(&self, stage: &'static str, note: impl Into<String>) {
        let mut debug = self.inner.input_debug.lock().await;
        debug.recent.push_back(InputDebugEntry {
            timestamp_ms: now_epoch_ms(),
            stage: stage.to_string(),
            peer_id: None,
            event_kind: "system".to_string(),
            key: None,
            scan_code: None,
            extended: None,
            note: Some(note.into()),
        });

        while debug.recent.len() > INPUT_DEBUG_RECENT_LIMIT {
            debug.recent.pop_front();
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

    pub async fn control_status(&self) -> ControlStatus {
        let mouse_state = self.inner.control_state.read().await.clone();
        let state = match mouse_state {
            ControlState::Remote { .. } => mouse_state,
            ControlState::Local => {
                if let Some(client_id) = self.current_keyboard_target().await {
                    ControlState::Remote { client_id }
                } else if let Some(client_id) = self.current_incoming_controller().await {
                    ControlState::Remote { client_id }
                } else {
                    ControlState::Local
                }
            }
        };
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
        let outgoing_peer_ids = self.current_outgoing_control_peer_ids().await;
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
        for peer_id in outgoing_peer_ids {
            self.send_control_cancel(&peer_id, "manual_return_to_local")
                .await;
        }
        self.return_incoming_controllers(ScreenPosition::Center, "manual_return_to_local", false)
            .await;
        Ok(OperationStatus {
            ok: true,
            message: "control returned to local device".to_string(),
        })
    }

    pub async fn handle_input_interrupted(&self, reason: &str) {
        tracing::info!(
            reason,
            "input control interrupted; returning to local control"
        );
        self.start_input_recovery_cooldown(reason).await;
        self.record_input_system_debug("input_interrupted", reason)
            .await;
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
        self.return_incoming_controllers(ScreenPosition::Center, reason, false)
            .await;
        self.broadcast_control_cancel(reason).await;
        crate::input::set_remote_control_enabled(false);
    }

    pub async fn retry_input_recovery(&self, reason: &str) {
        self.record_input_system_debug("input_recovery_retry", reason)
            .await;
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
        self.return_incoming_controllers(ScreenPosition::Center, reason, false)
            .await;
        self.broadcast_control_cancel(reason).await;
        crate::input::set_remote_control_enabled(false);
    }

    async fn start_input_recovery_cooldown(&self, reason: &str) {
        let until = now_epoch_ms().saturating_add(INPUT_RECOVERY_COOLDOWN_MS);
        let mut guard = self.inner.input_recovery_until_ms.lock().await;
        if *guard < until {
            *guard = until;
        }
        drop(guard);
        self.record_input_system_debug(
            "input_recovery_cooldown",
            format!("{reason}; until_ms={until}"),
        )
        .await;
    }

    async fn input_recovery_remaining_ms(&self) -> u64 {
        self.inner
            .input_recovery_until_ms
            .lock()
            .await
            .saturating_sub(now_epoch_ms())
    }

    pub async fn set_control_target(&self, device_id: &str) -> Result<OperationStatus> {
        self.set_control_target_from_boundary(device_id, None).await
    }

    async fn set_control_target_from_boundary(
        &self,
        device_id: &str,
        boundary: Option<ScreenPosition>,
    ) -> Result<OperationStatus> {
        let recovery_remaining_ms = self.input_recovery_remaining_ms().await;
        if recovery_remaining_ms > 0 {
            bail!("input recovery cooldown active for {recovery_remaining_ms}ms");
        }

        let local_settings = self.share_settings().await;
        if local_settings.pause_all || !any_input_enabled(&local_settings) {
            bail!("local input sharing is disabled");
        }

        {
            let state = self.inner.persisted.read().await;
            state
                .trusted_peers
                .iter()
                .find(|peer| peer.device_id == device_id)
                .ok_or_else(|| anyhow!("peer {device_id} is not paired"))?;
        }

        if !self.has_active_connection(device_id).await {
            bail!("peer {device_id} is not connected");
        }

        let previous_peer_ids = self
            .current_outgoing_control_peer_ids()
            .await
            .into_iter()
            .filter(|peer_id| peer_id != device_id)
            .collect::<Vec<_>>();
        for peer_id in previous_peer_ids {
            self.clear_input_target(&peer_id).await;
            self.send_control_cancel(&peer_id, "control_target_changed")
                .await;
        }

        if let Err(err) = self
            .send_control_handoff(device_id, boundary.unwrap_or(ScreenPosition::Center))
            .await
        {
            tracing::debug!(peer = %device_id, "control handoff failed before local state activation");
            self.clear_input_target(device_id).await;
            return Err(err);
        }

        if mouse_enabled(&local_settings) {
            self.set_control_state(ControlState::Remote {
                client_id: device_id.to_string(),
            })
            .await;
        } else {
            self.set_control_state(ControlState::Local).await;
        }
        if keyboard_enabled(&local_settings) {
            self.set_keyboard_focus(Some(device_id.to_string())).await;
        } else {
            self.set_keyboard_focus(None).await;
        }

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
        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(peer_id);
        self.inner
            .incoming_keyboard_sources
            .lock()
            .await
            .remove(peer_id);
        self.inner
            .pending_control_handoffs
            .lock()
            .await
            .remove(peer_id);
        self.clear_connecting(peer_id).await;
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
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

    async fn current_remote_client(&self) -> Option<String> {
        match self.inner.control_state.read().await.clone() {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(client_id),
        }
    }

    async fn current_incoming_controller(&self) -> Option<String> {
        self.incoming_controller_ids().await.into_iter().next()
    }

    async fn incoming_controller_ids(&self) -> Vec<String> {
        let mut peer_ids = self
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        peer_ids.extend(
            self.inner
                .incoming_keyboard_sources
                .lock()
                .await
                .iter()
                .cloned(),
        );
        let mut peer_ids = peer_ids.into_iter().collect::<Vec<_>>();
        peer_ids.sort();
        peer_ids
    }

    async fn current_outgoing_control_peer_ids(&self) -> Vec<String> {
        let mut peer_ids = HashSet::new();
        if let Some(peer_id) = self.current_remote_client().await {
            peer_ids.insert(peer_id);
        }
        if let Some(peer_id) = self.current_keyboard_target().await {
            peer_ids.insert(peer_id);
        }
        peer_ids.into_iter().collect()
    }

    async fn current_keyboard_target(&self) -> Option<String> {
        self.inner.keyboard_focus.read().await.clone()
    }

    async fn set_keyboard_focus(&self, target: Option<String>) {
        let previous = {
            let mut guard = self.inner.keyboard_focus.write().await;
            if *guard == target {
                return;
            }
            std::mem::replace(&mut *guard, target)
        };

        if let Some(peer_id) = previous {
            self.release_held_keyboard_inputs(&peer_id).await;
        }
        self.refresh_input_blocking().await;
    }

    async fn set_control_state(&self, state: ControlState) {
        if matches!(state, ControlState::Local) {
            if let Some(peer_id) = self.current_remote_client().await {
                self.release_held_mouse_inputs(&peer_id).await;
            }
        }

        {
            let mut guard = self.inner.control_state.write().await;
            *guard = state;
        }
        self.refresh_input_blocking().await;
    }

    async fn refresh_input_blocking(&self) {
        let keyboard_peer = self.current_keyboard_target().await;
        let mouse_peer = self.current_remote_client().await;
        let local_settings = self.share_settings().await;

        let can_send_keyboard = if let Some(peer_id) = keyboard_peer.as_deref() {
            keyboard_enabled(&local_settings) && self.has_active_connection(peer_id).await
        } else {
            false
        };
        if keyboard_peer.is_some() && (local_settings.pause_all || !can_send_keyboard) {
            if let Some(peer_id) = keyboard_peer.as_deref() {
                self.release_held_keyboard_inputs(peer_id).await;
            }
            *self.inner.keyboard_focus.write().await = None;
        }

        let Some(peer_id) = mouse_peer else {
            self.clear_pending_mouse_delta().await;
            crate::input::set_input_blocking(can_send_keyboard && !local_settings.pause_all, false);
            return;
        };

        let active = self.has_active_connection(&peer_id).await;
        let can_send_mouse = mouse_enabled(&local_settings);

        if !active || local_settings.pause_all || !can_send_mouse {
            self.release_held_mouse_inputs(&peer_id).await;
            self.clear_pending_mouse_delta().await;
            {
                let mut guard = self.inner.control_state.write().await;
                *guard = ControlState::Local;
            }
            crate::input::set_input_blocking(can_send_keyboard && !local_settings.pause_all, false);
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

    pub async fn broadcast_local_hello(&self) {
        self.broadcast(
            WsEnvelope::Hello {
                device: self.local_card().await,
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
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some("duplicate_or_stale_sequence".to_string()),
            )
            .await;
            return Ok(());
        }

        if packet.target_device_id != self.local_id().await {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some(format!("target_mismatch:{}", packet.target_device_id)),
            )
            .await;
            return Ok(());
        }

        let settings = self.share_settings().await;
        if settings.pause_all {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some("pause_all".to_string()),
            )
            .await;
            return Ok(());
        }

        if let Some(reason) = self
            .input_receive_block_reason(source_peer_id, &packet.event, &settings)
            .await
        {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some(reason),
            )
            .await;
            return Ok(());
        }

        self.record_input_debug("remote_received", Some(source_peer_id), &packet.event, None)
            .await;
        tracing::debug!(
            from = %source_peer_id,
            sequence = packet.sequence,
            "injecting remote input packet"
        );
        if let Err(err) = crate::input::inject_event(&packet.event) {
            self.record_input_debug(
                "remote_inject_failed",
                Some(source_peer_id),
                &packet.event,
                Some(err.to_string()),
            )
            .await;
            return Err(err);
        }
        self.record_input_debug("remote_injected", Some(source_peer_id), &packet.event, None)
            .await;
        if packet.event.is_mouse() {
            self.set_keyboard_focus(None).await;
            self.maybe_return_control_at_boundary(source_peer_id).await;
        }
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

    pub async fn handle_control_handoff(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if target_device_id != local_id || source_device_id != peer_id {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control handoff for a different device"
            );
            return Ok(());
        }

        if self.current_remote_client().await.is_some() {
            self.set_control_state(ControlState::Local).await;
        }
        self.set_keyboard_focus(None).await;

        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(peer_id.to_string(), boundary);
        self.inner
            .incoming_keyboard_sources
            .lock()
            .await
            .insert(peer_id.to_string());

        if let Some(position) = cursor_position_for_crossing(boundary) {
            let _ = crate::input::set_mouse_position(position);
        }

        let ack = WsEnvelope::ControlHandoffAck {
            source_device_id: local_id,
            target_device_id: peer_id.to_string(),
            boundary,
        };
        if let Err(err) = self.send_to_peer(peer_id, ack).await {
            self.inner
                .incoming_control_boundaries
                .lock()
                .await
                .remove(peer_id);
            self.inner
                .incoming_keyboard_sources
                .lock()
                .await
                .remove(peer_id);
            return Err(err);
        }
        Ok(())
    }

    pub async fn handle_control_handoff_ack(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if target_device_id != local_id || source_device_id != peer_id {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control handoff acknowledgement for a different device"
            );
            return Ok(());
        }

        if let Some(ack) = self
            .inner
            .pending_control_handoffs
            .lock()
            .await
            .remove(peer_id)
        {
            let _ = ack.send(boundary);
        }
        Ok(())
    }

    async fn send_control_handoff(&self, peer_id: &str, boundary: ScreenPosition) -> Result<()> {
        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(peer_id);
        self.inner
            .incoming_keyboard_sources
            .lock()
            .await
            .remove(peer_id);
        let (ack_tx, ack_rx) = oneshot::channel();
        self.inner
            .pending_control_handoffs
            .lock()
            .await
            .insert(peer_id.to_string(), ack_tx);

        let envelope = WsEnvelope::ControlHandoff {
            source_device_id: self.local_id().await,
            target_device_id: peer_id.to_string(),
            boundary,
        };
        if let Err(err) = self.send_to_peer(peer_id, envelope).await {
            self.inner
                .pending_control_handoffs
                .lock()
                .await
                .remove(peer_id);
            return Err(err);
        }

        match tokio::time::timeout(
            Duration::from_millis(CONTROL_HANDOFF_ACK_TIMEOUT_MS),
            ack_rx,
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err(anyhow!("control handoff acknowledgement was canceled")),
            Err(_) => {
                self.inner
                    .pending_control_handoffs
                    .lock()
                    .await
                    .remove(peer_id);
                Err(anyhow!(
                    "timed out waiting for control handoff acknowledgement"
                ))
            }
        }
    }

    pub async fn handle_control_return(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
        preserve_keyboard_focus: bool,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if target_device_id != local_id || source_device_id != peer_id {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control return for a different device"
            );
            return Ok(());
        }

        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(peer_id);
        if !preserve_keyboard_focus {
            self.inner
                .incoming_keyboard_sources
                .lock()
                .await
                .remove(peer_id);
        }

        let current = self.inner.control_state.read().await.clone();
        let controls_mouse =
            matches!(current, ControlState::Remote { ref client_id } if client_id == peer_id);
        let controls_keyboard = self.current_keyboard_target().await.as_deref() == Some(peer_id);
        if controls_keyboard && !preserve_keyboard_focus {
            self.set_keyboard_focus(None).await;
        }
        if controls_mouse {
            self.set_control_state(ControlState::Local).await;
            if let Some(position) = cursor_position_for_crossing(boundary) {
                let _ = crate::input::set_mouse_position(position);
            }
        }

        Ok(())
    }

    pub async fn handle_control_cancel(
        &self,
        peer_id: &str,
        source_device_id: String,
        reason: String,
    ) -> Result<()> {
        if source_device_id != peer_id {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                "ignored control cancel for a different source"
            );
            return Ok(());
        }

        self.record_input_system_debug("control_cancel_received", reason)
            .await;
        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(peer_id);
        self.inner
            .incoming_keyboard_sources
            .lock()
            .await
            .remove(peer_id);
        self.start_input_recovery_cooldown("peer_control_cancel")
            .await;

        let current = self.inner.control_state.read().await.clone();
        if matches!(current, ControlState::Remote { ref client_id } if client_id == peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
        if self.current_keyboard_target().await.as_deref() == Some(peer_id) {
            self.set_keyboard_focus(None).await;
        }
        crate::input::set_remote_control_enabled(false);
        Ok(())
    }

    pub async fn handle_local_input_captured(&self, captured: CapturedInput) {
        self.record_input_debug("local_captured", None, &captured.event, None)
            .await;

        if is_emergency_return(&captured) {
            tracing::info!("emergency hotkey pressed; returning control to local device");
            self.handle_input_interrupted("emergency_hotkey").await;
            return;
        }

        if captured.event.is_mouse() {
            self.notify_incoming_controllers_local_mouse_took_over(&captured)
                .await;
        }

        let recovery_remaining_ms = self.input_recovery_remaining_ms().await;
        if recovery_remaining_ms > 0 {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some(format!("input_recovery_cooldown:{recovery_remaining_ms}ms")),
            )
            .await;
            return;
        }

        let settings = self.share_settings().await;
        if settings.pause_all {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some("pause_all".to_string()),
            )
            .await;
            self.set_keyboard_focus(None).await;
            self.set_control_state(ControlState::Local).await;
            return;
        }

        let current = self.inner.control_state.read().await.clone();
        if captured.event.is_keyboard() {
            if let Some(client_id) = self.current_keyboard_target().await {
                self.send_captured_input_to_peer(&client_id, captured).await;
                return;
            }
        }

        match current {
            ControlState::Local => {
                if !mouse_enabled(&settings) || !captured.event.is_mouse() {
                    self.record_input_debug(
                        "local_dropped",
                        None,
                        &captured.event,
                        Some("control_state_local".to_string()),
                    )
                    .await;
                    return;
                }

                self.set_keyboard_focus(None).await;
                if let Some(position) = captured.mouse_position {
                    if let Some(direction) = boundary_for_position(position) {
                        if let Some(target_id) = self.target_for_boundary(direction).await {
                            if let Err(err) = self
                                .set_control_target_from_boundary(&target_id, Some(direction))
                                .await
                            {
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
                self.send_captured_input_to_peer(&client_id, captured).await;
            }
        }
    }

    async fn notify_incoming_controllers_local_mouse_took_over(&self, captured: &CapturedInput) {
        if self.current_remote_client().await.is_some()
            || self
                .inner
                .incoming_control_boundaries
                .lock()
                .await
                .is_empty()
        {
            return;
        }

        let Some(boundary) = captured.mouse_position.and_then(boundary_for_position) else {
            self.record_input_system_debug(
                "local_mouse_takeover_ignored",
                "local mouse movement stayed away from a return boundary",
            )
            .await;
            return;
        };
        self.set_keyboard_focus(None).await;
        self.return_incoming_controllers(boundary, "local_mouse_takeover", true)
            .await;
    }

    async fn return_incoming_controllers(
        &self,
        boundary: ScreenPosition,
        reason: &str,
        preserve_keyboard_focus: bool,
    ) {
        let peer_ids = if preserve_keyboard_focus {
            self.inner
                .incoming_control_boundaries
                .lock()
                .await
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        } else {
            self.incoming_controller_ids().await
        };
        for peer_id in peer_ids {
            let envelope = WsEnvelope::ControlReturn {
                source_device_id: self.local_id().await,
                target_device_id: peer_id.clone(),
                boundary,
                preserve_keyboard_focus,
            };
            if let Err(err) = self.send_to_peer(&peer_id, envelope).await {
                tracing::debug!(peer = %peer_id, reason, "failed to return incoming controller: {err:#}");
            }
            self.inner
                .incoming_control_boundaries
                .lock()
                .await
                .remove(&peer_id);
            if !preserve_keyboard_focus {
                self.inner
                    .incoming_keyboard_sources
                    .lock()
                    .await
                    .remove(&peer_id);
            }
        }
    }

    async fn broadcast_control_cancel(&self, reason: &str) {
        let envelope = WsEnvelope::ControlCancel {
            source_device_id: self.local_id().await,
            reason: reason.to_string(),
        };
        self.broadcast(envelope, None).await;
    }

    async fn send_control_cancel(&self, peer_id: &str, reason: &str) {
        let envelope = WsEnvelope::ControlCancel {
            source_device_id: self.local_id().await,
            reason: reason.to_string(),
        };
        if let Err(err) = self.send_to_peer(peer_id, envelope).await {
            tracing::debug!(peer = %peer_id, reason, "failed to send control cancel: {err:#}");
        }
    }

    async fn send_captured_input_to_peer(&self, client_id: &str, captured: CapturedInput) {
        if !self.has_active_connection(client_id).await {
            self.record_input_debug(
                "local_dropped",
                Some(client_id),
                &captured.event,
                Some("peer_not_connected".to_string()),
            )
            .await;
            self.clear_input_target(client_id).await;
            return;
        }

        if !self
            .can_send_input_to_peer(client_id, &captured.event)
            .await
        {
            self.record_input_debug(
                "local_dropped",
                Some(client_id),
                &captured.event,
                Some("sharing_disabled".to_string()),
            )
            .await;
            self.refresh_input_blocking().await;
            return;
        }

        let Some(event) = self.prepare_input_event(captured.event).await else {
            return;
        };

        let packet = InputPacket {
            source_device_id: self.local_id().await,
            target_device_id: client_id.to_string(),
            event: event.clone(),
            sequence: self.next_input_sequence().await,
            timestamp: now_epoch_s(),
        };
        let envelope = match self.encrypt_input_packet(client_id, &packet).await {
            Ok(packet) => WsEnvelope::SecureInput { packet },
            Err(err) => {
                tracing::warn!(peer = %client_id, "failed to encrypt input packet: {err:#}");
                self.clear_input_target(client_id).await;
                return;
            }
        };

        if let Err(err) = self.send_to_peer(client_id, envelope).await {
            self.record_input_debug(
                "local_send_failed",
                Some(client_id),
                &event,
                Some(err.to_string()),
            )
            .await;
            tracing::warn!(peer = %client_id, "failed to send input packet: {err:#}");
            self.clear_input_target(client_id).await;
        } else {
            self.record_input_debug("local_sent", Some(client_id), &event, None)
                .await;
            self.track_held_input(&event).await;
        }
    }

    async fn clear_input_target(&self, peer_id: &str) {
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
        if self.current_keyboard_target().await.as_deref() == Some(peer_id) {
            self.set_keyboard_focus(None).await;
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
        if local.pause_all || !self.has_active_connection(peer_id).await {
            return false;
        }

        match event {
            event if event.is_keyboard() => keyboard_enabled(&local),
            event if event.is_mouse() => mouse_enabled(&local),
            _ => false,
        }
    }

    async fn input_receive_block_reason(
        &self,
        peer_id: &str,
        event: &InputEvent,
        settings: &ShareSettings,
    ) -> Option<String> {
        if event.is_keyboard() && !keyboard_enabled(settings) {
            return Some("keyboard_receive_disabled".to_string());
        }
        if event.is_mouse() && !mouse_enabled(settings) {
            return Some("mouse_receive_disabled".to_string());
        }
        if self.current_remote_client().await.is_some() {
            return Some("local_is_controlling_remote".to_string());
        }
        if event.is_keyboard() {
            let has_keyboard_handoff = self
                .inner
                .incoming_keyboard_sources
                .lock()
                .await
                .contains(peer_id)
                || self
                    .inner
                    .incoming_control_boundaries
                    .lock()
                    .await
                    .contains_key(peer_id);
            if !has_keyboard_handoff {
                return Some("no_active_control_handoff".to_string());
            }
        } else if event.is_mouse()
            && !self
                .inner
                .incoming_control_boundaries
                .lock()
                .await
                .contains_key(peer_id)
        {
            return Some("no_active_control_handoff".to_string());
        }
        None
    }

    async fn prepare_input_event(&self, event: InputEvent) -> Option<InputEvent> {
        let InputEvent::MouseMove { dx, dy } = event else {
            return Some(event);
        };

        {
            let mut pending = self.inner.pending_mouse_delta.lock().await;
            pending.0 = pending.0.saturating_add(dx);
            pending.1 = pending.1.saturating_add(dy);
        }

        let now = now_epoch_ms();
        let mut last_sent_at = self.inner.last_mouse_sent_at_ms.lock().await;
        if now.saturating_sub(*last_sent_at) < MOUSE_MOVE_THROTTLE_MS {
            return None;
        }
        *last_sent_at = now;

        let mut pending = self.inner.pending_mouse_delta.lock().await;
        let (dx, dy) = *pending;
        *pending = (0, 0);
        if dx == 0 && dy == 0 {
            None
        } else {
            Some(InputEvent::MouseMove { dx, dy })
        }
    }

    async fn clear_pending_mouse_delta(&self) {
        let mut pending = self.inner.pending_mouse_delta.lock().await;
        *pending = (0, 0);
    }

    async fn track_held_input(&self, event: &InputEvent) {
        let Some(key) = held_input_key(event) else {
            return;
        };

        let mut held = self.inner.held_input_releases.lock().await;
        if let Some(release) = release_event_for(event) {
            held.insert(key, release);
        } else {
            held.remove(&key);
        }
    }

    async fn release_held_keyboard_inputs(&self, peer_id: &str) {
        self.release_held_inputs_matching(peer_id, InputEvent::is_keyboard)
            .await;
    }

    async fn release_held_mouse_inputs(&self, peer_id: &str) {
        self.release_held_inputs_matching(peer_id, InputEvent::is_mouse)
            .await;
    }

    async fn release_held_inputs_matching(
        &self,
        peer_id: &str,
        should_release: fn(&InputEvent) -> bool,
    ) {
        let releases: Vec<InputEvent> = {
            let mut held = self.inner.held_input_releases.lock().await;
            let mut releases = Vec::new();
            let mut retained = HashMap::new();
            for (key, event) in held.drain() {
                if should_release(&event) {
                    releases.push(event);
                } else {
                    retained.insert(key, event);
                }
            }
            *held = retained;
            releases
        };

        for event in releases {
            let packet = InputPacket {
                source_device_id: self.local_id().await,
                target_device_id: peer_id.to_string(),
                event,
                sequence: self.next_input_sequence().await,
                timestamp: now_epoch_s(),
            };
            let envelope = match self.encrypt_input_packet(peer_id, &packet).await {
                Ok(packet) => WsEnvelope::SecureInput { packet },
                Err(err) => {
                    tracing::debug!(peer = %peer_id, "failed to encrypt input release: {err:#}");
                    continue;
                }
            };

            if let Err(err) = self.send_to_peer(peer_id, envelope).await {
                tracing::debug!(peer = %peer_id, "failed to send input release: {err:#}");
            }
        }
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
    }

    async fn maybe_return_control_at_boundary(&self, source_peer_id: &str) {
        let Some(position) = crate::input::current_mouse_position() else {
            return;
        };
        let Some(boundary) = boundary_for_position(position) else {
            return;
        };

        let entry_boundary = self
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .get(source_peer_id)
            .copied();
        let should_return = match entry_boundary {
            Some(ScreenPosition::Center) | None => self
                .target_for_boundary(boundary)
                .await
                .as_deref()
                .is_some_and(|target_id| target_id == source_peer_id),
            Some(entry_boundary) => boundary == opposite_boundary(entry_boundary),
        };
        if !should_return {
            return;
        }

        let envelope = WsEnvelope::ControlReturn {
            source_device_id: self.local_id().await,
            target_device_id: source_peer_id.to_string(),
            boundary,
            preserve_keyboard_focus: false,
        };
        if let Err(err) = self.send_to_peer(source_peer_id, envelope).await {
            tracing::debug!(peer = %source_peer_id, "failed to return control: {err:#}");
        }
        self.inner
            .incoming_control_boundaries
            .lock()
            .await
            .remove(source_peer_id);
        self.inner
            .incoming_keyboard_sources
            .lock()
            .await
            .remove(source_peer_id);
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
            self.inner
                .incoming_keyboard_sources
                .lock()
                .await
                .remove(device_id);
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

fn increment_input_debug_counter(
    counters: &mut InputDebugCounters,
    stage: &str,
    event: &InputEvent,
) {
    match (stage, event.is_keyboard()) {
        ("local_captured", true) => counters.local_keyboard_captured += 1,
        ("local_captured", false) => counters.local_mouse_captured += 1,
        ("local_dropped", true) => counters.local_keyboard_dropped += 1,
        ("local_dropped", false) => counters.local_mouse_dropped += 1,
        ("local_sent", true) => counters.local_keyboard_sent += 1,
        ("local_sent", false) => counters.local_mouse_sent += 1,
        ("local_send_failed", _) => counters.local_send_failed += 1,
        ("remote_received", true) => counters.remote_keyboard_received += 1,
        ("remote_received", false) => counters.remote_mouse_received += 1,
        ("remote_dropped", true) => counters.remote_keyboard_dropped += 1,
        ("remote_dropped", false) => counters.remote_mouse_dropped += 1,
        ("remote_injected", true) => counters.remote_keyboard_injected += 1,
        ("remote_injected", false) => counters.remote_mouse_injected += 1,
        ("remote_inject_failed", true) => counters.remote_keyboard_inject_failed += 1,
        ("remote_inject_failed", false) => counters.remote_mouse_inject_failed += 1,
        _ => {}
    }
}

fn input_event_debug_fields(
    event: &InputEvent,
) -> (String, Option<String>, Option<u16>, Option<bool>) {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        } => (
            "key_down".to_string(),
            Some(key.clone()),
            *scan_code,
            Some(*extended),
        ),
        InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        } => (
            "key_up".to_string(),
            Some(key.clone()),
            *scan_code,
            Some(*extended),
        ),
        InputEvent::MouseMove { .. } => ("mouse_move".to_string(), None, None, None),
        InputEvent::MouseButtonDown { button } => {
            (format!("mouse_button_down:{button:?}"), None, None, None)
        }
        InputEvent::MouseButtonUp { button } => {
            (format!("mouse_button_up:{button:?}"), None, None, None)
        }
        InputEvent::MouseWheel { .. } => ("mouse_wheel".to_string(), None, None, None),
    }
}

fn is_emergency_return(captured: &CapturedInput) -> bool {
    matches!(&captured.event, InputEvent::KeyDown { key, .. } if key.eq_ignore_ascii_case("L") || key.eq_ignore_ascii_case("Delete"))
        && captured.modifiers.ctrl
        && captured.modifiers.alt
}

fn held_input_key(event: &InputEvent) -> Option<String> {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        }
        | InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        } => Some(format!("key:{key}:{scan_code:?}:{extended}")),
        InputEvent::MouseButtonDown { button } | InputEvent::MouseButtonUp { button } => {
            Some(format!("mouse:{button:?}"))
        }
        _ => None,
    }
}

fn release_event_for(event: &InputEvent) -> Option<InputEvent> {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        } => Some(InputEvent::KeyUp {
            key: key.clone(),
            scan_code: *scan_code,
            extended: *extended,
        }),
        InputEvent::MouseButtonDown { button } => Some(InputEvent::MouseButtonUp {
            button: button.clone(),
        }),
        _ => None,
    }
}

fn boundary_for_position(position: MousePosition) -> Option<ScreenPosition> {
    let bounds = crate::input::screen_bounds()?;
    let left = bounds.x;
    let top = bounds.y;
    let right = bounds.x + bounds.width.saturating_sub(1);
    let bottom = bounds.y + bounds.height.saturating_sub(1);
    if position.x <= left + MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Left)
    } else if position.x >= right.saturating_sub(MOUSE_BOUNDARY_PX) {
        Some(ScreenPosition::Right)
    } else if position.y <= top + MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Top)
    } else if position.y >= bottom.saturating_sub(MOUSE_BOUNDARY_PX) {
        Some(ScreenPosition::Bottom)
    } else {
        None
    }
}

fn cursor_position_for_crossing(source_boundary: ScreenPosition) -> Option<MousePosition> {
    let bounds = crate::input::screen_bounds()?;
    let right = bounds.x + bounds.width.saturating_sub(1);
    let bottom = bounds.y + bounds.height.saturating_sub(1);
    let inset_x = RETURN_CURSOR_INSET_PX.min(bounds.width.saturating_sub(1));
    let inset_y = RETURN_CURSOR_INSET_PX.min(bounds.height.saturating_sub(1));

    match opposite_boundary(source_boundary) {
        ScreenPosition::Left => Some(MousePosition {
            x: bounds.x + inset_x,
            y: bounds.y + bounds.height.saturating_sub(1) / 2,
        }),
        ScreenPosition::Right => Some(MousePosition {
            x: right.saturating_sub(inset_x),
            y: bounds.y + bounds.height.saturating_sub(1) / 2,
        }),
        ScreenPosition::Top => Some(MousePosition {
            x: bounds.x + bounds.width.saturating_sub(1) / 2,
            y: bounds.y + inset_y,
        }),
        ScreenPosition::Bottom => Some(MousePosition {
            x: bounds.x + bounds.width.saturating_sub(1) / 2,
            y: bottom.saturating_sub(inset_y),
        }),
        ScreenPosition::Center => None,
    }
}

fn opposite_boundary(boundary: ScreenPosition) -> ScreenPosition {
    match boundary {
        ScreenPosition::Left => ScreenPosition::Right,
        ScreenPosition::Right => ScreenPosition::Left,
        ScreenPosition::Top => ScreenPosition::Bottom,
        ScreenPosition::Bottom => ScreenPosition::Top,
        ScreenPosition::Center => ScreenPosition::Center,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{ClipboardCommand, ClipboardWorkerHandle};
    use crate::config::{AppConfig, AppPaths};
    use crate::input::{InputModifiers, MousePosition};
    use std::path::PathBuf;
    use tokio::sync::mpsc;

    const LOCAL_ID: &str = "local-device";
    const PEER_ID: &str = "peer-device";
    const SECOND_PEER_ID: &str = "second-peer-device";

    fn test_runtime(input_mode: InputShareMode) -> AppRuntime {
        let (apply_tx, _apply_rx) = std::sync::mpsc::channel::<ClipboardCommand>();
        AppRuntime::new(
            AppPaths {
                root: PathBuf::from("target/test-state"),
                state_file: PathBuf::from("target/test-state/state.json"),
            },
            PersistedState {
                config: AppConfig {
                    device_id: LOCAL_ID.to_string(),
                    device_name: "local".to_string(),
                    listen_addr: "127.0.0.1".to_string(),
                    listen_port: 45811,
                    poll_interval_ms: 600,
                    allow_images: true,
                    share_settings: ShareSettings {
                        share_clipboard: false,
                        share_keyboard: true,
                        share_mouse: true,
                        input_mode,
                        pause_all: false,
                    },
                    share_settings_updated_at_epoch_s: 1,
                    screen_layouts: Vec::new(),
                    screen_layouts_updated_at_epoch_s: 1,
                },
                trusted_peers: vec![
                    TrustedPeer {
                        device_id: PEER_ID.to_string(),
                        device_name: "peer".to_string(),
                        port: 45811,
                        supports_images: true,
                        host_hint: None,
                        outbound_token: "outbound-token".to_string(),
                        expected_inbound_token: "inbound-token".to_string(),
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                    },
                    TrustedPeer {
                        device_id: SECOND_PEER_ID.to_string(),
                        device_name: "peer-two".to_string(),
                        port: 45811,
                        supports_images: true,
                        host_hint: None,
                        outbound_token: "second-outbound-token".to_string(),
                        expected_inbound_token: "second-inbound-token".to_string(),
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                    },
                ],
                created_at_epoch_s: 1,
                updated_at_epoch_s: 1,
            },
            ClipboardWorkerHandle { apply_tx },
        )
    }

    fn captured_mouse_move() -> CapturedInput {
        CapturedInput {
            event: InputEvent::MouseMove { dx: 4, dy: 0 },
            mouse_position: None,
            modifiers: InputModifiers::default(),
        }
    }

    fn captured_mouse_at_boundary(boundary: ScreenPosition) -> CapturedInput {
        let bounds = crate::input::screen_bounds().unwrap_or(crate::input::ScreenBounds {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        });
        let right = bounds.x + bounds.width.saturating_sub(1);
        let bottom = bounds.y + bounds.height.saturating_sub(1);
        let position = match boundary {
            ScreenPosition::Left => MousePosition {
                x: bounds.x,
                y: bounds.y + bounds.height / 2,
            },
            ScreenPosition::Right => MousePosition {
                x: right,
                y: bounds.y + bounds.height / 2,
            },
            ScreenPosition::Top => MousePosition {
                x: bounds.x + bounds.width / 2,
                y: bounds.y,
            },
            ScreenPosition::Bottom => MousePosition {
                x: bounds.x + bounds.width / 2,
                y: bottom,
            },
            ScreenPosition::Center => MousePosition {
                x: bounds.x + bounds.width / 2,
                y: bounds.y + bounds.height / 2,
            },
        };
        CapturedInput {
            event: InputEvent::MouseMove { dx: 4, dy: 0 },
            mouse_position: Some(position),
            modifiers: InputModifiers::default(),
        }
    }

    fn input_packet(event: InputEvent, sequence: u64) -> InputPacket {
        InputPacket {
            source_device_id: PEER_ID.to_string(),
            target_device_id: LOCAL_ID.to_string(),
            event,
            sequence,
            timestamp: now_epoch_s(),
        }
    }

    fn key_down() -> InputEvent {
        InputEvent::KeyDown {
            key: "A".to_string(),
            scan_code: None,
            extended: false,
        }
    }

    #[tokio::test]
    async fn local_mouse_while_controlling_remote_keeps_keyboard_focus() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, mut rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime
            .set_control_state(ControlState::Remote {
                client_id: PEER_ID.to_string(),
            })
            .await;
        runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

        runtime
            .handle_local_input_captured(captured_mouse_move())
            .await;

        assert_eq!(
            runtime.current_keyboard_target().await.as_deref(),
            Some(PEER_ID)
        );
        assert_eq!(
            runtime.current_remote_client().await.as_deref(),
            Some(PEER_ID)
        );
        assert!(matches!(rx.try_recv(), Ok(WsEnvelope::SecureInput { .. })));
    }

    #[tokio::test]
    async fn remote_input_without_handoff_is_dropped() {
        let runtime = test_runtime(InputShareMode::Full);

        runtime
            .handle_received_input(PEER_ID, input_packet(key_down(), 1))
            .await
            .unwrap();

        let debug = runtime.input_debug_snapshot().await;
        assert_eq!(debug.counters.remote_keyboard_dropped, 1);
        assert_eq!(debug.counters.remote_keyboard_injected, 0);
        assert_eq!(
            debug.recent.last().and_then(|entry| entry.note.as_deref()),
            Some("no_active_control_handoff")
        );
    }

    #[tokio::test]
    async fn remote_input_with_handoff_is_injected() {
        let runtime = test_runtime(InputShareMode::Full);
        runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(PEER_ID.to_string(), ScreenPosition::Center);

        runtime
            .handle_received_input(PEER_ID, input_packet(key_down(), 1))
            .await
            .ok();

        let debug = runtime.input_debug_snapshot().await;
        assert_eq!(debug.counters.remote_keyboard_dropped, 0);
        assert_eq!(debug.counters.remote_keyboard_received, 1);
        assert_eq!(
            debug.counters.remote_keyboard_injected + debug.counters.remote_keyboard_inject_failed,
            1
        );
    }

    #[tokio::test]
    async fn failed_handoff_does_not_activate_remote_state() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        drop(rx);

        assert!(runtime.set_control_target(PEER_ID).await.is_err());
        assert_eq!(runtime.current_remote_client().await, None);
        assert_eq!(runtime.current_keyboard_target().await, None);
    }

    #[tokio::test]
    async fn control_target_activates_after_handoff_ack() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, mut rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;

        let task_runtime = runtime.clone();
        let task = tokio::spawn(async move { task_runtime.set_control_target(PEER_ID).await });

        let envelope = rx.recv().await.expect("handoff should be queued");
        assert!(matches!(
            envelope,
            WsEnvelope::ControlHandoff {
                ref source_device_id,
                ref target_device_id,
                boundary: ScreenPosition::Center,
            } if source_device_id == LOCAL_ID && target_device_id == PEER_ID
        ));
        assert_eq!(runtime.current_remote_client().await, None);
        assert_eq!(runtime.current_keyboard_target().await, None);

        runtime
            .handle_control_handoff_ack(
                PEER_ID,
                PEER_ID.to_string(),
                LOCAL_ID.to_string(),
                ScreenPosition::Center,
            )
            .await
            .unwrap();

        task.await.unwrap().unwrap();
        assert_eq!(
            runtime.current_remote_client().await.as_deref(),
            Some(PEER_ID)
        );
        assert_eq!(
            runtime.current_keyboard_target().await.as_deref(),
            Some(PEER_ID)
        );
    }

    #[tokio::test]
    async fn changing_control_target_cancels_previous_peer_before_new_activation() {
        let runtime = test_runtime(InputShareMode::Full);
        let (first_tx, mut first_rx) = mpsc::unbounded_channel();
        let (second_tx, mut second_rx) = mpsc::unbounded_channel();
        runtime
            .register_connection(PEER_ID.to_string(), first_tx)
            .await;
        runtime
            .register_connection(SECOND_PEER_ID.to_string(), second_tx)
            .await;
        runtime
            .set_control_state(ControlState::Remote {
                client_id: PEER_ID.to_string(),
            })
            .await;
        runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

        let task_runtime = runtime.clone();
        let task =
            tokio::spawn(async move { task_runtime.set_control_target(SECOND_PEER_ID).await });

        assert!(matches!(
            first_rx.recv().await,
            Some(WsEnvelope::ControlCancel {
                source_device_id,
                reason,
            }) if source_device_id == LOCAL_ID && reason == "control_target_changed"
        ));
        assert!(matches!(
            second_rx.recv().await,
            Some(WsEnvelope::ControlHandoff {
                source_device_id,
                target_device_id,
                boundary: ScreenPosition::Center,
            }) if source_device_id == LOCAL_ID && target_device_id == SECOND_PEER_ID
        ));
        assert_eq!(runtime.current_remote_client().await, None);
        assert_eq!(runtime.current_keyboard_target().await, None);

        runtime
            .handle_control_handoff_ack(
                SECOND_PEER_ID,
                SECOND_PEER_ID.to_string(),
                LOCAL_ID.to_string(),
                ScreenPosition::Center,
            )
            .await
            .unwrap();

        task.await.unwrap().unwrap();
        assert_eq!(
            runtime.current_remote_client().await.as_deref(),
            Some(SECOND_PEER_ID)
        );
        assert_eq!(
            runtime.current_keyboard_target().await.as_deref(),
            Some(SECOND_PEER_ID)
        );
    }

    #[tokio::test]
    async fn control_status_reports_incoming_controller() {
        let runtime = test_runtime(InputShareMode::Full);
        runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(PEER_ID.to_string(), ScreenPosition::Center);

        let status = runtime.control_status().await;
        assert!(matches!(
            status.state,
            ControlState::Remote { ref client_id } if client_id == PEER_ID
        ));
        assert_eq!(status.active_client_name.as_deref(), Some("peer"));
    }

    #[tokio::test]
    async fn return_local_sends_cancel_and_clears_incoming_controller() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, mut rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime
            .set_control_state(ControlState::Remote {
                client_id: PEER_ID.to_string(),
            })
            .await;
        runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;
        runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(PEER_ID.to_string(), ScreenPosition::Center);

        runtime.return_control_to_local().await.unwrap();

        assert_eq!(runtime.current_remote_client().await, None);
        assert_eq!(runtime.current_keyboard_target().await, None);
        assert!(!runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(PEER_ID));

        let mut saw_cancel = false;
        let mut saw_return = false;
        while let Ok(envelope) = rx.try_recv() {
            match envelope {
                WsEnvelope::ControlCancel {
                    source_device_id,
                    reason,
                } if source_device_id == LOCAL_ID && reason == "manual_return_to_local" => {
                    saw_cancel = true;
                }
                WsEnvelope::ControlReturn {
                    source_device_id,
                    target_device_id,
                    boundary: ScreenPosition::Center,
                    preserve_keyboard_focus: false,
                } if source_device_id == LOCAL_ID && target_device_id == PEER_ID => {
                    saw_return = true;
                }
                _ => {}
            }
        }
        assert!(saw_cancel);
        assert!(saw_return);
    }

    #[tokio::test]
    async fn local_trackpad_move_inside_screen_keeps_incoming_controller() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, mut rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(PEER_ID.to_string(), ScreenPosition::Left);

        runtime
            .handle_local_input_captured(captured_mouse_move())
            .await;

        assert_eq!(runtime.current_keyboard_target().await, None);
        assert!(runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(PEER_ID));
        assert!(rx.try_recv().is_err());

        let debug = runtime.input_debug_snapshot().await;
        assert_eq!(
            debug.recent.last().and_then(|entry| entry.note.as_deref()),
            Some("local mouse movement stayed away from a return boundary")
        );
    }

    #[tokio::test]
    async fn local_mouse_takeover_returns_mouse_but_keeps_keyboard_handoff() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, mut rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .insert(PEER_ID.to_string(), ScreenPosition::Left);
        runtime
            .inner
            .incoming_keyboard_sources
            .lock()
            .await
            .insert(PEER_ID.to_string());

        runtime
            .handle_local_input_captured(captured_mouse_at_boundary(ScreenPosition::Left))
            .await;

        assert!(!runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(PEER_ID));
        assert!(runtime
            .inner
            .incoming_keyboard_sources
            .lock()
            .await
            .contains(PEER_ID));
        assert!(matches!(
            rx.try_recv(),
            Ok(WsEnvelope::ControlReturn {
                source_device_id,
                target_device_id,
                preserve_keyboard_focus: true,
                ..
            }) if source_device_id == LOCAL_ID && target_device_id == PEER_ID
        ));

        runtime
            .handle_received_input(PEER_ID, input_packet(key_down(), 1))
            .await
            .ok();

        let debug = runtime.input_debug_snapshot().await;
        assert_eq!(debug.counters.remote_keyboard_dropped, 0);
        assert_eq!(debug.counters.remote_keyboard_received, 1);
    }

    #[tokio::test]
    async fn control_return_clears_keyboard_only_focus() {
        let runtime = test_runtime(InputShareMode::KeyboardOnly);
        let (tx, _rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

        runtime
            .handle_control_return(
                PEER_ID,
                PEER_ID.to_string(),
                LOCAL_ID.to_string(),
                ScreenPosition::Center,
                false,
            )
            .await
            .unwrap();

        assert_eq!(runtime.current_keyboard_target().await, None);
        assert_eq!(runtime.current_remote_client().await, None);
        assert!(!runtime
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(PEER_ID));
    }

    #[tokio::test]
    async fn control_return_can_preserve_keyboard_focus() {
        let runtime = test_runtime(InputShareMode::Full);
        let (tx, _rx) = mpsc::unbounded_channel();
        runtime.register_connection(PEER_ID.to_string(), tx).await;
        runtime
            .set_control_state(ControlState::Remote {
                client_id: PEER_ID.to_string(),
            })
            .await;
        runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

        runtime
            .handle_control_return(
                PEER_ID,
                PEER_ID.to_string(),
                LOCAL_ID.to_string(),
                ScreenPosition::Left,
                true,
            )
            .await
            .unwrap();

        assert_eq!(runtime.current_remote_client().await, None);
        assert_eq!(
            runtime.current_keyboard_target().await.as_deref(),
            Some(PEER_ID)
        );
    }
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
