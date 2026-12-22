use super::input_control::{CLAIM_MOTION_THRESHOLD_PX, MOUSE_MOVE_THROTTLE_MS};
use super::AppRuntime;
use crate::clipboard::{ClipboardCommand, ClipboardWorkerHandle};
use crate::config::{AppConfig, AppPaths, PersistedState};
use crate::file_transfer;
use crate::input::{CapturedInput, InputBackend, InputModifiers, MousePosition};
use crate::shell_drop::{DropTarget, ShellDropBackend};
use crate::types::{
    ControlState, CursorPoint, FileDragOffer, FileTransferChunk, FileTransferComplete,
    FileTransferFile, FileTransferStart, InputEvent, InputPacket, InputPlatformDebug,
    InputShareMode, InputTuning, KeyboardFollow, LayoutPlacement, MonitorInfo, MouseButton,
    PreferenceUpdate, ScreenLayout, ScreenPosition, ShareSettings, TransferDirection,
    TransferStatus, TrustedPeer, WsEnvelope,
};
use crate::util::{now_epoch_ms, now_epoch_s};
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const LOCAL_ID: &str = "local-device";
const PEER_ID: &str = "peer-device";
const SECOND_PEER_ID: &str = "second-peer-device";
pub(super) const TEST_SCREEN: MonitorInfo = MonitorInfo {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
    scale: 1.0,
    is_primary: true,
};

pub(super) struct MockInputBackend {
    pub(super) injected: std::sync::Mutex<Vec<InputEvent>>,
    pub(super) cursor: std::sync::Mutex<MousePosition>,
    pub(super) monitors: std::sync::Mutex<Vec<MonitorInfo>>,
    pub(super) badge: std::sync::Mutex<Option<String>>,
    /// `(keyboard, mouse)` as last requested.
    pub(super) blocking: std::sync::Mutex<(bool, bool)>,
}

impl Default for MockInputBackend {
    fn default() -> Self {
        Self {
            injected: Default::default(),
            cursor: Default::default(),
            monitors: std::sync::Mutex::new(vec![TEST_SCREEN]),
            badge: Default::default(),
            blocking: Default::default(),
        }
    }
}

impl InputBackend for MockInputBackend {
    fn set_remote_control_enabled(&self, enabled: bool) {
        self.set_input_blocking(enabled, enabled);
    }
    fn set_input_blocking(&self, keyboard: bool, mouse: bool) {
        *self.blocking.lock().unwrap() = (keyboard, mouse);
    }
    fn inject_event(&self, event: &InputEvent) -> Result<()> {
        self.injected.lock().unwrap().push(event.clone());
        if let InputEvent::MouseMove { dx, dy } = event {
            let mut cursor = self.cursor.lock().unwrap();
            let (x, y) =
                crate::layout::clamp_to_monitors(&self.monitors(), cursor.x + dx, cursor.y + dy);
            *cursor = MousePosition { x, y };
        }
        Ok(())
    }
    fn monitors(&self) -> Vec<MonitorInfo> {
        self.monitors.lock().unwrap().clone()
    }
    fn current_mouse_position(&self) -> Option<MousePosition> {
        Some(*self.cursor.lock().unwrap())
    }
    fn set_mouse_position(&self, position: MousePosition) -> bool {
        *self.cursor.lock().unwrap() = position;
        true
    }
    fn debug_snapshot(&self) -> InputPlatformDebug {
        InputPlatformDebug::default()
    }
    fn show_drag_badge(&self, text: Option<&str>) {
        *self.badge.lock().unwrap() = text.map(ToString::to_string);
    }
}

/// A shell where the user is dragging `dragged`, over the folder `under_cursor`.
#[derive(Default)]
pub(super) struct MockShellDropBackend {
    pub(super) dragged: std::sync::Mutex<Option<Vec<PathBuf>>>,
    pub(super) under_cursor: std::sync::Mutex<Option<PathBuf>>,
}

impl ShellDropBackend for MockShellDropBackend {
    fn is_file_drag_active(&self) -> bool {
        self.dragged.lock().unwrap().is_some()
    }
    fn catch_dragged_files(&self) -> Vec<PathBuf> {
        self.dragged.lock().unwrap().take().unwrap_or_default()
    }
    fn sample_drop_target(&self) -> Option<DropTarget> {
        Some(DropTarget::Desktop)
    }
    fn resolve_drop_dir(&self, _target: DropTarget) -> Option<PathBuf> {
        self.under_cursor.lock().unwrap().clone()
    }
}

pub(super) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(super) fn new(prefix: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("crabpaste-{prefix}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct TestHarness {
    runtime: AppRuntime,
    input: Arc<MockInputBackend>,
    shell: Arc<MockShellDropBackend>,
    _temp_dir: TempDir,
}

impl TestHarness {
    fn new(input_mode: InputShareMode) -> Self {
        let temp_dir = TempDir::new("agent-test");
        let (apply_tx, _apply_rx) = std::sync::mpsc::channel::<ClipboardCommand>();
        let input = Arc::new(MockInputBackend::default());
        let shell = Arc::new(MockShellDropBackend::default());
        let runtime = AppRuntime::with_backends(
            AppPaths {
                root: temp_dir.path().to_path_buf(),
                state_file: temp_dir.path().join("state.json"),
            },
            PersistedState {
                config: AppConfig {
                    device_id: LOCAL_ID.to_string(),
                    device_name: "local".to_string(),
                    listen_addr: "127.0.0.1".to_string(),
                    listen_port: 45811,
                    poll_interval_ms: 600,
                    allow_images: true,
                    mouse_speed_percent: 100,
                    tuning: InputTuning::default(),
                    close_to_tray: true,
                    share_settings: ShareSettings {
                        share_clipboard: false,
                        share_keyboard: true,
                        share_mouse: true,
                        input_mode,
                        pause_all: false,
                    },
                    share_settings_updated_at_epoch_s: 1,
                    screen_layouts: Vec::new(),
                    screen_layouts_updated_at_epoch_s: 1,
                },
                trusted_peers: vec![
                    TrustedPeer {
                        device_id: PEER_ID.to_string(),
                        device_name: "peer".to_string(),
                        port: 45811,
                        supports_images: true,
                        host_hint: None,
                        key: None,
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                        monitors: vec![TEST_SCREEN],
                    },
                    TrustedPeer {
                        device_id: SECOND_PEER_ID.to_string(),
                        device_name: "peer-two".to_string(),
                        port: 45811,
                        supports_images: true,
                        host_hint: None,
                        key: None,
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                        monitors: vec![TEST_SCREEN],
                    },
                ],
                created_at_epoch_s: 1,
                updated_at_epoch_s: 1,
            },
            ClipboardWorkerHandle { apply_tx },
            input.clone(),
            shell.clone(),
        );
        Self {
            runtime,
            input,
            shell,
            _temp_dir: temp_dir,
        }
    }
}

/// The harness (and its TempDir) lives as long as the runtime; dropping it
/// early let `save_snapshot` recreate the deleted directory and leak it.
fn test_runtime(input_mode: InputShareMode) -> TestHarness {
    TestHarness::new(input_mode)
}

impl std::ops::Deref for TestHarness {
    type Target = AppRuntime;

    fn deref(&self) -> &AppRuntime {
        &self.runtime
    }
}

fn captured_mouse_move() -> CapturedInput {
    CapturedInput {
        event: InputEvent::MouseMove { dx: 4, dy: 0 },
        mouse_position: None,
        modifiers: InputModifiers::default(),
        swallowed: false,
    }
}

/// A deliberate local mouse sweep: enough motion to count as a claim.
fn captured_mouse_sweep() -> CapturedInput {
    CapturedInput {
        event: InputEvent::MouseMove {
            dx: CLAIM_MOTION_THRESHOLD_PX as i32,
            dy: 0,
        },
        mouse_position: None,
        modifiers: InputModifiers::default(),
        swallowed: false,
    }
}

fn captured_key(event: InputEvent, swallowed: bool) -> CapturedInput {
    CapturedInput {
        event,
        mouse_position: None,
        modifiers: InputModifiers::default(),
        swallowed,
    }
}

fn input_packet(event: InputEvent, sequence: u64) -> InputPacket {
    InputPacket {
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        event,
        sequence,
    }
}

fn file_transfer_start() -> FileTransferStart {
    FileTransferStart {
        transfer_id: uuid::Uuid::new_v4().to_string(),
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        created_at_epoch_s: 1,
        files: vec![FileTransferFile {
            relative_path: "report.txt".to_string(),
            size: 0,
        }],
        empty_directories: Vec::new(),
    }
}

/// Our mouse pushes past the middle of one edge of the test screen.
fn captured_push_through(edge: ScreenPosition) -> CapturedInput {
    let (from, (dx, dy)) = match edge {
        ScreenPosition::Left => ((2, 540), (-10, 0)),
        ScreenPosition::Right => ((1917, 540), (10, 0)),
        ScreenPosition::Top => ((960, 2), (0, -10)),
        ScreenPosition::Bottom => ((960, 1077), (0, 10)),
        ScreenPosition::Center => ((960, 540), (1, 1)),
    };
    CapturedInput {
        event: InputEvent::MouseMove { dx, dy },
        mouse_position: Some(MousePosition {
            x: from.0 + dx,
            y: from.1 + dy,
        }),
        modifiers: InputModifiers::default(),
        swallowed: false,
    }
}

fn captured_button(event: InputEvent) -> CapturedInput {
    CapturedInput {
        event,
        mouse_position: None,
        modifiers: InputModifiers::default(),
        swallowed: false,
    }
}

const LEFT_DOWN: InputEvent = InputEvent::MouseButtonDown {
    button: MouseButton::Left,
};
const LEFT_UP: InputEvent = InputEvent::MouseButtonUp {
    button: MouseButton::Left,
};

/// Connects PEER_ID, puts it to our right and answers every handoff.
async fn neighbour_on_the_right(harness: &TestHarness) -> mpsc::UnboundedReceiver<WsEnvelope> {
    let (tx, mut rx) = mpsc::channel(256);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    harness.place_device(PEER_ID, 1920, 0, true).await.unwrap();
    let (seen_tx, seen_rx) = mpsc::unbounded_channel();
    let runtime = harness.runtime.clone();
    tokio::spawn(async move {
        while let Some(envelope) = rx.recv().await {
            let handoff = matches!(envelope, WsEnvelope::ControlHandoff { .. });
            if seen_tx.send(envelope).is_err() {
                break;
            }
            if handoff {
                runtime
                    .handle_control_handoff_ack(
                        PEER_ID,
                        PEER_ID.to_string(),
                        LOCAL_ID.to_string(),
                        ScreenPosition::Right,
                    )
                    .await
                    .unwrap();
            }
        }
    });
    seen_rx
}

// F24: tests run on a real Windows desktop where injection really happens,
// so use a key nothing reacts to.
fn key_down() -> InputEvent {
    InputEvent::KeyDown {
        key: "VK87".to_string(),
        scan_code: None,
        extended: false,
    }
}

fn key_up() -> InputEvent {
    InputEvent::KeyUp {
        key: "VK87".to_string(),
        scan_code: None,
        extended: false,
    }
}

#[tokio::test]
async fn local_mouse_while_controlling_remote_keeps_keyboard_focus() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_local_input_captured(captured_mouse_move())
        .await;

    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::Input { .. })));
}

