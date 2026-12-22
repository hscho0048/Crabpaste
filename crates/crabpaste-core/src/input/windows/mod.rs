mod display;
mod hooks;
mod inject;
mod keymap;
mod motion;
mod overlay;
mod process;
mod shield;

use super::{CapturedInput, InputModifiers, MousePosition};
use crate::types::{InputEvent, InputPlatformDebug};
use anyhow::{anyhow, Result};
use display::{input_desktop_name, screen_center_position};
use hooks::HookGuard;
use motion::{Motion, MotionTracker};
use process::set_precise_timers;
use shield::{create_input_shield_window, post_input_shield_update};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, LASTINPUTINFO, VK_HANGUL, VK_HANJA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageTime, GetMessageW, PeekMessageW, PostThreadMessageW,
    TranslateMessage, MSG, PM_NOREMOVE, WM_APP, WM_QUIT,
};

pub use display::{
    current_mouse_position, cursor_confined, is_default_input_desktop_active, monitors,
    set_mouse_position,
};
pub use inject::inject_event;
pub use overlay::show_drag_badge;
pub use process::prepare_process;

/// Thread message asking the capture thread to install its hooks again.
const WM_APP_REINSTALL_HOOKS: u32 = WM_APP + 2;
/// The user has been active this long without our hooks seeing anything.
const HOOK_SILENCE_MS: u32 = 2_000;
const HOOK_REINSTALL_INTERVAL_MS: u32 = 10_000;
const WHEEL_DEDUP_WINDOW_MS: u32 = 80;
/// `dwExtraInfo` stamped on every SendInput Crabpaste makes. Those events
/// were already routed, so the hooks let them through even while blocking.
pub(super) const CRABPASTE_INJECTION_TAG: usize = 0x4352_4142;

pub(super) static CAPTURE: OnceLock<CaptureState> = OnceLock::new();

#[derive(Debug, Clone, Copy)]
struct WheelMarker {
    time_ms: u32,
    delta_x: i32,
    delta_y: i32,
}

pub(super) struct CaptureState {
    tx: Mutex<Option<UnboundedSender<CapturedInput>>>,
    block_keyboard: AtomicBool,
    block_mouse: AtomicBool,
    capture_thread_running: AtomicBool,
    pub(super) ctrl_down: AtomicBool,
    pub(super) alt_down: AtomicBool,
    pub(super) shift_down: AtomicBool,
    pub(super) win_down: AtomicBool,
    input_shield_hwnd: AtomicPtr<c_void>,
    pub(super) input_shield_visible: AtomicBool,
    last_hook_wheel: Mutex<Option<WheelMarker>>,
    motion: Mutex<MotionTracker>,
    /// Where the cursor was when it left for another machine; `Some` exactly
    /// while the mouse is blocked here.
    parked_from: Mutex<Option<MousePosition>>,
    capture_thread_id: AtomicU32,
    last_hook_tick: AtomicU32,
    last_reinstall_tick: AtomicU32,
    key_latch: Mutex<[Option<bool>; 256]>,
}

