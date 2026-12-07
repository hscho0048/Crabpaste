//! File transfer protocol handlers and the transfer activity log.

use super::*;

impl AppRuntime {
    pub async fn transfer_activity(&self) -> Vec<TransferActivity> {
        let guard = self.inner.transfer_activity.lock().await;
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
        let mut guard = self.inner.transfer_activity.lock().await;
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

        let mut buffer = vec![0_u8; file_transfer::FILE_CHUNK_BYTES];
        for file in files {
            let mut input = std::fs::File::open(&file.source_path)
                .with_context(|| format!("failed to open {}", file.source_path.display()))?;
            let mut offset = 0_u64;
            loop {
                let read = file_transfer::read_file_chunk(&mut input, &mut buffer)?;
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
        if transfer.source_device_id != source_peer_id {
            bail!("file transfer source does not match websocket peer");
        }
        if transfer.target_device_id != self.local_id().await {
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
            None => tokio::task::spawn_blocking(crate::shell_drop::current_explorer_drop_dir)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(file_transfer::fallback_download_dir),
        };
        let transfer_id = transfer.transfer_id.clone();
        let total_bytes = transfer.files.iter().map(|file| file.size).sum::<u64>();
        let incoming = match file_transfer::prepare_incoming_transfer(
            source_peer_id.to_string(),
            &transfer_id,
            destination_dir,
            &transfer.files,
        ) {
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
            .incoming_file_transfers
            .lock()
            .await
            .insert(transfer_id, incoming);
        if let Some(previous) = previous {
            file_transfer::cleanup_transfer(previous);
        }
        Ok(())
    }

    pub async fn handle_file_transfer_chunk(
        &self,
        source_peer_id: &str,
        chunk: FileTransferChunk,
    ) -> Result<()> {
        if chunk.source_device_id != source_peer_id {
            bail!("file transfer chunk source does not match websocket peer");
        }
        if chunk.target_device_id != self.local_id().await {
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
        let mut transfers = self.inner.incoming_file_transfers.lock().await;
        let Some(transfer) = transfers.get_mut(&chunk.transfer_id) else {
            return Ok(());
        };
        let result = if transfer.source_peer_id != source_peer_id {
            Err(anyhow!("file transfer chunk peer mismatch"))
        } else if let Some(file) = transfer.files.get_mut(&chunk.relative_path) {
            file_transfer::append_chunk(file, chunk.offset, &data)
        } else {
            Err(anyhow!("file transfer chunk references an unknown file"))
        };
        let cleanup = if result.is_err() {
            transfers.remove(&chunk.transfer_id)
        } else {
            None
        };
        drop(transfers);
        if let Some(transfer) = cleanup {
            let files = transfer.files.len();
            file_transfer::cleanup_transfer(transfer);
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
        result
    }

    pub async fn handle_file_transfer_complete(
        &self,
        source_peer_id: &str,
        complete: FileTransferComplete,
    ) -> Result<()> {
        if complete.source_device_id != source_peer_id {
            bail!("file transfer completion source does not match websocket peer");
        }
        if complete.target_device_id != self.local_id().await {
            return Ok(());
        }

        let transfer = self
            .inner
            .incoming_file_transfers
            .lock()
            .await
            .remove(&complete.transfer_id);
        let Some(transfer) = transfer else {
            return Ok(());
        };
        let destination = transfer.destination_dir.clone();
        let file_count = transfer.files.len();
        let total_bytes = transfer
            .files
            .values()
            .map(|file| file.expected_size)
            .sum::<u64>();
        match file_transfer::finish_transfer(transfer) {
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
        if !self
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(peer_id)
            && !self.has_recent_drop_grant(peer_id).await
        {
            return Some("no_active_control_handoff".to_string());
        }
        None
    }

    async fn has_recent_drop_grant(&self, peer_id: &str) -> bool {
        let mut grants = self.inner.recent_drop_grants.lock().await;
        let now = now_epoch_ms();
        grants.retain(|_, expires_at_ms| *expires_at_ms >= now);
        grants.contains_key(peer_id)
    }
}