#[tokio::test]
async fn throttled_mouse_move_flushes_pending_delta() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    let now = now_epoch_ms();
    runtime.set_last_mouse_sent_at_ms_for_test(now).await;

    runtime
        .handle_local_input_captured(captured_mouse_move())
        .await;

    assert!(rx.try_recv().is_err());
    tokio::time::sleep(Duration::from_millis(MOUSE_MOVE_THROTTLE_MS + 50)).await;
    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::Input { .. })));
}

#[tokio::test]
async fn file_transfer_start_when_mouse_receive_disabled_is_ignored() {
    let runtime = test_runtime(InputShareMode::KeyboardOnly);
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    runtime
        .handle_file_transfer_start(PEER_ID, file_transfer_start())
        .await
        .unwrap();

    assert!(runtime.incoming_transfers_empty_for_test().await);
}

#[tokio::test]
async fn transfer_start_rejected_after_drop_grace_expires() {
    // An expired grant must not admit a transfer.
    let runtime = test_runtime(InputShareMode::Full);
    runtime
        .insert_drop_grant_for_test(PEER_ID, now_epoch_ms().saturating_sub(1))
        .await;

    runtime
        .handle_file_transfer_start(PEER_ID, file_transfer_start())
        .await
        .unwrap();

    assert!(runtime.incoming_transfers_empty_for_test().await);
    assert!(
        runtime.recent_drop_grants_empty_for_test().await,
        "expired grants are purged during the gate check"
    );
}

#[tokio::test]
async fn transfer_start_rejected_without_any_drop_grant() {
    // Security pin: no active boundary (even right after a mouse-up) and no
    // recent drop grant means a FileTransferStart is unsolicited and must be
    // ignored entirely.
    let runtime = test_runtime(InputShareMode::Full);

    runtime
        .handle_file_transfer_start(PEER_ID, file_transfer_start())
        .await
        .unwrap();

    assert!(runtime.incoming_transfers_empty_for_test().await);
}

#[tokio::test]
async fn rejected_transfer_start_records_failed_activity() {
    // A blocked FileTransferStart must be visible in the activity feed
    // instead of a silent debug log; the reason names the gate that fired.
    let runtime = test_runtime(InputShareMode::Full);

    runtime
        .handle_file_transfer_start(PEER_ID, file_transfer_start())
        .await
        .unwrap();

    let activity = runtime.transfer_activity().await;
    assert!(
        activity.iter().any(|entry| {
            entry.direction == TransferDirection::Incoming
                && entry.status == TransferStatus::Failed
                && entry
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("no_recent_drop"))
        }),
        "expected a failed incoming activity entry, got {activity:?}"
    );
}

#[tokio::test]
async fn remote_mouse_without_handoff_is_dropped() {
    // Mouse injection still strictly requires an incoming mouse handoff.
    let runtime = test_runtime(InputShareMode::Full);

    runtime
        .handle_received_input(
            PEER_ID,
            input_packet(
                InputEvent::MouseButtonDown {
                    button: crate::types::MouseButton::Left,
                },
                1,
            ),
        )
        .await
        .unwrap();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_mouse_dropped, 1);
    assert_eq!(debug.counters.remote_mouse_injected, 0);
    assert_eq!(
        debug.recent.last().and_then(|entry| entry.note.as_deref()),
        Some("no_active_control_handoff")
    );
}

#[tokio::test]
async fn keyboard_accepted_when_destination_local_across_handoff_states() {
    // ACTIVE MOUSE LOCATION = KEYBOARD DESTINATION for ALL keyboards:
    // whether idle, another peer holds the mouse, or this peer holds it,
    // incoming keyboard from a trusted peer is accepted and injected locally.
    for handoff_owner in [None, Some(PEER_ID), Some(SECOND_PEER_ID)] {
        let harness = TestHarness::new(InputShareMode::Full);
        if let Some(owner) = handoff_owner {
            harness
                .runtime
                .set_incoming_control_boundary(owner, ScreenPosition::Center)
                .await;
        }

        harness
            .runtime
            .handle_received_input(PEER_ID, input_packet(key_down(), 1))
            .await
            .unwrap();

        let debug = harness.runtime.input_debug_snapshot().await;
        assert_eq!(debug.counters.remote_keyboard_dropped, 0);
        assert_eq!(debug.counters.remote_keyboard_received, 1);
        assert_eq!(harness.input.injected.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn keyboard_rejected_when_destination_elsewhere() {
    // If this machine's keyboard destination points at a peer (the active
    // mouse is not here), incoming keyboard must be dropped — accepting it
    // here would type on the wrong machine.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime
        .register_connection(SECOND_PEER_ID.to_string(), tx)
        .await;
    runtime
        .set_keyboard_focus(Some(SECOND_PEER_ID.to_string()))
        .await;

    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .unwrap();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 1);
    assert_eq!(debug.counters.remote_keyboard_injected, 0);
}

#[tokio::test]
async fn failed_handoff_does_not_activate_remote_state() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    drop(rx);

    assert!(runtime.set_control_target(PEER_ID).await.is_err());
    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);
}

