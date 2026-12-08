//! File transfer protocol handlers and the transfer activity log.

use super::{validate_peer_envelope, AppRuntime};
use crate::file_transfer::{self, OutboundFile};
use crate::input::mouse_enabled;
use crate::types::{
    FileTransferChunk, FileTransferComplete, FileTransferFile, FileTransferStart, ShareSettings,
    TransferActivity, TransferDirection, TransferStatus, WsEnvelope,
};
use crate::util::{now_epoch_ms, now_epoch_s};
use anyhow::{anyhow, bail, Context, Result};
use base64::prelude::*;
use std::sync::{Arc, PoisonError};

const TRANSFER_ACTIVITY_LIMIT: usize = 20;

pub(super) type SharedIncoming = Arc<std::sync::Mutex<file_transfer::IncomingTransfer>>;

/// A receiving transfer. The sender id sits beside the shared state so async
/// code can match a peer without taking the blocking file mutex.
pub(super) struct IncomingSlot {
    pub(super) source_peer_id: String,
    pub(super) transfer: SharedIncoming,
}

/// Takes the transfer out even while another clone (a chunk task still
/// finishing) holds the Arc, so its `.part` files never leak.
fn take_incoming(shared: SharedIncoming) -> file_transfer::IncomingTransfer {
    match Arc::try_unwrap(shared) {
        Ok(mutex) => mutex.into_inner().unwrap_or_else(PoisonError::into_inner),
        Err(shared) => {
            let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *guard)
        }
    }
}

/// Deletes the `.part` files of abandoned transfers; returns how many files
/// they held.
pub(super) async fn discard_incoming(transfers: Vec<SharedIncoming>) -> usize {
    if transfers.is_empty() {
        return 0;
    }
    tokio::task::spawn_blocking(move || {
        transfers
            .into_iter()
            .map(|shared| {
                let transfer = take_incoming(shared);
                let files = transfer.files.len();
                file_transfer::cleanup_transfer(transfer);
                files
            })
            .sum()
    })
    .await
    .unwrap_or_else(|err| {
        tracing::warn!("transfer cleanup task failed: {err}");
        0
    })
}

impl AppRuntime {
    pub async fn transfer_activity(&self) -> Vec<TransferActivity> {
        let guard = self.inner.transfers.transfer_activity.lock().await;
        guard.iter().rev().cloned().collect()
    }

    pub(super) async fn record_transfer_activity(
        &self,
        direction: TransferDirection,
        peer_id: &str,
        files: usize,
        total_bytes: u64,
        status: TransferStatus,
        detail: Option<String>,
    ) {
        let peer_name = self.peer_name_for_id(peer_id).await;
        let mut guard = self.inner.transfers.transfer_activity.lock().await;
        guard.push_back(TransferActivity {
            at_epoch_ms: now_epoch_ms(),
            direction,
            peer_name,
            files,
            total_bytes,
            status,
            detail,
        });
        while guard.len() > TRANSFER_ACTIVITY_LIMIT {
            guard.pop_front();
        }
    }

    pub(super) async fn send_file_transfer_to_peer(
        &self,
        peer_id: &str,
        files: Vec<OutboundFile>,
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let total_bytes = files.iter().map(|file| file.size).sum::<u64>();
        let file_count = files.len();
        self.record_transfer_activity(
            TransferDirection::Outgoing,
            peer_id,
            file_count,
            total_bytes,
            TransferStatus::Started,
            None,
        )
        .await;
        let result = self.send_file_transfer_to_peer_inner(peer_id, files).await;
        let (status, detail) = match &result {
            Ok(()) => (TransferStatus::Completed, None),
            Err(err) => (TransferStatus::Failed, Some(format!("{err:#}"))),
        };
        self.record_transfer_activity(
            TransferDirection::Outgoing,
            peer_id,
            file_count,
            total_bytes,
            status,
            detail,
        )
        .await;
        result
    }

    pub(super) async fn send_file_transfer_to_peer_inner(
        &self,
        peer_id: &str,
        files: Vec<OutboundFile>,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        let transfer_id = uuid::Uuid::new_v4().to_string();
        let start = FileTransferStart {
            transfer_id: transfer_id.clone(),
            source_device_id: local_id.clone(),
            target_device_id: peer_id.to_string(),
            created_at_epoch_s: now_epoch_s(),
            files: files
                .iter()
                .map(|file| FileTransferFile {
                    relative_path: file.relative_path.clone(),
                    size: file.size,
                })
                .collect(),
        };
        self.send_to_peer(peer_id, WsEnvelope::FileTransferStart { transfer: start })
            .await?;

        for file in files {
            let source_path = file.source_path.clone();
            let mut input = tokio::task::spawn_blocking(move || std::fs::File::open(&source_path))
                .await
                .unwrap_or_else(|err| Err(std::io::Error::other(err.to_string())))
                .with_context(|| format!("failed to open {}", file.source_path.display()))?;
            let mut offset = 0_u64;
            let mut buffer = vec![0_u8; file_transfer::FILE_CHUNK_BYTES];
            loop {
                let (returned_input, returned_buffer, read_result) =
                    tokio::task::spawn_blocking(move || {
                        let res = file_transfer::read_file_chunk(&mut input, &mut buffer);
                        (input, buffer, res)
                    })
                    .await
                    .map_err(|err| anyhow!("read_file_chunk task failed: {err}"))?;
                input = returned_input;
                buffer = returned_buffer;
                let read = read_result?;
                if read == 0 {
                    break;
                }
                let chunk = FileTransferChunk {
                    transfer_id: transfer_id.clone(),
                    source_device_id: local_id.clone(),
                    target_device_id: peer_id.to_string(),
                    relative_path: file.relative_path.clone(),
                    offset,
                    data_base64: BASE64_STANDARD.encode(&buffer[..read]),
                };
                self.send_to_peer(peer_id, WsEnvelope::FileTransferChunk { chunk })
                    .await?;
                offset = offset.saturating_add(read as u64);
            }
        }

        let complete = FileTransferComplete {
            transfer_id,
            source_device_id: local_id,
            target_device_id: peer_id.to_string(),
        };
        self.send_to_peer(peer_id, WsEnvelope::FileTransferComplete { complete })
            .await?;
        Ok(())
    }

