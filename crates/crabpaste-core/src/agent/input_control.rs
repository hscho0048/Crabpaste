//! Keyboard/mouse ownership: local capture, remote injection, routing and
//! blocking. Invariant: MOUSE LOCATION = KEYBOARD DESTINATION.

use super::AppRuntime;
use crate::input::{keyboard_enabled, mouse_enabled, CapturedInput};
use crate::layout::Crossing;
use crate::types::{
    ControlState, ControlStatus, InputEvent, InputPacket, KeyboardFollow, MouseButton,
    OperationStatus, ScreenPosition, ShareSettings, WsEnvelope,
};
use crate::util::now_epoch_ms;
use anyhow::{bail, Result};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::sync::mpsc;

pub(super) const MOUSE_MOVE_THROTTLE_MS: u64 = 4;
const INPUT_RECOVERY_COOLDOWN_MS: u64 = 2_500;
/// Upper bound on how often a moving local mouse re-broadcasts the keyboard
/// destination claim. A destination *change* bypasses it and goes out at once.
const KEYBOARD_CLAIM_THROTTLE_MS: u64 = 300;
// Claim intent thresholds. Tune on real hardware: a palm brushing the
// trackpad or a jittery mouse must not steal the keyboard mid-word.
/// Net local motion (|dx|+|dy|) needed inside one window to claim. Jitter
/// goes back and forth and adds up to nothing.
pub(super) const CLAIM_MOTION_THRESHOLD_PX: u32 = 24;
const CLAIM_MOTION_WINDOW_MS: u64 = 400;
/// After a local physical key, motion alone does not claim for this long.
/// Clicks and wheel still claim immediately.
const CLAIM_TYPING_GUARD_MS: u64 = 500;
/// Queued messages beyond which mouse motion is merged instead of queued, so
/// a slow network makes the cursor coarser, not late.
const MOUSE_BACKLOG_LIMIT: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum HeldInputKey {
    Key {
        key: String,
        scan_code: Option<u16>,
        extended: bool,
    },
    Mouse(MouseButton),
}

impl AppRuntime {
    pub async fn control_status(&self) -> ControlStatus {
        let state = {
            let routing = self.inner.routing.inner.lock().await;
            match routing.control_state.clone() {
                ControlState::Remote { .. } => routing.control_state.clone(),
                ControlState::Local => {
                    if let Some(client_id) = routing.keyboard_focus.clone() {
                        ControlState::Remote { client_id }
                    } else {
                        let mut incoming = routing
                            .incoming_control_boundaries
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>();
                        incoming.sort();
                        if let Some(client_id) = incoming.into_iter().next() {
                            ControlState::Remote { client_id }
                        } else {
                            ControlState::Local
                        }
                    }
                }
            }
        };
        let active_client_name = match &state {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(self.peer_name_for_id(client_id).await),
        };
        ControlStatus {
            state,
            active_client_name,
        }
    }

    pub async fn return_control_to_local(&self) -> Result<OperationStatus> {
        let outgoing_peer_ids = self.current_outgoing_control_peer_ids().await;
        self.set_routing_targets(ControlState::Local, None).await;
        for peer_id in outgoing_peer_ids {
            self.send_control_cancel(&peer_id, "manual_return_to_local")
                .await;
        }
        self.return_incoming_controllers(ScreenPosition::Center, "manual_return_to_local", false)
            .await;
        Ok(OperationStatus {
            ok: true,
            message: "control returned to local device".to_string(),
        })
    }

    pub async fn handle_input_interrupted(&self, reason: &str) {
        tracing::info!(
            reason,
            "input control interrupted; returning to local control"
        );
        self.start_input_recovery_cooldown(reason).await;
        self.record_input_system_debug("input_interrupted", reason)
            .await;
        self.reset_input_routing(reason).await;
    }

    pub async fn retry_input_recovery(&self, reason: &str) {
        self.record_input_system_debug("input_recovery_retry", reason)
            .await;
        self.reset_input_routing(reason).await;
    }

    async fn reset_input_routing(&self, reason: &str) {
        {
            // Releases may have happened where we could not see them.
            let mut routing = self.inner.routing.inner.lock().await;
            routing.held_modifiers.clear();
            routing.held_buttons.clear();
        }
        self.set_routing_targets(ControlState::Local, None).await;
        self.return_incoming_controllers(ScreenPosition::Center, reason, false)
            .await;
        self.broadcast_control_cancel(reason).await;
        self.inner.input.set_remote_control_enabled(false);
    }

    pub(super) async fn start_input_recovery_cooldown(&self, reason: &str) {
        let until = now_epoch_ms().saturating_add(INPUT_RECOVERY_COOLDOWN_MS);
        {
            let mut guard = self.inner.routing.inner.lock().await;
            if guard.input_recovery_until_ms < until {
                guard.input_recovery_until_ms = until;
            }
        }
        self.record_input_system_debug(
            "input_recovery_cooldown",
            format!("{reason}; until_ms={until}"),
        )
        .await;
    }

    pub(super) async fn input_recovery_remaining_ms(&self) -> u64 {
        self.inner
            .routing
            .inner
            .lock()
            .await
            .input_recovery_until_ms
            .saturating_sub(now_epoch_ms())
    }

    pub(super) async fn current_remote_client(&self) -> Option<String> {
        match self.inner.routing.inner.lock().await.control_state.clone() {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(client_id),
        }
    }

    pub(super) async fn incoming_controller_ids(&self) -> Vec<String> {
        // Mouse ownership is the single source of truth: a peer controls this
        // machine iff it holds an incoming mouse boundary here.
        let mut peer_ids = self
            .inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        peer_ids.sort();
        peer_ids
    }

    pub(super) async fn incoming_control_boundary(&self, peer_id: &str) -> Option<ScreenPosition> {
        self.inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .get(peer_id)
            .copied()
    }

    pub(super) async fn set_incoming_control_boundary(
        &self,
        peer_id: &str,
        boundary: ScreenPosition,
    ) {
        self.inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .insert(peer_id.to_string(), boundary);
        self.notify_changed();
    }