#[tokio::test]
async fn control_target_activates_after_handoff_ack() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    let task_runtime = runtime.clone();
    let task = tokio::spawn(async move { task_runtime.set_control_target(PEER_ID).await });

    let envelope = rx.recv().await.expect("handoff should be queued");
    assert!(matches!(
        envelope,
        WsEnvelope::ControlHandoff {
            ref source_device_id,
            ref target_device_id,
            boundary: ScreenPosition::Center,
            ..
        } if source_device_id == LOCAL_ID && target_device_id == PEER_ID
    ));
    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);

    runtime
        .handle_control_handoff_ack(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
        )
        .await
        .unwrap();

    task.await.unwrap().unwrap();
    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
}

#[tokio::test]
async fn changing_control_target_cancels_previous_peer_before_new_activation() {
    let runtime = test_runtime(InputShareMode::Full);
    let (first_tx, mut first_rx) = mpsc::channel(32);
    let (second_tx, mut second_rx) = mpsc::channel(32);
    runtime
        .register_connection(PEER_ID.to_string(), first_tx)
        .await;
    runtime
        .register_connection(SECOND_PEER_ID.to_string(), second_tx)
        .await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    let task_runtime = runtime.clone();
    let task = tokio::spawn(async move { task_runtime.set_control_target(SECOND_PEER_ID).await });

    assert!(matches!(
        first_rx.recv().await,
        Some(WsEnvelope::ControlCancel {
            source_device_id,
            reason,
        }) if source_device_id == LOCAL_ID && reason == "control_target_changed"
    ));
    assert!(matches!(
        second_rx.recv().await,
        Some(WsEnvelope::ControlHandoff {
            source_device_id,
            target_device_id,
            boundary: ScreenPosition::Center,
            ..
        }) if source_device_id == LOCAL_ID && target_device_id == SECOND_PEER_ID
    ));
    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);

    runtime
        .handle_control_handoff_ack(
            SECOND_PEER_ID,
            SECOND_PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
        )
        .await
        .unwrap();

    task.await.unwrap().unwrap();
    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(SECOND_PEER_ID)
    );
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(SECOND_PEER_ID)
    );
}

#[tokio::test]
async fn control_status_reports_incoming_controller() {
    let runtime = test_runtime(InputShareMode::Full);
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;

    let status = runtime.control_status().await;
    assert!(matches!(
        status.state,
        ControlState::Remote { ref client_id } if client_id == PEER_ID
    ));
    assert_eq!(status.active_client_name.as_deref(), Some("peer"));
}

#[tokio::test]
async fn return_local_sends_cancel_and_clears_incoming_controller() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;

    runtime.return_control_to_local().await.unwrap();

    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);
    assert!(!runtime.has_incoming_control_boundary(PEER_ID).await);

    let mut saw_cancel = false;
    let mut saw_return = false;
    while let Ok(envelope) = rx.try_recv() {
        match envelope {
            WsEnvelope::ControlCancel {
                source_device_id,
                reason,
            } if source_device_id == LOCAL_ID && reason == "manual_return_to_local" => {
                saw_cancel = true;
            }
            WsEnvelope::ControlReturn {
                source_device_id,
                target_device_id,
                boundary: ScreenPosition::Center,
                destination_device_id,
                ..
            } if source_device_id == LOCAL_ID
                && target_device_id == PEER_ID
                // Manual return is local-safe: the receiver becomes its own
                // destination instead of being told to route here.
                && destination_device_id == PEER_ID =>
            {
                saw_return = true;
            }
            _ => {}
        }
    }
    assert!(saw_cancel);
    assert!(saw_return);
}

#[tokio::test]
async fn local_mouse_takeover_makes_this_machine_the_destination() {
    // B's own physical mouse taking over means B is now the active mouse
    // location: the takeover ControlReturn tells A the destination stays
    // with B, and A's keyboard keeps typing on B (accepted here).
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    runtime
        .take_cursor_from_controllers(ScreenPosition::Left)
        .await;

    assert!(!runtime.has_incoming_control_boundary(PEER_ID).await);
    assert!(matches!(
        rx.try_recv(),
        Ok(WsEnvelope::ControlReturn {
            source_device_id,
            target_device_id,
            destination_device_id,
            ..
        }) if source_device_id == LOCAL_ID
            && target_device_id == PEER_ID
            && destination_device_id == LOCAL_ID
    ));

    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .ok();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 0);
    assert_eq!(debug.counters.remote_keyboard_received, 1);
}

#[tokio::test]
async fn control_return_clears_keyboard_only_focus() {
    let runtime = test_runtime(InputShareMode::KeyboardOnly);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
            LOCAL_ID.to_string(),
            now_epoch_ms(),
            None,
        )
        .await
        .unwrap();

    assert_eq!(runtime.current_keyboard_target().await, None);
    assert_eq!(runtime.current_remote_client().await, None);
    assert!(!runtime.has_incoming_control_boundary(PEER_ID).await);
}

#[tokio::test]
async fn control_return_with_destination_receiver_clears_keyboard_target() {
    // Flavor "the cursor came home to you": destination == receiver means
    // this machine is the active mouse location again, so its keyboard
    // routing to the peer must clear.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            LOCAL_ID.to_string(),
            now_epoch_ms(),
            None,
        )
        .await
        .unwrap();

    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);
}

#[tokio::test]
async fn control_return_with_destination_sender_keeps_keyboard_on_peer() {
    // Flavor "the destination stays with me" (peer's own mouse took over):
    // the active mouse location is now the peer, so this machine keeps
    // routing its keyboard there even though mouse control ended.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            PEER_ID.to_string(),
            now_epoch_ms(),
            None,
        )
        .await
        .unwrap();

    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
}

#[tokio::test]
async fn boundary_return_routes_local_keyboard_to_departing_peer() {
    // Flavor sender side: the peer's cursor left this screen back to the
    // peer, so the active mouse location is now the peer — this machine's
    // keyboard must follow it there.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    runtime
        .finish_boundary_return(PEER_ID, ScreenPosition::Right, None)
        .await;

    assert!(matches!(
        rx.try_recv(),
        Ok(WsEnvelope::ControlReturn {
            destination_device_id,
            ..
        }) if destination_device_id == PEER_ID
    ));
    assert!(!runtime.has_incoming_control_boundary(PEER_ID).await);
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
}

#[tokio::test]
async fn local_mouse_claims_keyboard_destination() {
    // The user moved THIS machine's own mouse while the destination pointed
    // at a peer: the active mouse location is now here, so the claim clears
    // local routing and tells the peer the destination moved.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_local_input_captured(captured_mouse_sweep())
        .await;

    assert_eq!(runtime.current_keyboard_target().await, None);
    assert!(matches!(
        rx.try_recv(),
        Ok(WsEnvelope::ControlReturn {
            destination_device_id,
            ..
        }) if destination_device_id == LOCAL_ID
    ));
}

#[tokio::test]
async fn handoff_clears_outgoing_control_even_while_actively_routing_elsewhere() {
    // A peer's cursor arriving on our screen means the shared mouse is
    // now here: any outgoing routing to a THIRD peer (mouse or keyboard)
    // must clear too, since the active mouse location just changed.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    let (second_tx, _second_rx) = mpsc::channel(32);
    runtime
        .register_connection(SECOND_PEER_ID.to_string(), second_tx)
        .await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: SECOND_PEER_ID.to_string(),
        })
        .await;
    runtime
        .set_keyboard_focus(Some(SECOND_PEER_ID.to_string()))
        .await;

    runtime
        .handle_control_handoff(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            None,
        )
        .await
        .unwrap();

    assert_eq!(runtime.current_remote_client().await, None);
    assert_eq!(runtime.current_keyboard_target().await, None);
    assert!(runtime.has_incoming_control_boundary(PEER_ID).await);
}

#[tokio::test]
async fn incoming_mouse_does_not_reroute_local_keyboard() {
    // Mixed-device rule, per keyboard source: the PEER's mouse controlling
    // this machine must not touch THIS machine's keyboard routing. Our
    // keyboard follows our own control state (Local), so after receiving the
    // peer's mouse our keys still type locally and are never forwarded.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;

    runtime
        .handle_received_input(
            PEER_ID,
            input_packet(InputEvent::MouseMove { dx: 3, dy: 1 }, 1),
        )
        .await
        .ok();
    runtime
        .handle_local_input_captured(captured_key(key_down(), false))
        .await;

    assert_eq!(runtime.current_keyboard_target().await, None);
    assert!(rx.try_recv().is_err(), "local keys must not be forwarded");
    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.local_keyboard_sent, 0);
}