    pub async fn handle_file_transfer_start(
        &self,
        source_peer_id: &str,
        transfer: FileTransferStart,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if transfer.source_device_id != source_peer_id {
            bail!("file transfer source does not match websocket peer");
        }
        if !validate_peer_envelope(
            source_peer_id,
            &transfer.source_device_id,
            &transfer.target_device_id,
            &local_id,
        ) {
            return Ok(());
        }
        let settings = self.share_settings().await;
        if let Some(reason) = self
            .file_transfer_receive_block_reason(source_peer_id, &settings)
            .await
        {
            tracing::debug!(peer = %source_peer_id, reason, "ignored file transfer start");
            // Surface the rejection in the activity feed so a blocked drop is
            // diagnosable instead of a silent no-op.
            let total_bytes = transfer.files.iter().map(|file| file.size).sum::<u64>();
            self.record_transfer_activity(
                TransferDirection::Incoming,
                source_peer_id,
                transfer.files.len(),
                total_bytes,
                TransferStatus::Failed,
                Some(reason),
            )
            .await;
            return Ok(());
        }

        let destination_dir = match self
            .take_pending_file_drop_destination(source_peer_id)
            .await
        {
            Some(directory) => directory,
            None => {
                let shell_drop = self.inner.shell_drop.clone();
                tokio::task::spawn_blocking(move || shell_drop.current_explorer_drop_dir())
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_else(file_transfer::fallback_download_dir)
            }
        };
        let transfer_id = transfer.transfer_id.clone();
        let total_bytes = transfer.files.iter().map(|file| file.size).sum::<u64>();
        let peer_for_prepare = source_peer_id.to_string();
        let id_for_prepare = transfer_id.clone();
        let files_for_prepare = transfer.files.clone();
        let incoming = match tokio::task::spawn_blocking(move || {
            file_transfer::prepare_incoming_transfer(
                peer_for_prepare,
                &id_for_prepare,
                destination_dir,
                &files_for_prepare,
            )
        })
        .await
        .unwrap_or_else(|err| Err(anyhow!("prepare_incoming_transfer panicked: {err}")))
        {
            Ok(incoming) => incoming,
            Err(err) => {
                self.record_transfer_activity(
                    TransferDirection::Incoming,
                    source_peer_id,
                    transfer.files.len(),
                    total_bytes,
                    TransferStatus::Failed,
                    Some(format!("{err:#}")),
                )
                .await;
                return Err(err);
            }
        };
        self.record_transfer_activity(
            TransferDirection::Incoming,
            source_peer_id,
            transfer.files.len(),
            total_bytes,
            TransferStatus::Started,
            Some(incoming.destination_dir.display().to_string()),
        )
        .await;
        let previous = self
            .inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .insert(
                transfer_id,
                IncomingSlot {
                    source_peer_id: source_peer_id.to_string(),
                    transfer: Arc::new(std::sync::Mutex::new(incoming)),
                },
            );
        if let Some(previous) = previous {
            discard_incoming(vec![previous.transfer]).await;
        }
        Ok(())
    }

