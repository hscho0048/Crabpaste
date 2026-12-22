use crate::clipboard::{ClipboardCommand, ClipboardWorkerHandle};
use crate::config::{save_state, AppPaths, PersistedState};
use crate::input::{InputBackend, SystemInputBackend};
use crate::secure::PeerKey;
use crate::shell_drop::{ShellDropBackend, SystemShellDropBackend};
use crate::types::{
    ClipItem, ControlState, DeviceCard, DiscoveredPeer, InputEvent, InputTuning, LocalAgentInfo,
    MonitorInfo, MouseButton, OperationStatus, PeerSummary, PreferenceUpdate, ScreenPosition,
    ShareSettings, TransferActivity, WsEnvelope, EDGE_RESISTANCE_MAX_PX, PROTOCOL_VERSION,
};
use crate::util::{choose_primary_address, local_lan_address, now_epoch_s};
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc::Sender as StdSender, Arc};
use tokio::sync::{mpsc, oneshot, watch, Mutex, RwLock};

const DISCOVERED_PEER_TTL_SECS: u64 = 180;
pub(crate) const PEER_MESSAGE_QUEUE_CAPACITY: usize = 512;
/// File data waits in its own short queue, behind everything else.
pub(crate) const PEER_BULK_QUEUE_CAPACITY: usize = 8;

#[derive(Debug, Clone)]
pub struct OutboundPlan {
    pub peer_id: String,
    pub address: String,
    pub port: u16,
}

#[derive(Clone)]
pub(super) struct Connection {
    id: u64,
    pub(super) tx: mpsc::Sender<WsEnvelope>,
    bulk_tx: mpsc::Sender<WsEnvelope>,
}

pub(super) struct PeerRegistry {
    pub(super) persisted: RwLock<PersistedState>,
    pub(super) discovered: RwLock<HashMap<String, DiscoveredPeer>>,
    pub(super) active_connections: RwLock<HashMap<String, Connection>>,
    next_connection_id: AtomicU64,
    pub(super) connecting: Mutex<HashSet<String>>,
}

impl PeerRegistry {
    fn new(persisted: PersistedState) -> Self {
        Self {
            persisted: RwLock::new(persisted),
            discovered: RwLock::new(HashMap::new()),
            active_connections: RwLock::new(HashMap::new()),
            next_connection_id: AtomicU64::new(1),
            connecting: Mutex::new(HashSet::new()),
        }
    }
}

#[derive(Default)]
pub(in crate::agent) struct RoutingInner {
    pub(in crate::agent) control_state: ControlState,
    pub(in crate::agent) keyboard_focus: Option<String>,
    /// Lamport `(epoch, owner_device_id)` of the latest keyboard destination
    /// decision seen.
    pub(in crate::agent) keyboard_epoch: (u64, String),
    pub(in crate::agent) incoming_control_boundaries: HashMap<String, ScreenPosition>,
    /// `(window_start_ms, net dx, net dy)` of local motion toward a claim.
    pub(in crate::agent) claim_motion: (u64, i32, i32),
    /// `(last_push_ms, accumulated_px)` against a screen edge.
    pub(in crate::agent) edge_push: (u64, u32),
    /// Peers that did not answer a handoff, and until when to leave them be.
    pub(in crate::agent) handoff_retry_at_ms: HashMap<String, u64>,
    /// Buttons of this machine's own mouse that are down right now.
    pub(in crate::agent) held_buttons: HashSet<MouseButton>,
    /// Shift and Ctrl keys physically held here, with their KeyDown.
    pub(in crate::agent) held_modifiers: HashMap<input_control::HeldInputKey, InputEvent>,
    pub(in crate::agent) last_claim_sent_ms: u64,
    pub(in crate::agent) last_local_key_ms: u64,
    pub(in crate::agent) input_recovery_until_ms: u64,
}

pub(in crate::agent) struct RoutingState {
    pub(in crate::agent) inner: Mutex<RoutingInner>,
    pub(in crate::agent) pending_control_handoffs:
        Mutex<HashMap<String, oneshot::Sender<ScreenPosition>>>,
}

impl RoutingState {
    fn new() -> Self {
        Self {
            inner: Mutex::new(RoutingInner::default()),
            pending_control_handoffs: Mutex::new(HashMap::new()),
        }
    }
}

