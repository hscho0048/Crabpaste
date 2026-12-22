//! Sending and receiving files, and the list of transfers shown to the user.

use super::file_drag::shorten;
use super::AppRuntime;
use crate::file_transfer::{
    build_outbound_set, display_name, fallback_download_dir, read_file_chunk, IncomingTransfer,
    OutboundSet, FILE_CHUNK_BYTES,
};
use crate::input::mouse_enabled;
use crate::types::{
    FileTransferCancel, FileTransferChunk, FileTransferComplete, FileTransferFile,
    FileTransferProgress, FileTransferResult, FileTransferStart, OperationStatus, ShareSettings,
    TransferActivity, TransferDirection, TransferStatus, WsEnvelope,
};
use crate::util::{now_epoch_ms, now_epoch_s};
use anyhow::{anyhow, bail, Context, Result};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const TRANSFER_ACTIVITY_LIMIT: usize = 20;
/// Data sent but not yet written by the receiver. Everything in flight delays
/// mouse motion on the same connection, so this stays small.
const SEND_WINDOW_BYTES: u64 = 6 * FILE_CHUNK_BYTES as u64;
const PROGRESS_STEP_BYTES: u64 = 2 * FILE_CHUNK_BYTES as u64;
const PROGRESS_NOTIFY_INTERVAL: Duration = Duration::from_millis(150);
/// Longest silence of the receiver before a transfer is given up.
const PEER_SILENCE_TIMEOUT: Duration = Duration::from_secs(60);
const DROP_DIR_LOOKUP_TIMEOUT: Duration = Duration::from_millis(800);

pub(super) struct IncomingSlot {
    source_peer_id: String,
    /// `None` once finished, failed or cancelled while a write was running.
    transfer: Arc<std::sync::Mutex<Option<IncomingTransfer>>>,
    reported_bytes: u64,
    notified_at: Instant,
}

pub(super) struct OutgoingSlot {
    peer_id: String,
    state: watch::Sender<OutgoingState>,
}

#[derive(Debug, Clone, Default)]
struct OutgoingState {
    written_bytes: u64,
    outcome: Option<Outcome>,
}

#[derive(Debug, Clone)]
enum Outcome {
    Completed,
    Failed(String),
    Cancelled,
}

impl AppRuntime {
    /// Newest first.
    pub async fn transfer_activity(&self) -> Vec<TransferActivity> {
        let guard = self.inner.transfers.transfer_activity.lock().await;
        guard.iter().rev().cloned().collect()
    }

    async fn note_transfer(&self, activity: TransferActivity) {
        {
            let mut list = self.inner.transfers.transfer_activity.lock().await;
            list.retain(|existing| existing.id != activity.id);
            list.push_back(activity);
            while list.len() > TRANSFER_ACTIVITY_LIMIT {
                list.pop_front();
            }
        }
        self.notify_changed();
    }

    async fn update_transfer(&self, id: &str, change: impl FnOnce(&mut TransferActivity)) {
        {
            let mut list = self.inner.transfers.transfer_activity.lock().await;
            let Some(activity) = list.iter_mut().find(|activity| activity.id == id) else {
                return;
            };
            change(activity);
        }
        self.notify_changed();
    }

    async fn close_transfer(&self, id: &str, outcome: Outcome) {
        self.update_transfer(id, |activity| {
            let (status, detail) = match outcome {
                Outcome::Completed => {
                    activity.transferred_bytes = activity.total_bytes;
                    (TransferStatus::Completed, None)
                }
                Outcome::Failed(detail) => (TransferStatus::Failed, Some(detail)),
                Outcome::Cancelled => (TransferStatus::Cancelled, None),
            };
            activity.status = status;
            activity.detail = detail;
        })
        .await;
    }

    /// Folder the files of a received transfer are in.
    pub async fn transfer_destination(&self, id: &str) -> Option<PathBuf> {
        self.inner
            .transfers
            .transfer_activity
            .lock()
            .await
            .iter()
            .find(|activity| activity.id == id)
            .and_then(|activity| activity.destination.as_ref().map(PathBuf::from))
    }

