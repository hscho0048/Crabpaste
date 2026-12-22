//! Dragging files from one machine to another.
//!
//! Windows cannot continue a drag on another machine, so when the cursor
//! crosses with a drag, the source machine ends it on a window of its own and
//! keeps the file paths. The button stays physically down; releasing it over
//! the other screen sends the files into the folder under the cursor there.

use super::{validate_peer_envelope, AppRuntime};
use crate::file_transfer::display_name;
use crate::shell_drop::DropTarget;
use crate::types::{FileDragOffer, FileDragRelease, MouseButton, WsEnvelope};
use crate::util::now_epoch_ms;
use anyhow::{bail, Result};
use std::path::PathBuf;
use tokio::task::JoinHandle;

const FILE_DROP_DESTINATION_TTL_MS: u64 = 5_000;
const MAX_LABEL_CHARS: usize = 48;

/// Files of this machine that follow the cursor on a peer's screen.
pub(super) struct OutgoingDrag {
    pub(super) target_peer_id: String,
    pub(super) paths: Vec<PathBuf>,
    pub(super) label: String,
}

/// Files of a peer that follow the cursor on this screen.
pub(super) struct IncomingDrag {
    pub(super) source_peer_id: String,
    pub(super) items: usize,
    pub(super) label: String,
}

#[derive(Default)]
pub(super) struct FileDragState {
    pub(super) outgoing: Option<OutgoingDrag>,
    pub(super) incoming: Option<IncomingDrag>,
}

/// Folder lookup started at the moment of the drop.
pub(super) struct PendingDropDestination {
    pub(super) lookup: JoinHandle<Option<PathBuf>>,
    pub(super) expires_at_ms: u64,
}

impl AppRuntime {
    /// The cursor just crossed to `peer_id`: takes along the files being
    /// dragged on this screen, if any.
    pub(super) async fn carry_drag_to(&self, peer_id: &str) {
        if let Some(drag) = self.take_incoming_drag(None).await {
            self.announce_drag_over(&drag.source_peer_id).await;
        }
        if self.inner.shell_drop.is_file_drag_active() {
            self.take_dragged_files_for(peer_id).await;
        }
    }

    /// The same, for a cursor of `peer_id` that goes home with files it
    /// picked up on this screen.
    pub(super) async fn carry_drag_home(&self, peer_id: &str) {
        self.take_incoming_drag(None).await;
        if self.inner.shell_drop.is_file_drag_active() {
            self.take_dragged_files_for(peer_id).await;
            // Taking the files released the button here.
            self.forget_injected_button(peer_id, MouseButton::Left)
                .await;
        }
    }

    async fn take_dragged_files_for(&self, peer_id: &str) {
        let shell_drop = self.inner.shell_drop.clone();
        let paths = tokio::task::spawn_blocking(move || shell_drop.catch_dragged_files())
            .await
            .unwrap_or_default();
        let Some(first) = paths.first() else {
            return;
        };
        let label = display_name(first);
        let items = paths.len();
        tracing::info!(peer = %peer_id, items, "carrying dragged files to another machine");
        self.inner.transfers.file_drag_state.lock().await.outgoing = Some(OutgoingDrag {
            target_peer_id: peer_id.to_string(),
            paths,
            label: label.clone(),
        });
        self.notify_changed();
        let offer = FileDragOffer {
            source_device_id: self.local_id().await,
            target_device_id: peer_id.to_string(),
            items,
            label,
        };
        let _ = self
            .try_send_to_peer(peer_id, WsEnvelope::FileDragOffer { offer })
            .await;
    }

    pub async fn handle_file_drag_offer(&self, peer_id: &str, offer: FileDragOffer) -> Result<()> {
        if !self
            .is_from_trusted_peer(peer_id, &offer.source_device_id, &offer.target_device_id)
            .await
        {
            return Ok(());
        }
        if offer.items == 0 {
            self.forget_drags_with(peer_id).await;
            return Ok(());
        }
        // Only a cursor that is on its way between the two of us can carry
        // something.
        let shares_cursor = self.has_incoming_control_boundary(peer_id).await
            || self.current_remote_client().await.as_deref() == Some(peer_id);
        let drag = shares_cursor.then(|| IncomingDrag {
            source_peer_id: peer_id.to_string(),
            items: offer.items,
            label: shorten(&offer.label),
        });
        self.set_incoming_drag(drag).await;
        Ok(())
    }

    async fn set_incoming_drag(&self, drag: Option<IncomingDrag>) {
        let badge = drag.as_ref().map(|drag| match drag.items {
            1 => drag.label.clone(),
            items => format!("{}  +{}", drag.label, items - 1),
        });
        let previous = std::mem::replace(
            &mut self.inner.transfers.file_drag_state.lock().await.incoming,
            drag,
        );
        if previous.is_some() || badge.is_some() {
            self.inner.input.show_drag_badge(badge.as_deref());
            self.notify_changed();
        }
    }

    pub(super) async fn carries_files_from_peer(&self) -> bool {
        self.inner
            .transfers
            .file_drag_state
            .lock()
            .await
            .incoming
            .is_some()
    }

    /// Takes the drag offered by `peer_id`, removing the badge.
    async fn take_incoming_drag(&self, peer_id: Option<&str>) -> Option<IncomingDrag> {
        let drag = {
            let mut state = self.inner.transfers.file_drag_state.lock().await;
            let matches = state
                .incoming
                .as_ref()
                .is_some_and(|drag| peer_id.is_none_or(|peer_id| drag.source_peer_id == peer_id));
            matches.then(|| state.incoming.take()).flatten()
        };
        if drag.is_some() {
            self.inner.input.show_drag_badge(None);
            self.notify_changed();
        }
        drag
    }

