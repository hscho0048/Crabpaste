use super::control_handoff::{return_boundary_for_incoming_mouse, RETURN_CURSOR_INSET_PX};
use super::file_drag::{file_drag_ready_for_candidate, FILE_DRAG_MIN_DISTANCE_PX};
use super::input_control::{CLAIM_MOTION_THRESHOLD_PX, MOUSE_MOVE_THROTTLE_MS};
use super::AppRuntime;
use crate::clipboard::{ClipboardCommand, ClipboardWorkerHandle};
use crate::config::{AppConfig, AppPaths, PersistedState};
use crate::file_transfer;
use crate::input::{CapturedInput, InputBackend, InputModifiers, MousePosition, ScreenBounds};
use crate::shell_drop::{DropTarget, ShellDropBackend};
use crate::types::{
    ControlState, FileTransferChunk, FileTransferFile, FileTransferStart, InputEvent, InputPacket,
    InputPlatformDebug, InputShareMode, PreferenceUpdate, ScreenPosition, ShareSettings,
    TransferDirection, TransferStatus, TrustedPeer, WsEnvelope,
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
const TEST_SCREEN_BOUNDS: ScreenBounds = ScreenBounds {
    x: 0,
    y: 0,
    width: 1920,
    height: 1080,
};

#[derive(Default)]
struct MockInputBackend {
    injected: std::sync::Mutex<Vec<InputEvent>>,
    cursor: std::sync::Mutex<MousePosition>,
}

impl InputBackend for MockInputBackend {
    fn set_remote_control_enabled(&self, _enabled: bool) {}
    fn set_input_blocking(&self, _keyboard: bool, _mouse: bool) {}
    fn inject_event(&self, event: &InputEvent) -> Result<()> {
        self.injected.lock().unwrap().push(event.clone());
        Ok(())
    }
    fn screen_bounds(&self) -> Option<ScreenBounds> {
        Some(TEST_SCREEN_BOUNDS)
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
}

#[derive(Default)]
struct MockShellDropBackend;

impl ShellDropBackend for MockShellDropBackend {
    fn sample_drop_target(&self) -> Option<DropTarget> {
        None
    }
    fn resolve_drop_dir(&self, _target: DropTarget) -> Option<PathBuf> {
        None
    }
    fn current_explorer_drop_dir(&self) -> Option<PathBuf> {
        None
    }
    fn selected_explorer_files(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("crabpaste-{prefix}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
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
    _temp_dir: TempDir,
}

impl TestHarness {
    fn new(input_mode: InputShareMode) -> Self {
        let temp_dir = TempDir::new("agent-test");
        let (apply_tx, _apply_rx) = std::sync::mpsc::channel::<ClipboardCommand>();
        let input = Arc::new(MockInputBackend::default());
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
                        outbound_token: "outbound-token".to_string(),
                        expected_inbound_token: "inbound-token".to_string(),
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                    },
                    TrustedPeer {
                        device_id: SECOND_PEER_ID.to_string(),
                        device_name: "peer-two".to_string(),
                        port: 45811,
                        supports_images: true,
                        host_hint: None,
                        outbound_token: "second-outbound-token".to_string(),
                        expected_inbound_token: "second-inbound-token".to_string(),
                        paired_at_epoch_s: 1,
                        share_settings: ShareSettings {
                            share_clipboard: false,
                            share_keyboard: true,
                            share_mouse: true,
                            input_mode,
                            pause_all: false,
                        },
                    },
                ],
                created_at_epoch_s: 1,
                updated_at_epoch_s: 1,
            },
            ClipboardWorkerHandle { apply_tx },
            input.clone(),
            Arc::new(MockShellDropBackend),
        );
        Self {
            runtime,
            input,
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

fn captured_mouse_at_boundary(boundary: ScreenPosition) -> CapturedInput {
    let bounds = TEST_SCREEN_BOUNDS;
    let right = bounds.x + bounds.width.saturating_sub(1);
    let bottom = bounds.y + bounds.height.saturating_sub(1);
    let position = match boundary {
        ScreenPosition::Left => MousePosition {
            x: bounds.x,
            y: bounds.y + bounds.height / 2,
        },
        ScreenPosition::Right => MousePosition {
            x: right,
            y: bounds.y + bounds.height / 2,
        },
        ScreenPosition::Top => MousePosition {
            x: bounds.x + bounds.width / 2,
            y: bounds.y,
        },
        ScreenPosition::Bottom => MousePosition {
            x: bounds.x + bounds.width / 2,
            y: bottom,
        },
        ScreenPosition::Center => MousePosition {
            x: bounds.x + bounds.width / 2,
            y: bounds.y + bounds.height / 2,
        },
    };
    CapturedInput {
        event: InputEvent::MouseMove { dx: 4, dy: 0 },
        mouse_position: Some(position),
        modifiers: InputModifiers::default(),
        swallowed: false,
    }
}

fn input_packet(event: InputEvent, sequence: u64) -> InputPacket {
    InputPacket {
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        event,
        sequence,
        timestamp: now_epoch_s(),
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
    }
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
    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::SecureInput { .. })));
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
    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::SecureInput { .. })));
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
async fn transfer_start_uses_pending_drop_destination() {
    let runtime = test_runtime(InputShareMode::Full);
    let drop_dir = TempDir::new("drop-dest");
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;
    let destination = drop_dir.path().to_path_buf();
    runtime
        .insert_drop_destination_for_test(PEER_ID, destination.clone(), now_epoch_ms() + 10_000)
        .await;

    let start = file_transfer_start();
    let transfer_id = start.transfer_id.clone();
    runtime
        .handle_file_transfer_start(PEER_ID, start)
        .await
        .unwrap();

    assert_eq!(
        runtime.incoming_transfer_dest_for_test(&transfer_id).await,
        Some(destination)
    );
}

