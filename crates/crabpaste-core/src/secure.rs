//! Keys and encryption between machines.
//!
//! Pairing runs SPAKE2 over the 6-digit code: someone listening on the
//! network learns nothing about the key, and someone in between gets exactly
//! one guess per attempt. The resulting key authenticates every later
//! connection, which negotiates fresh session keys with the Noise pattern
//! `NNpsk0`. Recorded traffic therefore stays unreadable even if the saved
//! key leaks later.

use crate::types::WsEnvelope;
use anyhow::{anyhow, bail, Context, Result};
use base64::prelude::*;
use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::collections::VecDeque;
use std::sync::Arc;

const NOISE_PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
/// Largest encrypted frame Noise allows.
pub const MAX_FRAME_BYTES: usize = 65_535;
const TAG_BYTES: usize = 16;
const SEGMENT_BYTES: usize = MAX_FRAME_BYTES - TAG_BYTES - 1;
/// Largest message put back together from its segments (clipboard images).
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

const FLAG_MORE: u8 = 1;
const FLAG_BULK: u8 = 2;

// ---- long-term key -------------------------------------------------------

/// Shared by two paired machines; proves each to the other.
#[derive(Clone, PartialEq, Eq)]
pub struct PeerKey([u8; 32]);

impl std::fmt::Debug for PeerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PeerKey(..)")
    }
}

impl Serialize for PeerKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64_STANDARD.encode(self.0))
    }
}

impl<'de> Deserialize<'de> for PeerKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        BASE64_STANDARD
            .decode(text)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("invalid peer key"))
    }
}

// ---- pairing -------------------------------------------------------------

/// One side of a pairing that has sent its first message.
pub struct Pairing(Spake2<Ed25519Group>);

/// Keys both sides hold only if both used the same code.
pub struct PairingKeys {
    /// Seals what the machine that entered the code sends.
    pub requester: SealKey,
    /// Seals the answer of the machine that showed the code.
    pub responder: SealKey,
    pub peer: PeerKey,
}

impl Pairing {
    pub fn start_requester(code: &str) -> (Self, String) {
        let (state, message) = Spake2::start_a(&password(code), &requester_id(), &responder_id());
        (Self(state), BASE64_STANDARD.encode(message))
    }

    pub fn start_responder(code: &str) -> (Self, String) {
        let (state, message) = Spake2::start_b(&password(code), &requester_id(), &responder_id());
        (Self(state), BASE64_STANDARD.encode(message))
    }

    pub fn finish(self, message: &str) -> Result<PairingKeys> {
        let message = BASE64_STANDARD
            .decode(message)
            .context("invalid pairing message")?;
        let secret = self
            .0
            .finish(&message)
            .map_err(|_| anyhow!("invalid pairing message"))?;
        Ok(PairingKeys {
            requester: SealKey(blake3::derive_key(
                "crabpaste pairing requester v1",
                &secret,
            )),
            responder: SealKey(blake3::derive_key(
                "crabpaste pairing responder v1",
                &secret,
            )),
            peer: PeerKey(blake3::derive_key("crabpaste peer key v1", &secret)),
        })
    }
}

fn password(code: &str) -> Password {
    let digits = code
        .chars()
        .filter(char::is_ascii_digit)
        .collect::<String>();
    Password::new(digits.as_bytes())
}

fn requester_id() -> Identity {
    Identity::new(b"crabpaste requester")
}

fn responder_id() -> Identity {
    Identity::new(b"crabpaste responder")
}

/// Encrypts exactly one message, which is why the nonce can be fixed: every
/// pairing has new keys, and each direction its own.
pub struct SealKey([u8; 32]);

impl SealKey {
    pub fn seal<T: Serialize>(self, value: &T) -> Result<String> {
        let sealed = ChaCha20Poly1305::new((&self.0).into())
            .encrypt(&Nonce::default(), serde_json::to_vec(value)?.as_slice())
            .map_err(|_| anyhow!("failed to encrypt the pairing message"))?;
        Ok(BASE64_STANDARD.encode(sealed))
    }

    pub fn open<T: DeserializeOwned>(self, sealed: &str) -> Result<T> {
        let sealed = BASE64_STANDARD
            .decode(sealed)
            .context("invalid pairing message")?;
        let plain = ChaCha20Poly1305::new((&self.0).into())
            .decrypt(&Nonce::default(), sealed.as_slice())
            .map_err(|_| anyhow!("pairing code is invalid or expired"))?;
        serde_json::from_slice(&plain).context("invalid pairing message")
    }
}

// ---- connection ----------------------------------------------------------

pub struct Handshake(snow::HandshakeState);

