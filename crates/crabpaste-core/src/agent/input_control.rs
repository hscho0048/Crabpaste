//! Keyboard/mouse ownership: local capture, remote injection, routing and
//! blocking. Invariant: MOUSE LOCATION = KEYBOARD DESTINATION.

use super::*;

impl AppRuntime {
    pub async fn control_status(&self) -> ControlStatus {
        let mouse_state = self.inner.control_state.read().await.clone();
        let state = match mouse_state {
            ControlState::Remote { .. } => mouse_state,
            ControlState::Local => {
                if let Some(client_id) = self.current_keyboard_target().await {
                    ControlState::Remote { client_id }
                } else if let Some(client_id) = self.current_incoming_controller().await {
                    ControlState::Remote { client_id }
                } else {
                    ControlState::Local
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
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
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
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
        self.return_incoming_controllers(ScreenPosition::Center, reason, false)
            .await;
        self.broadcast_control_cancel(reason).await;
        crate::input::set_remote_control_enabled(false);
    }

    pub async fn retry_input_recovery(&self, reason: &str) {
        self.record_input_system_debug("input_recovery_retry", reason)
            .await;
        self.set_keyboard_focus(None).await;
        self.set_control_state(ControlState::Local).await;
        self.return_incoming_controllers(ScreenPosition::Center, reason, false)
            .await;
        self.broadcast_control_cancel(reason).await;
        crate::input::set_remote_control_enabled(false);
    }

    pub(super) async fn start_input_recovery_cooldown(&self, reason: &str) {
        let until = now_epoch_ms().saturating_add(INPUT_RECOVERY_COOLDOWN_MS);
        let mut guard = self.inner.input_recovery_until_ms.lock().await;
        if *guard < until {
            *guard = until;
        }
        drop(guard);
        self.record_input_system_debug(
            "input_recovery_cooldown",
            format!("{reason}; until_ms={until}"),
        )
        .await;
    }

    pub(super) async fn input_recovery_remaining_ms(&self) -> u64 {
        self.inner
            .input_recovery_until_ms
            .lock()
            .await
            .saturating_sub(now_epoch_ms())
    }

    pub(super) async fn current_remote_client(&self) -> Option<String> {
        match self.inner.control_state.read().await.clone() {
            ControlState::Local => None,
            ControlState::Remote { client_id } => Some(client_id),
        }
    }

    pub(super) async fn current_incoming_controller(&self) -> Option<String> {
        self.incoming_controller_ids().await.into_iter().next()
    }

    pub(super) async fn incoming_controller_ids(&self) -> Vec<String> {
        // Mouse ownership is the single source of truth: a peer controls this
        // machine iff it holds an incoming mouse boundary here.
        let mut peer_ids = self
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        peer_ids.sort();
        peer_ids
    }

    pub(super) async fn current_outgoing_control_peer_ids(&self) -> Vec<String> {
        let mut peer_ids = HashSet::new();
        if let Some(peer_id) = self.current_remote_client().await {
            peer_ids.insert(peer_id);
        }
        if let Some(peer_id) = self.current_keyboard_target().await {
            peer_ids.insert(peer_id);
        }
        peer_ids.into_iter().collect()
    }

    pub(super) async fn current_keyboard_target(&self) -> Option<String> {
        self.inner.keyboard_focus.read().await.clone()
    }

    pub(super) async fn set_keyboard_focus(&self, target: Option<String>) {
        let previous = {
            let mut guard = self.inner.keyboard_focus.write().await;
            if *guard == target {
                return;
            }
            std::mem::replace(&mut *guard, target)
        };

        if let Some(peer_id) = previous {
            self.release_held_keyboard_inputs(&peer_id).await;
        }
        self.refresh_input_blocking().await;
    }

    pub(super) async fn set_control_state(&self, state: ControlState) {
        if matches!(state, ControlState::Local) {
            if let Some(peer_id) = self.current_remote_client().await {
                self.release_held_mouse_inputs(&peer_id).await;
            }
        }

        {
            let mut guard = self.inner.control_state.write().await;
            *guard = state;
        }
        self.refresh_input_blocking().await;
    }

    pub(super) async fn refresh_input_blocking(&self) {
        let keyboard_peer = self.current_keyboard_target().await;
        let mouse_peer = self.current_remote_client().await;
        let local_settings = self.share_settings().await;

        let can_send_keyboard = if let Some(peer_id) = keyboard_peer.as_deref() {
            keyboard_enabled(&local_settings) && self.has_active_connection(peer_id).await
        } else {
            false
        };
        if keyboard_peer.is_some() && (local_settings.pause_all || !can_send_keyboard) {
            if let Some(peer_id) = keyboard_peer.as_deref() {
                self.release_held_keyboard_inputs(peer_id).await;
            }
            *self.inner.keyboard_focus.write().await = None;
        }

        let Some(peer_id) = mouse_peer else {
            self.clear_pending_mouse_delta().await;
            crate::input::set_input_blocking(can_send_keyboard && !local_settings.pause_all, false);
            return;
        };

        let active = self.has_active_connection(&peer_id).await;
        let can_send_mouse = mouse_enabled(&local_settings);

        if !active || local_settings.pause_all || !can_send_mouse {
            self.release_held_mouse_inputs(&peer_id).await;
            self.clear_pending_mouse_delta().await;
            {
                let mut guard = self.inner.control_state.write().await;
                *guard = ControlState::Local;
            }
            // Mouse ownership just returned local; keyboard follows it so the
            // two can never split.
            if self.current_keyboard_target().await.as_deref() == Some(peer_id.as_str()) {
                self.release_held_keyboard_inputs(&peer_id).await;
                *self.inner.keyboard_focus.write().await = None;
            }
            crate::input::set_input_blocking(false, false);
            return;
        }

        crate::input::set_input_blocking(can_send_keyboard, can_send_mouse);
    }

    pub async fn handle_received_input(
        &self,
        source_peer_id: &str,
        packet: InputPacket,
    ) -> Result<()> {
        if packet.source_device_id != source_peer_id {
            bail!("input packet source does not match websocket peer");
        }

        if !self
            .remember_input_sequence(source_peer_id, packet.sequence, packet.timestamp)
            .await
        {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some("duplicate_or_stale_sequence".to_string()),
            )
            .await;
            return Ok(());
        }

        if packet.target_device_id != self.local_id().await {
            self.record_input_debug(
                "remote_dropped",
                Some(source_peer_id),
                &packet.event,
                Some(format!("target_mismatch:{}", packet.target_device_id)),
            )
            .await;
            return Ok(());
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
            return Ok(());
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
            return Ok(());
        }

        self.record_input_debug("remote_received", Some(source_peer_id), &packet.event, None)
            .await;
        tracing::debug!(
            from = %source_peer_id,
            sequence = packet.sequence,
            "injecting remote input packet"
        );
        if let Err(err) = crate::input::inject_event(&packet.event) {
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
        if packet.event.is_mouse() {
            if is_left_mouse_up(&packet.event) {
                self.capture_incoming_file_drop_destination(source_peer_id)
                    .await;
            }
            // Deliberately no keyboard-state change here: a peer's mouse must
            // never write THIS machine's keyboard routing (per-source rule).
            // Our keyboard_focus follows our own control_state only, and
            // Remote state already rejects all incoming input upstream.
            self.maybe_return_control_at_boundary(source_peer_id, &packet.event)
                .await;
        }
        Ok(())
    }

    pub async fn handle_received_secure_input(
        &self,
        source_peer_id: &str,
        packet: SecureInputPacket,
    ) -> Result<()> {
        let packet = self.decrypt_input_packet(source_peer_id, packet).await?;
        self.handle_received_input(source_peer_id, packet).await
    }

    pub async fn handle_local_input_captured(&self, captured: CapturedInput) {
        self.record_input_debug("local_captured", None, &captured.event, None)
            .await;

        if is_emergency_return(&captured) {
            tracing::info!("emergency hotkey pressed; returning control to local device");
            self.handle_input_interrupted("emergency_hotkey").await;
            return;
        }

        let is_left_up = is_left_mouse_up(&captured.event);
        if is_left_mouse_down(&captured.event) {
            self.start_file_drag_gesture().await;
        } else if let InputEvent::MouseMove { dx, dy } = &captured.event {
            self.track_file_drag_motion(*dx, *dy).await;
        }

        if captured.event.is_mouse() {
            self.notify_incoming_controllers_local_mouse_took_over(&captured)
                .await;
        }

        let recovery_remaining_ms = self.input_recovery_remaining_ms().await;
        if recovery_remaining_ms > 0 {
            self.record_input_debug(
                "local_dropped",
                None,
                &captured.event,
                Some(format!("input_recovery_cooldown:{recovery_remaining_ms}ms")),
            )
            .await;
            if is_left_up {
                self.clear_file_drag_gesture().await;
            }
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
            self.set_keyboard_focus(None).await;
            self.set_control_state(ControlState::Local).await;
            if is_left_up {
                self.clear_file_drag_gesture().await;
            }
            return;
        }

        let current = self.inner.control_state.read().await.clone();
        if captured.event.is_keyboard() {
            if let Some(client_id) = self.current_keyboard_target().await {
                self.send_captured_input_to_peer(&client_id, captured).await;
                return;
            }
        }

        match current {
            ControlState::Local => {
                if !mouse_enabled(&settings) || !captured.event.is_mouse() {
                    self.record_input_debug(
                        "local_dropped",
                        None,
                        &captured.event,
                        Some("control_state_local".to_string()),
                    )
                    .await;
                    if is_left_up {
                        self.clear_file_drag_gesture().await;
                    }
                    return;
                }

                // Our own physical mouse is moving on our own screen: this
                // machine is now the active mouse location, so claim the
                // shared keyboard destination — clear local routing and tell
                // the peer the destination moved here (non-blocking; the
                // input hot path must never await a stalled peer queue).
                if let Some(stale_target) = self.current_keyboard_target().await {
                    self.set_keyboard_focus(None).await;
                    let envelope = WsEnvelope::ControlReturn {
                        source_device_id: self.local_id().await,
                        target_device_id: stale_target.clone(),
                        boundary: ScreenPosition::Center,
                        destination_device_id: self.local_id().await,
                    };
                    if !self.try_send_to_peer(&stale_target, envelope).await {
                        tracing::debug!(peer = %stale_target, "failed to send keyboard destination claim");
                    }
                }
                if let Some(position) = captured.mouse_position {
                    if let Some(direction) = boundary_for_position(position) {
                        if let Some(target_id) = self.target_for_boundary(direction).await {
                            self.capture_file_drag_candidate(&target_id).await;
                            if let Err(err) = self
                                .set_control_target_from_boundary(&target_id, Some(direction))
                                .await
                            {
                                self.clear_file_drag_gesture().await;
                                tracing::debug!(
                                    target = %target_id,
                                    "failed to move control to boundary target: {err:#}"
                                );
                            }
                        }
                    }
                }
                if is_left_up {
                    self.clear_file_drag_gesture().await;
                }
            }
            ControlState::Remote { client_id } => {
                if captured.event.is_keyboard() {
                    // Keyboard focus was not granted to this peer (mouse-only
                    // takeover). Keys stay local; forwarding them here would
                    // type on both machines at once.
                    self.record_input_debug(
                        "local_dropped",
                        Some(&client_id),
                        &captured.event,
                        Some("keyboard_not_focused".to_string()),
                    )
                    .await;
                    return;
                }
                let should_finish_file_drop = is_left_up;
                self.send_captured_input_to_peer(&client_id, captured).await;
                if should_finish_file_drop {
                    self.finish_file_drag_gesture(&client_id).await;
                }
            }
        }
    }

    pub(super) async fn send_captured_input_to_peer(
        &self,
        client_id: &str,
        captured: CapturedInput,
    ) {
        if !self.has_active_connection(client_id).await {
            self.record_input_debug(
                "local_dropped",
                Some(client_id),
                &captured.event,
                Some("peer_not_connected".to_string()),
            )
            .await;
            self.clear_input_target(client_id).await;
            return;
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
            return;
        }

        if captured.event.is_mouse() && !matches!(captured.event, InputEvent::MouseMove { .. }) {
            self.flush_pending_mouse_delta_to_peer(client_id).await;
        }

        let Some(event) = self.prepare_input_event(client_id, captured.event).await else {
            return;
        };

        self.send_input_event_to_peer(client_id, event).await;
    }

    /// Queues an input event without awaiting peer backpressure: the local
    /// input pipeline must never stall behind a slow connection. On a full
    /// queue, mouse movement is folded back into the pending delta and
    /// coalesced later, while key/button events fail fast and release the
    /// target so no held state drifts.
    pub(super) async fn send_input_event_to_peer(&self, client_id: &str, event: InputEvent) {
        let packet = InputPacket {
            source_device_id: self.local_id().await,
            target_device_id: client_id.to_string(),
            event: event.clone(),
            sequence: self.next_input_sequence().await,
            timestamp: now_epoch_s(),
        };
        let envelope = match self.encrypt_input_packet(client_id, &packet).await {
            Ok(packet) => WsEnvelope::SecureInput { packet },
            Err(err) => {
                tracing::warn!(peer = %client_id, "failed to encrypt input packet: {err:#}");
                self.clear_input_target(client_id).await;
                return;
            }
        };

        let sender = self
            .inner
            .active_connections
            .read()
            .await
            .get(client_id)
            .cloned();
        let Some(sender) = sender else {
            self.record_input_debug(
                "local_send_failed",
                Some(client_id),
                &event,
                Some("peer is not connected".to_string()),
            )
            .await;
            self.clear_input_target(client_id).await;
            return;
        };

        match sender.try_send(envelope) {
            Ok(()) => {
                self.record_input_debug("local_sent", Some(client_id), &event, None)
                    .await;
                self.track_held_input(&event).await;
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                if let InputEvent::MouseMove { dx, dy } = event {
                    let mut pending = self.inner.pending_mouse_delta.lock().await;
                    pending.0 = pending.0.saturating_add(dx);
                    pending.1 = pending.1.saturating_add(dy);
                    drop(pending);
                    self.record_input_debug(
                        "local_dropped",
                        Some(client_id),
                        &event,
                        Some("peer_queue_full_coalesced".to_string()),
                    )
                    .await;
                } else {
                    self.record_input_debug(
                        "local_send_failed",
                        Some(client_id),
                        &event,
                        Some("peer_queue_full".to_string()),
                    )
                    .await;
                    tracing::warn!(peer = %client_id, "peer message queue is full; returning control to local");
                    self.clear_input_target(client_id).await;
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.record_input_debug(
                    "local_send_failed",
                    Some(client_id),
                    &event,
                    Some("peer connection closed".to_string()),
                )
                .await;
                tracing::warn!(peer = %client_id, "failed to send input packet: connection closed");
                self.clear_input_target(client_id).await;
            }
        }
    }

    pub(super) async fn clear_input_target(&self, peer_id: &str) {
        if self.current_remote_client().await.as_deref() == Some(peer_id) {
            self.set_control_state(ControlState::Local).await;
        }
        if self.current_keyboard_target().await.as_deref() == Some(peer_id) {
            self.set_keyboard_focus(None).await;
        }
    }

    pub(super) async fn remember_input_sequence(
        &self,
        peer_id: &str,
        sequence: u64,
        timestamp: u64,
    ) -> bool {
        let now = now_epoch_s();
        if timestamp.abs_diff(now) > 30 {
            tracing::debug!(
                peer = %peer_id,
                sequence,
                timestamp,
                "dropped stale input packet"
            );
            return false;
        }

        // Sequences from a peer are strictly increasing over one connection,
        // so replay protection only needs the per-peer high-water mark. The
        // entry is reset when the connection is re-registered.
        let mut guard = self.inner.recent_input_packets.lock().await;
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
        } else if !self
            .inner
            .incoming_control_boundaries
            .lock()
            .await
            .contains_key(peer_id)
        {
            // Mouse injection still strictly requires the sending peer to own
            // incoming mouse control here.
            return Some("no_active_control_handoff".to_string());
        }
        None
    }

    pub(super) async fn prepare_input_event(
        &self,
        client_id: &str,
        event: InputEvent,
    ) -> Option<InputEvent> {
        let InputEvent::MouseMove { dx, dy } = event else {
            return Some(event);
        };

        {
            let mut pending = self.inner.pending_mouse_delta.lock().await;
            pending.0 = pending.0.saturating_add(dx);
            pending.1 = pending.1.saturating_add(dy);
        }

        let now = now_epoch_ms();
        let mut last_sent_at = self.inner.last_mouse_sent_at_ms.lock().await;
        if now.saturating_sub(*last_sent_at) < MOUSE_MOVE_THROTTLE_MS {
            self.schedule_pending_mouse_flush(client_id.to_string())
                .await;
            return None;
        }
        *last_sent_at = now;

        self.take_pending_mouse_delta()
            .await
            .map(|(dx, dy)| InputEvent::MouseMove { dx, dy })
    }

    pub(super) async fn clear_pending_mouse_delta(&self) {
        let mut pending = self.inner.pending_mouse_delta.lock().await;
        *pending = (0, 0);
    }

    pub(super) async fn take_pending_mouse_delta(&self) -> Option<(i32, i32)> {
        let mut pending = self.inner.pending_mouse_delta.lock().await;
        let (dx, dy) = *pending;
        *pending = (0, 0);
        if dx == 0 && dy == 0 {
            None
        } else {
            Some((dx, dy))
        }
    }

    pub(super) async fn schedule_pending_mouse_flush(&self, client_id: String) {
        {
            let mut scheduled = self.inner.mouse_flush_scheduled.lock().await;
            if *scheduled {
                return;
            }
            *scheduled = true;
        }

        let runtime = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(MOUSE_MOVE_THROTTLE_MS)).await;
            runtime.flush_pending_mouse_delta_to_peer(&client_id).await;
            *runtime.inner.mouse_flush_scheduled.lock().await = false;
        });
    }