#[tokio::test]
async fn unregister_connection_removes_pending_file_transfer_temps() {
    let runtime = test_runtime(InputShareMode::Full);
    let drop_dir = TempDir::new("drop-cleanup");
    let destination = drop_dir.path().to_path_buf();
    let transfer = file_transfer::prepare_incoming_transfer(
        PEER_ID.to_string(),
        "transfer",
        destination,
        &[FileTransferFile {
            relative_path: "report.txt".to_string(),
            size: 1,
        }],
    )
    .unwrap();
    let temp_path = transfer.files.values().next().unwrap().temp_path.clone();
    fs::write(&temp_path, b"x").unwrap();
    runtime
        .insert_incoming_transfer_for_test("transfer", transfer)
        .await;

    runtime.unregister_connection(PEER_ID).await;

    assert!(!temp_path.exists());
}

#[tokio::test]
async fn file_drag_candidate_requires_minimum_motion() {
    let runtime = test_runtime(InputShareMode::Full);
    runtime.start_file_drag_gesture().await;
    runtime.track_file_drag_motion(3, 4).await;
    {
        let state = runtime.file_drag_state_for_test().await;
        assert!(!file_drag_ready_for_candidate(&state));
    }

    runtime.track_file_drag_motion(1, 0).await;

    let state = runtime.file_drag_state_for_test().await;
    assert!(file_drag_ready_for_candidate(&state));
}

// Builds a real on-disk file and its OutboundFile metadata so the streaming
// send path (which opens source_path) can actually run in a test.
fn outbound_temp_file(
    dir: &TempDir,
    name: &str,
    contents: &[u8],
) -> crate::file_transfer::OutboundFile {
    let source_path = dir.path().join(name);
    fs::write(&source_path, contents).unwrap();
    crate::file_transfer::OutboundFile {
        source_path,
        relative_path: name.to_string(),
        size: contents.len() as u64,
    }
}

// Drives the drag gesture up to (but not including) the selection query, the
// way capture_file_drag_candidate would synchronously, without spawning
// PowerShell. Returns the latched gesture id.
async fn begin_drag_query(runtime: &AppRuntime, peer_id: &str) -> u64 {
    runtime.start_file_drag_gesture().await;
    runtime
        .track_file_drag_motion(FILE_DRAG_MIN_DISTANCE_PX as i32, 0)
        .await;
    runtime
        .begin_file_drag_candidate(peer_id)
        .await
        .expect("query should be reserved")
}