    /// The peer driving our cursor let go of the button it had pressed on its
    /// own screen. Its files, if any, go to what is under the cursor now.
    pub(super) async fn drop_files_from(&self, peer_id: &str) {
        if self.take_incoming_drag(Some(peer_id)).await.is_some() {
            self.expect_files_from(peer_id).await;
        }
    }

    /// Our own cursor came home carrying a peer's files and just dropped them
    /// here: ask the peer to send them.
    pub(super) async fn receive_dropped_files_here(&self) {
        let Some(drag) = self.take_incoming_drag(None).await else {
            return;
        };
        self.expect_files_from(&drag.source_peer_id).await;
        let release = FileDragRelease {
            source_device_id: drag.source_peer_id.clone(),
            target_device_id: self.local_id().await,
        };
        let sent = self
            .try_send_to_peer(
                &drag.source_peer_id,
                WsEnvelope::FileDragRelease { release },
            )
            .await;
        if !sent {
            tracing::warn!(peer = %drag.source_peer_id, "could not ask for the dropped files");
        }
    }

    /// Accepts one transfer from `peer_id` for a short while and starts
    /// looking up the folder it goes to.
    async fn expect_files_from(&self, peer_id: &str) {
        let expires_at_ms = now_epoch_ms().saturating_add(FILE_DROP_DESTINATION_TTL_MS);
        self.inner
            .transfers
            .recent_drop_grants
            .lock()
            .await
            .insert(peer_id.to_string(), expires_at_ms);
        // Sampled now: the cursor keeps moving after the drop.
        let Some(target) = self.inner.shell_drop.sample_drop_target() else {
            return;
        };
        let pending = PendingDropDestination {
            lookup: self.look_up_drop_dir(target),
            expires_at_ms,
        };
        self.inner
            .transfers
            .file_drop_destinations
            .lock()
            .await
            .insert(peer_id.to_string(), pending);
    }

    fn look_up_drop_dir(&self, target: DropTarget) -> JoinHandle<Option<PathBuf>> {
        let shell_drop = self.inner.shell_drop.clone();
        tokio::task::spawn_blocking(move || shell_drop.resolve_drop_dir(target))
    }

    pub async fn handle_file_drag_release(
        &self,
        peer_id: &str,
        release: FileDragRelease,
    ) -> Result<()> {
        // The peer names us as the source of the files.
        if release.target_device_id != peer_id
            || release.source_device_id != self.local_id().await
            || !self.is_trusted_peer(peer_id).await
        {
            return Ok(());
        }
        self.send_dragged_files(peer_id).await;
        Ok(())
    }

    /// The files we carried to `peer_id` were dropped there.
    pub(super) async fn send_dragged_files(&self, peer_id: &str) {
        let drag = {
            let mut state = self.inner.transfers.file_drag_state.lock().await;
            let matches = state
                .outgoing
                .as_ref()
                .is_some_and(|drag| drag.target_peer_id == peer_id);
            matches.then(|| state.outgoing.take()).flatten()
        };
        let Some(drag) = drag else {
            return;
        };
        self.notify_changed();
        let runtime = self.clone();
        let peer_id = peer_id.to_string();
        tokio::spawn(async move {
            runtime.send_paths_to_peer(&peer_id, drag.paths).await;
        });
    }

    /// Escape ends a drag on every machine, like it does within Windows.
    pub(super) async fn cancel_drag(&self) {
        let outgoing = self
            .inner
            .transfers
            .file_drag_state
            .lock()
            .await
            .outgoing
            .take();
        let incoming = self.take_incoming_drag(None).await;
        if let Some(drag) = outgoing {
            self.announce_drag_over(&drag.target_peer_id).await;
        }
        if let Some(drag) = incoming {
            self.announce_drag_over(&drag.source_peer_id).await;
        }
    }

    async fn announce_drag_over(&self, peer_id: &str) {
        self.notify_changed();
        let offer = FileDragOffer {
            source_device_id: self.local_id().await,
            target_device_id: peer_id.to_string(),
            items: 0,
            label: String::new(),
        };
        let _ = self
            .try_send_to_peer(peer_id, WsEnvelope::FileDragOffer { offer })
            .await;
    }

    /// Without this, files left over from an abandoned drag would be sent by
    /// some later click on that peer's screen.
    pub(super) async fn drop_outgoing_drag(&self, target_peer_id: Option<&str>) {
        let mut state = self.inner.transfers.file_drag_state.lock().await;
        let matches = state.outgoing.as_ref().is_some_and(|drag| {
            target_peer_id.is_none_or(|peer_id| drag.target_peer_id == peer_id)
        });
        if matches {
            state.outgoing = None;
            drop(state);
            self.notify_changed();
        }
    }

    pub(super) async fn forget_drags_with(&self, peer_id: &str) {
        self.take_incoming_drag(Some(peer_id)).await;
        self.drop_outgoing_drag(Some(peer_id)).await;
    }

    pub(super) async fn is_from_trusted_peer(
        &self,
        peer_id: &str,
        source_id: &str,
        target_id: &str,
    ) -> bool {
        self.is_trusted_peer(peer_id).await
            && validate_peer_envelope(peer_id, source_id, target_id, &self.local_id().await)
    }

    pub(super) fn ensure_source(peer_id: &str, source_id: &str) -> Result<()> {
        if peer_id != source_id {
            bail!("file transfer source does not match websocket peer");
        }
        Ok(())
    }
}

/// A peer's file name is shown on screen, so keep it short and on one line.
pub(super) fn shorten(label: &str) -> String {
    let mut chars = label.chars().filter(|ch| !ch.is_control());
    let mut short = chars.by_ref().take(MAX_LABEL_CHARS).collect::<String>();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
