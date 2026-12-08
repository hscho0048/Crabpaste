//! Control handoff/return state machine and screen-boundary math.

use super::{validate_peer_envelope, AppRuntime};
use crate::input::{keyboard_enabled, mouse_enabled, CapturedInput, MousePosition};
use crate::types::{
    ControlState, InputEvent, OperationStatus, ScreenPosition, ShareSettings, WsEnvelope,
};
use crate::util::now_epoch_ms;
use anyhow::{anyhow, bail, Result};
use std::time::Duration;
use tokio::sync::oneshot;

const CONTROL_HANDOFF_ACK_TIMEOUT_MS: u64 = 1_200;
const MOUSE_BOUNDARY_PX: i32 = 2;
pub(super) const RETURN_CURSOR_INSET_PX: i32 = 8;

impl AppRuntime {
    pub async fn set_control_target(&self, device_id: &str) -> Result<OperationStatus> {
        self.set_control_target_from_boundary(device_id, None).await
    }

    async fn validate_handoff_target(&self, device_id: &str) -> Result<ShareSettings> {
        let recovery_remaining_ms = self.input_recovery_remaining_ms().await;
        if recovery_remaining_ms > 0 {
            bail!("input recovery cooldown active for {recovery_remaining_ms}ms");
        }

        let local_settings = self.share_settings().await;
        if local_settings.pause_all || !mouse_enabled(&local_settings) {
            bail!("mouse sharing is disabled");
        }

        {
            let state = self.inner.peers.persisted.read().await;
            state
                .trusted_peers
                .iter()
                .find(|peer| peer.device_id == device_id)
                .ok_or_else(|| anyhow!("peer {device_id} is not paired"))?;
        }

        if !self.has_active_connection(device_id).await {
            bail!("peer {device_id} is not connected");
        }
        Ok(local_settings)
    }

    async fn send_handoff_with_optimistic_block(
        &self,
        device_id: &str,
        boundary: ScreenPosition,
        local_settings: &ShareSettings,
    ) -> Result<()> {
        // The ack round trip happens before local routing flips. Keys pressed
        // during it would otherwise type here (the hook does not block yet)
        // AND be forwarded to the peer once the handoff lands. Block the local
        // keyboard optimistically: the hook latches those keys as swallowed
        // and the bridge (busy awaiting this ack) routes them afterwards —
        // to the peer on success, re-injected locally on failure.
        let optimistic_keyboard_block =
            keyboard_enabled(local_settings) && mouse_enabled(local_settings);
        if optimistic_keyboard_block {
            self.inner
                .input
                .set_input_blocking(true, self.current_remote_client().await.is_some());
            self.record_input_system_debug(
                "handoff_keyboard_block",
                format!("blocking local keyboard while {device_id} acknowledges the handoff"),
            )
            .await;
        }

        if let Err(err) = self.send_control_handoff(device_id, boundary).await {
            tracing::debug!(peer = %device_id, "control handoff failed before local state activation");
            self.clear_input_target(device_id).await;
            if optimistic_keyboard_block {
                self.refresh_input_blocking().await;
                self.record_input_system_debug(
                    "handoff_keyboard_block_rollback",
                    format!("handoff to {device_id} failed; local keyboard blocking restored"),
                )
                .await;
            }
            return Err(err);
        }
        Ok(())
    }

    pub(super) async fn set_control_target_from_boundary(
        &self,
        device_id: &str,
        boundary: Option<ScreenPosition>,
    ) -> Result<OperationStatus> {
        let local_settings = self.validate_handoff_target(device_id).await?;

        let previous_peer_ids = self
            .current_outgoing_control_peer_ids()
            .await
            .into_iter()
            .filter(|peer_id| peer_id != device_id)
            .collect::<Vec<_>>();
        for peer_id in previous_peer_ids {
            self.clear_input_target(&peer_id).await;
            self.send_control_cancel(&peer_id, "control_target_changed")
                .await;
        }

        // A machine is never controller and controlled at once: end any
        // incoming control through the proper ControlReturn first, so the
        // peer's keyboard follows its own mouse home via its own state
        // machine instead of being force-flipped by a surprise handoff.
        // (No-op on the boundary-crossing path, which already returned them.)
        self.return_incoming_controllers(ScreenPosition::Center, "outgoing_control_target", false)
            .await;

        self.send_handoff_with_optimistic_block(
            device_id,
            boundary.unwrap_or(ScreenPosition::Center),
            &local_settings,
        )
        .await?;

        let local_settings = self.share_settings().await;
        if local_settings.pause_all || !mouse_enabled(&local_settings) {
            self.send_control_cancel(device_id, "sharing_disabled_during_handoff")
                .await;
            self.refresh_input_blocking().await;
            bail!("mouse sharing was disabled during handoff");
        }

        let keyboard_target = keyboard_enabled(&local_settings).then(|| device_id.to_string());
        self.set_routing_targets(
            ControlState::Remote {
                client_id: device_id.to_string(),
            },
            keyboard_target,
        )
        .await;

        Ok(OperationStatus {
            ok: true,
            message: format!(
                "control target set to {}",
                self.peer_name_for_id(device_id).await
            ),
        })
    }