#[tokio::test]
async fn file_drag_latches_target_before_selection_query_finishes() {
    // The target peer must be recorded synchronously when the query starts,
    // so a fast mouse-up still knows where to send.
    let runtime = test_runtime(InputShareMode::Full);
    let gesture_id = begin_drag_query(&runtime, PEER_ID).await;

    let state = runtime.file_drag_state_for_test().await;
    assert!(state.query_in_flight);
    assert_eq!(state.target_peer_id.as_deref(), Some(PEER_ID));
    assert_eq!(state.gesture_id, gesture_id);
    assert!(state.files.is_empty());
}

#[tokio::test]
async fn file_drag_finish_waits_for_slow_selection_query() {
    // Mouse-up arrives while the query is still in flight -> FinishPending,
    // no transfer yet. When the query completes with files, the sender emits
    // FileTransferStart.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    let gesture_id = begin_drag_query(&runtime, PEER_ID).await;

    runtime.finish_file_drag_gesture(PEER_ID).await;
    {
        let state = runtime.file_drag_state_for_test().await;
        assert_eq!(state.finish_requested_peer_id.as_deref(), Some(PEER_ID));
    }
    assert!(
        rx.try_recv().is_err(),
        "no transfer before the query resolves"
    );

    let temp_dir = TempDir::new("drag-wait");
    runtime
        .complete_file_drag_candidate(
            gesture_id,
            PEER_ID.to_string(),
            Ok(vec![outbound_temp_file(&temp_dir, "report.txt", b"hello")]),
        )
        .await;

    let envelope = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("send should have been scheduled")
        .expect("channel open");
    assert!(matches!(envelope, WsEnvelope::FileTransferStart { .. }));
}

#[tokio::test]
async fn late_selection_result_after_new_drag_is_ignored() {
    // A stale query result from an older gesture must not populate files on
    // a newer gesture.
    let runtime = test_runtime(InputShareMode::Full);
    let stale_gesture = begin_drag_query(&runtime, PEER_ID).await;

    // A new drag supersedes the first (bumps gesture_id).
    runtime.start_file_drag_gesture().await;

    let temp_dir = TempDir::new("drag-stale");
    runtime
        .complete_file_drag_candidate(
            stale_gesture,
            PEER_ID.to_string(),
            Ok(vec![outbound_temp_file(&temp_dir, "stale.txt", b"stale")]),
        )
        .await;

    let state = runtime.file_drag_state_for_test().await;
    assert!(
        state.files.is_empty(),
        "stale files must not leak into the new gesture"
    );
    assert_eq!(state.target_peer_id, None);
}

#[tokio::test]
async fn file_drag_empty_selection_clears_pending_finish_without_transfer() {
    // FinishPending + an empty selection result ends the gesture cleanly
    // with no transfer.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    let gesture_id = begin_drag_query(&runtime, PEER_ID).await;
    runtime.finish_file_drag_gesture(PEER_ID).await;

    runtime
        .complete_file_drag_candidate(gesture_id, PEER_ID.to_string(), Ok(Vec::new()))
        .await;

    {
        let state = runtime.file_drag_state_for_test().await;
        assert_eq!(state.finish_requested_peer_id, None);
        assert_eq!(state.target_peer_id, None);
        assert!(state.files.is_empty());
    }
    assert!(
        rx.try_recv().is_err(),
        "empty selection must not send a transfer"
    );
}