    pub(super) async fn remove_incoming_control_boundary(
        &self,
        peer_id: &str,
    ) -> Option<ScreenPosition> {
        let removed = self
            .inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .remove(peer_id);
        if removed.is_some() {
            self.notify_changed();
        }
        removed
    }

    pub(super) async fn has_incoming_control_boundary(&self, peer_id: &str) -> bool {
        self.inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .contains_key(peer_id)
    }

    pub(super) async fn has_any_incoming_control(&self) -> bool {
        !self
            .inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .is_empty()
    }

    pub(super) async fn current_outgoing_control_peer_ids(&self) -> Vec<String> {
        let routing = self.inner.routing.inner.lock().await;
        let mut peer_ids = HashSet::new();
        if let ControlState::Remote { client_id } = &routing.control_state {
            peer_ids.insert(client_id.clone());
        }
        if let Some(peer_id) = &routing.keyboard_focus {
            peer_ids.insert(peer_id.clone());
        }
        peer_ids.into_iter().collect()
    }

    pub(super) async fn current_keyboard_target(&self) -> Option<String> {
        self.inner.routing.inner.lock().await.keyboard_focus.clone()
    }

    pub(super) async fn set_routing_targets(
        &self,
        control_state: ControlState,
        keyboard_focus: Option<String>,
    ) {
        self.update_routing_targets(|_, _| (control_state, keyboard_focus))
            .await;
    }

    /// Picks the next mouse/keyboard targets from the current ones under a
    /// single routing lock, then releases whatever the old targets held.
    async fn update_routing_targets(
        &self,
        next: impl FnOnce(&ControlState, &Option<String>) -> (ControlState, Option<String>),
    ) {
        let (released_mouse_peer, released_keyboard_peer, keyboard_moved_to) = {
            let mut routing = self.inner.routing.inner.lock().await;
            let (control_state, keyboard_focus) =
                next(&routing.control_state, &routing.keyboard_focus);
            let moved = (routing.keyboard_focus != keyboard_focus).then(|| keyboard_focus.clone());
            let prev_mouse = match &routing.control_state {
                ControlState::Remote { client_id }
                    if matches!(control_state, ControlState::Local)
                        || matches!(&control_state, ControlState::Remote { client_id: next } if next != client_id) =>
                {
                    Some(client_id.clone())
                }
                _ => None,
            };
            let prev_keyboard = if routing.keyboard_focus != keyboard_focus {
                std::mem::replace(&mut routing.keyboard_focus, keyboard_focus)
            } else {
                None
            };
            routing.control_state = control_state;
            (prev_mouse, prev_keyboard, moved)
        };

        if let Some(peer_id) = released_mouse_peer {
            self.release_held_mouse_inputs(&peer_id).await;
            self.drop_outgoing_drag(Some(&peer_id)).await;
        }
        if let Some(peer_id) = released_keyboard_peer {
            self.release_held_keyboard_inputs(&peer_id).await;
        }
        self.refresh_input_blocking().await;
        if let Some(destination) = keyboard_moved_to {
            self.move_held_modifiers(destination).await;
        }
        self.notify_changed();
    }