impl Handshake {
    /// Both machine ids are part of it, so a key cannot be used to pose as a
    /// different machine or in the opposite direction.
    pub fn new(
        key: &PeerKey,
        initiator_id: &str,
        responder_id: &str,
        initiator: bool,
    ) -> Result<Self> {
        let prologue = serde_json::to_vec(&("crabpaste link v1", initiator_id, responder_id))?;
        let builder = snow::Builder::new(NOISE_PATTERN.parse()?)
            .prologue(&prologue)
            .psk(0, &key.0);
        Ok(Self(if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        }))
    }

    pub fn write(&mut self) -> Result<Vec<u8>> {
        let mut frame = vec![0; 256];
        let len = self.0.write_message(&[], &mut frame)?;
        frame.truncate(len);
        Ok(frame)
    }

    pub fn read(&mut self, frame: &[u8]) -> Result<()> {
        let mut payload = vec![0; frame.len()];
        self.0
            .read_message(frame, &mut payload)
            .map_err(|_| anyhow!("the peer could not prove its identity"))?;
        Ok(())
    }

    pub fn into_channel(self) -> Result<(Sealer, Opener)> {
        let transport = Arc::new(self.0.into_stateless_transport_mode()?);
        Ok((
            Sealer {
                transport: transport.clone(),
                nonce: 0,
            },
            Opener {
                transport,
                nonce: 0,
                partial: Default::default(),
            },
        ))
    }
}

/// A message cut into frames. Bulk data is sent frame by frame with other
/// messages in between, so a large image never holds up the mouse.
pub struct Outgoing {
    segments: VecDeque<Vec<u8>>,
}

impl Outgoing {
    pub fn new(envelope: WsEnvelope, bulk: bool) -> Result<Self> {
        let message = encode_envelope(envelope)?;
        if message.len() > MAX_MESSAGE_BYTES {
            bail!("message of {} bytes is too large to send", message.len());
        }
        Ok(Self::from_bytes(&message, bulk))
    }

    pub fn from_bytes(message: &[u8], bulk: bool) -> Self {
        let stream = if bulk { FLAG_BULK } else { 0 };
        let count = message.len().div_ceil(SEGMENT_BYTES).max(1);
        let segments = (0..count)
            .map(|index| {
                let start = index * SEGMENT_BYTES;
                let end = message.len().min(start + SEGMENT_BYTES);
                let more = if index + 1 < count { FLAG_MORE } else { 0 };
                let mut segment = Vec::with_capacity(end - start + 1);
                segment.push(stream | more);
                segment.extend_from_slice(&message[start..end]);
                segment
            })
            .collect();
        Self { segments }
    }

    /// Next frame to send; `None` when the message is complete.
    pub fn next_frame(&mut self, sealer: &mut Sealer) -> Result<Option<Vec<u8>>> {
        self.segments
            .pop_front()
            .map(|segment| sealer.seal(&segment))
            .transpose()
    }
}

pub struct Sealer {
    transport: Arc<snow::StatelessTransportState>,
    nonce: u64,
}

impl Sealer {
    fn seal(&mut self, segment: &[u8]) -> Result<Vec<u8>> {
        let mut frame = vec![0; segment.len() + TAG_BYTES];
        let len = self
            .transport
            .write_message(self.nonce, segment, &mut frame)?;
        frame.truncate(len);
        self.nonce += 1;
        Ok(frame)
    }
}

pub struct Opener {
    transport: Arc<snow::StatelessTransportState>,
    nonce: u64,
    partial: [Vec<u8>; 2],
}

impl Opener {
    /// Decrypts a frame; returns a message once its last frame is in. Frames
    /// that were changed, repeated, dropped or reordered fail here, and the
    /// connection must then be closed.
    pub fn open(&mut self, frame: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut segment = vec![0; frame.len()];
        let len = self
            .transport
            .read_message(self.nonce, frame, &mut segment)
            .map_err(|_| anyhow!("received a frame that was not encrypted by the peer"))?;
        self.nonce += 1;
        let (flags, part) = segment[..len]
            .split_first()
            .ok_or_else(|| anyhow!("received an empty frame"))?;
        let partial = &mut self.partial[usize::from(flags & FLAG_BULK != 0)];
        if partial.len() + part.len() > MAX_MESSAGE_BYTES {
            bail!("received message is too large");
        }
        partial.extend_from_slice(part);
        Ok((flags & FLAG_MORE == 0).then(|| std::mem::take(partial)))
    }
}

// ---- message format --------------------------------------------------------

/// JSON with its length in front, followed by raw file data if there is any.
fn encode_envelope(mut envelope: WsEnvelope) -> Result<Vec<u8>> {
    let data = match &mut envelope {
        WsEnvelope::FileTransferChunk { chunk } => std::mem::take(&mut chunk.data),
        _ => Vec::new(),
    };
    let json = serde_json::to_vec(&envelope)?;
    let mut message = Vec::with_capacity(4 + json.len() + data.len());
    message.extend_from_slice(&u32::try_from(json.len())?.to_le_bytes());
    message.extend_from_slice(&json);
    message.extend_from_slice(&data);
    Ok(message)
}

