//! Two complete agents talking over a real websocket, with only the mouse,
//! the keyboard and the shell replaced.

use super::pairing::TargetEndpoint;
use super::tests::{MockInputBackend, MockShellDropBackend, TempDir, TEST_SCREEN};
use super::{AppRuntime, OutboundPlan};
use crate::clipboard::{ClipboardCommand, ClipboardObserved, ClipboardWorkerHandle};
use crate::config::{AppPaths, PersistedState};
use crate::input::{CapturedInput, InputModifiers, MousePosition};
use crate::types::{
    ClipItem, GeneratePairCodeRequest, InputEvent, MonitorInfo, MouseButton, ScreenPosition,
    TransferStatus,
};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const LEFT_DOWN: InputEvent = InputEvent::MouseButtonDown {
    button: MouseButton::Left,
};
const LEFT_UP: InputEvent = InputEvent::MouseButtonUp {
    button: MouseButton::Left,
};

struct Machine {
    runtime: AppRuntime,
    input: Arc<MockInputBackend>,
    shell: Arc<MockShellDropBackend>,
    clipboard: Mutex<std::sync::mpsc::Receiver<ClipboardCommand>>,
    dir: TempDir,
}

impl Machine {
    fn new(id: &str, monitors: Vec<MonitorInfo>) -> Self {
        let dir = TempDir::new(id);
        let input = Arc::new(MockInputBackend::default());
        *input.monitors.lock().unwrap() = monitors;
        let shell = Arc::new(MockShellDropBackend::default());
        let mut state: PersistedState = crate::config::default_state();
        state.config.device_id = id.to_string();
        state.config.device_name = id.to_string();
        let (apply_tx, clipboard) = std::sync::mpsc::channel();
        let runtime = AppRuntime::with_backends(
            AppPaths {
                root: dir.path().to_path_buf(),
                state_file: dir.path().join("state.json"),
            },
            state,
            ClipboardWorkerHandle { apply_tx },
            input.clone(),
            shell.clone(),
        );
        Self {
            runtime,
            input,
            shell,
            clipboard: Mutex::new(clipboard),
            dir,
        }
    }

    async fn id(&self) -> String {
        self.runtime.local_id().await
    }

    fn cursor(&self) -> (i32, i32) {
        let cursor = self.input.cursor.lock().unwrap();
        (cursor.x, cursor.y)
    }

    fn put_cursor(&self, x: i32, y: i32) {
        *self.input.cursor.lock().unwrap() = MousePosition { x, y };
    }

    /// What the hook reports for one physical mouse motion.
    async fn move_mouse(&self, dx: i32, dy: i32) {
        let (x, y) = self.cursor();
        self.capture(
            InputEvent::MouseMove { dx, dy },
            Some(MousePosition {
                x: x + dx,
                y: y + dy,
            }),
        )
        .await;
    }

    async fn capture(&self, event: InputEvent, mouse_position: Option<MousePosition>) {
        let (keyboard, mouse) = *self.input.blocking.lock().unwrap();
        let swallowed = if event.is_keyboard() { keyboard } else { mouse };
        self.runtime
            .handle_local_input_captured(CapturedInput {
                event,
                mouse_position,
                modifiers: InputModifiers::default(),
                swallowed,
            })
            .await;
    }

    async fn drag(&self, path: &Path) {
        *self.shell.dragged.lock().unwrap() = Some(vec![path.to_path_buf()]);
    }

    async fn controls(&self, other: &Machine) -> bool {
        self.runtime.current_remote_client().await == Some(other.id().await)
    }

    async fn last_transfer(&self) -> Option<TransferStatus> {
        let activity = self.runtime.transfer_activity().await;
        activity.first().map(|activity| activity.status)
    }
}