    /// Shift and Ctrl held while the keyboard changes machines stay held at
    /// the new destination, so Shift+click works right after crossing. Alt
    /// and Win are left out: pressing them alone opens menus.
    fn move_held_modifiers(
        &self,
        destination: Option<String>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let (held, destination) = {
                let routing = self.inner.routing.inner.lock().await;
                if routing.keyboard_focus != destination {
                    // Moved on again meanwhile; that change takes care of it.
                    return;
                }
                (routing.held_modifiers.clone(), destination)
            };
            for (key, press) in held {
                let reinjected = &self.inner.input_pipeline.locally_reinjected_keys;
                match destination.as_deref() {
                    Some(peer_id) => {
                        reinjected.lock().await.remove(&key);
                        if let Some(release) = release_event_for(&press) {
                            self.inject_locally(&release).await;
                        }
                        self.send_input_event_to_peer(peer_id, press).await;
                    }
                    None => {
                        if self.inject_locally(&press).await {
                            reinjected.lock().await.insert(key);
                        }
                    }
                }
            }
        })
    }

    pub(super) async fn set_keyboard_focus(&self, target: Option<String>) {
        let previous = {
            let mut guard = self.inner.routing.inner.lock().await;
            if guard.keyboard_focus == target {
                return;
            }
            std::mem::replace(&mut guard.keyboard_focus, target.clone())
        };

        if let Some(peer_id) = previous {
            self.release_held_keyboard_inputs(&peer_id).await;
        }
        self.refresh_input_blocking().await;
        self.move_held_modifiers(target).await;
        self.notify_changed();
    }

    pub(super) async fn set_control_state(&self, state: ControlState) {
        let previous = {
            let mut guard = self.inner.routing.inner.lock().await;
            let prev = if matches!(state, ControlState::Local) {
                match &guard.control_state {
                    ControlState::Remote { client_id } => Some(client_id.clone()),
                    ControlState::Local => None,
                }
            } else {
                None
            };
            guard.control_state = state;
            prev
        };
        if let Some(peer_id) = previous {
            self.release_held_mouse_inputs(&peer_id).await;
            self.drop_outgoing_drag(Some(&peer_id)).await;
        }
        self.refresh_input_blocking().await;
        self.notify_changed();
    }

    pub(super) async fn refresh_input_blocking(&self) {
        let (keyboard_peer, mouse_peer) = {
            let routing = self.inner.routing.inner.lock().await;
            let mouse = match &routing.control_state {
                ControlState::Local => None,
                ControlState::Remote { client_id } => Some(client_id.clone()),
            };
            (routing.keyboard_focus.clone(), mouse)
        };
        let local_settings = self.share_settings().await;

        let can_send_keyboard = if let Some(peer_id) = keyboard_peer.as_deref() {
            keyboard_enabled(&local_settings) && self.has_active_connection(peer_id).await
        } else {
            false
        };
        // Dropping the destination here is local-only: pause/disconnect/
        // keyboard-off cannot be announced to a peer that may be gone. Both
        // machines can end up with no destination, which the unconditional
        // claim on the next local mouse move heals.
        if keyboard_peer.is_some() && (local_settings.pause_all || !can_send_keyboard) {
            if let Some(peer_id) = keyboard_peer.as_deref() {
                self.release_held_keyboard_inputs(peer_id).await;
            }
            self.inner.routing.inner.lock().await.keyboard_focus = None;
        }

        let Some(peer_id) = mouse_peer else {
            self.clear_pending_mouse_delta().await;
            self.inner
                .input
                .set_input_blocking(can_send_keyboard && !local_settings.pause_all, false);
            return;
        };

        let active = self.has_active_connection(&peer_id).await;
        let can_send_mouse = mouse_enabled(&local_settings);

        if !active || local_settings.pause_all || !can_send_mouse {
            self.release_held_mouse_inputs(&peer_id).await;
            self.clear_pending_mouse_delta().await;
            let drop_keyboard = {
                let mut routing = self.inner.routing.inner.lock().await;
                routing.control_state = ControlState::Local;
                if routing.keyboard_focus.as_deref() == Some(peer_id.as_str()) {
                    routing.keyboard_focus = None;
                    true
                } else {
                    false
                }
            };
            // Mouse ownership just returned local; keyboard follows it so the
            // two can never split.
            if drop_keyboard {
                self.release_held_keyboard_inputs(&peer_id).await;
            }
            self.inner.input.set_input_blocking(false, false);
            return;
        }

        self.inner
            .input
            .set_input_blocking(can_send_keyboard, can_send_mouse);
    }

    pub async fn handle_received_input(
        &self,
        source_peer_id: &str,
        packet: InputPacket,
    ) -> Result<()> {
        if !self
            .validate_incoming_input(source_peer_id, &packet)
            .await?
        {
            return Ok(());
        }
        self.inject_and_handle_remote_boundary(source_peer_id, &packet)
            .await
    }

    async fn validate_incoming_input(
        &self,
        source_peer_id: &str,
        packet: &InputPacket,
    ) -> Result<bool> {
        if packet.source_device_id != source_peer_id {
            bail!("input packet source does not match websocket peer");
        }
        if !self.is_trusted_peer(source_peer_id).await {
            return Ok(false);
        }

        if !self
            .remember_input_sequence(source_peer_id, packet.sequence)
            .await
        {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some("duplicate_or_stale_sequence".to_string()),
            )
            .await;
            return Ok(false);
        }

        if packet.target_device_id != self.local_id().await {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some(format!("target_mismatch:{}", packet.target_device_id)),
            )
            .await;
            return Ok(false);
        }

        let settings = self.share_settings().await;
        if settings.pause_all {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some("pause_all".to_string()),
            )
            .await;
            return Ok(false);
        }

        if let Some(reason) = self
            .input_receive_block_reason(source_peer_id, &packet.event, &settings)
            .await
        {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some(reason),
            )
            .await;
            return Ok(false);
        }

        Ok(true)
    }

    async fn inject_and_handle_remote_boundary(
        &self,
        source_peer_id: &str,
        packet: &InputPacket,
    ) -> Result<()> {
        self.record_input_debug("remote_received", Some(source_peer_id), &packet.event, None)
            .await;
        tracing::debug!(
            from = %source_peer_id,
            sequence = packet.sequence,
            "injecting remote input packet"
        );
        // Checked before injecting: the motion that leaves this screen moves
        // the cursor on the peer's screen, not along our edge.
        if let InputEvent::MouseMove { dx, dy } = packet.event {
            if let Some(crossing) = self.crossing_out(source_peer_id, dx, dy).await {
                self.carry_drag_home(source_peer_id).await;
                self.finish_boundary_return(
                    source_peer_id,
                    crossing.direction,
                    Some(crossing.entry),
                )
                .await;
                return Ok(());
            }
        }
        // The release of a button that went down on the peer's own screen:
        // it ends a file drag that crossed over. Injecting it alone would be
        // half a click here.
        if self
            .is_foreign_button_release(source_peer_id, &packet.event)
            .await
        {
            if is_left_mouse_up(&packet.event) {
                self.drop_files_from(source_peer_id).await;
            }
            return Ok(());
        }
        if let Err(err) = self.inner.input.inject_event(&packet.event) {
            self.record_input_debug(
                "remote_inject_failed",
                Some(source_peer_id),
                &packet.event,
                Some(err.to_string()),
            )
            .await;
            return Err(err);
        }
        self.record_input_debug("remote_injected", Some(source_peer_id), &packet.event, None)
            .await;
        self.track_injected_input(source_peer_id, &packet.event)
            .await;
        Ok(())
    }

    /// Finds out whether a peer's mouse motion takes the shared cursor off
    /// this screen and back to the peer's.
    async fn crossing_out(&self, peer_id: &str, dx: i32, dy: i32) -> Option<Crossing> {
        let entered_through = self.incoming_control_boundary(peer_id).await?;
        let position = self.inner.input.current_mouse_position()?;
        let from = (position.x, position.y);
        let to = (from.0.saturating_add(dx), from.1.saturating_add(dy));
        if self.stays_on_this_desktop(to) {
            return None;
        }
        if !self.peer_buttons_allow_crossing(peer_id).await {
            return None;
        }
        let crossing = self
            .crossing_home(peer_id, entered_through, from, to)
            .await?;
        self.pushes_through_edge(crossing.overshoot)
            .await
            .then_some(crossing)
    }

    fn stays_on_this_desktop(&self, to: (i32, i32)) -> bool {
        self.inner
            .input
            .monitors()
            .iter()
            .any(|monitor| monitor.contains(to.0, to.1))
            || self.inner.input.cursor_confined()
    }

    /// Leaving mid-selection or while moving a window would drop the button
    /// halfway; only a file drag may cross with the button down.
    async fn peer_buttons_allow_crossing(&self, peer_id: &str) -> bool {
        let held = self
            .inner
            .input_pipeline
            .injected_held_by_peer
            .lock()
            .await
            .get(peer_id)
            .map(|held| {
                held.keys()
                    .filter_map(|key| match key {
                        HeldInputKey::Mouse(button) => Some(*button),
                        HeldInputKey::Key { .. } => None,
                    })
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default();
        held.is_empty()
            || (held.contains(&MouseButton::Left) && self.inner.shell_drop.is_file_drag_active())
    }

    async fn is_foreign_button_release(&self, peer_id: &str, event: &InputEvent) -> bool {
        matches!(event, InputEvent::MouseButtonUp { .. })
            && !self.releases_injected_input(peer_id, event).await
    }

    /// Forgets that a peer holds a button here, after we released it.
    pub(super) async fn forget_injected_button(&self, peer_id: &str, button: MouseButton) {
        if let Some(held) = self
            .inner
            .input_pipeline
            .injected_held_by_peer
            .lock()
            .await
            .get_mut(peer_id)
        {
            held.remove(&HeldInputKey::Mouse(button));
        }
    }

    pub async fn handle_local_input_captured(&self, captured: CapturedInput) {
        self.record_input_debug("local_captured", None, &captured.event, None)
            .await;

        if is_emergency_return(&captured) {
            tracing::info!("emergency hotkey pressed; returning control to local device");
            self.handle_input_interrupted("emergency_hotkey").await;
            return;
        }

        self.track_physical_state(&captured.event).await;
        if captured.event.is_keyboard() {
            self.inner.routing.inner.lock().await.last_local_key_ms = now_epoch_ms();
            if is_escape_down(&captured.event) {
                self.cancel_drag().await;
            }
            self.route_captured_key(captured).await;
            return;
        }

        self.route_local_mouse(captured).await;
    }

    /// Follows which buttons and modifier keys are physically down on this
    /// machine, wherever their events are routed.
    async fn track_physical_state(&self, event: &InputEvent) {
        let mut routing = self.inner.routing.inner.lock().await;
        match event {
            InputEvent::MouseButtonDown { button } => {
                routing.held_buttons.insert(*button);
            }
            InputEvent::MouseButtonUp { button } => {
                routing.held_buttons.remove(button);
            }
            InputEvent::KeyDown { key, .. } if matches!(key.as_str(), "Shift" | "Control") => {
                if let Some(key) = held_input_key(event) {
                    routing.held_modifiers.insert(key, event.clone());
                }
            }
            InputEvent::KeyUp { .. } => {
                if let Some(key) = held_input_key(event) {
                    routing.held_modifiers.remove(&key);
                }
            }
            _ => {}
        }
    }

    async fn route_local_mouse(&self, captured: CapturedInput) {
        let recovery_remaining_ms = self.input_recovery_remaining_ms().await;
        if recovery_remaining_ms > 0 {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some(format!("input_recovery_cooldown:{recovery_remaining_ms}ms")),
            )
            .await;
            return;
        }

        let settings = self.share_settings().await;
        if settings.pause_all {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some("pause_all".to_string()),
            )
            .await;
            self.set_routing_targets(ControlState::Local, None).await;
            return;
        }

        if is_left_mouse_down(&captured.event) {
            self.drop_outgoing_drag(None).await;
        }
        let released_left = is_left_mouse_up(&captured.event);
        if let Some(client_id) = self.current_remote_client().await {
            self.send_captured_input_to_peer(&client_id, captured).await;
            if released_left {
                self.send_dragged_files(&client_id).await;
            }
            return;
        }
        if released_left {
            self.receive_dropped_files_here().await;
        }

        // Our own physical mouse is deliberately moving on our own screen:
        // this machine is now the active mouse location, so claim the shared
        // keyboard destination. The claim does not depend on current routing
        // — many paths (disconnect, pause, cancel, a lost claim) leave BOTH
        // machines with no destination, and only "the mouse is here" can heal
        // that.
        if self.local_mouse_shows_claim_intent(&captured.event).await {
            self.claim_keyboard_destination().await;
        }

        if !mouse_enabled(&settings) {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some("control_state_local".to_string()),
            )
            .await;
            return;
        }

        let Some(crossing) = self.crossing_away(&captured).await else {
            return;
        };
        self.take_cursor_from_controllers(crossing.direction).await;
        if self.follow_crossing(&crossing).await {
            self.carry_drag_to(&crossing.device_id).await;
        }
    }

    /// Finds out whether a motion of our own mouse takes the cursor off this
    /// screen and onto a connected peer's.
    async fn crossing_away(&self, captured: &CapturedInput) -> Option<Crossing> {
        let (InputEvent::MouseMove { dx, dy }, Some(position)) =
            (&captured.event, captured.mouse_position)
        else {
            return None;
        };
        let to = (position.x, position.y);
        if self.stays_on_this_desktop(to) {
            return None;
        }
        let from = (to.0.saturating_sub(*dx), to.1.saturating_sub(*dy));
        let crossing = self.crossing_from_here(from, to).await?;
        if !self.local_buttons_allow_crossing().await {
            return None;
        }
        self.pushes_through_edge(crossing.overshoot)
            .await
            .then_some(crossing)
    }

    async fn local_buttons_allow_crossing(&self) -> bool {
        let held = self.inner.routing.inner.lock().await.held_buttons.clone();
        held.is_empty()
            || (held.contains(&MouseButton::Left)
                && (self.inner.shell_drop.is_file_drag_active()
                    || self.carries_files_from_peer().await))
    }

    /// Broadcasts "the active mouse — and therefore the shared keyboard — is
    /// on this machine" to every connected trusted peer, and drops any local
    /// routing to a peer. Peers whose own cursor is currently on this screen
    /// are skipped: the shared cursor is theirs, so their control stands.
    ///
    /// Throttled while the destination is unchanged so a mouse-move burst
    /// cannot spam the socket; an actual change is sent immediately. Runs on
    /// the input hot path, so sends are `try_send` only.
    pub(super) async fn claim_keyboard_destination(&self) {
        let now = now_epoch_ms();
        let local_id = self.local_id().await;
        let (changed, keyboard_epoch) = {
            let mut routing = self.inner.routing.inner.lock().await;
            let changed = routing.keyboard_focus.is_some();
            if !changed
                && now.saturating_sub(routing.last_claim_sent_ms) < KEYBOARD_CLAIM_THROTTLE_MS
            {
                return;
            }
            routing.last_claim_sent_ms = now;
            // A new decision gets a new epoch; re-broadcasting an unchanged one
            // keeps its epoch so it cannot outrank a newer claim elsewhere.
            if changed || routing.keyboard_epoch.1 != local_id {
                routing.keyboard_epoch.0 = routing.keyboard_epoch.0.saturating_add(1);
                routing.keyboard_epoch.1 = local_id.clone();
            }
            (changed, routing.keyboard_epoch.0)
        };
        if changed {
            self.set_keyboard_focus(None).await;
        }
        for peer_id in self.claimable_peer_ids().await {
            let envelope = WsEnvelope::ControlReturn {
                source_device_id: local_id.clone(),
                target_device_id: peer_id.clone(),
                boundary: ScreenPosition::Center,
                destination_device_id: local_id.clone(),
                keyboard_epoch,
                entry: None,
            };
            if !self.try_send_to_peer(&peer_id, envelope).await {
                tracing::debug!(peer = %peer_id, "failed to send keyboard destination claim");
            }
        }
    }

    async fn claimable_peer_ids(&self) -> Vec<String> {
        let trusted = self
            .inner
            .peers
            .persisted
            .read()
            .await
            .trusted_peers
            .iter()
            .map(|peer| peer.device_id.clone())
            .collect::<Vec<_>>();
        let active = self
            .inner
            .peers
            .active_connections
            .read()
            .await
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        let incoming = self
            .inner
            .routing
            .inner
            .lock()
            .await
            .incoming_control_boundaries
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        trusted
            .into_iter()
            .filter(|peer_id| active.contains(peer_id) && !incoming.contains(peer_id))
            .collect()
    }

    /// A local mouse event is a claim only when it looks deliberate: a click
    /// or wheel, or enough motion inside one window — and motion alone never
    /// claims right after local typing (palm on the trackpad, jitter).
    pub(super) async fn local_mouse_shows_claim_intent(&self, event: &InputEvent) -> bool {
        let InputEvent::MouseMove { dx, dy } = event else {
            return match self.tuning().await.keyboard_follow {
                KeyboardFollow::Motion => event.is_mouse(),
                KeyboardFollow::Click => matches!(event, InputEvent::MouseButtonDown { .. }),
            };
        };
        if self.tuning().await.keyboard_follow == KeyboardFollow::Click {
            return false;
        }
        let now = now_epoch_ms();
        let mut routing = self.inner.routing.inner.lock().await;
        let typing = now.saturating_sub(routing.last_local_key_ms) < CLAIM_TYPING_GUARD_MS;
        if typing || now.saturating_sub(routing.claim_motion.0) > CLAIM_MOTION_WINDOW_MS {
            routing.claim_motion = (now, 0, 0);
        }
        if typing {
            return false;
        }
        let (_, x, y) = &mut routing.claim_motion;
        *x = x.saturating_add(*dx);
        *y = y.saturating_add(*dy);
        x.unsigned_abs().saturating_add(y.unsigned_abs()) >= CLAIM_MOTION_THRESHOLD_PX
    }

    /// Starts a new keyboard destination decision owned by `owner` and
    /// returns its Lamport epoch.
    pub(super) async fn bump_keyboard_epoch(&self, owner: &str) -> u64 {
        let mut routing = self.inner.routing.inner.lock().await;
        routing.keyboard_epoch.0 = routing.keyboard_epoch.0.saturating_add(1);
        routing.keyboard_epoch.1 = owner.to_string();
        routing.keyboard_epoch.0
    }

    pub(crate) async fn current_keyboard_epoch(&self) -> u64 {
        self.inner.routing.inner.lock().await.keyboard_epoch.0
    }

    /// Adopts `epoch` only if strictly newer than ours.
    pub(super) async fn raise_keyboard_epoch(&self, epoch: u64, owner: &str) {
        let mut routing = self.inner.routing.inner.lock().await;
        if epoch > routing.keyboard_epoch.0 {
            routing.keyboard_epoch = (epoch, owner.to_string());
        }
    }

    /// A peer's Hello: catch the clock up (a restarted side is back at 0).
    /// The owner is cleared rather than guessed, so our next claim bumps
    /// past every decision the peer knows of.
    pub(crate) async fn note_peer_keyboard_epoch(&self, epoch: u64) {
        self.raise_keyboard_epoch(epoch, "").await;
    }

    /// Folds a received decision into the Lamport clock. Returns true when
    /// `(epoch, owner)` is not older than the latest decision known here;
    /// ties on epoch break by device id, so every machine picks the same
    /// winner. Epoch 0 (legacy peer) is always applied.
    pub(super) async fn observe_keyboard_epoch(&self, epoch: u64, owner: &str) -> bool {
        if epoch == 0 {
            return true;
        }
        let mut routing = self.inner.routing.inner.lock().await;
        if (epoch, owner) >= (routing.keyboard_epoch.0, routing.keyboard_epoch.1.as_str()) {
            routing.keyboard_epoch = (epoch, owner.to_string());
            true
        } else {
            false
        }
    }

    /// Delivers one captured key exactly once. The hook latched, per key,
    /// whether it swallowed the key locally (`captured.swallowed`); routing
    /// can have changed since, so this reconciles the two.
    async fn route_captured_key(&self, captured: CapturedInput) {
        if !captured.swallowed {
            // Already typed here by the OS; forwarding too would double it.
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some("typed_locally".to_string()),
            )
            .await;
            self.settle_typed_release(&captured.event).await;
            return;
        }

        let destination = self.current_keyboard_target().await;
        let Some(key) = held_input_key(&captured.event) else {
            return;
        };
        if !matches!(captured.event, InputEvent::KeyDown { .. }) {
            // A release follows wherever its press went.
            let pressed_here = self
                .inner
                .input_pipeline
                .locally_reinjected_keys
                .lock()
                .await
                .remove(&key);
            if pressed_here {
                self.inject_locally(&captured.event).await;
            }
            let pressed_on_peer = self
                .inner
                .input_pipeline
                .held_input_releases
                .lock()
                .await
                .contains_key(&key);
            match destination {
                Some(client_id) if pressed_on_peer => {
                    self.send_captured_input_to_peer(&client_id, captured).await;
                }
                _ if !pressed_here => {
                    // Its press went to a peer that already got the release
                    // (release_held_keyboard_inputs) when routing moved.
                    self.record_input_debug(
                        "local_dropped",
                        None,
                        &captured.event,
                        Some("release_already_sent".to_string()),
                    )
                    .await;
                }
                _ => {}
            }
            return;
        }

        if let Some(client_id) = destination {
            if self
                .send_captured_input_to_peer(&client_id, captured.clone())
                .await
            {
                return;
            }
        }
        // Swallowed, but there is no remote destination (any more): type it
        // here instead of losing it.
        if self.inject_locally(&captured.event).await {
            self.inner
                .input_pipeline
                .locally_reinjected_keys
                .lock()
                .await
                .insert(key);
        }
    }

    /// The OS here already saw this key's release. A modifier carried along
    /// to a peer still has to be released there.
    async fn settle_typed_release(&self, event: &InputEvent) {
        let (InputEvent::KeyUp { .. }, Some(key)) = (event, held_input_key(event)) else {
            return;
        };
        let pipeline = &self.inner.input_pipeline;
        pipeline.locally_reinjected_keys.lock().await.remove(&key);
        let held_on_peer = pipeline.held_input_releases.lock().await.contains_key(&key);
        if let (true, Some(peer_id)) = (held_on_peer, self.current_keyboard_target().await) {
            self.send_input_event_to_peer(&peer_id, event.clone()).await;
        }
    }

    async fn inject_locally(&self, event: &InputEvent) -> bool {
        match self.inner.input.inject_event(event) {
            Ok(()) => {
                self.record_input_debug("local_reinjected", None, event, None)
                    .await;
                true
            }
            Err(err) => {
                self.record_input_debug(
                    "local_reinject_failed",
                    None,
                    event,
                    Some(err.to_string()),
                )
                .await;
                false
            }
        }
    }

    /// Returns false when the event was not queued for the peer.
    pub(super) async fn send_captured_input_to_peer(
        &self,
        client_id: &str,
        captured: CapturedInput,
    ) -> bool {
        if !self.has_active_connection(client_id).await {
            self.record_input_debug(
                "local_dropped",
                Some(client_id),
                &captured.event,
                Some("peer_not_connected".to_string()),
            )
            .await;
            self.clear_input_target(client_id).await;
            return false;
        }

        if !self
            .can_send_input_to_peer(client_id, &captured.event)
            .await
        {
            self.record_input_debug(
                "local_dropped",
                Some(client_id),
                &captured.event,
                Some("sharing_disabled".to_string()),
            )
            .await;
            self.refresh_input_blocking().await;
            return false;
        }

        if captured.event.is_mouse() && !matches!(captured.event, InputEvent::MouseMove { .. }) {
            self.flush_pending_mouse_delta_to_peer(client_id).await;
        }

        let Some(event) = self.prepare_input_event(client_id, captured.event).await else {
            // Mouse motion coalesced into the pending delta.
            return true;
        };

        self.send_input_event_to_peer(client_id, event).await
    }

    /// Queues an input event without awaiting peer backpressure: the local
    /// input pipeline must never stall behind a slow connection. On a full
    /// queue, mouse movement is folded back into the pending delta and
    /// coalesced later, while key/button events fail fast and release the
    /// target so no held state drifts. Returns false when the event was not
    /// queued (coalesced mouse motion counts as queued).
    async fn queue_input(
        &self,
        client_id: &str,
        event: &InputEvent,
    ) -> std::result::Result<
        std::result::Result<(), mpsc::error::TrySendError<WsEnvelope>>,
        &'static str,
    > {
        // The sequence lock is held from numbering until the packet is in the
        // queue: the receiver drops anything not above its high-water mark,
        // so concurrent senders (bridge, mouse flush, releases) must enqueue
        // in sequence order.
        let mut sequence = self.inner.input_pipeline.input_sequence.lock().await;
        *sequence = sequence.saturating_add(1);
        let packet = InputPacket {
            source_device_id: self.local_id().await,
            target_device_id: client_id.to_string(),
            event: event.clone(),
            sequence: *sequence,
        };
        let envelope = WsEnvelope::Input { packet };
        let Some(sender) = self.connection(client_id).await.map(|peer| peer.tx) else {
            return Err("peer is not connected");
        };
        let backlog = sender.max_capacity() - sender.capacity();
        if matches!(event, InputEvent::MouseMove { .. }) && backlog > MOUSE_BACKLOG_LIMIT {
            return Ok(Err(mpsc::error::TrySendError::Full(envelope)));
        }
        Ok(sender.try_send(envelope))
    }

    pub(super) async fn send_input_event_to_peer(
        &self,
        client_id: &str,
        event: InputEvent,
    ) -> bool {
        match self.queue_input(client_id, &event).await {
            Ok(Ok(())) => {
                self.record_input_debug("local_sent", Some(client_id), &event, None)
                    .await;
                self.track_held_input(&event).await;
                true
            }
            Ok(Err(mpsc::error::TrySendError::Full(_))) => {
                if let InputEvent::MouseMove { dx, dy } = event {
                    {
                        let mut throttle = self.inner.input_pipeline.mouse_throttle.lock().await;
                        throttle.pending_delta.0 += f64::from(dx);
                        throttle.pending_delta.1 += f64::from(dy);
                    }
                    self.schedule_pending_mouse_flush(client_id.to_string())
                        .await;
                    self.record_input_debug(
                        "local_dropped",
                        Some(client_id),
                        &event,
                        Some("peer_queue_full_coalesced".to_string()),
                    )
                    .await;
                    true
                } else {
                    self.record_input_debug(
                        "local_send_failed",
                        Some(client_id),
                        &event,
                        Some("peer_queue_full".to_string()),
                    )
                    .await;
                    tracing::warn!(peer = %client_id, "peer message queue is full; returning control to local");
                    // Held key/button state would drift if we kept routing to
                    // a stalled queue, so routing goes local. The peer cannot
                    // be told (its queue is the thing that is full); its next
                    // mouse move re-claims the destination and heals this.
                    self.clear_input_target(client_id).await;
                    false
                }
            }
            Ok(Err(mpsc::error::TrySendError::Closed(_))) => {
                self.record_input_debug(
                    "local_send_failed",
                    Some(client_id),
                    &event,
                    Some("peer connection closed".to_string()),
                )
                .await;
                tracing::warn!(peer = %client_id, "failed to send input packet: connection closed");
                self.clear_input_target(client_id).await;
                false
            }
            Err(reason) => {
                self.record_input_debug(
                    "local_send_failed",
                    Some(client_id),
                    &event,
                    Some(reason.to_string()),
                )
                .await;
                self.clear_input_target(client_id).await;
                false
            }
        }
    }

    pub(super) async fn clear_input_target(&self, peer_id: &str) {
        self.update_routing_targets(|state, focus| {
            let state = match state {
                ControlState::Remote { client_id } if client_id == peer_id => ControlState::Local,
                other => other.clone(),
            };
            let focus = focus.clone().filter(|focus| focus != peer_id);
            (state, focus)
        })
        .await;
    }

    pub(super) async fn remember_input_sequence(&self, peer_id: &str, sequence: u64) -> bool {
        // Sequences from a peer are strictly increasing over one connection,
        // so the per-peer high-water mark is enough. The
        // entry is reset when the connection is re-registered.
        let mut guard = self.inner.input_pipeline.recent_input_packets.lock().await;
        match guard.entry(peer_id.to_string()) {
            Entry::Vacant(entry) => {
                entry.insert(sequence);
                true
            }
            Entry::Occupied(mut entry) => {
                if sequence > *entry.get() {
                    entry.insert(sequence);
                    true
                } else {
                    false
                }
            }
        }
    }

    pub(super) async fn can_send_input_to_peer(&self, peer_id: &str, event: &InputEvent) -> bool {
        let local = self.share_settings().await;
        if local.pause_all || !self.has_active_connection(peer_id).await {
            return false;
        }

        match event {
            event if event.is_keyboard() => keyboard_enabled(&local),
            event if event.is_mouse() => mouse_enabled(&local),
            _ => false,
        }
    }

    pub(super) async fn input_receive_block_reason(
        &self,
        peer_id: &str,
        event: &InputEvent,
        settings: &ShareSettings,
    ) -> Option<String> {
        if event.is_keyboard() && !keyboard_enabled(settings) {
            return Some("keyboard_receive_disabled".to_string());
        }
        if event.is_mouse() && !mouse_enabled(settings) {
            return Some("mouse_receive_disabled".to_string());
        }
        // Releasing something this peer pressed here always goes through:
        // routing may have moved on (cursor returned, destination changed)
        // between its press and its release, and dropping it would leave the
        // key or button stuck down on this machine.
        if self.releases_injected_input(peer_id, event).await {
            return None;
        }
        // While we drive a remote cursor the shared cursor is not here, so no
        // remote input may be injected (this also blocks double typing).
        if self.current_remote_client().await.is_some() {
            return Some("local_is_controlling_remote".to_string());
        }
        if event.is_keyboard() {
            // ACTIVE MOUSE LOCATION = KEYBOARD DESTINATION for all shared
            // keyboards: any trusted peer's keyboard is accepted whenever
            // this machine is the current destination, regardless of which
            // peer owns the incoming mouse. If our own destination points at
            // a peer, injecting here would type on the wrong machine.
            if self.current_keyboard_target().await.is_some() {
                return Some("keyboard_destination_elsewhere".to_string());
            }
        } else if !self.has_incoming_control_boundary(peer_id).await {
            // Mouse injection still strictly requires the sending peer to own
            // incoming mouse control here.
            return Some("no_active_control_handoff".to_string());
        }
        None
    }

    async fn releases_injected_input(&self, peer_id: &str, event: &InputEvent) -> bool {
        if release_event_for(event).is_some() {
            return false;
        }
        let Some(key) = held_input_key(event) else {
            return false;
        };
        self.inner
            .input_pipeline
            .injected_held_by_peer
            .lock()
            .await
            .get(peer_id)
            .is_some_and(|held| held.contains_key(&key))
    }

    async fn track_injected_input(&self, peer_id: &str, event: &InputEvent) {
        let Some(key) = held_input_key(event) else {
            return;
        };
        let mut all = self.inner.input_pipeline.injected_held_by_peer.lock().await;
        match release_event_for(event) {
            Some(release) => {
                all.entry(peer_id.to_string())
                    .or_default()
                    .insert(key, release);
            }
            None => {
                if let Some(held) = all.get_mut(peer_id) {
                    held.remove(&key);
                }
            }
        }
    }

    /// Releases, on this machine, every key/button the peer pressed here and
    /// never released (disconnect, cancel).
    pub(super) async fn release_injected_inputs_from(&self, peer_id: &str, reason: &str) {
        let held = self
            .inner
            .input_pipeline
            .injected_held_by_peer
            .lock()
            .await
            .remove(peer_id);
        for release in held.into_iter().flat_map(HashMap::into_values) {
            if let Err(err) = self.inner.input.inject_event(&release) {
                tracing::debug!(peer = %peer_id, "failed to release injected input: {err:#}");
            }
            self.record_input_debug(
                "remote_released",
                Some(peer_id),
                &release,
                Some(reason.to_string()),
            )
            .await;
        }
    }

    pub(super) async fn prepare_input_event(
        &self,
        client_id: &str,
        event: InputEvent,
    ) -> Option<InputEvent> {
        let InputEvent::MouseMove { dx, dy } = event else {
            return Some(event);
        };

        let speed = self.mouse_motion_factor(client_id).await;
        let now = now_epoch_ms();
        let needs_schedule = {
            let mut throttle = self.inner.input_pipeline.mouse_throttle.lock().await;
            throttle.pending_delta.0 += f64::from(dx) * speed;
            throttle.pending_delta.1 += f64::from(dy) * speed;
            if now.saturating_sub(throttle.last_sent_at_ms) < MOUSE_MOVE_THROTTLE_MS {
                true
            } else {
                throttle.last_sent_at_ms = now;
                return take_whole_mouse_delta(&mut throttle.pending_delta)
                    .map(|(dx, dy)| InputEvent::MouseMove { dx, dy });
            }
        };
        if needs_schedule {
            self.schedule_pending_mouse_flush(client_id.to_string())
                .await;
        }
        None
    }

    pub(super) async fn clear_pending_mouse_delta(&self) {
        self.inner
            .input_pipeline
            .mouse_throttle
            .lock()
            .await
            .pending_delta = (0.0, 0.0);
    }

    pub(super) async fn schedule_pending_mouse_flush(&self, client_id: String) {
        {
            let mut throttle = self.inner.input_pipeline.mouse_throttle.lock().await;
            if throttle.flush_scheduled {
                return;
            }
            throttle.flush_scheduled = true;
        }

        let runtime = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(MOUSE_MOVE_THROTTLE_MS)).await;
            runtime
                .inner
                .input_pipeline
                .mouse_throttle
                .lock()
                .await
                .flush_scheduled = false;
            runtime.flush_pending_mouse_delta_to_peer(&client_id).await;
        });
    }

    pub(super) fn flush_pending_mouse_delta_to_peer<'a>(
        &'a self,
        client_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if self.current_remote_client().await.as_deref() != Some(client_id) {
                self.clear_pending_mouse_delta().await;
                return;
            }
            let delta = {
                let mut throttle = self.inner.input_pipeline.mouse_throttle.lock().await;
                let Some(delta) = take_whole_mouse_delta(&mut throttle.pending_delta) else {
                    return;
                };
                throttle.last_sent_at_ms = now_epoch_ms();
                delta
            };
            let _ = self
                .send_input_event_to_peer(
                    client_id,
                    InputEvent::MouseMove {
                        dx: delta.0,
                        dy: delta.1,
                    },
                )
                .await;
        })
    }

    pub(super) async fn track_held_input(&self, event: &InputEvent) {
        let Some(key) = held_input_key(event) else {
            return;
        };

        let mut held = self.inner.input_pipeline.held_input_releases.lock().await;
        if let Some(release) = release_event_for(event) {
            held.insert(key, release);
        } else {
            held.remove(&key);
        }
    }

    pub(super) async fn release_held_keyboard_inputs(&self, peer_id: &str) {
        self.release_held_inputs_matching(peer_id, InputEvent::is_keyboard)
            .await;
    }

    pub(super) async fn release_held_mouse_inputs(&self, peer_id: &str) {
        self.release_held_inputs_matching(peer_id, InputEvent::is_mouse)
            .await;
    }

    pub(super) async fn release_held_inputs_matching(
        &self,
        peer_id: &str,
        should_release: fn(&InputEvent) -> bool,
    ) {
        let releases: Vec<InputEvent> = {
            let mut held = self.inner.input_pipeline.held_input_releases.lock().await;
            let mut releases = Vec::new();
            let mut retained = HashMap::new();
            for (key, event) in held.drain() {
                if should_release(&event) {
                    releases.push(event);
                } else {
                    retained.insert(key, event);
                }
            }
            *held = retained;
            releases
        };

        for event in releases {
            // Releases run inside the fail-fast path of a full peer queue, so
            // they are best effort: never block on that same queue.
            if !matches!(self.queue_input(peer_id, &event).await, Ok(Ok(()))) {
                tracing::debug!(peer = %peer_id, "failed to queue input release");
            }
        }
    }
}