#[tokio::test]
async fn sender_records_activity_when_drag_transfer_starts() {
    // A successful drag send records an outgoing transfer activity entry.
    let runtime = test_runtime(InputShareMode::Full);
    let temp_dir = TempDir::new("drag-activity");
    let (tx, mut rx) = mpsc::channel(64);
    runtime.register_connection(PEER_ID.to_string(), tx).await;

    runtime
        .deliver_dragged_files(
            PEER_ID,
            vec![outbound_temp_file(&temp_dir, "report.txt", b"hi")],
        )
        .await;

    let activity = runtime.transfer_activity().await;
    assert!(activity
        .iter()
        .any(|entry| entry.direction == TransferDirection::Outgoing));
    // And the wire actually carried a FileTransferStart.
    let mut saw_start = false;
    while let Ok(envelope) = rx.try_recv() {
        if matches!(envelope, WsEnvelope::FileTransferStart { .. }) {
            saw_start = true;
        }
    }
    assert!(saw_start);
}

#[tokio::test]
async fn transfer_start_accepted_within_drop_grace_after_boundary_return() {
    // RC-2: the sender's slow selection query delays FileTransferStart; if
    // the cursor has already returned home, the boundary is gone — but a
    // verified drop grant recorded at the injected mouse-up keeps the
    // transfer acceptable within the TTL.
    let runtime = test_runtime(InputShareMode::Full);
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;
    // Same helper path the verified drop flow uses; requires the boundary.
    assert!(runtime.grant_recent_drop(PEER_ID).await);
    // Boundary returns before the delayed FileTransferStart arrives.
    runtime.remove_incoming_control_boundary(PEER_ID).await;
    // Pre-set a drop destination so the fallback shell lookup is skipped.
    let drop_dir = TempDir::new("drop-grace");
    runtime
        .insert_drop_destination_for_test(
            PEER_ID,
            drop_dir.path().to_path_buf(),
            now_epoch_ms() + 10_000,
        )
        .await;

    let start = file_transfer_start();
    let transfer_id = start.transfer_id.clone();
    runtime
        .handle_file_transfer_start(PEER_ID, start)
        .await
        .unwrap();

    assert!(runtime.has_incoming_transfer_for_test(&transfer_id).await);
}

#[tokio::test]
async fn drop_grant_requires_active_handoff() {
    // A grant can only be minted while the peer holds incoming mouse
    // control — the unsolicited-transfer rule cannot be bypassed.
    let runtime = test_runtime(InputShareMode::Full);
    assert!(!runtime.grant_recent_drop(PEER_ID).await);
    assert!(runtime.recent_drop_grants_empty_for_test().await);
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
                    .is_some_and(|detail| detail.contains("no_active_control_handoff"))
        }),
        "expected a failed incoming activity entry, got {activity:?}"
    );
}

