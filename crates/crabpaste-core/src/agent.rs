use crate::clipboard::{
    fingerprint_item, ClipboardCommand, ClipboardObserved, ClipboardWorkerHandle,
};
use crate::config::{save_state, AppPaths, PersistedState};
use crate::types::{
    ClipItem, ClipboardMessage, DeviceCard, DiscoveredPeer, GeneratePairCodeRequest,
    LocalAgentInfo, OperationStatus, OutboundPairRequest, PairCodeResponse, PairRequest,
    PairResponse, TrustedPeer, WsEnvelope, PROTOCOL_VERSION,
};
use crate::util::{
    choose_primary_address, now_epoch_s, parse_host_port, random_pair_code, random_token,
};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::sync::{mpsc::Sender as StdSender, Arc};
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};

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
        let advertised_address = local_ip_address::local_ip().ok().map(|ip| ip.to_string());
        DeviceCard {
            device_id: config.device_id,
            device_name: config.device_name,
            listen_port: config.listen_port,
            supports_images: config.allow_images,
            protocol_version: PROTOCOL_VERSION,
            advertised_address,
        }
    }

    pub async fn local_info(&self) -> LocalAgentInfo {
        let config = self.inner.persisted.read().await.config.clone();
        let advertised_address = local_ip_address::local_ip().ok().map(|ip| ip.to_string());
        LocalAgentInfo {
            device: DeviceCard {
                device_id: config.device_id.clone(),
                device_name: config.device_name.clone(),
                listen_port: config.listen_port,
                supports_images: config.allow_images,
                protocol_version: PROTOCOL_VERSION,
                advertised_address,
            },
            bind_addr: format!("{}:{}", config.listen_addr, config.listen_port),
            poll_interval_ms: config.poll_interval_ms,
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
        device_name: Option<String>,
        poll_interval_ms: Option<u64>,
        allow_images: Option<bool>,
    ) -> Result<OperationStatus> {
        let mut changed = Vec::new();

        {
            let mut state = self.inner.persisted.write().await;

            if let Some(device_name) = device_name {
                let trimmed = device_name.trim();
                if !trimmed.is_empty() && state.config.device_name != trimmed {
                    state.config.device_name = trimmed.to_string();
                    changed.push("device_name");
                }
            }

            if let Some(poll_interval_ms) = poll_interval_ms {
                let bounded = poll_interval_ms.max(100);
                if state.config.poll_interval_ms != bounded {
                    state.config.poll_interval_ms = bounded;
                    changed.push("poll_interval_ms");
                }
            }

            if let Some(allow_images) = allow_images {
                if state.config.allow_images != allow_images {
                    state.config.allow_images = allow_images;
                    changed.push("allow_images");
                }
            }

            state.updated_at_epoch_s = now_epoch_s();
        }

        if changed.is_empty() {
            return Ok(OperationStatus {
                ok: true,
                message: "no settings changed".to_string(),
            });
        }

        self.save_snapshot().await?;

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "updated {}; restart the agent to fully apply clipboard polling and discovery settings",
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

    pub async fn upsert_peer(
        &self,
        card: DeviceCard,
        host_hint: Option<String>,
        expected_inbound_token: String,
        outbound_token: String,
    ) -> Result<TrustedPeer> {
        let mut updated: Option<TrustedPeer> = None;
        {
            let mut state = self.inner.persisted.write().await;
            if let Some(peer) = state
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
                updated = Some(peer.clone());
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
                };
                state.trusted_peers.push(peer.clone());
                updated = Some(peer);
            }
            state.updated_at_epoch_s = now_epoch_s();
        }
        self.save_snapshot().await?;
        Ok(updated.expect("peer must be set"))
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

fn host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}