pub(super) fn is_emergency_return(captured: &CapturedInput) -> bool {
    matches!(&captured.event, InputEvent::KeyDown { key, .. } if key.eq_ignore_ascii_case("L") || key.eq_ignore_ascii_case("Delete"))
        && captured.modifiers.ctrl
        && captured.modifiers.alt
}

fn is_left_mouse_down(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::MouseButtonDown {
            button: MouseButton::Left
        }
    )
}

fn is_escape_down(event: &InputEvent) -> bool {
    matches!(event, InputEvent::KeyDown { key, .. } if key == "Escape")
}

pub(super) fn is_left_mouse_up(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::MouseButtonUp {
            button: crate::types::MouseButton::Left
        }
    )
}

pub(super) fn held_input_key(event: &InputEvent) -> Option<HeldInputKey> {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        }
        | InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        } => Some(HeldInputKey::Key {
            key: key.clone(),
            scan_code: *scan_code,
            extended: *extended,
        }),
        InputEvent::MouseButtonDown { button } | InputEvent::MouseButtonUp { button } => {
            Some(HeldInputKey::Mouse(*button))
        }
        _ => None,
    }
}

pub(super) fn release_event_for(event: &InputEvent) -> Option<InputEvent> {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        } => Some(InputEvent::KeyUp {
            key: key.clone(),
            scan_code: *scan_code,
            extended: *extended,
        }),
        InputEvent::MouseButtonDown { button } => {
            Some(InputEvent::MouseButtonUp { button: *button })
        }
        _ => None,
    }
}

fn take_whole_mouse_delta(pending: &mut (f64, f64)) -> Option<(i32, i32)> {
    // Whole pixels go out; the fraction left by speed scaling carries
    // over so slow motion at low speeds still adds up.
    let (dx, dy) = (pending.0.trunc(), pending.1.trunc());
    pending.0 -= dx;
    pending.1 -= dy;
    let (dx, dy) = (dx as i32, dy as i32);
    if dx == 0 && dy == 0 {
        None
    } else {
        Some((dx, dy))
    }
}
