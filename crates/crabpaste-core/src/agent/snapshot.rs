//! One consistent picture of the agent for the main window.

use super::arrangement::monitors_of;
use super::AppRuntime;
use crate::types::{AppSnapshot, DragView, PeerView, PlacedDevice};
use std::collections::HashMap;

impl AppRuntime {
    pub async fn snapshot(&self) -> AppSnapshot {
        let device = self.local_card().await;
        let arrangement = self.arrangement().await;
        let placed = arrangement
            .peers
            .into_iter()
            .map(|(peer, position)| {
                let spot = PlacedDevice {
                    placement: peer.placement,
                    position,
                };
                (peer.device_id, spot)
            })
            .collect::<HashMap<_, _>>();
        let connected = self.connections().await;
        let state = self.inner.peers.persisted.read().await.clone();
        let mut peers = state
            .trusted_peers
            .iter()
            .map(|peer| PeerView {
                device_id: peer.device_id.clone(),
                device_name: peer.device_name.clone(),
                connected: connected.contains_key(&peer.device_id),
                needs_pairing: peer.key.is_none(),
                monitors: monitors_of(peer, None),
                placed: placed.get(&peer.device_id).copied(),
            })
            .collect::<Vec<_>>();
        peers.sort_by(|a, b| a.device_name.cmp(&b.device_name));

        let mouse_at = self.current_remote_client().await;
        let keyboard_at = self.current_keyboard_target().await;
        let platform = self.inner.input.debug_snapshot();
        let config = state.config;
        AppSnapshot {
            bind_addr: format!("{}:{}", config.listen_addr, config.listen_port),
            monitors: arrangement.local,
            peers,
            discovered: self.discovered_list().await,
            mouse_at: mouse_at.unwrap_or_else(|| device.device_id.clone()),
            keyboard_at: keyboard_at.unwrap_or_else(|| device.device_id.clone()),
            controlled_by: self.incoming_controller_ids().await.into_iter().next(),
            drag: self.drag_view().await,
            share_settings: config.share_settings,
            tuning: config.tuning,
            mouse_speed_percent: config.mouse_speed_percent,
            poll_interval_ms: config.poll_interval_ms,
            allow_images: config.allow_images,
            close_to_tray: config.close_to_tray,
            input_recovering: self.input_recovery_remaining_ms().await > 0,
            capture_running: platform.capture_thread_running,
            secure_desktop: !platform.input_desktop_is_default,
            transfers: self.transfer_activity().await,
            device,
        }
    }

    async fn drag_view(&self) -> Option<DragView> {
        let drag = self.inner.transfers.file_drag_state.lock().await;
        if let Some(incoming) = &drag.incoming {
            return Some(DragView {
                source_device_id: incoming.source_peer_id.clone(),
                items: incoming.items,
                label: incoming.label.clone(),
            });
        }
        let outgoing = drag.outgoing.as_ref()?;
        Some(DragView {
            source_device_id: self.local_id().await,
            items: outgoing.paths.len(),
            label: outgoing.label.clone(),
        })
    }
}