    pub async fn cancel_transfer(&self, id: &str) -> Result<OperationStatus> {
        let outgoing_peer = {
            let outgoing = self.inner.transfers.outgoing_file_transfers.lock().await;
            outgoing.get(id).map(|slot| {
                finish_outgoing(slot, Outcome::Cancelled);
                slot.peer_id.clone()
            })
        };
        let (peer_id, source, target) = if let Some(peer_id) = outgoing_peer {
            (peer_id.clone(), self.local_id().await, peer_id)
        } else if let Some(peer_id) = self.discard_incoming(id, None).await {
            self.close_transfer(id, Outcome::Cancelled).await;
            (peer_id.clone(), peer_id, self.local_id().await)
        } else {
            bail!("transfer is already over");
        };
        self.send_transfer_cancel(&peer_id, id, source, target)
            .await;
        Ok(OperationStatus {
            ok: true,
            message: "transfer cancelled".to_string(),
        })
    }

    async fn send_transfer_cancel(&self, peer_id: &str, id: &str, source: String, target: String) {
        let cancel = FileTransferCancel {
            transfer_id: id.to_string(),
            source_device_id: source,
            target_device_id: target,
        };
        let _ = self
            .send_to_peer(peer_id, WsEnvelope::FileTransferCancel { cancel })
            .await;
    }

    pub(super) async fn abort_transfers_with(&self, peer_id: &str) {
        for slot in self
            .inner
            .transfers
            .outgoing_file_transfers
            .lock()
            .await
            .values()
            .filter(|slot| slot.peer_id == peer_id)
        {
            finish_outgoing(slot, Outcome::Failed("connection_lost".to_string()));
        }
        let incoming = self
            .inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .iter()
            .filter(|(_, slot)| slot.source_peer_id == peer_id)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in incoming {
            self.discard_incoming(&id, Some(peer_id)).await;
            self.close_transfer(&id, Outcome::Failed("connection_lost".to_string()))
                .await;
        }
        self.inner
            .transfers
            .file_drop_destinations
            .lock()
            .await
            .remove(peer_id);
    }

    // ---- sending -------------------------------------------------------

    pub(super) async fn send_paths_to_peer(&self, peer_id: &str, paths: Vec<PathBuf>) {
        let id = uuid::Uuid::new_v4().to_string();
        let (state, _) = watch::channel(OutgoingState::default());
        self.inner
            .transfers
            .outgoing_file_transfers
            .lock()
            .await
            .insert(
                id.clone(),
                OutgoingSlot {
                    peer_id: peer_id.to_string(),
                    state: state.clone(),
                },
            );
        self.note_transfer(TransferActivity {
            id: id.clone(),
            at_epoch_ms: now_epoch_ms(),
            direction: TransferDirection::Outgoing,
            peer_name: self.peer_name_for_id(peer_id).await,
            label: paths
                .first()
                .map(|path| display_name(path))
                .unwrap_or_default(),
            items: paths.len(),
            files: paths.len(),
            total_bytes: 0,
            transferred_bytes: 0,
            destination: None,
            status: TransferStatus::Started,
            detail: None,
        })
        .await;

        let result = self.send_paths(&id, peer_id, paths, state.clone()).await;
        self.inner
            .transfers
            .outgoing_file_transfers
            .lock()
            .await
            .remove(&id);
        let reported = state.borrow().outcome.clone();
        let outcome = match (reported, result) {
            (Some(outcome), _) => outcome,
            (None, Ok(())) => Outcome::Completed,
            (None, Err(err)) => {
                tracing::warn!(peer = %peer_id, "failed to send dragged files: {err:#}");
                let local_id = self.local_id().await;
                self.send_transfer_cancel(peer_id, &id, local_id, peer_id.to_string())
                    .await;
                Outcome::Failed(format!("{err:#}"))
            }
        };
        self.close_transfer(&id, outcome).await;
    }

    async fn send_paths(
        &self,
        id: &str,
        peer_id: &str,
        paths: Vec<PathBuf>,
        state: watch::Sender<OutgoingState>,
    ) -> Result<()> {
        let set = tokio::task::spawn_blocking(move || build_outbound_set(&paths))
            .await
            .context("reading the dragged files failed")??;
        if set.is_empty() {
            bail!("nothing_to_send");
        }
        self.update_transfer(id, |activity| {
            activity.files = set.files.len();
            activity.total_bytes = set.total_bytes();
        })
        .await;

        let sender = TransferSender {
            runtime: self,
            id,
            peer_id,
            local_id: self.local_id().await,
            progress: state.subscribe(),
            sent_bytes: 0,
            notified_at: Instant::now(),
        };
        sender.run(set).await
    }

