use super::AppRuntime;
use crate::secure::{Pairing, PairingKeys, PeerKey};
use crate::types::{
    DeviceCard, GeneratePairCodeRequest, OperationStatus, OutboundPairRequest, PairCodeResponse,
    PairFinish, PairFinishReply, PairResponse, PairStart, PairStartReply, TrustedPeer, WsEnvelope,
};
use crate::util::{
    host_for_url, is_reachable_lan_ip, now_epoch_s, parse_host_port, random_pair_code,
    ranked_reachable_addresses,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::Mutex;

const BAD_CODE: &str = "pairing code is invalid or expired";
const MAX_CODE_FAILURES: u32 = 5;
const MAX_PAIRING_SESSIONS: usize = 16;
const PAIRING_SESSION_TTL_S: u64 = 30;

#[derive(Debug, Clone)]
pub(super) struct TargetEndpoint {
    pub(super) address: String,
    pub(super) port: u16,
}

struct ActivePairCode {
    code: String,
    expires_at_epoch_s: u64,
    failures: u32,
    /// Pairings that got our answer and still have to prove they know the
    /// code. Each can try once.
    sessions: HashMap<String, PendingPairing>,
}

struct PendingPairing {
    keys: PairingKeys,
    started_at_epoch_s: u64,
}

pub(super) struct PairingManager {
    active_pair_code: Mutex<Option<ActivePairCode>>,
    http_client: reqwest::Client,
}

impl PairingManager {
    pub(super) fn new() -> Self {
        Self {
            active_pair_code: Mutex::new(None),
            http_client: reqwest::Client::new(),
        }
    }
}

impl AppRuntime {
    pub async fn generate_pair_code(&self, request: GeneratePairCodeRequest) -> PairCodeResponse {
        let ttl = request.ttl_secs.unwrap_or(300).clamp(30, 900);
        let code = random_pair_code();
        let expires_at_epoch_s = now_epoch_s() + ttl;
        let mut guard = self.inner.pairing.active_pair_code.lock().await;
        *guard = Some(ActivePairCode {
            code: code.clone(),
            expires_at_epoch_s,
            failures: 0,
            sessions: HashMap::new(),
        });
        PairCodeResponse {
            code,
            expires_at_epoch_s,
        }
    }

    /// Another machine wants to pair: answers without telling whether its
    /// code is right.
    pub async fn accept_pair_start(&self, request: PairStart) -> Result<PairStartReply> {
        let now = now_epoch_s();
        let mut guard = self.inner.pairing.active_pair_code.lock().await;
        let active = guard
            .as_mut()
            .filter(|active| active.expires_at_epoch_s >= now)
            .ok_or_else(|| anyhow!(BAD_CODE))?;
        active
            .sessions
            .retain(|_, session| now <= session.started_at_epoch_s + PAIRING_SESSION_TTL_S);
        if active.sessions.len() >= MAX_PAIRING_SESSIONS {
            bail!("too many pairing attempts at once");
        }
        let (pairing, message) = Pairing::start_responder(&active.code);
        let session_id = uuid::Uuid::new_v4().to_string();
        active.sessions.insert(
            session_id.clone(),
            PendingPairing {
                keys: pairing.finish(&request.message)?,
                started_at_epoch_s: now,
            },
        );
        Ok(PairStartReply {
            session_id,
            message,
        })
    }

    pub async fn accept_pair_finish(&self, request: PairFinish) -> Result<PairFinishReply> {
        let (card, keys) = {
            let mut guard = self.inner.pairing.active_pair_code.lock().await;
            let active = guard
                .as_mut()
                .filter(|active| active.expires_at_epoch_s >= now_epoch_s())
                .ok_or_else(|| anyhow!(BAD_CODE))?;
            let PendingPairing { keys, .. } = active
                .sessions
                .remove(&request.session_id)
                .ok_or_else(|| anyhow!(BAD_CODE))?;
            match keys.requester.open::<DeviceCard>(&request.sealed_card) {
                Ok(card) => {
                    // One code connects one machine.
                    *guard = None;
                    (card, (keys.responder, keys.peer))
                }
                Err(err) => {
                    // Six digits only hold because nobody may keep guessing.
                    active.failures += 1;
                    if active.failures >= MAX_CODE_FAILURES {
                        *guard = None;
                    }
                    return Err(err);
                }
            }
        };
        let (seal, key) = keys;
        let host_hint = card.advertised_address.clone();
        self.upsert_peer(card, host_hint, key).await?;
        Ok(PairFinishReply {
            sealed_card: seal.seal(&self.local_card().await)?,
        })
    }

    pub async fn pair_outbound(&self, request: OutboundPairRequest) -> Result<PairResponse> {
        let endpoints = self.resolve_target_endpoints(&request.target).await?;
        self.pair_with(endpoints, &request.code).await
    }

    pub(super) async fn pair_with(
        &self,
        endpoints: Vec<TargetEndpoint>,
        code: &str,
    ) -> Result<PairResponse> {
        let mut reach_errors = Vec::new();
        for endpoint in endpoints {
            let base = format!(
                "http://{}:{}/api/pair",
                host_for_url(&endpoint.address),
                endpoint.port
            );
            let (pairing, message) = Pairing::start_requester(code);
            let started = self
                .post_pairing(&format!("{base}/start"), &PairStart { message })
                .await;
            let reply: PairStartReply = match started {
                Ok(response) => read_pairing_reply(response).await?,
                Err(err) => {
                    reach_errors.push(format!("{base}: {err}"));
                    continue;
                }
            };
            let keys = pairing.finish(&reply.message)?;
            let finish = PairFinish {
                session_id: reply.session_id,
                sealed_card: keys.requester.seal(&self.local_card().await)?,
            };
            let response = self
                .post_pairing(&format!("{base}/finish"), &finish)
                .await
                .context("failed to reach remote agent")?;
            let reply: PairFinishReply = read_pairing_reply(response).await?;
            // Opens only if the other side knew the code as well.
            let card: DeviceCard = keys.responder.open(&reply.sealed_card)?;

            let host_hint = card
                .advertised_address
                .clone()
                .or(Some(endpoint.address.clone()));
            self.upsert_peer(card.clone(), host_hint, keys.peer).await?;
            // Usable right away; only the side that asked places the other,
            // so the two never disagree.
            self.place_new_device(&card.device_id).await?;
            return Ok(PairResponse {
                responder_card: card,
            });
        }

        bail!(
            "failed to reach remote agent; tried {}",
            reach_errors.join("; ")
        )
    }

    async fn post_pairing<T: Serialize>(
        &self,
        url: &str,
        body: &T,
    ) -> reqwest::Result<reqwest::Response> {
        self.inner
            .pairing
            .http_client
            .post(url)
            .timeout(Duration::from_secs(3))
            .json(body)
            .send()
            .await
    }

    async fn resolve_target_endpoints(&self, target: &str) -> Result<Vec<TargetEndpoint>> {
        let discovered = self.inner.peers.discovered.read().await;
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

    pub async fn upsert_peer(
        &self,
        card: DeviceCard,
        host_hint: Option<String>,
        key: PeerKey,
    ) -> Result<TrustedPeer> {
        let updated = {
            let mut state = self.inner.peers.persisted.write().await;
            let updated = if let Some(peer) = state
                .trusted_peers
                .iter_mut()
                .find(|peer| peer.device_id == card.device_id)
            {
                peer.device_name = card.device_name.clone();
                peer.port = card.listen_port;
                peer.supports_images = card.supports_images;
                peer.host_hint = host_hint.clone().or_else(|| peer.host_hint.clone());
                peer.key = Some(key);
                peer.share_settings = card.share_settings.clone();
                peer.monitors = crate::layout::sane_monitors(&card.monitors);
                peer.clone()
            } else {
                let peer = TrustedPeer {
                    device_id: card.device_id.clone(),
                    device_name: card.device_name.clone(),
                    port: card.listen_port,
                    supports_images: card.supports_images,
                    host_hint,
                    key: Some(key),
                    paired_at_epoch_s: now_epoch_s(),
                    share_settings: card.share_settings.clone(),
                    monitors: crate::layout::sane_monitors(&card.monitors),
                };
                state.trusted_peers.push(peer.clone());
                peer
            };
            state.updated_at_epoch_s = now_epoch_s();
            updated
        };
        self.save_snapshot().await?;
        self.notify_changed();
        Ok(updated)
    }

    pub async fn remove_peer(&self, device_id: &str) -> Result<OperationStatus> {
        let removed = {
            let mut state = self.inner.peers.persisted.write().await;
            let before_len = state.trusted_peers.len();
            state
                .trusted_peers
                .retain(|peer| peer.device_id != device_id);
            let changed = state.trusted_peers.len() < before_len;
            if changed {
                state
                    .config
                    .screen_layouts
                    .retain(|layout| layout.device_id != device_id);
                state.updated_at_epoch_s = now_epoch_s();
            }
            changed
        };
        if removed {
            let _ = self.try_send_to_peer(device_id, WsEnvelope::Unpair).await;
            self.unregister_connection(device_id).await;
            self.save_snapshot().await?;
            self.notify_changed();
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

async fn read_pairing_reply<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        bail!("the other machine runs an older version");
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        bail!("remote agent rejected pairing: {status} {text}");
    }
    response
        .json()
        .await
        .context("failed to parse the pairing reply")
}