#[derive(Default)]
pub(in crate::agent) struct MouseThrottleState {
    pub(in crate::agent) last_sent_at_ms: u64,
    pub(in crate::agent) pending_delta: (f64, f64),
    pub(in crate::agent) flush_scheduled: bool,
}

pub(in crate::agent) struct InputPipelineState {
    pub(in crate::agent) input_sequence: Mutex<u64>,
    pub(in crate::agent) mouse_throttle: Mutex<MouseThrottleState>,
    pub(in crate::agent) held_input_releases:
        Mutex<HashMap<input_control::HeldInputKey, InputEvent>>,
    pub(in crate::agent) injected_held_by_peer:
        Mutex<HashMap<String, HashMap<input_control::HeldInputKey, InputEvent>>>,
    pub(in crate::agent) locally_reinjected_keys: Mutex<HashSet<input_control::HeldInputKey>>,
    pub(in crate::agent) recent_input_packets: Mutex<HashMap<String, u64>>,
}

impl InputPipelineState {
    fn new() -> Self {
        Self {
            input_sequence: Mutex::new(0),
            mouse_throttle: Mutex::new(MouseThrottleState::default()),
            held_input_releases: Mutex::new(HashMap::new()),
            injected_held_by_peer: Mutex::new(HashMap::new()),
            locally_reinjected_keys: Mutex::new(HashSet::new()),
            recent_input_packets: Mutex::new(HashMap::new()),
        }
    }
}

pub(in crate::agent) struct FileTransferManager {
    pub(in crate::agent) file_drag_state: Mutex<file_drag::FileDragState>,
    pub(in crate::agent) incoming_file_transfers: Mutex<HashMap<String, transfer::IncomingSlot>>,
    pub(in crate::agent) outgoing_file_transfers: Mutex<HashMap<String, transfer::OutgoingSlot>>,
    pub(in crate::agent) file_drop_destinations:
        Mutex<HashMap<String, file_drag::PendingDropDestination>>,
    pub(in crate::agent) recent_drop_grants: Mutex<HashMap<String, u64>>,
    pub(in crate::agent) transfer_activity: Mutex<VecDeque<TransferActivity>>,
}

impl FileTransferManager {
    fn new() -> Self {
        Self {
            file_drag_state: Mutex::new(file_drag::FileDragState::default()),
            incoming_file_transfers: Mutex::new(HashMap::new()),
            outgoing_file_transfers: Mutex::new(HashMap::new()),
            file_drop_destinations: Mutex::new(HashMap::new()),
            recent_drop_grants: Mutex::new(HashMap::new()),
            transfer_activity: Mutex::new(VecDeque::new()),
        }
    }
}

pub(in crate::agent) struct DiagnosticsState {
    pub(in crate::agent) input_debug: Mutex<debug::InputDebugState>,
}

impl DiagnosticsState {
    fn new() -> Self {
        Self {
            input_debug: Mutex::new(debug::InputDebugState::default()),
        }
    }
}

struct InnerState {
    paths: AppPaths,
    peers: PeerRegistry,
    pairing: pairing::PairingManager,
    routing: RoutingState,
    input_pipeline: InputPipelineState,
    transfers: FileTransferManager,
    diagnostics: DiagnosticsState,
    recent_message_ids: Mutex<HashMap<String, u64>>,
    clipboard_tx: StdSender<ClipboardCommand>,
    input: Arc<dyn InputBackend>,
    shell_drop: Arc<dyn ShellDropBackend>,
    announced_monitors: Mutex<Vec<MonitorInfo>>,
    /// Counts state changes the UI may care about.
    changes: watch::Sender<u64>,
}

#[derive(Clone)]
pub struct AppRuntime {
    inner: Arc<InnerState>,
}

mod arrangement;
mod clipboard_sync;
mod control_handoff;
mod debug;
mod file_drag;
mod input_control;
mod pairing;
mod snapshot;
#[cfg(test)]
mod tests;
mod transfer;
#[cfg(test)]
mod two_machines_tests;

impl AppRuntime {
    pub fn new(
        paths: AppPaths,
        persisted: PersistedState,
        clipboard: ClipboardWorkerHandle,
    ) -> Self {
        Self::with_backends(
            paths,
            persisted,
            clipboard,
            Arc::new(SystemInputBackend),
            Arc::new(SystemShellDropBackend),
        )
    }