    pub async fn handle_control_handoff(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if !self.is_trusted_peer(peer_id).await
            || !validate_peer_envelope(peer_id, &source_device_id, &target_device_id, &local_id)
        {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control handoff for a different device"
            );
            return Ok(());
        }

        if let Some(previous_peer) = self.current_remote_client().await {
            if previous_peer != peer_id {
                self.clear_input_target(&previous_peer).await;
                self.send_control_cancel(&previous_peer, "incoming_control_handoff")
                    .await;
            }
        }
        // The peer's cursor arrived on this screen; keyboard follows the
        // mouse, so any outgoing routing ends here.
        self.set_routing_targets(ControlState::Local, None).await;

        self.set_incoming_control_boundary(peer_id, boundary).await;

        if let Some(bounds) = self.inner.input.screen_bounds() {
            if let Some(position) = cursor_position_for_crossing(bounds, boundary) {
                let _ = self.inner.input.set_mouse_position(position);
            }
        }

        let ack = WsEnvelope::ControlHandoffAck {
            source_device_id: local_id,
            target_device_id: peer_id.to_string(),
            boundary,
        };
        if let Err(err) = self.send_to_peer(peer_id, ack).await {
            self.remove_incoming_control_boundary(peer_id).await;
            return Err(err);
        }
        Ok(())
    }

    pub async fn handle_control_handoff_ack(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if !validate_peer_envelope(peer_id, &source_device_id, &target_device_id, &local_id) {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control handoff acknowledgement for a different device"
            );
            return Ok(());
        }

        if let Some(ack) = self
            .inner
            .routing
            .pending_control_handoffs
            .lock()
            .await
            .remove(peer_id)
        {
            let _ = ack.send(boundary);
        }
        Ok(())
    }

    pub(super) async fn send_control_handoff(
        &self,
        peer_id: &str,
        boundary: ScreenPosition,
    ) -> Result<()> {
        self.remove_incoming_control_boundary(peer_id).await;
        let (ack_tx, ack_rx) = oneshot::channel();
        self.inner
            .routing
            .pending_control_handoffs
            .lock()
            .await
            .insert(peer_id.to_string(), ack_tx);

        let envelope = WsEnvelope::ControlHandoff {
            source_device_id: self.local_id().await,
            target_device_id: peer_id.to_string(),
            boundary,
        };
        if let Err(err) = self.send_to_peer(peer_id, envelope).await {
            self.inner
                .routing
                .pending_control_handoffs
                .lock()
                .await
                .remove(peer_id);
            return Err(err);
        }

        match tokio::time::timeout(
            Duration::from_millis(CONTROL_HANDOFF_ACK_TIMEOUT_MS),
            ack_rx,
        )
        .await
        {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(_)) => Err(anyhow!("control handoff acknowledgement was canceled")),
            Err(_) => {
                self.inner
                    .routing
                    .pending_control_handoffs
                    .lock()
                    .await
                    .remove(peer_id);
                Err(anyhow!(
                    "timed out waiting for control handoff acknowledgement"
                ))
            }
        }
    }

    pub async fn handle_control_return(
        &self,
        peer_id: &str,
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
        destination_device_id: String,
        keyboard_epoch: u64,
    ) -> Result<()> {
        let local_id = self.local_id().await;
        if !self.is_trusted_peer(peer_id).await
            || !validate_peer_envelope(peer_id, &source_device_id, &target_device_id, &local_id)
        {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                target = %target_device_id,
                "ignored control return for a different device"
            );
            return Ok(());
        }

        self.remove_incoming_control_boundary(peer_id).await;

        // ACTIVE MOUSE LOCATION = KEYBOARD DESTINATION for all keyboards.
        // destination == sender: the active mouse stays with the peer, so
        // this machine keeps (or starts) routing its keyboard there.
        // destination == us (or empty, from legacy peers): the cursor came
        // home to this machine, so local keyboard routing to the peer ends.
        if destination_device_id == peer_id {
            // Lamport arbitration: a claim older than the latest decision we
            // know of (including our own claim) loses, so two machines that
            // claim at once converge on one destination whatever the latency.
            if !self.observe_keyboard_epoch(keyboard_epoch, peer_id).await {
                self.record_input_system_debug(
                    "keyboard_claim_rejected",
                    format!("stale claim from {peer_id}; keyboard_epoch={keyboard_epoch}"),
                )
                .await;
            } else if keyboard_enabled(&self.share_settings().await) {
                self.set_keyboard_focus(Some(peer_id.to_string())).await;
            }
        } else {
            // "Destination is you" (cursor came home, or a local-safe reset)
            // applies unconditionally; only a strictly newer epoch is folded
            // in. An equal one must not mint an owner (the sender did not
            // bump), or the two clocks would disagree on the same number.
            self.raise_keyboard_epoch(keyboard_epoch, &local_id).await;
            if self.current_keyboard_target().await.as_deref() == Some(peer_id) {
                self.set_keyboard_focus(None).await;
            }
        }
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
            if let Some(bounds) = self.inner.input.screen_bounds() {
                if let Some(position) = cursor_position_for_crossing(bounds, boundary) {
                    let _ = self.inner.input.set_mouse_position(position);
                }
            }
        }

        Ok(())
    }

    pub async fn handle_control_cancel(
        &self,
        peer_id: &str,
        source_device_id: String,
        reason: String,
    ) -> Result<()> {
        if source_device_id != peer_id || !self.is_trusted_peer(peer_id).await {
            tracing::debug!(
                peer = %peer_id,
                source = %source_device_id,
                "ignored control cancel for a different source"
            );
            return Ok(());
        }

        self.record_input_system_debug("control_cancel_received", reason)
            .await;
        self.remove_incoming_control_boundary(peer_id).await;
        self.inner
            .transfers
            .recent_drop_grants
            .lock()
            .await
            .remove(peer_id);
        self.release_injected_inputs_from(peer_id, "peer_control_cancel")
            .await;
        self.start_input_recovery_cooldown("peer_control_cancel")
            .await;

        self.clear_input_target(peer_id).await;
        self.inner.input.set_remote_control_enabled(false);
        Ok(())
    }

    pub(super) async fn notify_incoming_controllers_local_mouse_took_over(
        &self,
        captured: &CapturedInput,
    ) {
        if self.current_remote_client().await.is_some() || !self.has_any_incoming_control().await {
            return;
        }

        let Some(bounds) = self.inner.input.screen_bounds() else {
            return;
        };
        let Some(boundary) = captured
            .mouse_position
            .and_then(|position| boundary_for_position(bounds, position))
        else {
            self.record_input_system_debug(
                "local_mouse_takeover_ignored",
                "local mouse movement stayed away from a return boundary",
            )
            .await;
            return;
        };
        // This machine's own mouse is now the active cursor: the shared
        // keyboard destination is here, so the peers must route their
        // keyboards to us (destination_stays_local). This IS the claim, so
        // let the throttle skip a duplicate right after.
        self.inner.routing.inner.lock().await.last_claim_sent_ms = now_epoch_ms();
        self.set_keyboard_focus(None).await;
        self.return_incoming_controllers(boundary, "local_mouse_takeover", true)
            .await;
    }

    /// `destination_stays_local`: true when this machine's mouse claimed the
    /// shared cursor (peers should route their keyboards here); false for
    /// local-safe resets (manual/emergency return), where every machine goes
    /// back to typing on itself.
    pub(super) async fn return_incoming_controllers(
        &self,
        boundary: ScreenPosition,
        reason: &str,
        destination_stays_local: bool,
    ) {
        let local_id = self.local_id().await;
        let keyboard_epoch = if destination_stays_local {
            self.bump_keyboard_epoch(&local_id).await
        } else {
            self.current_keyboard_epoch().await
        };
        for peer_id in self.incoming_controller_ids().await {
            let destination_device_id = if destination_stays_local {
                local_id.clone()
            } else {
                peer_id.clone()
            };
            let envelope = WsEnvelope::ControlReturn {
                source_device_id: local_id.clone(),
                target_device_id: peer_id.clone(),
                boundary,
                destination_device_id,
                keyboard_epoch,
            };
            // Runs inside the local input hot path (boundary takeover);
            // never await a stalled peer queue here.
            if !self.try_send_to_peer(&peer_id, envelope).await {
                tracing::debug!(peer = %peer_id, reason, "failed to return incoming controller");
            }
            self.remove_incoming_control_boundary(&peer_id).await;
        }
    }

    pub(super) async fn broadcast_control_cancel(&self, reason: &str) {
        let envelope = WsEnvelope::ControlCancel {
            source_device_id: self.local_id().await,
            reason: reason.to_string(),
        };
        // Fired from the emergency-return hot path; a stalled peer queue must
        // not delay restoring local control.
        let peer_ids = self
            .inner
            .peers
            .active_connections
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for peer_id in peer_ids {
            if !self.try_send_to_peer(&peer_id, envelope.clone()).await {
                tracing::debug!(peer = %peer_id, reason, "failed to queue control cancel");
            }
        }
    }

    pub(super) async fn send_control_cancel(&self, peer_id: &str, reason: &str) {
        let envelope = WsEnvelope::ControlCancel {
            source_device_id: self.local_id().await,
            reason: reason.to_string(),
        };
        if let Err(err) = self.send_to_peer(peer_id, envelope).await {
            tracing::debug!(peer = %peer_id, reason, "failed to send control cancel: {err:#}");
        }
    }

    pub(super) async fn target_for_boundary(&self, direction: ScreenPosition) -> Option<String> {
        let state = self.inner.peers.persisted.read().await;
        let active = self.inner.peers.active_connections.read().await;

        state
            .config
            .screen_layouts
            .iter()
            .find(|layout| {
                layout.position == direction
                    && active.contains_key(&layout.device_id)
                    && state
                        .trusted_peers
                        .iter()
                        .any(|peer| peer.device_id == layout.device_id)
            })
            .map(|layout| layout.device_id.clone())
    }

    pub(super) async fn maybe_return_control_at_boundary(
        &self,
        source_peer_id: &str,
        event: &InputEvent,
    ) {
        let Some(position) = self.inner.input.current_mouse_position() else {
            return;
        };
        let Some(bounds) = self.inner.input.screen_bounds() else {
            return;
        };

        let entry_boundary = self.incoming_control_boundary(source_peer_id).await;
        let boundary = match entry_boundary {
            Some(ScreenPosition::Center) | None => boundary_for_position(bounds, position),
            Some(entry_boundary) => {
                return_boundary_for_incoming_mouse(bounds, position, event, entry_boundary)
            }
        };
        let Some(boundary) = boundary else {
            return;
        };
        let should_return = match entry_boundary {
            Some(ScreenPosition::Center) | None => self
                .target_for_boundary(boundary)
                .await
                .as_deref()
                .is_some_and(|target_id| target_id == source_peer_id),
            Some(entry_boundary) => boundary == opposite_boundary(entry_boundary),
        };
        if !should_return {
            return;
        }

        self.finish_boundary_return(source_peer_id, boundary).await;
    }

    /// The peer's cursor is leaving this screen through a boundary: mouse
    /// ownership goes home with it, and since the active mouse location is
    /// now the peer, THIS machine's keyboard follows it there too.
    pub(super) async fn finish_boundary_return(
        &self,
        source_peer_id: &str,
        boundary: ScreenPosition,
    ) {
        let envelope = WsEnvelope::ControlReturn {
            source_device_id: self.local_id().await,
            target_device_id: source_peer_id.to_string(),
            boundary,
            destination_device_id: source_peer_id.to_string(),
            keyboard_epoch: self.bump_keyboard_epoch(source_peer_id).await,
        };
        if let Err(err) = self.send_to_peer(source_peer_id, envelope).await {
            tracing::debug!(peer = %source_peer_id, "failed to return control: {err:#}");
        }
        self.remove_incoming_control_boundary(source_peer_id).await;
        if keyboard_enabled(&self.share_settings().await) {
            self.set_keyboard_focus(Some(source_peer_id.to_string()))
                .await;
        }
    }
}

