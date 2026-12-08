use super::AppRuntime;
use crate::types::{InputEvent, InputPacket, SecureInputPacket, TrustedPeer};
use anyhow::{anyhow, Context, Result};
use base64::prelude::*;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use rand::RngCore;

impl AppRuntime {
    pub(super) async fn peer_cipher(&self, peer_id: &str) -> Result<ChaCha20Poly1305> {
        let state = self.inner.peers.persisted.read().await;
        if let Some(cipher) = self.inner.peers.ciphers.read().await.get(peer_id).cloned() {
            return Ok(cipher);
        }

        let peer = state
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .ok_or_else(|| anyhow!("peer {peer_id} is not paired"))?;
        let cipher = derive_input_cipher(&state.config.device_id, peer);
        self.inner
            .peers
            .ciphers
            .write()
            .await
            .insert(peer_id.to_string(), cipher.clone());
        Ok(cipher)
    }

    pub(super) async fn invalidate_peer_cipher(&self, peer_id: &str) {
        self.inner.peers.ciphers.write().await.remove(peer_id);
    }

    pub(super) async fn encrypt_input_packet(
        &self,
        peer_id: &str,
        packet: &InputPacket,
    ) -> Result<SecureInputPacket> {
        let cipher = self.peer_cipher(peer_id).await?;
        let mut nonce_bytes = [0_u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = serde_json::to_vec(&packet.event)?;
        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let ciphertext = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: &plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("failed to encrypt input packet"))?;

        Ok(SecureInputPacket {
            source_device_id: packet.source_device_id.clone(),
            target_device_id: packet.target_device_id.clone(),
            sequence: packet.sequence,
            timestamp: packet.timestamp,
            nonce_base64: BASE64_STANDARD.encode(nonce_bytes),
            ciphertext_base64: BASE64_STANDARD.encode(ciphertext),
        })
    }

    pub(super) async fn decrypt_input_packet(
        &self,
        peer_id: &str,
        packet: SecureInputPacket,
    ) -> Result<InputPacket> {
        let cipher = self.peer_cipher(peer_id).await?;
        let nonce_bytes = BASE64_STANDARD
            .decode(&packet.nonce_base64)
            .context("invalid input packet nonce")?;
        if nonce_bytes.len() != 12 {
            anyhow::bail!("unexpected input packet nonce length");
        }
        let ciphertext = BASE64_STANDARD
            .decode(&packet.ciphertext_base64)
            .context("invalid input packet ciphertext")?;
        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let plaintext = match cipher.decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: &ciphertext,
                aad: aad.as_bytes(),
            },
        ) {
            Ok(plaintext) => plaintext,
            Err(_) => {
                self.invalidate_peer_cipher(peer_id).await;
                anyhow::bail!("failed to decrypt input packet");
            }
        };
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
}

pub(super) fn derive_input_cipher(local_id: &str, peer: &TrustedPeer) -> ChaCha20Poly1305 {
    let mut ids = [local_id, peer.device_id.as_str()];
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

    let key = *hasher.finalize().as_bytes();
    ChaCha20Poly1305::new((&key).into())
}

pub(super) fn input_packet_aad(
    source: &str,
    target: &str,
    sequence: u64,
    timestamp: u64,
) -> String {
    format!("{source}\0{target}\0{sequence}\0{timestamp}")
}