    pub fn with_backends(
        paths: AppPaths,
        persisted: PersistedState,
        clipboard: ClipboardWorkerHandle,
        input: Arc<dyn InputBackend>,
        shell_drop: Arc<dyn ShellDropBackend>,
    ) -> Self {
        Self {
            inner: Arc::new(InnerState {
                paths,
                peers: PeerRegistry::new(persisted),
                pairing: pairing::PairingManager::new(),
                routing: RoutingState::new(),
                input_pipeline: InputPipelineState::new(),
                transfers: FileTransferManager::new(),
                diagnostics: DiagnosticsState::new(),
                recent_message_ids: Mutex::new(HashMap::new()),
                clipboard_tx: clipboard.apply_tx,
                input,
                shell_drop,
                announced_monitors: Mutex::new(Vec::new()),
                changes: watch::channel(0).0,
            }),
        }
    }

    pub fn shutdown_clipboard(&self) {
        let _ = self.inner.clipboard_tx.send(ClipboardCommand::Shutdown);
    }

    pub async fn local_id(&self) -> String {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .config
            .device_id
            .clone()
    }

    pub async fn local_card(&self) -> DeviceCard {
        let config = self.inner.peers.persisted.read().await.config.clone();
        device_card_from_config(config, self.inner.input.monitors())
    }

    pub async fn set_actual_listen_port(&self, port: u16) {
        self.inner.peers.persisted.write().await.config.listen_port = port;
    }

    pub async fn local_info(&self) -> LocalAgentInfo {
        let state = self.inner.peers.persisted.read().await.clone();
        let control_status = self.control_status().await;
        LocalAgentInfo {
            device: device_card_from_config(state.config.clone(), self.inner.input.monitors()),
            bind_addr: format!("{}:{}", state.config.listen_addr, state.config.listen_port),
            poll_interval_ms: state.config.poll_interval_ms,
            mouse_speed_percent: state.config.mouse_speed_percent,
            share_settings: state.config.share_settings,
            control_status,
            screen_layouts: state.config.screen_layouts,
        }
    }

    pub async fn discovered_list(&self) -> Vec<DiscoveredPeer> {
        let now = now_epoch_s();
        let mut guard = self.inner.peers.discovered.write().await;
        guard.retain(|_, peer| {
            now.saturating_sub(peer.last_seen_epoch_s) <= DISCOVERED_PEER_TTL_SECS
        });
        let mut list = guard.values().cloned().collect::<Vec<_>>();
        list.sort_by(|a, b| a.device_name.cmp(&b.device_name));
        list
    }

    pub async fn trusted_peers(&self) -> Vec<PeerSummary> {
        let state = self.inner.peers.persisted.read().await;
        let mut peers = state
            .trusted_peers
            .iter()
            .map(PeerSummary::from)
            .collect::<Vec<_>>();
        peers.sort_by(|a, b| a.device_name.cmp(&b.device_name));
        peers
    }

    pub(super) async fn save_snapshot(&self) -> Result<()> {
        let paths = self.inner.paths.clone();
        let snapshot = self.inner.peers.persisted.read().await.clone();
        tokio::task::spawn_blocking(move || save_state(&paths, &snapshot))
            .await
            .unwrap_or_else(|err| Err(anyhow!("save_state task panicked: {err}")))
    }

    pub async fn closes_to_tray(&self) -> bool {
        self.inner.peers.persisted.read().await.config.close_to_tray
    }