pub(super) fn boundary_for_position(
    bounds: crate::input::ScreenBounds,
    position: MousePosition,
) -> Option<ScreenPosition> {
    let left = bounds.x;
    let top = bounds.y;
    let right = bounds.right();
    let bottom = bounds.bottom();
    if position.x <= left + MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Left)
    } else if position.x >= right.saturating_sub(MOUSE_BOUNDARY_PX) {
        Some(ScreenPosition::Right)
    } else if position.y <= top + MOUSE_BOUNDARY_PX {
        Some(ScreenPosition::Top)
    } else if position.y >= bottom.saturating_sub(MOUSE_BOUNDARY_PX) {
        Some(ScreenPosition::Bottom)
    } else {
        None
    }
}

pub(super) fn return_boundary_for_incoming_mouse(
    bounds: crate::input::ScreenBounds,
    position: MousePosition,
    event: &InputEvent,
    entry_boundary: ScreenPosition,
) -> Option<ScreenPosition> {
    let direct_boundary = boundary_for_position(bounds, position);
    let expected_boundary = opposite_boundary(entry_boundary);
    if direct_boundary == Some(expected_boundary) || entry_boundary == ScreenPosition::Center {
        return direct_boundary;
    }

    let InputEvent::MouseMove { dx, dy } = event else {
        return direct_boundary;
    };
    if motion_points_to_boundary(expected_boundary, *dx, *dy)
        && position_near_boundary(bounds, position, expected_boundary, RETURN_CURSOR_INSET_PX)
    {
        Some(expected_boundary)
    } else {
        direct_boundary
    }
}