impl CaptureState {
    fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            block_keyboard: AtomicBool::new(false),
            block_mouse: AtomicBool::new(false),
            capture_thread_running: AtomicBool::new(false),
            ctrl_down: AtomicBool::new(false),
            alt_down: AtomicBool::new(false),
            shift_down: AtomicBool::new(false),
            win_down: AtomicBool::new(false),
            input_shield_hwnd: AtomicPtr::new(std::ptr::null_mut()),
            input_shield_visible: AtomicBool::new(false),
            last_hook_wheel: Mutex::new(None),
            motion: Mutex::new(MotionTracker::default()),
            parked_from: Mutex::new(None),
            capture_thread_id: AtomicU32::new(0),
            last_hook_tick: AtomicU32::new(0),
            last_reinstall_tick: AtomicU32::new(0),
            key_latch: Mutex::new([None; 256]),
        }
    }

    fn modifiers(&self) -> InputModifiers {
        InputModifiers {
            ctrl: self.ctrl_down.load(Ordering::Relaxed),
            alt: self.alt_down.load(Ordering::Relaxed),
            shift: self.shift_down.load(Ordering::Relaxed),
            win: self.win_down.load(Ordering::Relaxed),
        }
    }

    pub(super) fn send(&self, event: InputEvent, mouse_position: Option<MousePosition>) {
        let swallowed = if event.is_keyboard() {
            self.should_block_keyboard()
        } else {
            self.should_block_mouse()
        };
        self.send_with(event, mouse_position, swallowed);
    }

    pub(super) fn send_with(
        &self,
        event: InputEvent,
        mouse_position: Option<MousePosition>,
        swallowed: bool,
    ) {
        if let Some(tx) = self.tx.lock().ok().and_then(|guard| guard.clone()) {
            let _ = tx.send(CapturedInput {
                event,
                mouse_position,
                modifiers: self.modifiers(),
                swallowed,
            });
        }
    }

    pub(super) fn latch_key(&self, vk: u32, is_down: bool) -> bool {
        if matches!(vk as u16, VK_HANGUL | VK_HANJA) {
            return self.should_block_keyboard();
        }
        let block = self.should_block_keyboard() && is_down;
        let Ok(mut latch) = self.key_latch.lock() else {
            return block;
        };
        let slot = &mut latch[(vk & 0xFF) as usize];
        let decision = slot.unwrap_or(block);
        *slot = is_down.then_some(decision);
        decision
    }

    pub(super) fn should_block_keyboard(&self) -> bool {
        self.block_keyboard.load(Ordering::Relaxed)
    }

    pub(super) fn should_block_mouse(&self) -> bool {
        self.block_mouse.load(Ordering::Acquire)
    }

    fn motion_to(&self, reported: MousePosition) -> Motion {
        let cursor = current_mouse_position().unwrap_or(reported);
        self.motion
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .motion(reported, cursor, Instant::now())
    }

    pub(super) fn note_cursor_jump(&self, from: Option<MousePosition>) {
        if let Some(from) = from {
            self.motion
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .note_jump(from, Instant::now());
        }
    }

    pub(super) fn note_hook_alive(&self) {
        self.last_hook_tick
            .store(unsafe { GetTickCount() }, Ordering::Relaxed);
    }

    /// Hides the local cursor in the middle of the primary display while the
    /// mouse drives another machine, away from hot corners and auto-hiding
    /// taskbars, and puts it back afterwards.
    fn park_or_restore_cursor(&self, blocked: bool) {
        let mut parked_from = self
            .parked_from
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if blocked == parked_from.is_some() {
            return;
        }
        set_precise_timers(blocked);
        if blocked {
            let Some(center) = screen_center_position() else {
                return;
            };
            *parked_from = Some(current_mouse_position().unwrap_or(center));
            let _ = set_mouse_position(center);
        } else if let Some(position) = parked_from.take() {
            let _ = set_mouse_position(position);
        }
    }

    fn forget_modifiers(&self) {
        for modifier in [
            &self.ctrl_down,
            &self.alt_down,
            &self.shift_down,
            &self.win_down,
        ] {
            modifier.store(false, Ordering::Relaxed);
        }
    }

    fn set_input_shield_window(&self, hwnd: Option<HWND>) {
        self.input_shield_hwnd
            .store(hwnd.unwrap_or(std::ptr::null_mut()), Ordering::Release);
    }

    fn update_input_shield(&self) {
        let hwnd = self.input_shield_hwnd.load(Ordering::Acquire);
        post_input_shield_update(hwnd);
    }

    pub(super) fn record_hook_wheel(&self, delta_x: i32, delta_y: i32, time_ms: u32) {
        if let Ok(mut guard) = self.last_hook_wheel.lock() {
            *guard = Some(WheelMarker {
                time_ms,
                delta_x,
                delta_y,
            });
        }
    }

    pub(super) fn should_skip_duplicate_wheel(&self, delta_x: i32, delta_y: i32) -> bool {
        let now = unsafe { GetMessageTime() } as u32;
        let Ok(mut guard) = self.last_hook_wheel.lock() else {
            return false;
        };

        let duplicate = guard.is_some_and(|marker| {
            marker.delta_x == delta_x
                && marker.delta_y == delta_y
                && now.wrapping_sub(marker.time_ms) <= WHEEL_DEDUP_WINDOW_MS
        });
        if duplicate {
            *guard = None;
        }
        duplicate
    }
}