    pub async fn handle_file_transfer_progress(
        &self,
        peer_id: &str,
        progress: FileTransferProgress,
    ) -> Result<()> {
        self.with_outgoing(peer_id, &progress.transfer_id, |slot| {
            slot.state.send_modify(|state| {
                state.written_bytes = state.written_bytes.max(progress.received_bytes);
            });
        })
        .await;
        Ok(())
    }

    pub async fn handle_file_transfer_result(
        &self,
        peer_id: &str,
        result: FileTransferResult,
    ) -> Result<()> {
        let outcome = if result.ok {
            Outcome::Completed
        } else {
            Outcome::Failed(result.detail.unwrap_or_default())
        };
        self.with_outgoing(peer_id, &result.transfer_id, |slot| {
            finish_outgoing(slot, outcome);
        })
        .await;
        Ok(())
    }

    async fn with_outgoing(
        &self,
        peer_id: &str,
        id: &str,
        act: impl FnOnce(&OutgoingSlot),
    ) -> bool {
        let outgoing = self.inner.transfers.outgoing_file_transfers.lock().await;
        match outgoing.get(id).filter(|slot| slot.peer_id == peer_id) {
            Some(slot) => {
                act(slot);
                true
            }
            None => false,
        }
    }

    /// Either side may cancel; the id tells which role we have.
    pub async fn handle_file_transfer_cancel(
        &self,
        peer_id: &str,
        cancel: FileTransferCancel,
    ) -> Result<()> {
        let id = &cancel.transfer_id;
        let was_outgoing = self
            .with_outgoing(peer_id, id, |slot| {
                finish_outgoing(slot, Outcome::Cancelled)
            })
            .await;
        if !was_outgoing && self.discard_incoming(id, Some(peer_id)).await.is_some() {
            self.close_transfer(id, Outcome::Cancelled).await;
        }
        Ok(())
    }

    // ---- receiving -----------------------------------------------------

    pub async fn handle_file_transfer_start(
        &self,
        source_peer_id: &str,
        transfer: FileTransferStart,
    ) -> Result<()> {
        Self::ensure_source(source_peer_id, &transfer.source_device_id)?;
        if !self
            .is_from_trusted_peer(
                source_peer_id,
                &transfer.source_device_id,
                &transfer.target_device_id,
            )
            .await
        {
            return Ok(());
        }
        let id = transfer.transfer_id.clone();
        let total_bytes = transfer
            .files
            .iter()
            .fold(0_u64, |total, file| total.saturating_add(file.size));
        let roots = dragged_items(&transfer);
        self.note_transfer(TransferActivity {
            id: id.clone(),
            at_epoch_ms: now_epoch_ms(),
            direction: TransferDirection::Incoming,
            peer_name: self.peer_name_for_id(source_peer_id).await,
            label: roots.first().map(|root| shorten(root)).unwrap_or_default(),
            items: roots.len(),
            files: transfer.files.len(),
            total_bytes,
            transferred_bytes: 0,
            destination: None,
            status: TransferStatus::Started,
            detail: None,
        })
        .await;

        let settings = self.share_settings().await;
        if let Some(reason) = self
            .file_transfer_receive_block_reason(source_peer_id, &settings)
            .await
        {
            tracing::debug!(peer = %source_peer_id, reason, "refused file transfer");
            self.refuse_transfer(source_peer_id, &id, reason).await;
            return Ok(());
        }

        let destination = self.take_drop_destination(source_peer_id).await;
        let prepared =
            tokio::task::spawn_blocking(move || prepare_incoming(destination, &transfer))
                .await
                .context("preparing the file transfer failed")?;
        let incoming = match prepared {
            Ok(incoming) => incoming,
            Err(err) => {
                self.refuse_transfer(source_peer_id, &id, format!("{err:#}"))
                    .await;
                return Err(err);
            }
        };
        let destination = incoming.destination_dir.display().to_string();
        self.update_transfer(&id, |activity| activity.destination = Some(destination))
            .await;
        self.inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .insert(
                id,
                IncomingSlot {
                    source_peer_id: source_peer_id.to_string(),
                    transfer: Arc::new(std::sync::Mutex::new(Some(incoming))),
                    reported_bytes: 0,
                    notified_at: Instant::now(),
                },
            );
        Ok(())
    }