#[tokio::test]
async fn empty_selection_with_pending_finish_records_failed_activity() {
    // The user dropped, but the Explorer selection resolved empty: the drop
    // must surface as a failed outgoing activity entry, and no transfer may
    // be sent.
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    let gesture_id = begin_drag_query(&runtime, PEER_ID).await;
    runtime.finish_file_drag_gesture(PEER_ID).await;

    runtime
        .complete_file_drag_candidate(gesture_id, PEER_ID.to_string(), Ok(Vec::new()))
        .await;

    let activity = runtime.transfer_activity().await;
    assert!(
        activity.iter().any(|entry| {
            entry.direction == TransferDirection::Outgoing && entry.status == TransferStatus::Failed
        }),
        "expected a failed outgoing activity entry, got {activity:?}"
    );
    assert!(rx.try_recv().is_err(), "no transfer may be sent");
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
async fn local_trackpad_move_inside_screen_keeps_incoming_controller() {
    let runtime = test_runtime(InputShareMode::Full);
    let (tx, mut rx) = mpsc::channel(32);
    runtime.register_connection(PEER_ID.to_string(), tx).await;
    runtime
        .set_incoming_control_boundary(PEER_ID, ScreenPosition::Left)
        .await;

    runtime
        .handle_local_input_captured(captured_mouse_move())
        .await;

    assert_eq!(runtime.current_keyboard_target().await, None);
    assert!(runtime.has_incoming_control_boundary(PEER_ID).await);
    assert!(rx.try_recv().is_err());

    let debug = runtime.input_debug_snapshot().await;
    assert_eq!(
        debug.recent.last().and_then(|entry| entry.note.as_deref()),
        Some("local mouse movement stayed away from a return boundary")
    );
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
        .handle_local_input_captured(captured_mouse_at_boundary(ScreenPosition::Left))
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
        .finish_boundary_return(PEER_ID, ScreenPosition::Right)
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
async fn oversized_encoded_chunk_is_rejected_before_decode() {
    let runtime = test_runtime(InputShareMode::Full);
    let chunk = FileTransferChunk {
        transfer_id: "transfer".to_string(),
        source_device_id: PEER_ID.to_string(),
        target_device_id: LOCAL_ID.to_string(),
        relative_path: "report.txt".to_string(),
        offset: 0,
        data_base64: "A".repeat(file_transfer::MAX_ENCODED_CHUNK_LEN + 4),
    };

    let result = runtime.handle_file_transfer_chunk(PEER_ID, chunk).await;

    assert!(result
        .unwrap_err()
        .to_string()
        .contains("maximum encoded size"));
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

#[test]
fn incoming_mouse_return_detects_outward_motion_near_entry_edge() {
    let bounds = TEST_SCREEN_BOUNDS;
    let right = bounds.right();
    let position = MousePosition {
        x: right.saturating_sub(RETURN_CURSOR_INSET_PX),
        y: bounds.y + bounds.height.saturating_sub(1) / 2,
    };

    assert_eq!(
        return_boundary_for_incoming_mouse(
            bounds,
            position,
            &InputEvent::MouseMove { dx: 1, dy: 0 },
            ScreenPosition::Left,
        ),
        Some(ScreenPosition::Right)
    );
}

#[test]
fn incoming_mouse_return_ignores_inward_motion_near_entry_edge() {
    let bounds = TEST_SCREEN_BOUNDS;
    let right = bounds.right();
    let position = MousePosition {
        x: right.saturating_sub(RETURN_CURSOR_INSET_PX),
        y: bounds.y + bounds.height.saturating_sub(1) / 2,
    };

    assert_eq!(
        return_boundary_for_incoming_mouse(
            bounds,
            position,
            &InputEvent::MouseMove { dx: -1, dy: 0 },
            ScreenPosition::Left,
        ),
        None
    );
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
                .send_input_event_to_peer(PEER_ID, InputEvent::MouseMove { dx: i, dy: 0 })
                .await
        }));
    }
    for task in tasks {
        assert!(task.await.unwrap());
    }

    let mut last = 0;
    while let Ok(envelope) = rx.try_recv() {
        let WsEnvelope::SecureInput { packet } = envelope else {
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

    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::SecureInput { .. })));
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

#[tokio::test]
async fn crypto_roundtrip_and_invalid_ciphertext_rejection() {
    let harness = TestHarness::new(InputShareMode::Full);
    let packet = input_packet(key_down(), 7);
    let encrypted = harness
        .runtime
        .encrypt_input_packet(PEER_ID, &packet)
        .await
        .unwrap();

    // Shared symmetric key decrypts valid packet.
    let decrypted = harness
        .runtime
        .decrypt_input_packet(PEER_ID, encrypted.clone())
        .await
        .unwrap();
    assert_eq!(decrypted.sequence, 7);

    // Tampered ciphertext must fail authentication.
    let mut tampered = encrypted;
    tampered.ciphertext_base64 = "AAAA".to_string();
    assert!(harness
        .runtime
        .decrypt_input_packet(PEER_ID, tampered)
        .await
        .is_err());

    // Unknown peer has no cipher.
    assert!(harness
        .runtime
        .encrypt_input_packet("unknown-peer", &packet)
        .await
        .is_err());

    // Re-pairing rotates the tokens: the cached cipher must not survive.
    let old = harness
        .runtime
        .encrypt_input_packet(PEER_ID, &packet)
        .await
        .unwrap();
    harness
        .runtime
        .upsert_peer(
            peer_card(PEER_ID),
            None,
            "rotated-inbound".to_string(),
            "rotated-outbound".to_string(),
        )
        .await
        .unwrap();
    assert!(harness
        .runtime
        .decrypt_input_packet(PEER_ID, old)
        .await
        .is_err());

    harness.runtime.remove_peer(PEER_ID).await.unwrap();
    assert!(harness
        .runtime
        .encrypt_input_packet(PEER_ID, &packet)
        .await
        .is_err());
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
    }
}