/// Waits for something the other machine does in response.
macro_rules! eventually {
    ($condition:expr) => {{
        let started = Instant::now();
        while !$condition {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "never happened: {}",
                stringify!($condition)
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }};
}

/// Serves a machine's network side; returns its port.
async fn serve(machine: &Machine) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = crate::http_api::router(machine.runtime.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    port
}

/// Passes everything on to `port` and keeps a copy, like someone listening
/// on the network.
async fn listen_in(port: u16) -> (u16, Arc<Mutex<Vec<u8>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let own_port = listener.local_addr().unwrap().port();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let copy = heard.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let server = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let (client_in, client_out) = client.into_split();
            let (server_in, server_out) = server.into_split();
            for (mut from, mut to) in [(client_in, server_out), (server_in, client_out)] {
                let copy = copy.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0; 65_536];
                    while let Ok(read @ 1..) = from.read(&mut buffer).await {
                        copy.lock().unwrap().extend_from_slice(&buffer[..read]);
                        if to.write_all(&buffer[..read]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    (own_port, heard)
}

async fn pair(asking: &Machine, showing: &Machine, port: u16) {
    let code = showing
        .runtime
        .generate_pair_code(GeneratePairCodeRequest { ttl_secs: None })
        .await
        .code;
    let endpoint = TargetEndpoint {
        address: "127.0.0.1".to_string(),
        port,
    };
    asking
        .runtime
        .pair_with(vec![endpoint], &code)
        .await
        .unwrap();
}

async fn link(left: &Machine, right: &Machine, port: u16) {
    let plan = OutboundPlan {
        peer_id: right.id().await,
        address: "127.0.0.1".to_string(),
        port,
    };
    tokio::spawn(crate::peer::connect_outbound(left.runtime.clone(), plan));
    eventually!(
        left.runtime.has_active_connection("b-right").await
            && right.runtime.has_active_connection("a-left").await
    );
}

/// Pairs both and connects them over the network, with `right` to the right
/// of `left`.
async fn connected(
    left_screens: Vec<MonitorInfo>,
    right_screens: Vec<MonitorInfo>,
) -> [Machine; 2] {
    let left = Machine::new("a-left", left_screens);
    let right = Machine::new("b-right", right_screens);
    let port = serve(&right).await;
    pair(&left, &right, port).await;
    link(&left, &right, port).await;
    eventually!(!right.runtime.local_info().await.screen_layouts.is_empty());
    [left, right]
}

fn display(x: i32, y: i32, width: i32, height: i32, scale: f32, is_primary: bool) -> MonitorInfo {
    MonitorInfo {
        x,
        y,
        width,
        height,
        scale,
        is_primary,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn arrangement_is_mirrored_and_the_cursor_travels_both_ways() {
    // Staggered displays on the left machine, a scaled one on the right.
    let [left, right] = connected(
        vec![
            display(0, 0, 1920, 1080, 1.0, true),
            display(1920, 702, 2560, 1600, 1.5, false),
        ],
        vec![display(0, 0, 3840, 2160, 2.0, true)],
    )
    .await;
    let seen_from_right = right.runtime.snapshot().await.peers[0].placed.unwrap();
    assert_eq!(seen_from_right.position, ScreenPosition::Left);

    // The right screen ends at 1691; below it the cursor eases onto its corner.
    for (y, back_at) in [(900, 900), (1500, 1500), (1900, 1690)] {
        left.put_cursor(4478, y);
        left.move_mouse(10, 0).await;
        assert!(left.controls(&right).await);
        eventually!(right.runtime.has_incoming_control_boundary("a-left").await);
        // At the edge, not in the middle.
        eventually!((1..20).contains(&right.cursor().0));

        // Straight back: comes out where it went in.
        left.move_mouse(-40, 0).await;
        eventually!(!left.controls(&right).await);
        eventually!(
            (4440..4478).contains(&left.cursor().0) && (left.cursor().1 - back_at).abs() <= 2
        );
        right.put_cursor(500, 500);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_motion_arrives_pixel_for_pixel() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    left.put_cursor(1919, 400);
    left.move_mouse(3, 0).await;
    assert!(left.controls(&right).await);
    let start = right.cursor();
    for _ in 0..100 {
        left.move_mouse(1, 0).await;
    }
    eventually!(right.cursor() == (start.0 + 100, start.1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keys_go_to_the_machine_with_the_cursor() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    let key = |down| {
        let (key, scan_code, extended) = ("A".to_string(), Some(0x1E), false);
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
    };
    let typed = |machine: &Machine| {
        let injected = machine.input.injected.lock().unwrap();
        injected.iter().filter(|event| event.is_keyboard()).count()
    };

    left.put_cursor(1919, 400);
    left.move_mouse(3, 0).await;
    // Both keyboards type where the cursor is.
    left.capture(key(true), None).await;
    left.capture(key(false), None).await;
    eventually!(typed(&right) == 2);
    assert!(!right.input.blocking.lock().unwrap().0);

    // The cursor goes home; now the right keyboard types on the left.
    left.move_mouse(-40, 0).await;
    eventually!(right.runtime.current_keyboard_target().await.is_some());
    right.capture(key(true), None).await;
    right.capture(key(false), None).await;
    eventually!(typed(&left) == 2);
    assert_eq!(typed(&right), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn folder_dragged_to_the_other_machine() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    let folder = left.dir.path().join("Photos");
    fs::create_dir_all(folder.join("2026")).unwrap();
    fs::write(folder.join("2026/a.jpg"), vec![1_u8; 300_000]).unwrap();
    let desktop = right.dir.path().join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    *right.shell.under_cursor.lock().unwrap() = Some(desktop.clone());

    left.put_cursor(1910, 400);
    left.capture(LEFT_DOWN, None).await;
    left.drag(&folder).await;
    left.move_mouse(20, 0).await;
    assert!(left.controls(&right).await);
    eventually!(right.input.badge.lock().unwrap().as_deref() == Some("Photos"));
    left.move_mouse(200, 50).await;
    left.capture(LEFT_UP, None).await;

    eventually!(left.last_transfer().await == Some(TransferStatus::Completed));
    assert_eq!(right.last_transfer().await, Some(TransferStatus::Completed));
    assert_eq!(
        fs::read(desktop.join("Photos/2026/a.jpg")).unwrap(),
        vec![1_u8; 300_000]
    );
    assert_eq!(fs::read_dir(&desktop).unwrap().count(), 1);
    assert_eq!(*right.input.badge.lock().unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_fetched_from_the_other_machine() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    let file = right.dir.path().join("notes.txt");
    fs::write(&file, b"from the right").unwrap();
    let desktop = left.dir.path().join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    *left.shell.under_cursor.lock().unwrap() = Some(desktop.clone());

    left.put_cursor(1919, 400);
    left.move_mouse(3, 0).await;
    left.capture(LEFT_DOWN, None).await;
    eventually!(right.input.injected.lock().unwrap().contains(&LEFT_DOWN));
    right.drag(&file).await;
    left.move_mouse(-60, 0).await;
    eventually!(!left.controls(&right).await);
    eventually!(left.input.badge.lock().unwrap().as_deref() == Some("notes.txt"));
    left.capture(LEFT_UP, None).await;

    eventually!(right.last_transfer().await == Some(TransferStatus::Completed));
    assert_eq!(
        fs::read(desktop.join("notes.txt")).unwrap(),
        b"from the right"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cursor_stays_responsive_and_cancel_works_during_a_big_transfer() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    let file = left.dir.path().join("video.mp4");
    fs::File::create(&file)
        .unwrap()
        .set_len(4 * 1024 * 1024 * 1024)
        .unwrap();
    let desktop = right.dir.path().join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    *right.shell.under_cursor.lock().unwrap() = Some(desktop.clone());

    left.put_cursor(1910, 400);
    left.capture(LEFT_DOWN, None).await;
    left.drag(&file).await;
    left.move_mouse(20, 0).await;
    left.capture(LEFT_UP, None).await;
    eventually!(right
        .runtime
        .transfer_activity()
        .await
        .first()
        .is_some_and(|transfer| transfer.transferred_bytes > 0));

    let mut slowest = Duration::ZERO;
    for _ in 0..20 {
        let target = right.cursor().0 + 7;
        let sent = Instant::now();
        left.move_mouse(7, 0).await;
        eventually!(right.cursor().0 == target);
        slowest = slowest.max(sent.elapsed());
    }
    assert!(slowest < Duration::from_millis(250), "{slowest:?}");

    let id = left.runtime.transfer_activity().await[0].id.clone();
    left.runtime.cancel_transfer(&id).await.unwrap();
    eventually!(right.last_transfer().await == Some(TransferStatus::Cancelled));
    eventually!(left.last_transfer().await == Some(TransferStatus::Cancelled));
    assert_eq!(fs::read_dir(&desktop).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_readable_crosses_the_network() {
    const SECRET: &str = "correct horse battery staple";
    let left = Machine::new("a-left", vec![TEST_SCREEN]);
    let right = Machine::new("b-right", vec![TEST_SCREEN]);
    let (port, heard) = listen_in(serve(&right).await).await;
    pair(&left, &right, port).await;
    link(&left, &right, port).await;

    // Clipboard: a text, and an image larger than many frames.
    let image = "A".repeat(3_000_000);
    for (item, fingerprint) in [
        (
            ClipItem::Text {
                text: SECRET.to_string(),
            },
            "text",
        ),
        (
            ClipItem::ImagePng {
                png_base64: image.clone(),
                width: 1,
                height: 1,
            },
            "image",
        ),
    ] {
        left.runtime
            .handle_local_clipboard_observed(ClipboardObserved {
                item,
                fingerprint: fingerprint.to_string(),
            })
            .await;
    }
    let mut received = Vec::new();
    eventually!({
        received.extend(right.clipboard.lock().unwrap().try_iter());
        received.len() == 2
    });
    assert!(received.iter().any(|command| matches!(
        command,
        ClipboardCommand::Apply { item: ClipItem::Text { text } } if text == SECRET
    )));
    assert!(received.iter().any(|command| matches!(
        command,
        ClipboardCommand::Apply { item: ClipItem::ImagePng { png_base64, .. } } if *png_base64 == image
    )));

    // A file, dragged over and dropped.
    let file = left.dir.path().join("private-name.txt");
    fs::write(&file, SECRET).unwrap();
    let desktop = right.dir.path().join("Desktop");
    fs::create_dir_all(&desktop).unwrap();
    *right.shell.under_cursor.lock().unwrap() = Some(desktop.clone());
    left.put_cursor(1910, 400);
    left.capture(LEFT_DOWN, None).await;
    left.drag(&file).await;
    left.move_mouse(20, 0).await;
    left.capture(LEFT_UP, None).await;
    eventually!(left.last_transfer().await == Some(TransferStatus::Completed));
    assert_eq!(
        fs::read(desktop.join("private-name.txt")).unwrap(),
        SECRET.as_bytes()
    );

    let heard = heard.lock().unwrap();
    assert!(heard.len() > image.len(), "the listener was in between");
    for private in [
        SECRET,
        "private-name",
        "AAAAAAAAAAAAAAAA",
        "mouse_move",
        "listen_port",
    ] {
        assert!(
            !heard
                .windows(private.len())
                .any(|part| part == private.as_bytes()),
            "{private} was readable"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stranger_with_a_known_device_id_cannot_connect() {
    let left = Machine::new("a-left", vec![TEST_SCREEN]);
    let right = Machine::new("b-right", vec![TEST_SCREEN]);
    let port = serve(&right).await;
    pair(&left, &right, port).await;

    // Same device id, but its key comes from pairing with someone else.
    let stranger = Machine::new("a-left", vec![TEST_SCREEN]);
    let other = Machine::new("b-right", vec![TEST_SCREEN]);
    pair(&stranger, &other, serve(&other).await).await;
    let plan = OutboundPlan {
        peer_id: "b-right".to_string(),
        address: "127.0.0.1".to_string(),
        port,
    };
    let result = crate::peer::connect_outbound(stranger.runtime.clone(), plan).await;
    assert!(result.is_err());
    assert!(!right.runtime.has_active_connection("a-left").await);

    link(&left, &right, port).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn huge_clipboard_items_do_not_cost_the_connection() {
    let [left, right] = connected(vec![TEST_SCREEN], vec![TEST_SCREEN]).await;
    let received = || {
        let clipboard = right.clipboard.lock().unwrap();
        match clipboard.try_recv() {
            Ok(ClipboardCommand::Apply {
                item: ClipItem::Text { text },
            }) => Some(text.len()),
            _ => None,
        }
    };
    let copy = |len: usize| ClipboardObserved {
        item: ClipItem::Text {
            text: "x".repeat(len),
        },
        fingerprint: String::new(),
    };

    // Several times what one websocket frame may hold.
    let large = 17 * 1024 * 1024;
    left.runtime
        .handle_local_clipboard_observed(copy(large))
        .await;
    eventually!(received() == Some(large));

    // Beyond our own limit it is skipped, and what follows still arrives.
    let too_large = crate::secure::MAX_MESSAGE_BYTES;
    left.runtime
        .handle_local_clipboard_observed(copy(too_large))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    left.runtime.handle_local_clipboard_observed(copy(5)).await;
    eventually!(received() == Some(5));
    assert!(left.runtime.has_active_connection("b-right").await);
}