    async fn take_drop_destination(&self, peer_id: &str) -> PathBuf {
        let pending = self
            .inner
            .transfers
            .file_drop_destinations
            .lock()
            .await
            .remove(peer_id)
            .filter(|pending| pending.expires_at_ms >= now_epoch_ms());
        let found = match pending {
            Some(pending) => tokio::time::timeout(DROP_DIR_LOOKUP_TIMEOUT, pending.lookup)
                .await
                .ok()
                .and_then(Result::ok)
                .flatten(),
            None => None,
        };
        found.unwrap_or_else(fallback_download_dir)
    }

    async fn refuse_transfer(&self, peer_id: &str, id: &str, reason: String) {
        self.close_transfer(id, Outcome::Failed(reason.clone()))
            .await;
        self.send_transfer_result(peer_id, id, false, Some(reason))
            .await;
    }

    async fn send_transfer_result(
        &self,
        peer_id: &str,
        id: &str,
        ok: bool,
        detail: Option<String>,
    ) {
        let result = FileTransferResult {
            transfer_id: id.to_string(),
            source_device_id: peer_id.to_string(),
            target_device_id: self.local_id().await,
            ok,
            detail,
        };
        let _ = self
            .send_to_peer(peer_id, WsEnvelope::FileTransferResult { result })
            .await;
    }

    pub async fn handle_file_transfer_chunk(
        &self,
        source_peer_id: &str,
        chunk: FileTransferChunk,
    ) -> Result<()> {
        Self::ensure_source(source_peer_id, &chunk.source_device_id)?;
        let id = chunk.transfer_id.clone();
        let Some(transfer) = self.incoming_from(source_peer_id, &id).await? else {
            // Cancelled or failed here; the rest is still on its way.
            return Ok(());
        };
        let written = tokio::task::spawn_blocking(move || write_chunk(&transfer, &chunk))
            .await
            .context("writing the file chunk failed")?;
        match written {
            Ok(received_bytes) => {
                self.report_progress(source_peer_id, &id, received_bytes)
                    .await;
                Ok(())
            }
            Err(err) => {
                if self
                    .discard_incoming(&id, Some(source_peer_id))
                    .await
                    .is_some()
                {
                    self.refuse_transfer(source_peer_id, &id, format!("{err:#}"))
                        .await;
                }
                Err(err)
            }
        }
    }

    async fn incoming_from(
        &self,
        peer_id: &str,
        id: &str,
    ) -> Result<Option<Arc<std::sync::Mutex<Option<IncomingTransfer>>>>> {
        let transfers = self.inner.transfers.incoming_file_transfers.lock().await;
        match transfers.get(id) {
            Some(slot) if slot.source_peer_id == peer_id => Ok(Some(slot.transfer.clone())),
            Some(_) => bail!("file transfer belongs to another peer"),
            None => Ok(None),
        }
    }

    async fn report_progress(&self, peer_id: &str, id: &str, received_bytes: u64) {
        let (report, notify) = {
            let mut transfers = self.inner.transfers.incoming_file_transfers.lock().await;
            let Some(slot) = transfers.get_mut(id) else {
                return;
            };
            let report = received_bytes >= slot.reported_bytes + PROGRESS_STEP_BYTES;
            if report {
                slot.reported_bytes = received_bytes;
            }
            let notify = slot.notified_at.elapsed() >= PROGRESS_NOTIFY_INTERVAL;
            if notify {
                slot.notified_at = Instant::now();
            }
            (report, notify)
        };
        if report {
            let progress = FileTransferProgress {
                transfer_id: id.to_string(),
                source_device_id: peer_id.to_string(),
                target_device_id: self.local_id().await,
                received_bytes,
            };
            let _ = self
                .send_to_peer(peer_id, WsEnvelope::FileTransferProgress { progress })
                .await;
        }
        if notify {
            self.update_transfer(id, |activity| activity.transferred_bytes = received_bytes)
                .await;
        }
    }