#[tokio::test]
async fn pairing_accept_and_remove_peer_updates_trusted_peers() {
    let harness = TestHarness::new(InputShareMode::Full);
    let code = harness
        .runtime
        .generate_pair_code(crate::types::GeneratePairCodeRequest { ttl_secs: Some(60) })
        .await;
    let resp = harness
        .runtime
        .accept_pair_request(crate::types::PairRequest {
            pairing_code: code.code,
            requester_card: peer_card("new-peer"),
            requester_inbound_token: "peer-outbound".to_string(),
        })
        .await
        .unwrap();
    assert!(resp.accepted);
    assert!(harness.runtime.is_trusted_peer("new-peer").await);
    harness
        .runtime
        .update_screen_layouts(vec![crate::types::ScreenLayout {
            device_id: "new-peer".to_string(),
            device_name: "New Peer".to_string(),
            position: ScreenPosition::Left,
            width: 1920,
            height: 1080,
            dpi_scale: 1.0,
            is_primary: false,
        }])
        .await
        .unwrap();

    harness.runtime.remove_peer("new-peer").await.unwrap();
    assert!(!harness.runtime.is_trusted_peer("new-peer").await);
    assert!(harness.runtime.local_info().await.screen_layouts.is_empty());
}

#[tokio::test]
async fn pairing_code_is_revoked_after_repeated_wrong_guesses() {
    let harness = TestHarness::new(InputShareMode::Full);
    let limit = super::pairing::MAX_PAIR_CODE_FAILURES;
    let attempt = |pairing_code: &str| {
        harness.accept_pair_request(crate::types::PairRequest {
            pairing_code: pairing_code.to_string(),
            requester_card: peer_card("new-peer"),
            requester_inbound_token: "peer-outbound".to_string(),
        })
    };
    let request = || crate::types::GeneratePairCodeRequest { ttl_secs: Some(60) };

    // A few typos still leave the code usable.
    let code = harness.generate_pair_code(request()).await.code;
    for _ in 1..limit {
        assert!(attempt("wrong").await.is_err());
    }
    assert!(attempt(&code).await.is_ok());

    // One more wrong guess and even the right code is refused.
    let code = harness.generate_pair_code(request()).await.code;
    for _ in 0..limit {
        assert!(attempt("wrong").await.is_err());
    }
    assert!(attempt(&code).await.is_err());
}

/// A clipboard-sharing runtime that trusts exactly one peer, plus everything
/// its clipboard worker would have been asked to do.
fn clipboard_runtime(
    local_id: &str,
    peer_id: &str,
    outbound_token: &str,
    inbound_token: &str,
) -> (TestHarness, mpsc::Receiver<ClipboardCommand>) {
    let temp_dir = TempDir::new("clipboard-ws");
    let share_settings = ShareSettings {
        share_clipboard: true,
        ..Default::default()
    };
    let mut state = crate::config::default_state();
    state.config.device_id = local_id.to_string();
    state.config.share_settings = share_settings.clone();
    state.trusted_peers.push(TrustedPeer {
        device_id: peer_id.to_string(),
        device_name: peer_id.to_string(),
        port: 45811,
        supports_images: true,
        host_hint: None,
        outbound_token: outbound_token.to_string(),
        expected_inbound_token: inbound_token.to_string(),
        paired_at_epoch_s: 1,
        share_settings,
    });
    let (apply_tx, apply_rx) = std::sync::mpsc::channel::<ClipboardCommand>();
    let (tx, rx) = mpsc::channel(8);
    std::thread::spawn(move || {
        while let Ok(command) = apply_rx.recv() {
            if tx.blocking_send(command).is_err() {
                break;
            }
        }
    });
    let input = Arc::new(MockInputBackend::default());
    let runtime = AppRuntime::with_backends(
        AppPaths {
            root: temp_dir.path().to_path_buf(),
            state_file: temp_dir.path().join("state.json"),
        },
        state,
        ClipboardWorkerHandle { apply_tx },
        input.clone(),
        Arc::new(MockShellDropBackend),
    );
    let harness = TestHarness {
        runtime,
        input,
        _temp_dir: temp_dir,
    };
    (harness, rx)
}