#[tokio::test]
async fn taking_control_returns_incoming_controller_first() {
    // If the peer's mouse currently controls this machine and we take
    // outgoing control of that peer, the peer must be told its control ended
    // (ControlReturn) BEFORE the handoff arrives — so its keyboard follows
    // its own mouse home through its own state machine instead of being
    // force-flipped by a surprise handoff.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    let task_runtime = runtime.clone();
    let task = tokio::spawn(async move { task_runtime.set_control_target(PEER_ID).await });

    let first = rx.recv().await.expect("first envelope");
    assert!(
        matches!(
            first,
            WsEnvelope::ControlReturn {
                ref target_device_id,
                ..
            } if target_device_id == PEER_ID
        ),
        "expected ControlReturn before handoff, got {first:?}"
    );
    let second = rx.recv().await.expect("second envelope");
    assert!(matches!(second, WsEnvelope::ControlHandoff { .. }));

    runtime
        .handle_control_handoff_ack(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
        )
        .await
        .unwrap();
    task.await.unwrap().unwrap();

    assert!(!runtime.has_any_incoming_control().await);
    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
}

#[tokio::test]
async fn keyboard_rejected_while_controlling_remote() {
    // While we drive a remote cursor, the shared cursor is not on our
    // screen; injecting the peer's keyboard here would type on the wrong
    // machine (and enable double typing).
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;

    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .ok();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 1);
    assert_eq!(debug.counters.remote_keyboard_received, 0);
}

#[tokio::test]
async fn keyboard_not_forwarded_to_mouse_only_target() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;

    runtime
        .handle_local_input_captured(captured_key(key_down(), false))
        .await;

    assert!(rx.try_recv().is_err());
    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.local_keyboard_dropped, 1);
    assert_eq!(debug.counters.local_keyboard_sent, 0);
}

#[tokio::test]
async fn boundary_target_takes_keyboard_even_when_peer_typed_here() {
    // Crossing into the peer moves the shared cursor there: our keyboard
    // must follow, and the peer's stale keyboard grant into us is revoked.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    let task_runtime = runtime.clone();
    let task = tokio::spawn(async move { task_runtime.set_control_target(PEER_ID).await });

    // The peer's incoming control is ended first, then the handoff follows.
    let envelope = rx.recv().await.expect("return should be queued");
    assert!(matches!(envelope, WsEnvelope::ControlReturn { .. }));
    let envelope = rx.recv().await.expect("handoff should be queued");
    assert!(matches!(envelope, WsEnvelope::ControlHandoff { .. }));

    runtime
        .handle_control_handoff_ack(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
        )
        .await
        .unwrap();

    task.await.unwrap().unwrap();
    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
    assert!(!runtime.has_incoming_control_boundary(PEER_ID).await);
}

#[tokio::test]
async fn reconnect_resets_input_sequence_tracking() {
    let runtime = test_runtime(InputShareMode::Full);
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;

    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 50))
        .await
        .ok();
    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 50))
        .await
        .ok();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 1);

    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Center)
        .await;
    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .ok();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 1);
    assert_eq!(debug.counters.remote_keyboard_received, 2);
}

#[tokio::test]
async fn full_peer_queue_coalesces_mouse_move_without_blocking() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(1);
    runtime
        .register_connection(PEER_ID.to_string(), tx.clone())
        .await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    tx.send(WsEnvelope::Ping { ts: 0 }).await.unwrap();

    tokio::time::timeout(
        Duration::from_millis(500),
        runtime.handle_local_input_captured(captured_mouse_move()),
    )
    .await
    .expect("input handling must not block on a full peer queue");

    assert_eq!(
        runtime.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    assert_eq!(runtime.pending_mouse_delta_for_test().await, (4.0, 0.0));
}

#[tokio::test]
async fn full_peer_queue_key_event_fails_fast_and_clears_target() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(1);
    runtime
        .register_connection(PEER_ID.to_string(), tx.clone())
        .await;
    runtime
        .set_control_state(ControlState::Remote {
            client_id: PEER_ID.to_string(),
        })
        .await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;
    tx.send(WsEnvelope::Ping { ts: 0 }).await.unwrap();

    tokio::time::timeout(
        Duration::from_millis(500),
        runtime.handle_local_input_captured(captured_key(key_down(), true)),
    )
    .await
    .expect("key handling must not block on a full peer queue");

    assert_eq!(runtime.current_keyboard_target().await, None);
    assert_eq!(runtime.current_remote_client().await, None);
    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.local_send_failed, 1);
    // The undeliverable press typed here instead; its release follows it.
    runtime
        .handle_local_input_captured(captured_key(key_up(), true))
        .await;
    assert!(runtime.locally_reinjected_keys_empty_for_test().await);
}

#[tokio::test]
async fn severed_destination_is_healed_by_local_mouse_move() {
    // Both machines can end up with NO destination at all (disconnect, pause,
    // cancel, a lost claim). The claim must therefore be unconditional: with
    // no stale focus to clear, moving this machine's own mouse still tells the
    // peer where the shared keyboard belongs.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    assert_eq!(runtime.current_keyboard_target().await, None);

    runtime
        .handle_local_input_captured(captured_mouse_sweep())
        .await;

    assert!(matches!(
        rx.try_recv(),
        Ok(WsEnvelope::ControlReturn {
            target_device_id,
            destination_device_id,
            keyboard_epoch,
            ..
        }) if target_device_id == PEER_ID
            && destination_device_id == LOCAL_ID
            && keyboard_epoch > 0
    ));

    // A mouse-move burst must not spam the socket while nothing changes.
    runtime
        .handle_local_input_captured(captured_mouse_sweep())
        .await;
    assert!(rx.try_recv().is_err());
}

async fn peer_claim(runtime: &AppRuntime, keyboard_epoch: u64) {
    runtime
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
            PEER_ID.to_string(),
            keyboard_epoch,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn concurrent_claims_converge_on_one_destination() {
    // Both machines claim at once with the same Lamport epoch. Whatever the
    // latency, exactly one side must accept the other's claim.
    let local = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    local.register_connection(PEER_ID.to_string(), tx).await;
    local
        .handle_local_input_captured(captured_mouse_sweep())
        .await;
    let Ok(WsEnvelope::ControlReturn {
        keyboard_epoch: local_epoch,
        ..
    }) = rx.try_recv()
    else {
        panic!("local claim must be sent");
    };

    // The peer's concurrent claim carries the same epoch; ties break by
    // device id ("peer-device" > "local-device"), so it wins here...
    peer_claim(&local, local_epoch).await;
    assert_eq!(
        local.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );

    // ...and the peer, holding its own (epoch, "peer-device"), rejects ours.
    let peer_side = test_runtime(InputShareMode::Full);
    peer_side
        .set_keyboard_epoch_for_test(local_epoch, PEER_ID)
        .await;
    assert!(
        !peer_side
            .observe_keyboard_epoch(local_epoch, LOCAL_ID)
            .await
    );

    // An older claim never overrides a newer decision.
    local.set_keyboard_focus(None).await;
    local.bump_keyboard_epoch(LOCAL_ID).await;
    peer_claim(&local, local_epoch).await;
    assert_eq!(local.current_keyboard_target().await, None);
}

#[tokio::test]
async fn restarted_side_claim_wins_after_hello() {
    // A restarted process is back at epoch 0 while the peer remembers 57.
    // The peer's Hello catches the clock up so the first claim is accepted.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime.note_peer_keyboard_epoch(57).await;

    runtime
        .handle_local_input_captured(captured_mouse_sweep())
        .await;

    let Ok(WsEnvelope::ControlReturn { keyboard_epoch, .. }) = rx.try_recv() else {
        panic!("claim must be sent");
    };
    let peer_side = test_runtime(InputShareMode::Full);
    peer_side
        .set_keyboard_epoch_for_test(57, "zz-other-device")
        .await;
    assert!(
        peer_side
            .observe_keyboard_epoch(keyboard_epoch, LOCAL_ID)
            .await
    );
}

#[tokio::test]
async fn destination_is_you_at_same_epoch_keeps_owner() {
    // A local-safe return carries the current epoch unbumped. Minting
    // ourselves as owner at that same number would split the two clocks.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    // Owner sorts below LOCAL_ID, so an equal-epoch "mint myself" would win.
    runtime.set_keyboard_epoch_for_test(5, "a-device").await;

    runtime
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
            LOCAL_ID.to_string(),
            5,
            None,
        )
        .await
        .unwrap();

    assert_eq!(
        runtime.keyboard_epoch_for_test().await,
        (5, "a-device".to_string())
    );
}