    pub async fn handle_file_transfer_complete(
        &self,
        source_peer_id: &str,
        complete: FileTransferComplete,
    ) -> Result<()> {
        Self::ensure_source(source_peer_id, &complete.source_device_id)?;
        let id = complete.transfer_id;
        let Some(transfer) = self.incoming_from(source_peer_id, &id).await? else {
            return Ok(());
        };
        self.inner
            .transfers
            .incoming_file_transfers
            .lock()
            .await
            .remove(&id);
        let finished = tokio::task::spawn_blocking(move || {
            take_transfer(&transfer)
                .ok_or_else(|| anyhow!("transfer is already over"))
                .and_then(IncomingTransfer::finish)
        })
        .await
        .context("finishing the file transfer failed")?;
        match finished {
            Ok(saved) => {
                tracing::info!(peer = %source_peer_id, items = saved.len(), "received files");
                self.close_transfer(&id, Outcome::Completed).await;
                self.send_transfer_result(source_peer_id, &id, true, None)
                    .await;
                Ok(())
            }
            Err(err) => {
                self.refuse_transfer(source_peer_id, &id, format!("{err:#}"))
                    .await;
                Err(err)
            }
        }
    }

    /// Drops a transfer and its partial files; returns the peer that was
    /// sending it.
    async fn discard_incoming(&self, id: &str, from: Option<&str>) -> Option<String> {
        let slot = {
            let mut transfers = self.inner.transfers.incoming_file_transfers.lock().await;
            let matches = transfers
                .get(id)
                .is_some_and(|slot| from.is_none_or(|peer_id| slot.source_peer_id == peer_id));
            matches.then(|| transfers.remove(id)).flatten()
        }?;
        let transfer = slot.transfer;
        // Dropping it deletes the partial files.
        let _ = tokio::task::spawn_blocking(move || drop(take_transfer(&transfer))).await;
        Some(slot.source_peer_id)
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
        // Files are only ever accepted right after they were dropped here by
        // the user's own hand; no peer can push files on its own.
        let mut grants = self.inner.transfers.recent_drop_grants.lock().await;
        match grants.remove(peer_id) {
            Some(expires_at_ms) if expires_at_ms >= now_epoch_ms() => None,
            _ => Some("no_recent_drop".to_string()),
        }
    }
}

/// Names of the items the peer dragged, without what is inside folders.
fn dragged_items(start: &FileTransferStart) -> Vec<&str> {
    let mut items: Vec<&str> = Vec::new();
    let paths = start.files.iter().map(|file| file.relative_path.as_str());
    let paths = paths.chain(start.empty_directories.iter().map(String::as_str));
    for path in paths {
        let item = path.split('/').next().unwrap_or(path);
        // Everything below one folder is listed together.
        if items.last() != Some(&item) {
            items.push(item);
        }
    }
    items.sort_unstable();
    items.dedup();
    items
}

fn finish_outgoing(slot: &OutgoingSlot, outcome: Outcome) {
    slot.state.send_modify(|state| {
        state.outcome.get_or_insert(outcome);
    });
}

fn take_transfer(
    transfer: &std::sync::Mutex<Option<IncomingTransfer>>,
) -> Option<IncomingTransfer> {
    transfer
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

fn prepare_incoming(destination: PathBuf, start: &FileTransferStart) -> Result<IncomingTransfer> {
    let prepare = |directory: PathBuf| {
        IncomingTransfer::prepare(
            &start.transfer_id,
            directory,
            &start.files,
            &start.empty_directories,
        )
    };
    let fallback = fallback_download_dir();
    prepare(destination.clone()).or_else(|err| {
        // Protected folders and full or removed drives.
        if destination == fallback {
            Err(err)
        } else {
            tracing::debug!("drop folder is not writable, using Downloads: {err:#}");
            prepare(fallback)
        }
    })
}

fn write_chunk(
    transfer: &std::sync::Mutex<Option<IncomingTransfer>>,
    chunk: &FileTransferChunk,
) -> Result<u64> {
    let mut transfer = transfer.lock().unwrap_or_else(PoisonError::into_inner);
    let transfer = transfer
        .as_mut()
        .ok_or_else(|| anyhow!("transfer is already over"))?;
    transfer.append_chunk(&chunk.relative_path, chunk.offset, &chunk.data)?;
    Ok(transfer.received_bytes)
}

struct TransferSender<'a> {
    runtime: &'a AppRuntime,
    id: &'a str,
    peer_id: &'a str,
    local_id: String,
    progress: watch::Receiver<OutgoingState>,
    sent_bytes: u64,
    notified_at: Instant,
}