/// Runs a real server and an outbound client, and checks that a clipboard
/// item above the library's default 16 MiB frame limit arrives both ways,
/// and that one above our own limit is skipped without losing the connection.
#[tokio::test]
async fn large_clipboard_items_do_not_drop_the_connection() {
    let next_text = |mut rx: mpsc::Receiver<ClipboardCommand>| async move {
        let command = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .expect("clipboard item did not arrive");
        match command {
            Some(ClipboardCommand::Apply {
                item: crate::types::ClipItem::Text { text },
            }) => (text.len(), rx),
            other => panic!("unexpected clipboard command: {other:?}"),
        }
    };
    let (server, server_rx) = clipboard_runtime(LOCAL_ID, PEER_ID, "to-peer", "to-local");
    let (client, client_rx) = clipboard_runtime(PEER_ID, LOCAL_ID, "to-local", "to-peer");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = crate::http_api::router(server.runtime.clone())
        .into_make_service_with_connect_info::<std::net::SocketAddr>();
    let serve = tokio::spawn(async move { axum::serve(listener, app).await });
    let session = tokio::spawn(crate::peer::connect_outbound(
        client.runtime.clone(),
        super::OutboundPlan {
            peer_id: LOCAL_ID.to_string(),
            address: "127.0.0.1".to_string(),
            port,
            outbound_token: "to-local".to_string(),
        },
    ));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !server.has_active_connection(PEER_ID).await
            || !client.has_active_connection(LOCAL_ID).await
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("peers did not connect");

    let observed = |len: usize| crate::clipboard::ClipboardObserved {
        item: crate::types::ClipItem::Text {
            text: "x".repeat(len),
        },
        fingerprint: String::new(),
    };
    let large = 17 * 1024 * 1024;
    client
        .handle_local_clipboard_observed(observed(large))
        .await;
    let (len, server_rx) = next_text(server_rx).await;
    assert_eq!(len, large);
    server
        .handle_local_clipboard_observed(observed(large))
        .await;
    let (len, _client_rx) = next_text(client_rx).await;
    assert_eq!(len, large);

    client
        .handle_local_clipboard_observed(observed(crate::peer::MAX_WS_MESSAGE_BYTES))
        .await;
    client.handle_local_clipboard_observed(observed(5)).await;
    let (len, _server_rx) = next_text(server_rx).await;
    assert_eq!(len, 5, "the oversized item must be skipped");
    assert!(!session.is_finished());

    session.abort();
    serve.abort();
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
                outbound_token: "outbound-token".to_string(),
                expected_inbound_token: "inbound-token".to_string(),
                paired_at_epoch_s: 1,
                share_settings: ShareSettings {
                    share_clipboard: true,
                    share_keyboard: true,
                    share_mouse: true,
                    input_mode: InputShareMode::Full,
                    pause_all: false,
                },
            }],
            created_at_epoch_s: 1,
            updated_at_epoch_s: 1,
        },
        ClipboardWorkerHandle { apply_tx },
        Arc::new(MockInputBackend::default()),
        Arc::new(MockShellDropBackend),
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
    harness.handle_local_clipboard_observed(image()).await;
    assert!(matches!(rx.try_recv(), Ok(WsEnvelope::Clipboard { .. })));

    card.supports_images = false;
    harness.note_peer_hello(card).await.unwrap();
    while rx.try_recv().is_ok() {}
    harness.handle_local_clipboard_observed(image()).await;
    assert!(rx.try_recv().is_err());
}