#[tokio::test]
async fn small_or_typing_time_motion_does_not_claim() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    // Jitter below the threshold keeps the destination.
    runtime
        .handle_local_input_captured(captured_mouse_move())
        .await;
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );
    assert!(rx.try_recv().is_err());

    // Right after a local key, even a big sweep is not a claim...
    runtime
        .handle_local_input_captured(captured_key(key_down(), true))
        .await;
    runtime
        .handle_local_input_captured(captured_key(key_up(), true))
        .await;
    while rx.try_recv().is_ok() {}
    runtime
        .handle_local_input_captured(captured_mouse_sweep())
        .await;
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );

    // ...but a click is.
    runtime
        .handle_local_input_captured(CapturedInput {
            event: InputEvent::MouseButtonDown {
                button: crate::types::MouseButton::Left,
            },
            mouse_position: None,
            modifiers: InputModifiers::default(),
            swallowed: false,
        })
        .await;
    assert_eq!(runtime.current_keyboard_target().await, None);
}

#[tokio::test]
async fn key_typed_locally_is_never_forwarded() {
    // The hook let the key through (routing flipped after it decided):
    // forwarding it as well would type it twice.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    runtime
        .handle_local_input_captured(captured_key(key_down(), false))
        .await;
    runtime
        .handle_local_input_captured(captured_key(key_up(), false))
        .await;

    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn swallowed_key_without_destination_types_locally() {
    // The hook ate the key, then routing went local: the key is re-injected
    // here (press and release) instead of being lost, and nothing is sent.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    runtime
        .handle_local_input_captured(captured_key(key_down(), true))
        .await;
    let debug = runtime.input_debug_snapshot().await;
    assert!(debug
        .recent
        .iter()
        .any(|entry| entry.stage.starts_with("local_reinject")));
    assert_eq!(runtime.locally_reinjected_keys_len_for_test().await, 1);

    // Even if routing now points at the peer, the release follows the press.
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;
    runtime
        .handle_local_input_captured(captured_key(key_up(), true))
        .await;
    assert!(runtime.locally_reinjected_keys_empty_for_test().await);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn release_is_injected_even_when_destination_elsewhere() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .ok();
    // Our cursor left with the peer's: our destination now points at it.
    runtime.set_keyboard_focus(Some(PEER_ID.to_string())).await;
    runtime
        .handle_received_input(PEER_ID, input_packet(key_up(), 2))
        .await
        .ok();

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(
        debug.counters.remote_keyboard_dropped, 0,
        "a release of a key the peer pressed here must not be gated"
    );
    assert!(runtime.injected_held_empty_for_test(Some(PEER_ID)).await);

    // A release for something the peer never pressed here is still gated.
    runtime
        .handle_received_input(PEER_ID, input_packet(key_up(), 3))
        .await
        .ok();
    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(debug.counters.remote_keyboard_dropped, 1);
}

#[tokio::test]
async fn disconnect_releases_keys_the_peer_held_here() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .handle_received_input(PEER_ID, input_packet(key_down(), 1))
        .await
        .ok();
    assert!(!runtime.injected_held_empty_for_test(Some(PEER_ID)).await);

    runtime.unregister_connection(PEER_ID).await;

    assert!(runtime.injected_held_empty_for_test(None).await);
    let debug = runtime.input_debug_snapshot().await;
    let released = debug
        .recent
        .iter()
        .filter(|entry| entry.stage == "remote_released")
        .count();
    assert_eq!(released, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_sends_enqueue_in_sequence_order() {
    // Bridge, mouse flush and release paths send concurrently; the receiver
    // drops anything not above its high-water mark, so queue order must
    // equal sequence order.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(512);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    let mut tasks = Vec::new();
    for i in 0..200 {
        let runtime = runtime.clone();
        tasks.push(tokio::spawn(async move {
            runtime
                .send_input_event_to_peer(
                    PEER_ID,
                    InputEvent::MouseWheel {
                        delta_x: 0,
                        delta_y: i,
                    },
                )
                .await
        }));
    }
    for task in tasks {
        assert!(task.await.unwrap());
    }

    let mut last = 0;
    while let Ok(envelope) = rx.try_recv() {
        let WsEnvelope::Input { packet } = envelope else {
            continue;
        };
        assert!(packet.sequence > last, "queue order broke sequence order");
        last = packet.sequence;
    }
    assert_eq!(last, 200);
}

#[tokio::test]
async fn keys_during_handoff_await_cannot_type_locally_and_forward() {
    // The ack round trip runs before routing flips. Keys pressed during it
    // used to type here AND be forwarded once the handoff landed; local
    // keyboard blocking now starts before the await, so they land once.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    let pending = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.set_control_target(PEER_ID).await }
    });

    let handoff = rx.recv().await.expect("peer must receive the handoff");
    assert!(matches!(handoff, WsEnvelope::ControlHandoff { .. }));
    let debug = runtime.input_debug_snapshot().await;
    assert!(
        debug
            .recent
            .iter()
            .any(|entry| entry.stage == "handoff_keyboard_block"),
        "local keyboard must be blocked before the ack is awaited"
    );

    runtime
        .handle_control_handoff_ack(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Center,
        )
        .await
        .unwrap();
    pending.await.unwrap().unwrap();
    assert_eq!(
        runtime.current_keyboard_target().await.as_deref(),
        Some(PEER_ID)
    );

    runtime
        .handle_local_input_captured(captured_key(key_down(), true))
        .await;

    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::Input { .. })));
    assert!(rx.try_recv().is_err(), "key must be delivered exactly once");
}