pub struct InputCaptureHandle {
    shutdown_tx: mpsc::Sender<()>,
    thread_id: u32,
    thread: Option<thread::JoinHandle<()>>,
}

impl InputCaptureHandle {
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
}

impl Drop for InputCaptureHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(());
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub fn start_capture(tx: UnboundedSender<CapturedInput>) -> Result<InputCaptureHandle> {
    let state = CAPTURE.get_or_init(CaptureState::new);
    *state
        .tx
        .lock()
        .map_err(|_| anyhow!("input capture state is poisoned"))? = Some(tx);

    let (shutdown_tx, shutdown_rx) = mpsc::channel::<()>();
    let (thread_id_tx, thread_id_rx) = mpsc::channel::<Result<u32>>();

    let thread = thread::Builder::new()
        .name("crabpaste-input-capture".to_string())
        .spawn(move || {
            let state = CAPTURE.get_or_init(CaptureState::new);
            state.capture_thread_running.store(true, Ordering::Relaxed);
            let thread_id = unsafe {
                // Every mouse event on this machine waits for the hook.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                GetCurrentThreadId()
            };

            let shield_guard = match create_input_shield_window() {
                Ok(guard) => {
                    state.set_input_shield_window(Some(guard.0));
                    state.update_input_shield();
                    Some(guard)
                }
                Err(err) => {
                    tracing::warn!("touchpad input shield is unavailable: {err:#}");
                    None
                }
            };

            let mut keyboard_hook = HookGuard::install_keyboard();
            let mut mouse_hook = HookGuard::install_mouse();

            if keyboard_hook.is_none() || mouse_hook.is_none() {
                state.set_input_shield_window(None);
                state.input_shield_visible.store(false, Ordering::Relaxed);
                drop(keyboard_hook);
                drop(mouse_hook);
                drop(shield_guard);
                let _ = thread_id_tx.send(Err(anyhow!("failed to install Windows input hooks")));
                state.capture_thread_running.store(false, Ordering::Relaxed);
                return;
            }

            let mut message = MSG::default();
            // Ensure the Win32 message queue exists before exposing thread_id
            // so Drop::PostThreadMessageW(WM_QUIT) cannot race queue creation.
            unsafe {
                let _ = PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            }
            state.note_hook_alive();
            state.capture_thread_id.store(thread_id, Ordering::Release);
            let _ = thread_id_tx.send(Ok(thread_id));
            loop {
                if shutdown_rx.try_recv().is_ok() {
                    break;
                }

                let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
                if result <= 0 {
                    break;
                }
                if message.hwnd.is_null() && message.message == WM_APP_REINSTALL_HOOKS {
                    drop(keyboard_hook.take());
                    drop(mouse_hook.take());
                    keyboard_hook = HookGuard::install_keyboard();
                    mouse_hook = HookGuard::install_mouse();
                    if keyboard_hook.is_none() || mouse_hook.is_none() {
                        // Ending the thread makes the watchdog start over.
                        break;
                    }
                    continue;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }

            state.capture_thread_id.store(0, Ordering::Release);
            state.set_input_shield_window(None);
            state.input_shield_visible.store(false, Ordering::Relaxed);
            drop(keyboard_hook);
            drop(mouse_hook);
            drop(shield_guard);
            state.capture_thread_running.store(false, Ordering::Relaxed);
            state.block_keyboard.store(false, Ordering::Relaxed);
            state.block_mouse.store(false, Ordering::Release);
            state.park_or_restore_cursor(false);
        })
        .map_err(|err| anyhow!("failed to spawn input capture thread: {err}"))?;

    let thread_id = thread_id_rx
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| anyhow!("timed out while starting Windows input hooks"))??;

    Ok(InputCaptureHandle {
        shutdown_tx,
        thread_id,
        thread: Some(thread),
    })
}