pub(super) fn motion_points_to_boundary(boundary: ScreenPosition, dx: i32, dy: i32) -> bool {
    match boundary {
        ScreenPosition::Left => dx < 0,
        ScreenPosition::Right => dx > 0,
        ScreenPosition::Top => dy < 0,
        ScreenPosition::Bottom => dy > 0,
        ScreenPosition::Center => false,
    }
}

pub(super) fn position_near_boundary(
    bounds: crate::input::ScreenBounds,
    position: MousePosition,
    boundary: ScreenPosition,
    margin_px: i32,
) -> bool {
    let right = bounds.right();
    let bottom = bounds.bottom();
    match boundary {
        ScreenPosition::Left => position.x <= bounds.x + margin_px,
        ScreenPosition::Right => position.x >= right.saturating_sub(margin_px),
        ScreenPosition::Top => position.y <= bounds.y + margin_px,
        ScreenPosition::Bottom => position.y >= bottom.saturating_sub(margin_px),
        ScreenPosition::Center => false,
    }
}

pub(super) fn cursor_position_for_crossing(
    bounds: crate::input::ScreenBounds,
    source_boundary: ScreenPosition,
) -> Option<MousePosition> {
    let right = bounds.right();
    let bottom = bounds.bottom();
    let inset_x = RETURN_CURSOR_INSET_PX.min(bounds.width.saturating_sub(1));
    let inset_y = RETURN_CURSOR_INSET_PX.min(bounds.height.saturating_sub(1));

    match opposite_boundary(source_boundary) {
        ScreenPosition::Left => Some(MousePosition {
            x: bounds.x + inset_x,
            y: bounds.y + bounds.height.saturating_sub(1) / 2,
        }),
        ScreenPosition::Right => Some(MousePosition {
            x: right.saturating_sub(inset_x),
            y: bounds.y + bounds.height.saturating_sub(1) / 2,
        }),
        ScreenPosition::Top => Some(MousePosition {
            x: bounds.x + bounds.width.saturating_sub(1) / 2,
            y: bounds.y + inset_y,
        }),
        ScreenPosition::Bottom => Some(MousePosition {
            x: bounds.x + bounds.width.saturating_sub(1) / 2,
            y: bottom.saturating_sub(inset_y),
        }),
        ScreenPosition::Center => None,
    }
}

pub(super) fn opposite_boundary(boundary: ScreenPosition) -> ScreenPosition {
    match boundary {
        ScreenPosition::Left => ScreenPosition::Right,
        ScreenPosition::Right => ScreenPosition::Left,
        ScreenPosition::Top => ScreenPosition::Bottom,
        ScreenPosition::Bottom => ScreenPosition::Top,
        ScreenPosition::Center => ScreenPosition::Center,
    }
}
