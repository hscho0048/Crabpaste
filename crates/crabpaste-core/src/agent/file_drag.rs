//! Explorer drag gesture tracking and drop-destination capture.

use super::AppRuntime;
use crate::file_transfer::{self, OutboundFile};
use crate::types::{TransferDirection, TransferStatus};
use crate::util::now_epoch_ms;
use anyhow::{anyhow, Result};
use std::path::PathBuf;

pub(super) const FILE_DRAG_MIN_DISTANCE_PX: u32 = 8;
const FILE_DROP_DESTINATION_TTL_MS: u64 = 5_000;

#[derive(Default)]
pub(super) struct FileDragState {
    pub(super) left_button_down: bool,
    pub(super) drag_distance_px: u32,
    pub(super) query_in_flight: bool,
    pub(super) gesture_id: u64,
    pub(super) target_peer_id: Option<String>,
    pub(super) finish_requested_peer_id: Option<String>,
    pub(super) files: Vec<OutboundFile>,
}

pub(super) struct PendingDropDestination {
    pub(super) directory: PathBuf,
    pub(super) expires_at_ms: u64,
}

impl AppRuntime {
    /// Records a short-lived drop grant for `peer_id` — but only while that
    /// peer actually holds incoming mouse control here, so a grant can only
    /// ever originate from a verified drop, never from arbitrary network
    /// input. Returns whether the grant was recorded.
    pub(super) async fn grant_recent_drop(&self, peer_id: &str) -> bool {
        if !self.has_incoming_control_boundary(peer_id).await {
            return false;
        }
        self.inner.transfers.recent_drop_grants.lock().await.insert(
            peer_id.to_string(),
            now_epoch_ms().saturating_add(FILE_DROP_DESTINATION_TTL_MS),
        );
        true
    }

    pub(super) async fn capture_incoming_file_drop_destination(&self, source_peer_id: &str) {
        // The grant keeps a FileTransferStart acceptable for a short window
        // even if the sender's cursor returns home before its slow Explorer
        // selection query resolves; it doubles as the active-handoff check.
        if !self.grant_recent_drop(source_peer_id).await {
            return;
        }
        // Sample what sits under the cursor NOW (cheap Win32) — the cursor
        // keeps moving after the drop, so a late sample resolves the wrong
        // window. Only the slow folder resolution runs detached.
        let Some(target) = self.inner.shell_drop.sample_drop_target() else {
            return;
        };
        let runtime = self.clone();
        let shell_drop = self.inner.shell_drop.clone();
        let source_peer_id = source_peer_id.to_string();
        tokio::spawn(async move {
            let directory =
                tokio::task::spawn_blocking(move || shell_drop.resolve_drop_dir(target))
                    .await
                    .ok()
                    .flatten();
            let Some(directory) = directory else {
                return;
            };
            runtime
                .inner
                .transfers
                .file_drop_destinations
                .lock()
                .await
                .insert(
                    source_peer_id,
                    PendingDropDestination {
                        directory,
                        expires_at_ms: now_epoch_ms().saturating_add(FILE_DROP_DESTINATION_TTL_MS),
                    },
                );
        });
    }

    pub(super) async fn take_pending_file_drop_destination(
        &self,
        source_peer_id: &str,
    ) -> Option<PathBuf> {
        let pending = self
            .inner
            .transfers
            .file_drop_destinations
            .lock()
            .await
            .remove(source_peer_id)?;
        (pending.expires_at_ms >= now_epoch_ms()).then_some(pending.directory)
    }

    pub(super) async fn start_file_drag_gesture(&self) {
        let mut state = self.inner.transfers.file_drag_state.lock().await;
        // New generation: any in-flight query from a prior gesture becomes
        // stale and its late result will be discarded.
        state.gesture_id = state.gesture_id.wrapping_add(1);
        state.left_button_down = true;
        state.drag_distance_px = 0;
        state.query_in_flight = false;
        state.target_peer_id = None;
        state.finish_requested_peer_id = None;
        state.files.clear();
    }

    pub(super) async fn clear_file_drag_gesture(&self) {
        let mut state = self.inner.transfers.file_drag_state.lock().await;
        // Note: gesture_id is intentionally left untouched so an in-flight
        // query for the current gesture still matches and is handled (rather
        // than a fresh gesture racing the same id).
        state.left_button_down = false;
        state.drag_distance_px = 0;
        state.query_in_flight = false;
        state.target_peer_id = None;
        state.finish_requested_peer_id = None;
        state.files.clear();
    }

    pub(super) async fn track_file_drag_motion(&self, dx: i32, dy: i32) {
        let mut state = self.inner.transfers.file_drag_state.lock().await;
        if !state.left_button_down {
            return;
        }
        let distance = dx.unsigned_abs().saturating_add(dy.unsigned_abs());
        state.drag_distance_px = state.drag_distance_px.saturating_add(distance);
    }

    /// Synchronously reserves a selection query for `target_peer_id`: latches
    /// the target and marks the query in flight, returning the gesture id the
    /// spawned query must carry so a stale result can be recognised. Returns
    /// `None` if this gesture is not eligible for a query right now.
    pub(super) async fn begin_file_drag_candidate(&self, target_peer_id: &str) -> Option<u64> {
        let mut state = self.inner.transfers.file_drag_state.lock().await;
        if !file_drag_ready_for_candidate(&state) || state.query_in_flight {
            return None;
        }
        state.query_in_flight = true;
        // Latch the target now, not at completion: mouse-up may arrive before
        // the slow query returns, and finish must know which peer to send to.
        state.target_peer_id = Some(target_peer_id.to_string());
        Some(state.gesture_id)
    }