    pub(super) async fn flush_pending_mouse_delta_to_peer(&self, client_id: &str) {
        if self.current_remote_client().await.as_deref() != Some(client_id) {
            self.clear_pending_mouse_delta().await;
            return;
        }
        let Some((dx, dy)) = self.take_pending_mouse_delta().await else {
            return;
        };
        *self.inner.last_mouse_sent_at_ms.lock().await = now_epoch_ms();
        self.send_input_event_to_peer(client_id, InputEvent::MouseMove { dx, dy })
            .await;
    }

    pub(super) async fn track_held_input(&self, event: &InputEvent) {
        let Some(key) = held_input_key(event) else {
            return;
        };

        let mut held = self.inner.held_input_releases.lock().await;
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
            let mut held = self.inner.held_input_releases.lock().await;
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
            let packet = InputPacket {
                source_device_id: self.local_id().await,
                target_device_id: peer_id.to_string(),
                event,
                sequence: self.next_input_sequence().await,
                timestamp: now_epoch_s(),
            };
            let envelope = match self.encrypt_input_packet(peer_id, &packet).await {
                Ok(packet) => WsEnvelope::SecureInput { packet },
                Err(err) => {
                    tracing::debug!(peer = %peer_id, "failed to encrypt input release: {err:#}");
                    continue;
                }
            };

            // Releases run inside the fail-fast path of a full peer queue;
            // best-effort try_send keeps them from blocking on that same queue.
            if !self.try_send_to_peer(peer_id, envelope).await {
                tracing::debug!(peer = %peer_id, "failed to queue input release");
            }
        }
    }

    pub(super) async fn next_input_sequence(&self) -> u64 {
        let mut guard = self.inner.input_sequence.lock().await;
        *guard = guard.saturating_add(1);
        *guard
    }

    pub(super) async fn encrypt_input_packet(
        &self,
        peer_id: &str,
        packet: &InputPacket,
    ) -> Result<SecureInputPacket> {
        let key = self.input_encryption_key(peer_id).await?;
        let cipher = ChaCha20Poly1305::new((&key).into());
        let mut nonce_bytes = [0_u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);

        let plaintext =
            serde_json::to_vec(&packet.event).context("failed to serialize input event")?;
        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("failed to encrypt input event"))?;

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
        let key = self.input_encryption_key(peer_id).await?;
        let cipher = ChaCha20Poly1305::new((&key).into());
        let nonce = BASE64_STANDARD
            .decode(packet.nonce_base64.as_bytes())
            .context("invalid input packet nonce")?;
        let ciphertext = BASE64_STANDARD
            .decode(packet.ciphertext_base64.as_bytes())
            .context("invalid input packet ciphertext")?;

        if nonce.len() != 12 {
            bail!("invalid input packet nonce length");
        }

        let aad = input_packet_aad(
            &packet.source_device_id,
            &packet.target_device_id,
            packet.sequence,
            packet.timestamp,
        );
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("failed to decrypt input event"))?;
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

    pub(super) async fn input_encryption_key(&self, peer_id: &str) -> Result<[u8; 32]> {
        let local_id = self.local_id().await;
        let state = self.inner.persisted.read().await;
        let peer = state
            .trusted_peers
            .iter()
            .find(|peer| peer.device_id == peer_id)
            .ok_or_else(|| anyhow!("peer {peer_id} is not paired"))?;

        let mut ids = [local_id.as_str(), peer.device_id.as_str()];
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

        Ok(*hasher.finalize().as_bytes())
    }
}