impl TransferSender<'_> {
    async fn run(mut self, set: OutboundSet) -> Result<()> {
        let transfer = FileTransferStart {
            transfer_id: self.id.to_string(),
            source_device_id: self.local_id.clone(),
            target_device_id: self.peer_id.to_string(),
            created_at_epoch_s: now_epoch_s(),
            files: set
                .files
                .iter()
                .map(|file| FileTransferFile {
                    relative_path: file.relative_path.clone(),
                    size: file.size,
                })
                .collect(),
            empty_directories: set.empty_directories,
        };
        self.send(WsEnvelope::FileTransferStart { transfer })
            .await?;
        for file in &set.files {
            self.send_file(&file.source_path, &file.relative_path, file.size)
                .await?;
        }
        let complete = FileTransferComplete {
            transfer_id: self.id.to_string(),
            source_device_id: self.local_id.clone(),
            target_device_id: self.peer_id.to_string(),
        };
        self.send(WsEnvelope::FileTransferComplete { complete })
            .await?;
        self.wait_until(|state| state.outcome.is_some()).await
    }

    async fn send_file(
        &mut self,
        source: &std::path::Path,
        wire_path: &str,
        size: u64,
    ) -> Result<()> {
        if size == 0 {
            return Ok(());
        }
        let path = source.to_path_buf();
        let mut input = tokio::task::spawn_blocking(move || std::fs::File::open(path))
            .await
            .context("opening the file failed")?
            .with_context(|| format!("failed to open {}", source.display()))?;
        let mut buffer = vec![0_u8; FILE_CHUNK_BYTES];
        let mut offset = 0_u64;
        while offset < size {
            let wanted = usize::try_from(size - offset)
                .map_or(FILE_CHUNK_BYTES, |left| left.min(FILE_CHUNK_BYTES));
            let (returned_input, returned_buffer, read) = tokio::task::spawn_blocking(move || {
                let read = read_file_chunk(&mut input, &mut buffer[..wanted]);
                (input, buffer, read)
            })
            .await
            .context("reading the file failed")?;
            input = returned_input;
            buffer = returned_buffer;
            if read? < wanted {
                bail!("file_changed");
            }
            let chunk = FileTransferChunk {
                transfer_id: self.id.to_string(),
                source_device_id: self.local_id.clone(),
                target_device_id: self.peer_id.to_string(),
                relative_path: wire_path.to_string(),
                offset,
                data: buffer[..wanted].to_vec(),
            };
            let limit = (self.sent_bytes + wanted as u64).saturating_sub(SEND_WINDOW_BYTES);
            self.wait_until(|state| state.outcome.is_some() || state.written_bytes >= limit)
                .await?;
            self.send(WsEnvelope::FileTransferChunk { chunk }).await?;
            offset += wanted as u64;
            self.sent_bytes += wanted as u64;
            self.show_progress().await;
        }
        Ok(())
    }

    async fn send(&self, envelope: WsEnvelope) -> Result<()> {
        if self.progress.borrow().outcome.is_some() {
            bail!("transfer is already over");
        }
        self.runtime.send_bulk_to_peer(self.peer_id, envelope).await
    }

    async fn wait_until(&mut self, ready: impl Fn(&OutgoingState) -> bool) -> Result<()> {
        loop {
            {
                let state = self.progress.borrow_and_update();
                if ready(&state) {
                    return Ok(());
                }
            }
            // Any sign of life restarts the clock: big files on slow disks
            // take long, but not without progress.
            match tokio::time::timeout(PEER_SILENCE_TIMEOUT, self.progress.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => bail!("transfer is already over"),
                Err(_) => bail!("peer_not_responding"),
            }
        }
    }

    async fn show_progress(&mut self) {
        if self.notified_at.elapsed() < PROGRESS_NOTIFY_INTERVAL {
            return;
        }
        self.notified_at = Instant::now();
        let done = self.progress.borrow().written_bytes;
        self.runtime
            .update_transfer(self.id, |activity| activity.transferred_bytes = done)
            .await;
    }
}