    pub(super) async fn capture_file_drag_candidate(&self, target_peer_id: &str) {
        let Some(gesture_id) = self.begin_file_drag_candidate(target_peer_id).await else {
            return;
        };

        // The Explorer selection query shells out to PowerShell (hundreds of
        // ms). Run it off the input pipeline so the boundary crossing stays
        // smooth; the result lands before — or is awaited by — the drop.
        let runtime = self.clone();
        let shell_drop = self.inner.shell_drop.clone();
        let target_peer_id = target_peer_id.to_string();
        tokio::spawn(async move {
            let files = tokio::task::spawn_blocking(move || {
                shell_drop
                    .selected_explorer_files()
                    .and_then(file_transfer::build_outbound_files)
            })
            .await
            .unwrap_or_else(|err| Err(anyhow!("drag selection task failed: {err}")));
            runtime
                .complete_file_drag_candidate(gesture_id, target_peer_id, files)
                .await;
        });
    }

    /// Applies a selection query result. Late results from a superseded
    /// gesture are ignored. If the drop was already released for this target
    /// (FinishPending), the transfer is sent here; otherwise the resolved
    /// files wait for the imminent mouse-up.
    pub(super) async fn complete_file_drag_candidate(
        &self,
        gesture_id: u64,
        target_peer_id: String,
        result: Result<Vec<OutboundFile>>,
    ) {
        let (to_send, failed_detail) = {
            let mut state = self.inner.transfers.file_drag_state.lock().await;
            if state.gesture_id != gesture_id {
                // Stale result from a drag that has already been superseded:
                // ignore entirely so it cannot corrupt the current gesture.
                return;
            }
            state.query_in_flight = false;
            let finish_matches =
                state.finish_requested_peer_id.as_deref() == Some(target_peer_id.as_str());
            match result {
                Ok(files) if !files.is_empty() => {
                    if finish_matches {
                        // Mouse-up already happened: hand off and send below.
                        state.finish_requested_peer_id = None;
                        state.target_peer_id = None;
                        (Some(files), None)
                    } else {
                        // Drop not released yet: park the files for finish.
                        state.target_peer_id = Some(target_peer_id.clone());
                        state.files = files;
                        (None, None)
                    }
                }
                Ok(_) => {
                    let detail = if finish_matches {
                        // Empty selection with a pending finish: the user
                        // dropped something that could not be read — surface
                        // it in the activity feed instead of a silent no-op.
                        state.finish_requested_peer_id = None;
                        state.target_peer_id = None;
                        state.files.clear();
                        Some("explorer selection empty".to_string())
                    } else {
                        None
                    };
                    (None, detail)
                }
                Err(err) => {
                    tracing::debug!("failed to prepare dragged files: {err:#}");
                    let detail = if finish_matches {
                        state.finish_requested_peer_id = None;
                        state.target_peer_id = None;
                        state.files.clear();
                        Some(format!("{err:#}"))
                    } else {
                        None
                    };
                    (None, detail)
                }
            }
        };

        if let Some(detail) = failed_detail {
            // Recorded outside the drag-state lock.
            self.record_transfer_activity(
                TransferDirection::Outgoing,
                &target_peer_id,
                0,
                0,
                TransferStatus::Failed,
                Some(detail),
            )
            .await;
            return;
        }
        if let Some(files) = to_send {
            self.spawn_file_drag_send(target_peer_id, files);
        }
    }

    pub(super) async fn finish_file_drag_gesture(&self, peer_id: &str) {
        let files = {
            let mut state = self.inner.transfers.file_drag_state.lock().await;
            state.left_button_down = false;

            if state.target_peer_id.as_deref() == Some(peer_id) && !state.files.is_empty() {
                // Selection already resolved for this peer: take and send.
                state.target_peer_id = None;
                state.finish_requested_peer_id = None;
                std::mem::take(&mut state.files)
            } else if state.query_in_flight && state.target_peer_id.as_deref() == Some(peer_id) {
                // Selection query still resolving: remember the release so the
                // query's completion sends the transfer (FinishPending). Do
                // NOT clear — that would drop the in-flight query's target.
                state.finish_requested_peer_id = Some(peer_id.to_string());
                return;
            } else {
                // No pending query and no files: nothing was dragged.
                state.target_peer_id = None;
                state.finish_requested_peer_id = None;
                state.files.clear();
                return;
            }
        };

        self.spawn_file_drag_send(peer_id.to_string(), files);
    }

    /// Spawns the streaming send so the input hot path is never blocked by
    /// per-file network I/O.
    fn spawn_file_drag_send(&self, peer_id: String, files: Vec<OutboundFile>) {
        let runtime = self.clone();
        tokio::spawn(async move {
            runtime.deliver_dragged_files(&peer_id, files).await;
        });
    }

    /// Awaitable send seam (spawned in production, driven directly in tests).
    pub(super) async fn deliver_dragged_files(&self, peer_id: &str, files: Vec<OutboundFile>) {
        if let Err(err) = self.send_file_transfer_to_peer(peer_id, files).await {
            tracing::warn!(peer = %peer_id, "failed to send dragged files: {err:#}");
        }
    }
}

pub(super) fn file_drag_ready_for_candidate(state: &FileDragState) -> bool {
    state.left_button_down
        && state.files.is_empty()
        && state.drag_distance_px >= FILE_DRAG_MIN_DISTANCE_PX
}