pub(super) fn is_emergency_return(captured: &CapturedInput) -> bool {
    matches!(&captured.event, InputEvent::KeyDown { key, .. } if key.eq_ignore_ascii_case("L") || key.eq_ignore_ascii_case("Delete"))
        && captured.modifiers.ctrl
        && captured.modifiers.alt
}

pub(super) fn is_left_mouse_down(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::MouseButtonDown {
            button: crate::types::MouseButton::Left
        }
    )
}

pub(super) fn is_left_mouse_up(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::MouseButtonUp {
            button: crate::types::MouseButton::Left
        }
    )
}

pub(super) fn held_input_key(event: &InputEvent) -> Option<String> {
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
        } => Some(format!("key:{key}:{scan_code:?}:{extended}")),
        InputEvent::MouseButtonDown { button } | InputEvent::MouseButtonUp { button } => {
            Some(format!("mouse:{button:?}"))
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
        InputEvent::MouseButtonDown { button } => Some(InputEvent::MouseButtonUp {
            button: button.clone(),
        }),
        _ => None,
    }
}

pub(super) fn input_packet_aad(
    source: &str,
    target: &str,
    sequence: u64,
    timestamp: u64,
) -> String {
    format!("{source}\0{target}\0{sequence}\0{timestamp}")
}
