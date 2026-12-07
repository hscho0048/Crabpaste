//! Input debug snapshot and counters exposed to the UI diagnostics panel.

use super::*;

impl AppRuntime {
    pub async fn input_debug_snapshot(&self) -> InputDebugSnapshot {
        let mut active_connection_ids = self
            .inner
            .active_connections
            .read()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        active_connection_ids.sort();

        let keyboard_focus_peer_id = self.current_keyboard_target().await;
        let mouse_control_peer_id = self.current_remote_client().await;
        let incoming_controller_ids = self.incoming_controller_ids().await;
        let input_recovery_until_ms = *self.inner.input_recovery_until_ms.lock().await;
        let now_ms = now_epoch_ms();
        let input_recovery_active = input_recovery_until_ms > now_ms;

        let debug = self.inner.input_debug.lock().await;
        InputDebugSnapshot {
            now_epoch_ms: now_ms,
            control_status: self.control_status().await,
            mouse_control_peer_id,
            keyboard_focus_peer_id,
            incoming_controller_ids,
            input_recovery_active,
            input_recovery_until_ms: input_recovery_active.then_some(input_recovery_until_ms),
            share_settings: self.share_settings().await,
            active_connection_ids,
            platform: crate::input::debug_snapshot(),
            counters: debug.counters.clone(),
            recent: debug.recent.iter().cloned().collect(),
        }
    }

    pub(super) async fn record_input_debug(
        &self,
        stage: &'static str,
        peer_id: Option<&str>,
        event: &InputEvent,
        note: Option<String>,
    ) {
        let mut debug = self.inner.input_debug.lock().await;
        increment_input_debug_counter(&mut debug.counters, stage, event);

        let should_keep_recent =
            event.is_keyboard() || !matches!(event, InputEvent::MouseMove { .. });
        if !should_keep_recent {
            return;
        }

        let (event_kind, key, scan_code, extended) = input_event_debug_fields(event);
        debug.recent.push_back(InputDebugEntry {
            timestamp_ms: now_epoch_ms(),
            stage: stage.to_string(),
            peer_id: peer_id.map(ToString::to_string),
            event_kind,
            key,
            scan_code,
            extended,
            note,
        });

        while debug.recent.len() > INPUT_DEBUG_RECENT_LIMIT {
            debug.recent.pop_front();
        }
    }

    pub(super) async fn record_input_system_debug(
        &self,
        stage: &'static str,
        note: impl Into<String>,
    ) {
        let mut debug = self.inner.input_debug.lock().await;
        debug.recent.push_back(InputDebugEntry {
            timestamp_ms: now_epoch_ms(),
            stage: stage.to_string(),
            peer_id: None,
            event_kind: "system".to_string(),
            key: None,
            scan_code: None,
            extended: None,
            note: Some(note.into()),
        });

        while debug.recent.len() > INPUT_DEBUG_RECENT_LIMIT {
            debug.recent.pop_front();
        }
    }
}

pub(super) fn increment_input_debug_counter(
    counters: &mut InputDebugCounters,
    stage: &str,
    event: &InputEvent,
) {
    match (stage, event.is_keyboard()) {
        ("local_captured", true) => counters.local_keyboard_captured += 1,
        ("local_captured", false) => counters.local_mouse_captured += 1,
        ("local_dropped", true) => counters.local_keyboard_dropped += 1,
        ("local_dropped", false) => counters.local_mouse_dropped += 1,
        ("local_sent", true) => counters.local_keyboard_sent += 1,
        ("local_sent", false) => counters.local_mouse_sent += 1,
        ("local_send_failed", _) => counters.local_send_failed += 1,
        ("remote_received", true) => counters.remote_keyboard_received += 1,
        ("remote_received", false) => counters.remote_mouse_received += 1,
        ("remote_dropped", true) => counters.remote_keyboard_dropped += 1,
        ("remote_dropped", false) => counters.remote_mouse_dropped += 1,
        ("remote_injected", true) => counters.remote_keyboard_injected += 1,
        ("remote_injected", false) => counters.remote_mouse_injected += 1,
        ("remote_inject_failed", true) => counters.remote_keyboard_inject_failed += 1,
        ("remote_inject_failed", false) => counters.remote_mouse_inject_failed += 1,
        _ => {}
    }
}

pub(super) fn input_event_debug_fields(
    event: &InputEvent,
) -> (String, Option<String>, Option<u16>, Option<bool>) {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        } => (
            "key_down".to_string(),
            Some(key.clone()),
            *scan_code,
            Some(*extended),
        ),
        InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        } => (
            "key_up".to_string(),
            Some(key.clone()),
            *scan_code,
            Some(*extended),
        ),
        InputEvent::MouseMove { .. } => ("mouse_move".to_string(), None, None, None),
        InputEvent::MouseButtonDown { button } => {
            (format!("mouse_button_down:{button:?}"), None, None, None)
        }
        InputEvent::MouseButtonUp { button } => {
            (format!("mouse_button_up:{button:?}"), None, None, None)
        }
        InputEvent::MouseWheel { .. } => ("mouse_wheel".to_string(), None, None, None),
    }
}
