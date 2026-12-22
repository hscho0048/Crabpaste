use super::AppRuntime;
use crate::types::{
    DeviceCard, GeneratePairCodeRequest, OperationStatus, OutboundPairRequest, PairCodeResponse,
    PairRequest, PairResponse, TrustedPeer, WsEnvelope,
};
use crate::util::{
    host_for_url, is_reachable_lan_ip, now_epoch_s, parse_host_port, random_pair_code,
    random_token, ranked_reachable_addresses,
};
use anyhow::{bail, Context, Result};
use std::time::Duration;
use tokio::sync::Mutex;

/// Wrong guesses a pairing code survives. It is only 6 digits and the pairing
/// route is reachable from the whole LAN, so it must not be guessable.
pub(super) const MAX_PAIR_CODE_FAILURES: u32 = 5;

#[derive(Debug, Clone)]
struct TargetEndpoint {
    address: String,
    port: u16,
}

#[derive(Debug, Clone)]
pub(super) struct ActivePairCode {
    pub(super) code: String,
    pub(super) expires_at_epoch_s: u64,
    failures: u32,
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
        });
        PairCodeResponse {
            code,
            expires_at_epoch_s,
        }
    }

    async fn consume_pair_code(&self, candidate: &str) -> bool {
        let mut guard = self.inner.pairing.active_pair_code.lock().await;
        let Some(active) = guard.as_mut() else {
            return false;
        };
        if active.expires_at_epoch_s < now_epoch_s() {
            *guard = None;
            return false;
        }
        if active.code == candidate {
            *guard = None;
            return true;
        }
        active.failures += 1;
        if active.failures >= MAX_PAIR_CODE_FAILURES {
            tracing::warn!("pairing code revoked after too many wrong attempts");
            *guard = None;
        }
        false
    }

    pub async fn accept_pair_request(&self, req: PairRequest) -> Result<PairResponse> {
        if !self.consume_pair_code(&req.pairing_code).await {
            bail!("pairing code is invalid or expired; generate a new code and try again");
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

        let mut reach_errors = Vec::new();
        for endpoint in endpoints {
            let url = format!(
                "http://{}:{}/api/pair/request",
                host_for_url(&endpoint.address),
                endpoint.port
            );

            let response = match self
                .inner
                .pairing
                .http_client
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
        expected_inbound_token: String,
        outbound_token: String,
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
            self.invalidate_peer_cipher(&card.device_id).await;
            updated
        };
        self.save_snapshot().await?;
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
                self.invalidate_peer_cipher(device_id).await;
            }
            changed
        };
        if removed {
            let _ = self.try_send_to_peer(device_id, WsEnvelope::Unpair).await;
            self.unregister_connection(device_id).await;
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