pub fn set_remote_control_enabled(enabled: bool) {
    if !enabled {
        let state = CAPTURE.get_or_init(CaptureState::new);
        if let Ok(mut latch) = state.key_latch.lock() {
            *latch = [None; 256];
        }
        // Releases that happened on a lock screen never reached the hooks.
        state.forget_modifiers();
    }
    set_input_blocking(enabled, enabled);
}

pub fn set_input_blocking(keyboard: bool, mouse: bool) {
    let state = CAPTURE.get_or_init(CaptureState::new);
    state.block_keyboard.store(keyboard, Ordering::Relaxed);
    state.block_mouse.store(mouse, Ordering::Release);
    state.update_input_shield();
    state.park_or_restore_cursor(mouse);
}

/// Windows silently removes a low-level hook that once answered too slowly.
/// Call about once a second: when the user is active but the hooks are not
/// being called, they are installed again.
pub fn repair_silent_hooks() -> bool {
    let state = CAPTURE.get_or_init(CaptureState::new);
    let thread_id = state.capture_thread_id.load(Ordering::Acquire);
    let mut last_input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if thread_id == 0 || unsafe { GetLastInputInfo(&mut last_input) } == 0 {
        return false;
    }
    let now = unsafe { GetTickCount() };
    let silence = last_input
        .dwTime
        .wrapping_sub(state.last_hook_tick.load(Ordering::Relaxed)) as i32;
    let since_reinstall = now.wrapping_sub(state.last_reinstall_tick.load(Ordering::Relaxed));
    if silence < HOOK_SILENCE_MS as i32 || since_reinstall < HOOK_REINSTALL_INTERVAL_MS {
        return false;
    }
    state.last_reinstall_tick.store(now, Ordering::Relaxed);
    unsafe { PostThreadMessageW(thread_id, WM_APP_REINSTALL_HOOKS, 0, 0) != 0 }
}

pub fn debug_snapshot() -> InputPlatformDebug {
    let state = CAPTURE.get_or_init(CaptureState::new);
    let input_desktop_name = input_desktop_name();
    InputPlatformDebug {
        capture_thread_running: state.capture_thread_running.load(Ordering::Relaxed),
        block_keyboard: state.block_keyboard.load(Ordering::Relaxed),
        block_mouse: state.block_mouse.load(Ordering::Relaxed),
        input_shield_visible: state.input_shield_visible.load(Ordering::Relaxed),
        ctrl_down: state.ctrl_down.load(Ordering::Relaxed),
        alt_down: state.alt_down.load(Ordering::Relaxed),
        shift_down: state.shift_down.load(Ordering::Relaxed),
        win_down: state.win_down.load(Ordering::Relaxed),
        input_desktop_is_default: input_desktop_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("Default")),
        input_desktop_name,
        current_mouse_position: current_mouse_position(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangul_press_without_release_does_not_pin_later_presses() {
        let state = CaptureState::new();
        // Pressed while typing locally; the key never reports KeyUp.
        assert!(!state.latch_key(VK_HANGUL as u32, true));
        // Now controlling a peer: the next press must be swallowed.
        state.block_keyboard.store(true, Ordering::Relaxed);
        assert!(state.latch_key(VK_HANGUL as u32, true));
        // Ordinary keys still keep their press decision for the release.
        assert!(state.latch_key(0x41, true));
        state.block_keyboard.store(false, Ordering::Relaxed);
        assert!(state.latch_key(0x41, false));
    }

    #[test]
    fn keymap_roundtrips_shift_and_function_keys() {
        assert_eq!(
            keymap::key_name_from_vk(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT as u32
            )
            .as_deref(),
            Some("Shift")
        );
        assert_eq!(
            keymap::vk_from_key_name("F12"),
            Some(windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F12)
        );
        assert_eq!(keymap::key_name_from_vk(0x41).as_deref(), Some("A"));
        assert_eq!(keymap::vk_from_key_name("a"), Some(0x41));
    }
}