    pub async fn handle_file_transfer_chunk(
        &self,
        source_peer_id: &str,
        chunk: FileTransferChunk,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if chunk.source_device_id != source_peer_id {
            bail!("file transfer chunk source does not match websocket peer");
        }
        if !validate_peer_envelope(
            source_peer_id,
            &chunk.source_device_id,
            &chunk.target_device_id,
            &local_id,
        ) {
            return Ok(());
        }

        // Bound memory before decoding: a hostile peer must not make us
        // allocate more than one chunk's worth of data.
        if chunk.data_base64.len() > file_transfer::MAX_ENCODED_CHUNK_LEN {
            bail!("file transfer chunk exceeds the maximum encoded size");
        }
        let data = BASE64_STANDARD
            .decode(chunk.data_base64.as_bytes())
            .context("invalid file transfer chunk base64")?;
        let transfer = {
            let transfers = self.inner.transfers.incoming_file_transfers.lock().await;
            match transfers.get(&chunk.transfer_id) {
                Some(slot) if slot.source_peer_id == source_peer_id => slot.transfer.clone(),
                Some(_) => bail!("file transfer chunk peer mismatch"),
                None => return Ok(()),
            }
        };
        let rel_path = chunk.relative_path.clone();
        let offset = chunk.offset;
        // The clone moves into the task and is gone when it returns, so a
        // failure below can unwrap the transfer without waiting on it.
        let result = tokio::task::spawn_blocking(move || {
            let mut transfer = transfer
                .lock()
                .map_err(|_| anyhow!("file transfer state is poisoned"))?;
            match transfer.files.get_mut(&rel_path) {
                Some(file) => file_transfer::append_chunk(file, offset, &data),
                None => Err(anyhow!("file transfer chunk references an unknown file")),
            }
        })
        .await
        .unwrap_or_else(|err| Err(anyhow!("append_chunk task failed: {err}")));
        if result.is_err() {
            let removed = self
                .inner
                .transfers
                .incoming_file_transfers
                .lock()
                .await
                .remove(&chunk.transfer_id);
            if let Some(slot) = removed {
                let files = discard_incoming(vec![slot.transfer]).await;
                let detail = result
                    .as_ref()
                    .err()
                    .map(|err| format!("{err:#}"))
                    .unwrap_or_default();
                self.record_transfer_activity(
                    TransferDirection::Incoming,
                    source_peer_id,
                    files,
                    0,
                    TransferStatus::Failed,
                    Some(detail),
                )
                .await;
            }
        }
        result
    }

    pub async fn handle_file_transfer_complete(
        &self,
        source_peer_id: &str,
        complete: FileTransferComplete,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if complete.source_device_id != source_peer_id {
            bail!("file transfer completion source does not match websocket peer");
        }
        if !validate_peer_envelope(
            source_peer_id,
            &complete.source_device_id,
            &complete.target_device_id,
            &local_id,
        ) {
            return Ok(());
        }

        let slot = {
            let mut transfers = self.inner.transfers.incoming_file_transfers.lock().await;
            match transfers.get(&complete.transfer_id) {
                // Only the sender may finish (or, by finishing, tear down) it.
                Some(slot) if slot.source_peer_id != source_peer_id => {
                    bail!("file transfer completion peer mismatch")
                }
                Some(_) => transfers.remove(&complete.transfer_id),
                None => None,
            }
        };
        let Some(slot) = slot else {
            return Ok(());
        };
        let (destination, file_count, total_bytes, finish_result) =
            tokio::task::spawn_blocking(move || {
                let transfer = take_incoming(slot.transfer);
                let destination = transfer.destination_dir.clone();
                let file_count = transfer.files.len();
                let total_bytes = transfer
                    .files
                    .values()
                    .map(|file| file.expected_size)
                    .sum::<u64>();
                let res = file_transfer::finish_transfer(transfer);
                (destination, file_count, total_bytes, res)
            })
            .await
            .unwrap_or_else(|err| {
                (
                    std::path::PathBuf::new(),
                    0,
                    0,
                    Err(anyhow!("finish_transfer task panicked: {err}")),
                )
            });
        match finish_result {
            Ok(saved) => {
                tracing::info!(
                    peer = %source_peer_id,
                    files = saved.len(),
                    destination = %destination.display(),
                    "received dragged files"
                );
                self.record_transfer_activity(
                    TransferDirection::Incoming,
                    source_peer_id,
                    saved.len(),
                    total_bytes,
                    TransferStatus::Completed,
                    Some(destination.display().to_string()),
                )
                .await;
                Ok(())
            }
            Err(err) => {
                self.record_transfer_activity(
                    TransferDirection::Incoming,
                    source_peer_id,
                    file_count,
                    total_bytes,
                    TransferStatus::Failed,
                    Some(format!("{err:#}")),
                )
                .await;
                Err(err)
            }
        }
    }

    pub(super) async fn file_transfer_receive_block_reason(
        &self,
        peer_id: &str,
        settings: &ShareSettings,
    ) -> Option<String> {
        if settings.pause_all {
            return Some("pause_all".to_string());
        }
        if !mouse_enabled(settings) {
            return Some("mouse_receive_disabled".to_string());
        }
        if self.current_remote_client().await.is_some() {
            return Some("local_is_controlling_remote".to_string());
        }
        // A verified recent drop keeps the transfer acceptable for a short
        // window even after the sender's cursor returned home (its Explorer
        // selection query can delay FileTransferStart by seconds). A peer
        // that never dropped during an active handoff still cannot start a
        // transfer.
        if !self.has_incoming_control_boundary(peer_id).await
            && !self.has_recent_drop_grant(peer_id).await
        {
            return Some("no_active_control_handoff".to_string());
        }
        None
    }

    async fn has_recent_drop_grant(&self, peer_id: &str) -> bool {
        let mut grants = self.inner.transfers.recent_drop_grants.lock().await;
        let now = now_epoch_ms();
        grants.retain(|_, expires_at_ms| *expires_at_ms >= now);
        grants.contains_key(peer_id)
    }
}