pub fn decode_envelope(message: &[u8]) -> Result<WsEnvelope> {
    let (json, data) = message
        .split_first_chunk::<4>()
        .and_then(|(len, rest)| rest.split_at_checked(u32::from_le_bytes(*len) as usize))
        .ok_or_else(|| anyhow!("truncated message"))?;
    let mut envelope: WsEnvelope = serde_json::from_slice(json).context("invalid message")?;
    if let WsEnvelope::FileTransferChunk { chunk } = &mut envelope {
        chunk.data = data.to_vec();
    }
    Ok(envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FileTransferChunk;

    fn pair(requester_code: &str, responder_code: &str) -> (PairingKeys, PairingKeys) {
        let (requester, first) = Pairing::start_requester(requester_code);
        let (responder, second) = Pairing::start_responder(responder_code);
        (
            requester.finish(&second).unwrap(),
            responder.finish(&first).unwrap(),
        )
    }

    fn connect(key_a: &PeerKey, key_b: &PeerKey) -> Result<[(Sealer, Opener); 2]> {
        let mut a = Handshake::new(key_a, "a", "b", true)?;
        let mut b = Handshake::new(key_b, "a", "b", false)?;
        b.read(&a.write()?)?;
        a.read(&b.write()?)?;
        Ok([a.into_channel()?, b.into_channel()?])
    }

    #[test]
    fn same_code_gives_the_same_key_and_a_wrong_one_nothing() {
        let (a, b) = pair("482 913", "482913");
        assert_eq!(a.peer, b.peer);
        let sealed = a.requester.seal(&"card").unwrap();
        assert_eq!(b.requester.open::<String>(&sealed).unwrap(), "card");

        let (a, b) = pair("482913", "482914");
        assert_ne!(a.peer, b.peer);
        let sealed = a.requester.seal(&"card").unwrap();
        assert!(b.requester.open::<String>(&sealed).is_err());
    }

    #[test]
    fn every_pairing_and_connection_has_new_keys() {
        assert_ne!(
            pair("111111", "111111").0.peer,
            pair("111111", "111111").0.peer
        );

        let key = pair("1", "1").0.peer;
        let mut frames = Vec::new();
        for _ in 0..2 {
            let [(mut sealer, _), _] = connect(&key, &key).unwrap();
            frames.push(sealer.seal(b"same text").unwrap());
        }
        assert_ne!(frames[0], frames[1]);
    }

    #[test]
    fn only_the_paired_machine_can_connect() {
        let key = pair("1", "1").0.peer;
        let other = pair("1", "1").0.peer;
        assert!(connect(&key, &key).is_ok());
        assert!(connect(&key, &other).is_err());

        // The key alone does not let one machine pose as another.
        let mut a = Handshake::new(&key, "mallory", "b", true).unwrap();
        let mut b = Handshake::new(&key, "a", "b", false).unwrap();
        assert!(b.read(&a.write().unwrap()).is_err());
    }

    #[test]
    fn changed_or_repeated_frames_are_rejected() {
        let key = pair("1", "1").0.peer;
        let [(mut sealer, _), (_, mut opener)] = connect(&key, &key).unwrap();
        let first = sealer.seal(b"\0one").unwrap();
        assert_eq!(opener.open(&first).unwrap().unwrap(), b"one");
        assert!(opener.open(&first).is_err());

        let mut second = sealer.seal(b"\0two").unwrap();
        assert!(!second.windows(3).any(|part| part == b"two"));
        second[0] ^= 1;
        assert!(opener.open(&second).is_err());
    }

    #[test]
    fn small_messages_overtake_large_ones() {
        let key = pair("1", "1").0.peer;
        let [(mut sealer, _), (_, mut opener)] = connect(&key, &key).unwrap();
        let image = vec![9_u8; 200_000];
        let mut large = Outgoing::from_bytes(&image, true);
        let mut small = Outgoing::from_bytes(b"mouse", false);

        let frame = large.next_frame(&mut sealer).unwrap().unwrap();
        assert!(frame.len() <= MAX_FRAME_BYTES);
        assert!(opener.open(&frame).unwrap().is_none());
        let frame = small.next_frame(&mut sealer).unwrap().unwrap();
        assert_eq!(opener.open(&frame).unwrap().unwrap(), b"mouse");
        let mut received = None;
        while let Some(frame) = large.next_frame(&mut sealer).unwrap() {
            received = opener.open(&frame).unwrap();
        }
        assert_eq!(received.unwrap(), image);
    }

    #[test]
    fn file_data_travels_as_raw_bytes() {
        let chunk = FileTransferChunk {
            transfer_id: "t".to_string(),
            source_device_id: "a".to_string(),
            target_device_id: "b".to_string(),
            relative_path: "f".to_string(),
            offset: 7,
            data: (0..=255).collect(),
        };
        let message = encode_envelope(WsEnvelope::FileTransferChunk { chunk }).unwrap();
        let WsEnvelope::FileTransferChunk { chunk } = decode_envelope(&message).unwrap() else {
            panic!("wrong message");
        };
        assert_eq!(chunk.data, (0..=255).collect::<Vec<u8>>());
        assert_eq!(chunk.offset, 7);

        assert!(decode_envelope(&message[..3]).is_err());
        assert!(decode_envelope(&[255, 255, 255, 255, 0]).is_err());
    }
}