    /// Resolves whenever something the UI shows may have changed.
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    pub(super) fn notify_changed(&self) {
        self.inner
            .changes
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    async fn broadcast_local_hello(&self) {
        let envelope = WsEnvelope::Hello {
            device: self.local_card().await,
            keyboard_epoch: self.current_keyboard_epoch().await,
        };
        self.broadcast(envelope, None).await;
        self.notify_changed();
    }

    /// Peers place this machine by its displays, so tell them when a display
    /// is connected, removed or rearranged.
    async fn announce_changed_monitors(&self) {
        let monitors = self.inner.input.monitors();
        let changed = {
            let mut announced = self.inner.announced_monitors.lock().await;
            let changed = *announced != monitors && !monitors.is_empty();
            if changed {
                *announced = monitors;
            }
            changed
        };
        if changed {
            self.broadcast_local_hello().await;
        }
    }

    pub async fn update_local_preferences(
        &self,
        update: PreferenceUpdate,
    ) -> Result<OperationStatus> {
        let pause_all_requested = update.pause_all;
        let (changed, clipboard_config_update) = {
            let mut state = self.inner.peers.persisted.write().await;
            apply_local_preference_update(&mut state, update)
        };

        if changed.is_empty() {
            return Ok(OperationStatus {
                ok: true,
                message: "no settings changed".to_string(),
            });
        }

        if let Some((poll_interval, allow_images)) = clipboard_config_update {
            let _ = self
                .inner
                .clipboard_tx
                .send(ClipboardCommand::UpdateConfig {
                    poll_interval,
                    allow_images,
                });
        }

        self.save_snapshot().await?;
        if pause_all_requested == Some(true) {
            self.set_routing_targets(ControlState::Local, None).await;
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

    /// Key of a paired machine; without one it cannot connect.
    pub(crate) async fn peer_key(&self, peer_id: &str) -> Option<PeerKey> {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .and_then(|peer| peer.key.clone())
    }

    pub async fn register_connection(&self, peer_id: String, tx: mpsc::Sender<WsEnvelope>) -> u64 {
        self.register_connection_with_bulk(peer_id, tx.clone(), tx)
            .await
    }

    pub async fn register_connection_with_bulk(
        &self,
        peer_id: String,
        tx: mpsc::Sender<WsEnvelope>,
        bulk_tx: mpsc::Sender<WsEnvelope>,
    ) -> u64 {
        self.inner
            .input_pipeline
            .recent_input_packets
            .lock()
            .await
            .remove(&peer_id);
        let id = self
            .inner
            .peers
            .next_connection_id
            .fetch_add(1, Ordering::Relaxed);
        self.inner
            .peers
            .active_connections
            .write()
            .await
            .insert(peer_id, Connection { id, tx, bulk_tx });
        self.notify_changed();
        id
    }

    pub async fn unregister_connection_session(&self, peer_id: &str, conn_id: u64) {
        let removed = {
            let mut conns = self.inner.peers.active_connections.write().await;
            if conns.get(peer_id).is_some_and(|conn| conn.id == conn_id) {
                conns.remove(peer_id);
                true
            } else {
                false
            }
        };
        if removed {
            self.cleanup_disconnected_peer(peer_id).await;
        }
    }

    pub async fn unregister_connection(&self, peer_id: &str) {
        self.inner
            .peers
            .active_connections
            .write()
            .await
            .remove(peer_id);
        self.cleanup_disconnected_peer(peer_id).await;
    }

    async fn cleanup_disconnected_peer(&self, peer_id: &str) {
        self.remove_incoming_control_boundary(peer_id).await;
        self.inner
            .routing
            .pending_control_handoffs
            .lock()
            .await
            .remove(peer_id);
        self.abort_transfers_with(peer_id).await;
        self.forget_drags_with(peer_id).await;
        self.inner
            .transfers
            .recent_drop_grants
            .lock()
            .await
            .remove(peer_id);
        self.release_injected_inputs_from(peer_id, "peer_disconnected")
            .await;
        self.clear_connecting(peer_id).await;
        self.clear_input_target(peer_id).await;
        self.notify_changed();
    }

    pub async fn has_active_connection(&self, peer_id: &str) -> bool {
        self.inner
            .peers
            .active_connections
            .read()
            .await
            .contains_key(peer_id)
    }

    pub async fn mark_connecting(&self, peer_id: &str) -> bool {
        self.inner
            .peers
            .connecting
            .lock()
            .await
            .insert(peer_id.to_string())
    }

    pub async fn clear_connecting(&self, peer_id: &str) {
        self.inner.peers.connecting.lock().await.remove(peer_id);
    }

    pub async fn send_heartbeats(&self) {
        let envelope = WsEnvelope::Ping { ts: now_epoch_s() };
        for connection in self.connections().await.into_values() {
            // A stalled peer must not hold up the others; its next heartbeat
            // comes soon enough.
            let _ = connection.tx.try_send(envelope.clone());
        }
        self.announce_changed_monitors().await;
    }

    async fn connections(&self) -> HashMap<String, Connection> {
        self.inner.peers.active_connections.read().await.clone()
    }

    async fn connection(&self, peer_id: &str) -> Option<Connection> {
        self.inner
            .peers
            .active_connections
            .read()
            .await
            .get(peer_id)
            .cloned()
    }

    pub async fn desired_outbound_plans(&self) -> Vec<OutboundPlan> {
        let state = self.inner.peers.persisted.read().await;
        let discovered = self.inner.peers.discovered.read().await;
        let active = self.inner.peers.active_connections.read().await;
        let connecting = self.inner.peers.connecting.lock().await;

        let local_id = state.config.device_id.clone();
        let mut plans = Vec::new();

        for peer in &state.trusted_peers {
            if peer.key.is_none() || local_id.as_str() >= peer.device_id.as_str() {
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
                });
            }
        }

        plans
    }

    pub async fn send_to_peer(&self, peer_id: &str, envelope: WsEnvelope) -> Result<()> {
        let connection = self
            .connection(peer_id)
            .await
            .ok_or_else(|| anyhow!("peer is not connected"))?;
        connection
            .tx
            .send(envelope)
            .await
            .map_err(|_| anyhow!("failed to queue websocket message"))
    }

    /// Queues file data behind all other traffic to the peer.
    pub(super) async fn send_bulk_to_peer(
        &self,
        peer_id: &str,
        envelope: WsEnvelope,
    ) -> Result<()> {
        let connection = self
            .connection(peer_id)
            .await
            .ok_or_else(|| anyhow!("peer is not connected"))?;
        connection
            .bulk_tx
            .send(envelope)
            .await
            .map_err(|_| anyhow!("failed to queue websocket message"))
    }

    pub async fn broadcast(&self, envelope: WsEnvelope, exclude_peer_id: Option<&str>) {
        let trusted = self
            .inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .clone();

        for (peer_id, connection) in self.connections().await {
            if exclude_peer_id == Some(peer_id.as_str()) {
                continue;
            }

            if let WsEnvelope::Clipboard { message } = &envelope {
                let peer = trusted.iter().find(|peer| peer.device_id == peer_id);
                let peer_settings = peer
                    .map(|peer| peer.share_settings.clone())
                    .unwrap_or_default();
                if peer_settings.pause_all || !peer_settings.share_clipboard {
                    continue;
                }

                if matches!(message.item, ClipItem::ImagePng { .. })
                    && !peer.map(|peer| peer.supports_images).unwrap_or(false)
                {
                    continue;
                }
            }

            if matches!(envelope, WsEnvelope::Clipboard { .. }) {
                // Images can be large: they wait behind the input, and not
                // in front of whoever is relaying them.
                let envelope = envelope.clone();
                tokio::spawn(async move { connection.bulk_tx.send(envelope).await });
            } else {
                let _ = connection.tx.send(envelope.clone()).await;
            }
        }
    }

    pub(super) async fn peer_name_for_id(&self, device_id: &str) -> String {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .find(|p| p.device_id == device_id)
            .map(|p| p.device_name.clone())
            .unwrap_or_else(|| device_id.to_string())
    }

    pub(super) async fn share_settings(&self) -> ShareSettings {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .config
            .share_settings
            .clone()
    }

    pub(super) async fn peer_share_settings(&self, peer_id: &str) -> ShareSettings {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .map(|peer| peer.share_settings.clone())
            .unwrap_or_default()
    }

    pub(super) async fn is_trusted_peer(&self, peer_id: &str) -> bool {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .any(|peer| peer.device_id == peer_id)
    }

    pub(super) async fn tuning(&self) -> InputTuning {
        self.inner
            .peers
            .persisted
            .read()
            .await
            .config
            .tuning
            .clone()
    }

    pub(super) async fn try_send_to_peer(&self, peer_id: &str, envelope: WsEnvelope) -> bool {
        match self.connection(peer_id).await {
            Some(connection) => connection.tx.try_send(envelope).is_ok(),
            None => false,
        }
    }

    pub async fn update_discovered(&self, peer: DiscoveredPeer) {
        self.inner
            .peers
            .discovered
            .write()
            .await
            .insert(peer.device_id.clone(), peer);
        self.notify_changed();
    }

    pub async fn remove_discovered_by_fullname(&self, fullname: &str) {
        self.inner
            .peers
            .discovered
            .write()
            .await
            .retain(|_, peer| peer.service_fullname != fullname);
        self.notify_changed();
    }

    pub async fn note_peer_hello(&self, device: DeviceCard) -> Result<()> {
        let mut changed = false;
        let mut local_share_changed = false;
        let mut local_layout_changed = false;
        let local_monitors = self.inner.input.monitors();
        let peer_monitors = crate::layout::sane_monitors(&device.monitors);
        {
            let mut state = self.inner.peers.persisted.write().await;
            // An unpaired device must not rewrite our settings or layout.
            let Some(peer) = state
                .trusted_peers
                .iter_mut()
                .find(|peer| peer.device_id == device.device_id)
            else {
                return Ok(());
            };
            if peer.device_name != device.device_name
                || peer.port != device.listen_port
                || peer.supports_images != device.supports_images
                || peer.share_settings != device.share_settings
                || peer.monitors != peer_monitors
            {
                peer.device_name = device.device_name.clone();
                peer.port = device.listen_port;
                peer.supports_images = device.supports_images;
                peer.share_settings = device.share_settings.clone();
                peer.monitors = peer_monitors;
                if device.advertised_address.is_some() {
                    peer.host_hint = device.advertised_address.clone();
                }
                state.updated_at_epoch_s = now_epoch_s();
                changed = true;
            }

            let remote_settings_are_newer = device.share_settings_updated_at_epoch_s
                > state.config.share_settings_updated_at_epoch_s;
            if remote_settings_are_newer && state.config.share_settings != device.share_settings {
                state.config.share_settings = device.share_settings.clone();
                state.config.share_settings_updated_at_epoch_s =
                    device.share_settings_updated_at_epoch_s;
                state.updated_at_epoch_s = now_epoch_s();
                local_share_changed = true;
                changed = true;
            }

            if arrangement::adopt_peer_layout(&mut state.config, &device, &local_monitors) {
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
            self.notify_changed();
        }
        Ok(())
    }
}

#[cfg(test)]
impl AppRuntime {
    pub(super) async fn set_last_mouse_sent_at_ms_for_test(&self, ms: u64) {
        self.inner
            .input_pipeline
            .mouse_throttle
            .lock()
            .await
            .last_sent_at_ms = ms;
    }

    pub(super) async fn pending_mouse_delta_for_test(&self) -> (f64, f64) {
        self.inner
            .input_pipeline
            .mouse_throttle
            .lock()
            .await
            .pending_delta
    }

    pub(super) async fn take_pending_mouse_delta_for_test(&self) -> Option<(i32, i32)> {
        let mut throttle = self.inner.input_pipeline.mouse_throttle.lock().await;
        let (dx, dy) = (
            throttle.pending_delta.0.trunc(),
            throttle.pending_delta.1.trunc(),
        );
        throttle.pending_delta.0 -= dx;
        throttle.pending_delta.1 -= dy;
        let (dx, dy) = (dx as i32, dy as i32);
        if dx == 0 && dy == 0 {
            None
        } else {
            Some((dx, dy))
        }
    }

    pub(super) async fn set_keyboard_epoch_for_test(&self, epoch: u64, owner: &str) {
        self.inner.routing.inner.lock().await.keyboard_epoch = (epoch, owner.to_string());
    }

    pub(super) async fn keyboard_epoch_for_test(&self) -> (u64, String) {
        self.inner.routing.inner.lock().await.keyboard_epoch.clone()
    }

    pub(super) async fn incoming_transfers_empty_for_test(&self) -> bool {
        self.inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .is_empty()
    }

    pub(super) async fn has_incoming_transfer_for_test(&self, id: &str) -> bool {
        self.inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .contains_key(id)
    }

    pub(super) async fn insert_drop_grant_for_test(&self, peer_id: &str, expires_at_ms: u64) {
        self.inner
            .transfers
            .recent_drop_grants
            .lock()
            .await
            .insert(peer_id.to_string(), expires_at_ms);
    }

    pub(super) async fn recent_drop_grants_empty_for_test(&self) -> bool {
        self.inner
            .transfers
            .recent_drop_grants
            .lock()
            .await
            .is_empty()
    }

    /// Whether the peer was sent this press and not yet its release.
    pub(super) async fn holds_on_peer_for_test(&self, event: &InputEvent) -> bool {
        let key = input_control::held_input_key(event).unwrap();
        let held = self.inner.input_pipeline.held_input_releases.lock().await;
        held.contains_key(&key)
    }

    pub(super) async fn locally_reinjected_keys_empty_for_test(&self) -> bool {
        self.inner
            .input_pipeline
            .locally_reinjected_keys
            .lock()
            .await
            .is_empty()
    }

    pub(super) async fn locally_reinjected_keys_len_for_test(&self) -> usize {
        self.inner
            .input_pipeline
            .locally_reinjected_keys
            .lock()
            .await
            .len()
    }

    pub(super) async fn injected_held_empty_for_test(&self, peer_id: Option<&str>) -> bool {
        let guard = self.inner.input_pipeline.injected_held_by_peer.lock().await;
        match peer_id {
            Some(peer_id) => guard.get(peer_id).is_none_or(|m| m.is_empty()),
            None => guard.is_empty(),
        }
    }
}

pub(super) fn validate_peer_envelope(
    peer_id: &str,
    source_id: &str,
    target_id: &str,
    local_id: &str,
) -> bool {
    source_id == peer_id && target_id == local_id
}

fn apply_local_preference_update(
    state: &mut PersistedState,
    update: PreferenceUpdate,
) -> (Vec<&'static str>, Option<(std::time::Duration, bool)>) {
    let mut changed = Vec::new();
    let mut share_changed = false;

    if let Some(name) = update.device_name {
        let trimmed = name.trim().to_string();
        if !trimmed.is_empty() && state.config.device_name != trimmed {
            state.config.device_name = trimmed;
            changed.push("device_name");
        }
    }

    if let Some(poll_ms) = update.poll_interval_ms {
        let bounded = poll_ms.max(100);
        if state.config.poll_interval_ms != bounded {
            state.config.poll_interval_ms = bounded;
            changed.push("poll_interval_ms");
        }
    }

    update_field(
        &mut state.config.allow_images,
        update.allow_images,
        "allow_images",
        &mut changed,
    );

    if let Some(percent) = update.mouse_speed_percent {
        let range = crate::config::MOUSE_SPEED_PERCENT_RANGE;
        let bounded = percent.clamp(*range.start(), *range.end());
        if state.config.mouse_speed_percent != bounded {
            state.config.mouse_speed_percent = bounded;
            changed.push("mouse_speed_percent");
        }
    }

    update_field(
        &mut state.config.tuning.edge_resistance_px,
        update
            .edge_resistance_px
            .map(|px| px.min(EDGE_RESISTANCE_MAX_PX)),
        "edge_resistance_px",
        &mut changed,
    );
    update_field(
        &mut state.config.tuning.ease_edges,
        update.ease_edges,
        "ease_edges",
        &mut changed,
    );
    update_field(
        &mut state.config.tuning.match_display_scale,
        update.match_display_scale,
        "match_display_scale",
        &mut changed,
    );
    update_field(
        &mut state.config.tuning.keyboard_follow,
        update.keyboard_follow,
        "keyboard_follow",
        &mut changed,
    );
    update_field(
        &mut state.config.close_to_tray,
        update.close_to_tray,
        "close_to_tray",
        &mut changed,
    );

    share_changed |= update_field(
        &mut state.config.share_settings.share_clipboard,
        update.share_clipboard,
        "share_clipboard",
        &mut changed,
    );
    share_changed |= update_field(
        &mut state.config.share_settings.share_keyboard,
        update.share_keyboard,
        "share_keyboard",
        &mut changed,
    );
    share_changed |= update_field(
        &mut state.config.share_settings.share_mouse,
        update.share_mouse,
        "share_mouse",
        &mut changed,
    );
    share_changed |= update_field(
        &mut state.config.share_settings.input_mode,
        update.input_mode,
        "input_mode",
        &mut changed,
    );
    share_changed |= update_field(
        &mut state.config.share_settings.pause_all,
        update.pause_all,
        "pause_all",
        &mut changed,
    );

    let mut clipboard_config_update = None;
    if !changed.is_empty() {
        if share_changed {
            state.config.share_settings_updated_at_epoch_s = now_epoch_s();
        }
        if changed
            .iter()
            .any(|name| matches!(*name, "poll_interval_ms" | "allow_images"))
        {
            clipboard_config_update = Some((
                std::time::Duration::from_millis(state.config.poll_interval_ms),
                state.config.allow_images,
            ));
        }
        state.updated_at_epoch_s = now_epoch_s();
    }

    (changed, clipboard_config_update)
}

fn update_field<T: PartialEq>(
    current: &mut T,
    next: Option<T>,
    name: &'static str,
    changed: &mut Vec<&'static str>,
) -> bool {
    if let Some(next) = next {
        if *current != next {
            *current = next;
            changed.push(name);
            return true;
        }
    }
    false
}

fn device_card_from_config(
    config: crate::config::AppConfig,
    monitors: Vec<MonitorInfo>,
) -> DeviceCard {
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
        monitors,
    }
}