#[tokio::test]
async fn mouse_speed_scales_motion_and_carries_fractions() {
    let runtime = test_runtime(InputShareMode::Full);
    runtime
        .update_local_preferences(PreferenceUpdate {
            mouse_speed_percent: Some(50),
            ..Default::default()
        })
        .await
        .unwrap();

    // 3px at 50% = 1.5px: one whole pixel goes out, half a pixel waits.
    for _ in 0..3 {
        runtime
            .prepare_input_event(PEER_ID, InputEvent::MouseMove { dx: 1, dy: 0 })
            .await;
    }
    assert_eq!(
        runtime.take_pending_mouse_delta_for_test().await,
        Some((1, 0))
    );
    assert_eq!(runtime.pending_mouse_delta_for_test().await, (0.5, 0.0));

    // Out-of-range values clamp instead of freezing or flinging the cursor.
    runtime
        .update_local_preferences(PreferenceUpdate {
            mouse_speed_percent: Some(0),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(runtime.local_info().await.mouse_speed_percent, 25);
}

#[tokio::test]
async fn unregister_connection_session_ignores_stale_session_and_removes_current() {
    let harness = TestHarness::new(InputShareMode::Full);
    let (tx1, _rx1) = mpsc::channel(8);
    let (tx2, _rx2) = mpsc::channel(8);
    let id1 = harness
        .runtime
        .register_connection(PEER_ID.to_string(), tx1)
        .await;
    let id2 = harness
        .runtime
        .register_connection(PEER_ID.to_string(), tx2)
        .await;
    assert_ne!(id1, id2);

    // Stale session disconnect must not remove the newer connection.
    harness
        .runtime
        .unregister_connection_session(PEER_ID, id1)
        .await;
    assert!(harness.runtime.has_active_connection(PEER_ID).await);

    // Current session disconnect removes it.
    harness
        .runtime
        .unregister_connection_session(PEER_ID, id2)
        .await;
    assert!(!harness.runtime.has_active_connection(PEER_ID).await);
}

#[tokio::test]
async fn keyboard_only_mode_rejects_outgoing_control_handoff() {
    let harness = TestHarness::new(InputShareMode::KeyboardOnly);
    let (tx, _rx) = mpsc::channel(8);
    harness
        .runtime
        .register_connection(PEER_ID.to_string(), tx)
        .await;

    let err = harness
        .runtime
        .set_control_target(PEER_ID)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("mouse sharing is disabled"));
    assert_eq!(harness.runtime.current_remote_client().await, None);
}

fn peer_card(device_id: &str) -> crate::types::DeviceCard {
    crate::types::DeviceCard {
        device_id: device_id.to_string(),
        device_name: "New Peer".to_string(),
        listen_port: 45811,
        supports_images: true,
        protocol_version: crate::types::PROTOCOL_VERSION,
        advertised_address: Some("192.168.1.50".to_string()),
        share_settings: ShareSettings::default(),
        share_settings_updated_at_epoch_s: 1,
        screen_layouts: Vec::new(),
        screen_layouts_updated_at_epoch_s: 1,
        monitors: vec![TEST_SCREEN],
    }
}

/// Pairs as "new-peer" the way another machine does over the network.
async fn try_code(runtime: &AppRuntime, code: &str) -> Result<crate::types::DeviceCard> {
    use crate::types::{PairFinish, PairStart};
    let (pairing, message) = crate::secure::Pairing::start_requester(code);
    let reply = runtime.accept_pair_start(PairStart { message }).await?;
    let keys = pairing.finish(&reply.message)?;
    let reply = runtime
        .accept_pair_finish(PairFinish {
            session_id: reply.session_id,
            sealed_card: keys.requester.seal(&peer_card("new-peer"))?,
        })
        .await?;
    let card = keys.responder.open(&reply.sealed_card)?;
    assert_eq!(runtime.peer_key("new-peer").await, Some(keys.peer));
    Ok(card)
}

#[tokio::test]
async fn pairing_code_works_once_and_cannot_be_guessed() {
    let harness = test_runtime(InputShareMode::Full);
    let new_code =
        || harness.generate_pair_code(crate::types::GeneratePairCodeRequest { ttl_secs: Some(60) });
    let wrong = |code: &str| if code == "000000" { "000001" } else { "000000" };

    let code = new_code().await.code;
    assert!(try_code(&harness, wrong(&code)).await.is_err());
    assert!(!harness.is_trusted_peer("new-peer").await);
    assert!(try_code(&harness, &code).await.is_ok());
    assert!(try_code(&harness, &code).await.is_err());

    // After a few wrong guesses even the right code is dead.
    let code = new_code().await.code;
    for _ in 0..5 {
        assert!(try_code(&harness, wrong(&code)).await.is_err());
    }
    assert!(try_code(&harness, &code).await.is_err());
}

#[tokio::test]
async fn pairing_accept_and_remove_peer_updates_trusted_peers() {
    let harness = TestHarness::new(InputShareMode::Full);
    let code = harness
        .runtime
        .generate_pair_code(crate::types::GeneratePairCodeRequest { ttl_secs: Some(60) })
        .await;
    let card = try_code(&harness, &code.code).await.unwrap();
    assert_eq!(card.device_id, LOCAL_ID);
    assert!(harness.runtime.is_trusted_peer("new-peer").await);
    harness
        .runtime
        .place_device("new-peer", -1920, 0, true)
        .await
        .unwrap();
    assert_eq!(harness.local_info().await.screen_layouts.len(), 1);

    harness.runtime.remove_peer("new-peer").await.unwrap();
    assert!(!harness.runtime.is_trusted_peer("new-peer").await);
    assert!(harness.runtime.local_info().await.screen_layouts.is_empty());
}

#[tokio::test]
async fn clipboard_sync_filters_untrusted_and_disallowed_images() {
    let temp_dir = TempDir::new("clipboard-sync");
    let (apply_tx, apply_rx) = std::sync::mpsc::channel::<ClipboardCommand>();
    let runtime = AppRuntime::with_backends(
        AppPaths {
            root: temp_dir.path().to_path_buf(),
            state_file: temp_dir.path().join("state.json"),
        },
        PersistedState {
            config: AppConfig {
                device_id: LOCAL_ID.to_string(),
                device_name: "local".to_string(),
                listen_addr: "127.0.0.1".to_string(),
                listen_port: 45811,
                poll_interval_ms: 600,
                allow_images: false,
                mouse_speed_percent: 100,
                tuning: InputTuning::default(),
                close_to_tray: true,
                share_settings: ShareSettings {
                    share_clipboard: true,
                    share_keyboard: true,
                    share_mouse: true,
                    input_mode: InputShareMode::Full,
                    pause_all: false,
                },
                share_settings_updated_at_epoch_s: 1,
                screen_layouts: Vec::new(),
                screen_layouts_updated_at_epoch_s: 1,
            },
            trusted_peers: vec![TrustedPeer {
                device_id: PEER_ID.to_string(),
                device_name: "peer".to_string(),
                port: 45811,
                supports_images: true,
                host_hint: None,
                key: None,
                paired_at_epoch_s: 1,
                share_settings: ShareSettings {
                    share_clipboard: true,
                    share_keyboard: true,
                    share_mouse: true,
                    input_mode: InputShareMode::Full,
                    pause_all: false,
                },
                monitors: Vec::new(),
            }],
            created_at_epoch_s: 1,
            updated_at_epoch_s: 1,
        },
        ClipboardWorkerHandle { apply_tx },
        Arc::new(MockInputBackend::default()),
        Arc::new(MockShellDropBackend::default()),
    );

    // Untrusted peer is ignored.
    runtime
        .handle_received_clipboard(
            "untrusted-peer",
            crate::types::ClipboardMessage {
                message_id: "m1".to_string(),
                origin_device_id: "untrusted-peer".to_string(),
                created_at_epoch_s: now_epoch_s(),
                item: crate::types::ClipItem::Text {
                    text: "ignore".to_string(),
                },
            },
        )
        .await
        .unwrap();
    assert!(apply_rx.try_recv().is_err());

    // Text from trusted peer is applied.
    runtime
        .handle_received_clipboard(
            PEER_ID,
            crate::types::ClipboardMessage {
                message_id: "m3".to_string(),
                origin_device_id: PEER_ID.to_string(),
                created_at_epoch_s: now_epoch_s(),
                item: crate::types::ClipItem::Text {
                    text: "hello".to_string(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        apply_rx.try_recv(),
        Ok(ClipboardCommand::Apply { item: _ })
    ));

    // Our own message echoed back by a peer is not re-applied.
    runtime
        .handle_received_clipboard(
            PEER_ID,
            crate::types::ClipboardMessage {
                message_id: "m4".to_string(),
                origin_device_id: LOCAL_ID.to_string(),
                created_at_epoch_s: now_epoch_s(),
                item: crate::types::ClipItem::Text {
                    text: "echo".to_string(),
                },
            },
        )
        .await
        .unwrap();
    assert!(apply_rx.try_recv().is_err());

    // Duplicate message_id is ignored.
    runtime
        .handle_received_clipboard(
            PEER_ID,
            crate::types::ClipboardMessage {
                message_id: "m3".to_string(),
                origin_device_id: PEER_ID.to_string(),
                created_at_epoch_s: now_epoch_s(),
                item: crate::types::ClipItem::Text {
                    text: "hello".to_string(),
                },
            },
        )
        .await
        .unwrap();
    assert!(apply_rx.try_recv().is_err());
}

#[tokio::test]
async fn clipboard_image_is_not_sent_to_peer_without_image_support() {
    let harness = TestHarness::new(InputShareMode::Full);
    harness
        .update_local_preferences(PreferenceUpdate {
            share_clipboard: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    let image = || crate::clipboard::ClipboardObserved {
        item: crate::types::ClipItem::ImagePng {
            png_base64: "AAAA".to_string(),
            width: 1,
            height: 1,
        },
        fingerprint: "img".to_string(),
    };

    // The peer's own settings come from its Hello; share its clipboard first.
    let mut card = peer_card(PEER_ID);
    card.share_settings.share_clipboard = true;
    harness.note_peer_hello(card.clone()).await.unwrap();
    while rx.try_recv().is_ok() {}
    harness.handle_local_clipboard_observed(image()).await;
    let sent = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
    assert!(matches!(sent, Ok(Some(WsEnvelope::Clipboard { .. }))));

    card.supports_images = false;
    harness.note_peer_hello(card).await.unwrap();
    while rx.try_recv().is_ok() {}
    harness.handle_local_clipboard_observed(image()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(rx.try_recv().is_err());
}

// ---- crossing between screens ------------------------------------------

#[tokio::test]
async fn cursor_crosses_at_its_own_height_and_comes_back_there() {
    let harness = test_runtime(InputShareMode::Full);
    let mut seen = neighbour_on_the_right(&harness).await;

    harness
        .handle_local_input_captured(CapturedInput {
            event: InputEvent::MouseMove { dx: 12, dy: 0 },
            mouse_position: Some(MousePosition { x: 1925, y: 300 }),
            modifiers: InputModifiers::default(),
            swallowed: false,
        })
        .await;

    assert_eq!(
        harness.current_remote_client().await.as_deref(),
        Some(PEER_ID)
    );
    let entry = loop {
        if let WsEnvelope::ControlHandoff { entry, .. } = seen.recv().await.unwrap() {
            break entry.unwrap();
        }
    };
    assert_eq!(entry.y, 300);
    assert!((0..20).contains(&entry.x));

    harness
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            LOCAL_ID.to_string(),
            1,
            Some(CursorPoint { x: 1900, y: 777 }),
        )
        .await
        .unwrap();
    assert_eq!(
        *harness.input.cursor.lock().unwrap(),
        MousePosition { x: 1900, y: 777 }
    );
}

#[tokio::test]
async fn cursor_stays_when_nothing_is_beyond_the_edge() {
    let harness = test_runtime(InputShareMode::Full);
    let _seen = neighbour_on_the_right(&harness).await;
    for edge in [
        ScreenPosition::Left,
        ScreenPosition::Top,
        ScreenPosition::Bottom,
        ScreenPosition::Center,
    ] {
        harness
            .handle_local_input_captured(captured_push_through(edge))
            .await;
        assert_eq!(harness.current_remote_client().await, None, "{edge:?}");
    }
}

#[tokio::test]
async fn entry_point_outside_every_display_is_moved_onto_one() {
    let harness = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(32);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    harness
        .handle_control_handoff(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            Some(CursorPoint { x: 9_000, y: -50 }),
        )
        .await
        .unwrap();
    assert_eq!(
        *harness.input.cursor.lock().unwrap(),
        MousePosition { x: 1919, y: 0 }
    );
}

#[tokio::test]
async fn edge_resistance_needs_a_sustained_push() {
    let harness = test_runtime(InputShareMode::Full);
    let _seen = neighbour_on_the_right(&harness).await;
    harness
        .update_local_preferences(PreferenceUpdate {
            edge_resistance_px: Some(25),
            ..Default::default()
        })
        .await
        .unwrap();

    // Each push goes 8 px past the edge.
    for _ in 0..3 {
        harness
            .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
            .await;
        assert_eq!(harness.current_remote_client().await, None);
    }
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    assert!(harness.current_remote_client().await.is_some());
}

#[tokio::test]
async fn selecting_text_to_the_edge_does_not_cross() {
    let harness = test_runtime(InputShareMode::Full);
    let _seen = neighbour_on_the_right(&harness).await;
    harness
        .handle_local_input_captured(captured_button(LEFT_DOWN))
        .await;
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    assert_eq!(harness.current_remote_client().await, None);

    harness
        .handle_local_input_captured(captured_button(LEFT_UP))
        .await;
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    assert!(harness.current_remote_client().await.is_some());
}

#[tokio::test]
async fn unanswered_handoff_is_not_retried_on_every_motion() {
    let harness = test_runtime(InputShareMode::Full);
    // Connected, but nobody answers.
    let (tx, _rx) = mpsc::channel(256);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    harness.place_device(PEER_ID, 1920, 0, true).await.unwrap();

    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    let started = std::time::Instant::now();
    for _ in 0..20 {
        harness
            .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
            .await;
    }
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(harness.current_remote_client().await, None);
}

#[tokio::test]
async fn peer_cursor_leaves_through_its_own_side_only() {
    let harness = test_runtime(InputShareMode::Full);
    let mut seen = neighbour_on_the_right(&harness).await;
    harness
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;
    *harness.input.cursor.lock().unwrap() = MousePosition { x: 1900, y: 200 };

    // Far past the bottom, where nobody sits: the cursor just stops there.
    harness
        .handle_received_input(
            PEER_ID,
            input_packet(InputEvent::MouseMove { dx: 0, dy: 5_000 }, 1),
        )
        .await
        .unwrap();
    assert!(harness.has_incoming_control_boundary(PEER_ID).await);
    assert_eq!(harness.input.cursor.lock().unwrap().y, 1079);

    harness
        .handle_received_input(
            PEER_ID,
            input_packet(InputEvent::MouseMove { dx: 40, dy: -79 }, 2),
        )
        .await
        .unwrap();
    assert!(!harness.has_incoming_control_boundary(PEER_ID).await);
    let entry = loop {
        if let WsEnvelope::ControlReturn { entry, .. } = seen.recv().await.unwrap() {
            break entry.unwrap();
        }
    };
    assert_eq!(entry.y, 1000);
}

#[tokio::test]
async fn motion_matches_the_scaling_of_the_other_display() {
    let harness = test_runtime(InputShareMode::Full);
    let mut card = peer_card(PEER_ID);
    card.monitors = vec![MonitorInfo {
        width: 3840,
        height: 2160,
        scale: 2.0,
        ..TEST_SCREEN
    }];
    harness.note_peer_hello(card).await.unwrap();
    assert_eq!(harness.mouse_motion_factor(PEER_ID).await, 2.0);

    harness
        .update_local_preferences(PreferenceUpdate {
            match_display_scale: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(harness.mouse_motion_factor(PEER_ID).await, 1.0);
}

// ---- arrangement sync --------------------------------------------------

fn layout_for(device_id: &str, x: i32, y: i32, updated_at_ms: u64) -> ScreenLayout {
    ScreenLayout {
        device_id: device_id.to_string(),
        device_name: "peer".to_string(),
        position: ScreenPosition::Right,
        width: 1920,
        height: 1080,
        dpi_scale: 1.0,
        is_primary: false,
        placement: Some(LayoutPlacement { x, y, scale: 1.0 }),
        updated_at_ms,
    }
}

#[tokio::test]
async fn newer_arrangement_of_a_pair_wins_and_is_mirrored() {
    let harness = test_runtime(InputShareMode::Full);
    // The peer put us to its right, 300 px lower.
    let mut card = peer_card(PEER_ID);
    card.screen_layouts = vec![layout_for(LOCAL_ID, 1920, 300, 50)];
    harness.note_peer_hello(card.clone()).await.unwrap();

    let placed = |snapshot: crate::types::AppSnapshot| {
        snapshot
            .peers
            .into_iter()
            .find(|peer| peer.device_id == PEER_ID)
            .unwrap()
            .placed
    };
    let spot = placed(harness.snapshot().await).unwrap();
    assert_eq!(spot.position, ScreenPosition::Left);
    assert_eq!((spot.placement.x, spot.placement.y), (-1920, -300));

    // Our later edit survives the peer's old hello...
    harness.place_device(PEER_ID, 1920, 0, true).await.unwrap();
    harness.note_peer_hello(card).await.unwrap();
    let spot = placed(harness.snapshot().await).unwrap();
    assert_eq!(spot.position, ScreenPosition::Right);

    // ...and so does taking the device off the canvas.
    harness.unplace_device(PEER_ID).await.unwrap();
    assert_eq!(placed(harness.snapshot().await), None);
}

// ---- keyboard ----------------------------------------------------------

fn shift(down: bool) -> InputEvent {
    let (key, scan_code, extended) = ("Shift".to_string(), Some(0x2A), false);
    if down {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        }
    } else {
        InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        }
    }
}

#[tokio::test]
async fn held_shift_travels_with_the_cursor() {
    let harness = test_runtime(InputShareMode::Full);
    let _seen = neighbour_on_the_right(&harness).await;
    harness
        .handle_local_input_captured(captured_key(shift(true), false))
        .await;
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;

    // Released here, pressed there.
    assert_eq!(*harness.input.injected.lock().unwrap(), [shift(false)]);
    assert!(harness.holds_on_peer_for_test(&shift(true)).await);

    // The physical release reaches the peer although the OS here saw it.
    harness
        .handle_local_input_captured(captured_key(shift(false), false))
        .await;
    assert!(!harness.holds_on_peer_for_test(&shift(true)).await);
}

#[tokio::test]
async fn shift_pressed_on_the_peer_is_still_down_after_coming_home() {
    let harness = test_runtime(InputShareMode::Full);
    let _seen = neighbour_on_the_right(&harness).await;
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    harness
        .handle_local_input_captured(captured_key(shift(true), true))
        .await;
    harness
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            LOCAL_ID.to_string(),
            5,
            None,
        )
        .await
        .unwrap();
    assert_eq!(*harness.input.injected.lock().unwrap(), [shift(true)]);

    harness
        .handle_local_input_captured(captured_key(shift(false), true))
        .await;
    assert_eq!(
        *harness.input.injected.lock().unwrap(),
        [shift(true), shift(false)]
    );
    assert!(harness.locally_reinjected_keys_empty_for_test().await);
}

#[tokio::test]
async fn jitter_never_claims_the_keyboard() {
    let harness = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(256);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    harness.set_keyboard_focus(Some(PEER_ID.to_string())).await;
    for step in 0..200 {
        let dx = if step % 2 == 0 { 3 } else { -3 };
        let mut event = captured_mouse_move();
        event.event = InputEvent::MouseMove { dx, dy: 0 };
        harness.handle_local_input_captured(event).await;
    }
    assert!(harness.current_keyboard_target().await.is_some());
}

#[tokio::test]
async fn click_mode_ignores_motion_and_wheel() {
    let harness = test_runtime(InputShareMode::Full);
    let (tx, _rx) = mpsc::channel(256);
    harness.register_connection(PEER_ID.to_string(), tx).await;
    harness
        .update_local_preferences(PreferenceUpdate {
            keyboard_follow: Some(KeyboardFollow::Click),
            ..Default::default()
        })
        .await
        .unwrap();
    harness.set_keyboard_focus(Some(PEER_ID.to_string())).await;

    harness
        .handle_local_input_captured(captured_mouse_sweep())
        .await;
    harness
        .handle_local_input_captured(captured_button(InputEvent::MouseWheel {
            delta_x: 0,
            delta_y: 120,
        }))
        .await;
    assert!(harness.current_keyboard_target().await.is_some());

    harness
        .handle_local_input_captured(captured_button(LEFT_DOWN))
        .await;
    assert_eq!(harness.current_keyboard_target().await, None);
}

// ---- files -------------------------------------------------------------

#[tokio::test]
async fn abandoned_drag_is_not_sent_by_a_later_click() {
    let harness = test_runtime(InputShareMode::Full);
    let files = TempDir::new("abandoned");
    let path = files.path().join("secret.txt");
    fs::write(&path, b"x").unwrap();
    let mut seen = neighbour_on_the_right(&harness).await;

    harness
        .handle_local_input_captured(captured_button(LEFT_DOWN))
        .await;
    *harness.shell.dragged.lock().unwrap() = Some(vec![path]);
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    assert!(harness.snapshot().await.drag.is_some());

    // Back home without dropping, then over again and an ordinary click.
    harness
        .handle_control_return(
            PEER_ID,
            PEER_ID.to_string(),
            LOCAL_ID.to_string(),
            ScreenPosition::Left,
            LOCAL_ID.to_string(),
            5,
            None,
        )
        .await
        .unwrap();
    assert!(harness.snapshot().await.drag.is_none());
    harness
        .handle_local_input_captured(captured_button(LEFT_UP))
        .await;
    harness
        .handle_local_input_captured(captured_push_through(ScreenPosition::Right))
        .await;
    for event in [LEFT_DOWN, LEFT_UP] {
        harness
            .handle_local_input_captured(captured_button(event))
            .await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(envelope) = seen.try_recv() {
        assert!(!matches!(envelope, WsEnvelope::FileTransferStart { .. }));
    }
    assert!(harness.transfer_activity().await.is_empty());
}

#[tokio::test]
async fn escape_cancels_a_drag_on_both_machines() {
    let harness = test_runtime(InputShareMode::Full);
    let mut seen = neighbour_on_the_right(&harness).await;
    harness
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;
    let offer = |items| FileDragOffer {
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        items,
        label: "a.txt".to_string(),
    };
    harness
        .handle_file_drag_offer(PEER_ID, offer(3))
        .await
        .unwrap();
    assert_eq!(
        harness.input.badge.lock().unwrap().as_deref(),
        Some("a.txt  +2")
    );

    harness
        .handle_local_input_captured(captured_key(
            InputEvent::KeyDown {
                key: "Escape".to_string(),
                scan_code: None,
                extended: false,
            },
            false,
        ))
        .await;
    assert_eq!(*harness.input.badge.lock().unwrap(), None);
    let told = loop {
        if let WsEnvelope::FileDragOffer { offer } = seen.recv().await.unwrap() {
            break offer;
        }
    };
    assert_eq!(told.items, 0);
}

#[tokio::test]
async fn offer_without_a_shared_cursor_is_ignored() {
    let harness = test_runtime(InputShareMode::Full);
    harness
        .handle_file_drag_offer(
            PEER_ID,
            FileDragOffer {
                source_device_id: PEER_ID.to_string(),
                target_device_id: LOCAL_ID.to_string(),
                items: 1,
                label: "a.txt".to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(*harness.input.badge.lock().unwrap(), None);
}

/// Accepts one transfer of a 4-byte file into `dir`.
async fn started_transfer(harness: &TestHarness, dir: &Path) -> String {
    *harness.shell.under_cursor.lock().unwrap() = Some(dir.to_path_buf());
    harness
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;
    harness
        .handle_file_drag_offer(
            PEER_ID,
            FileDragOffer {
                source_device_id: PEER_ID.to_string(),
                target_device_id: LOCAL_ID.to_string(),
                items: 1,
                label: "report.txt".to_string(),
            },
        )
        .await
        .unwrap();
    harness
        .handle_received_input(PEER_ID, input_packet(LEFT_UP, 1))
        .await
        .unwrap();
    // The cursor may already be home again when the files arrive.
    harness.remove_incoming_control_boundary(PEER_ID).await;
    let mut start = file_transfer_start();
    start.files[0].size = 4;
    let id = start.transfer_id.clone();
    harness
        .handle_file_transfer_start(PEER_ID, start)
        .await
        .unwrap();
    assert!(harness.has_incoming_transfer_for_test(&id).await);
    id
}

fn chunk(id: &str, data: Vec<u8>) -> FileTransferChunk {
    FileTransferChunk {
        transfer_id: id.to_string(),
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        relative_path: "report.txt".to_string(),
        offset: 0,
        data,
    }
}

#[tokio::test]
async fn dropped_files_land_in_the_folder_under_the_cursor() {
    let harness = test_runtime(InputShareMode::Full);
    let dir = TempDir::new("drop");
    let id = started_transfer(&harness, dir.path()).await;
    harness
        .handle_file_transfer_chunk(PEER_ID, chunk(&id, b"data".to_vec()))
        .await
        .unwrap();
    harness
        .handle_file_transfer_complete(
            PEER_ID,
            FileTransferComplete {
                transfer_id: id.clone(),
                source_device_id: PEER_ID.to_string(),
                target_device_id: LOCAL_ID.to_string(),
            },
        )
        .await
        .unwrap();

    assert_eq!(fs::read(dir.path().join("report.txt")).unwrap(), b"data");
    let activity = harness.transfer_activity().await;
    assert_eq!(activity.len(), 1);
    assert_eq!(activity[0].status, TransferStatus::Completed);
    // The release never pressed anything here, so it is not half a click.
    assert!(harness.input.injected.lock().unwrap().is_empty());

    // One drop admits one transfer.
    harness
        .handle_file_transfer_start(PEER_ID, file_transfer_start())
        .await
        .unwrap();
    assert!(harness.incoming_transfers_empty_for_test().await);
}

#[tokio::test]
async fn broken_transfer_leaves_no_files() {
    for disconnect in [true, false] {
        let harness = test_runtime(InputShareMode::Full);
        let dir = TempDir::new("broken");
        let id = started_transfer(&harness, dir.path()).await;
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        if disconnect {
            harness.unregister_connection(PEER_ID).await;
        } else {
            let oversized = vec![0; file_transfer::FILE_CHUNK_BYTES + 1];
            let result = harness
                .handle_file_transfer_chunk(PEER_ID, chunk(&id, oversized))
                .await;
            assert!(result.is_err());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let activity = harness.transfer_activity().await;
        assert_eq!(activity[0].status, TransferStatus::Failed);
    }
}

#[tokio::test]
async fn receiver_can_cancel_a_transfer() {
    let harness = test_runtime(InputShareMode::Full);
    let dir = TempDir::new("cancel");
    let id = started_transfer(&harness, dir.path()).await;
    harness.cancel_transfer(&id).await.unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(
        harness.transfer_activity().await[0].status,
        TransferStatus::Cancelled
    );
    // Data still on its way is ignored quietly.
    harness
        .handle_file_transfer_chunk(PEER_ID, chunk(&id, b"data".to_vec()))
        .await
        .unwrap();
    assert!(harness.cancel_transfer(&id).await.is_err());
}
