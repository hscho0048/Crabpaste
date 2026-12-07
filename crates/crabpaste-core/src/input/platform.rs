use super::{CapturedInput, InputModifiers, MousePosition, ScreenBounds, ScreenSize};
use crate::types::{InputDebugMousePosition, InputEvent, InputPlatformDebug, MouseButton};
use anyhow::{anyhow, Result};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use windows_sys::Win32::Foundation::{GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC_EX,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12,
    VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LEFT, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageTime, GetMessageW, GetSystemMetrics, PostThreadMessageW, RegisterClassW,
    SetCursorPos, SetLayeredWindowAttributes, SetWindowPos, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, HWND_MESSAGE, HWND_TOPMOST, KBDLLHOOKSTRUCT, LWA_ALPHA,
    MA_NOACTIVATEANDEAT, MSG, MSLLHOOKSTRUCT, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, SW_SHOWNOACTIVATE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_GESTURE, WM_GESTURENOTIFY,
    WM_INPUT, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_POINTERHWHEEL,
    WM_POINTERWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const LLKHF_EXTENDED: u32 = 0x01;
const LLKHF_INJECTED: u32 = 0x10;
const LLMHF_INJECTED: u32 = 0x01;
const VK_LCONTROL_CODE: u16 = 0xA2;
const VK_RCONTROL_CODE: u16 = 0xA3;
const VK_RSHIFT_CODE: u16 = 0xA1;
const VK_RMENU_CODE: u16 = 0xA5;
const VK_RWIN_CODE: u16 = 0x5C;
const VK_SNAPSHOT_CODE: u16 = 0x2C;
const VK_HANGUL_CODE: u16 = 0x15;
const VK_HANJA_CODE: u16 = 0x19;
const RAW_MOUSE_USAGE_PAGE: u16 = 0x01;
const RAW_MOUSE_USAGE: u16 = 0x02;
const RAW_KEYBOARD_USAGE_PAGE: u16 = 0x01;
const RAW_KEYBOARD_USAGE: u16 = 0x06;
// Hook movement works for regular mice and precision touchpads. While blocked, keep the
// local cursor near the crossed edge so movement can continue without a visible center warp.
const USE_RAW_MOUSE_MOVE: bool = false;
const USE_RAW_KEYBOARD_CAPTURE: bool = false;
const BLOCKED_POINTER_EDGE_MARGIN: i32 = 64;
const SUPPRESSED_MOUSE_MOVE_TOLERANCE_PX: i32 = 2;
const RI_KEY_BREAK: u16 = 0x0001;
const RI_KEY_E0: u16 = 0x0002;
const XBUTTON1_DATA: u32 = 0x0001;
const XBUTTON2_DATA: u32 = 0x0002;
const WHEEL_DEDUP_WINDOW_MS: u32 = 80;
/// `dwExtraInfo` stamped on every SendInput Crabpaste makes. Those events
/// were already routed, so the hooks let them through even while blocking.
const CRABPASTE_INJECTION_TAG: usize = 0x4352_4142;
const SCAN_RSHIFT: u16 = 0x36;
const SCAN_RWIN: u16 = 0x5C;

static CAPTURE: OnceLock<CaptureState> = OnceLock::new();

#[derive(Debug, Clone, Copy)]
struct WheelMarker {
    time_ms: u32,
    delta_x: i32,
    delta_y: i32,
}

struct CaptureState {
    tx: Mutex<Option<UnboundedSender<CapturedInput>>>,
    block_keyboard: AtomicBool,
    block_mouse: AtomicBool,
    capture_thread_running: AtomicBool,
    ctrl_down: AtomicBool,
    alt_down: AtomicBool,
    shift_down: AtomicBool,
    win_down: AtomicBool,
    raw_mouse_available: AtomicBool,
    raw_keyboard_available: AtomicBool,
    input_shield_hwnd: AtomicPtr<c_void>,
    input_shield_visible: AtomicBool,
    last_hook_wheel: Mutex<Option<WheelMarker>>,
    last_mouse_position: Mutex<Option<MousePosition>>,
    suppressed_mouse_move: Mutex<Option<MousePosition>>,
    /// Per virtual key: the block decision taken at its KeyDown while it is
    /// held. Cleared when remote control is switched off (desktop switch,
    /// recovery), where the hook may have missed KeyUps; peers already got
    /// their releases from `release_held_*` on that path.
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
            raw_mouse_available: AtomicBool::new(false),
            raw_keyboard_available: AtomicBool::new(false),
            input_shield_hwnd: AtomicPtr::new(std::ptr::null_mut()),
            input_shield_visible: AtomicBool::new(false),
            last_hook_wheel: Mutex::new(None),
            last_mouse_position: Mutex::new(None),
            suppressed_mouse_move: Mutex::new(None),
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

    fn send(&self, event: InputEvent, mouse_position: Option<MousePosition>) {
        let swallowed = if event.is_keyboard() {
            self.should_block_keyboard()
        } else {
            self.should_block_mouse()
        };
        self.send_with(event, mouse_position, swallowed);
    }

    fn send_with(&self, event: InputEvent, mouse_position: Option<MousePosition>, swallowed: bool) {
        if let Some(tx) = self.tx.lock().ok().and_then(|guard| guard.clone()) {
            let _ = tx.send(CapturedInput {
                event,
                mouse_position,
                modifiers: self.modifiers(),
                swallowed,
            });
        }
    }

    /// Decides once per key press whether the local OS sees it: KeyDown
    /// latches the current blocking flag, repeats reuse it, KeyUp reuses and
    /// clears it. A KeyUp with no latch (press not seen by the hook, so the
    /// OS saw it) always passes, or that key would stay down locally.
    fn latch_key(&self, vk: u32, is_down: bool) -> bool {
        if matches!(vk as u16, VK_HANGUL_CODE | VK_HANJA_CODE) {
            // Han/Eng and Hanja keys often send KeyDown with no KeyUp, so a
            // latch would never clear and pin every later press to the first
            // press's decision. They never auto-repeat: decide each event.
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

    fn should_block_keyboard(&self) -> bool {
        self.block_keyboard.load(Ordering::Relaxed)
    }

    fn should_block_mouse(&self) -> bool {
        self.block_mouse.load(Ordering::Relaxed)
    }

    fn raw_mouse_available(&self) -> bool {
        self.raw_mouse_available.load(Ordering::Relaxed)
    }

    fn set_raw_mouse_available(&self, available: bool) {
        self.raw_mouse_available.store(available, Ordering::Relaxed);
    }

    fn set_raw_keyboard_available(&self, available: bool) {
        self.raw_keyboard_available
            .store(available, Ordering::Relaxed);
    }

    fn set_mouse_reference(&self, position: Option<MousePosition>) {
        if let Ok(mut guard) = self.last_mouse_position.lock() {
            *guard = position;
        }
    }

    fn mouse_reference(&self) -> Option<MousePosition> {
        self.last_mouse_position
            .lock()
            .ok()
            .and_then(|guard| *guard)
    }

    fn park_mouse_reference_near_edge(&self) {
        if let Some(position) = current_mouse_position()
            .and_then(parked_blocked_pointer_position)
            .or_else(screen_center_position)
        {
            self.set_mouse_reference(Some(position));
            self.suppress_next_mouse_move_to(position);
            unsafe {
                let _ = SetCursorPos(position.x, position.y);
            }
        }
    }

    fn suppress_next_mouse_move_to(&self, position: MousePosition) {
        if let Ok(mut guard) = self.suppressed_mouse_move.lock() {
            *guard = Some(position);
        }
    }

    fn take_suppressed_mouse_move(&self, position: MousePosition) -> bool {
        let Ok(mut guard) = self.suppressed_mouse_move.lock() else {
            return false;
        };
        let Some(target) = *guard else {
            return false;
        };

        *guard = None;
        (position.x - target.x).abs() <= SUPPRESSED_MOUSE_MOVE_TOLERANCE_PX
            && (position.y - target.y).abs() <= SUPPRESSED_MOUSE_MOVE_TOLERANCE_PX
    }

    fn set_input_shield_window(&self, hwnd: Option<HWND>) {
        self.input_shield_hwnd
            .store(hwnd.unwrap_or(std::ptr::null_mut()), Ordering::Relaxed);
    }

    fn update_input_shield(&self, visible: bool) {
        let hwnd = self.input_shield_hwnd.load(Ordering::Relaxed);
        if hwnd.is_null() {
            return;
        }

        if visible {
            if let Some((x, y, width, height)) = virtual_screen_rect() {
                unsafe {
                    let _ = SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        } else if self.input_shield_visible.swap(false, Ordering::Relaxed) {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        } else {
            return;
        }

        self.input_shield_visible.store(visible, Ordering::Relaxed);
    }

    fn record_hook_wheel(&self, delta_x: i32, delta_y: i32, time_ms: u32) {
        if let Ok(mut guard) = self.last_hook_wheel.lock() {
            *guard = Some(WheelMarker {
                time_ms,
                delta_x,
                delta_y,
            });
        }
    }

    fn should_skip_duplicate_wheel(&self, delta_x: i32, delta_y: i32) -> bool {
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
            let thread_id = unsafe { GetCurrentThreadId() };
            let raw_input_window = match create_raw_input_window() {
                Ok(hwnd) => {
                    let state = CAPTURE.get_or_init(CaptureState::new);
                    state.set_raw_mouse_available(true);
                    state.set_raw_keyboard_available(USE_RAW_KEYBOARD_CAPTURE);
                    Some(hwnd)
                }
                Err(err) => {
                    let state = CAPTURE.get_or_init(CaptureState::new);
                    state.set_raw_mouse_available(false);
                    state.set_raw_keyboard_available(false);
                    tracing::warn!(
                        "Raw Input capture is unavailable, using hook fallback: {err:#}"
                    );
                    None
                }
            };
            let input_shield_window = match create_input_shield_window() {
                Ok(hwnd) => {
                    let state = CAPTURE.get_or_init(CaptureState::new);
                    state.set_input_shield_window(Some(hwnd));
                    state.update_input_shield(state.should_block_mouse());
                    Some(hwnd)
                }
                Err(err) => {
                    tracing::warn!("touchpad input shield is unavailable: {err:#}");
                    None
                }
            };
            let keyboard_hook = unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), std::ptr::null_mut(), 0)
            };
            let mouse_hook = unsafe {
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), std::ptr::null_mut(), 0)
            };

            if keyboard_hook.is_null() || mouse_hook.is_null() {
                if !keyboard_hook.is_null() {
                    unsafe {
                        let _ = UnhookWindowsHookEx(keyboard_hook);
                    }
                }
                if !mouse_hook.is_null() {
                    unsafe {
                        let _ = UnhookWindowsHookEx(mouse_hook);
                    }
                }
                if let Some(hwnd) = raw_input_window {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                if let Some(hwnd) = input_shield_window {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    CAPTURE
                        .get_or_init(CaptureState::new)
                        .set_input_shield_window(None);
                }
                let _ = thread_id_tx.send(Err(anyhow!("failed to install Windows input hooks")));
                CAPTURE
                    .get_or_init(CaptureState::new)
                    .capture_thread_running
                    .store(false, Ordering::Relaxed);
                return;
            }

            let _ = thread_id_tx.send(Ok(thread_id));
            let mut message = MSG::default();
            loop {
                if shutdown_rx.try_recv().is_ok() {
                    break;
                }

                let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
                if result <= 0 {
                    break;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }

            unsafe {
                let _ = UnhookWindowsHookEx(keyboard_hook);
                let _ = UnhookWindowsHookEx(mouse_hook);
                if let Some(hwnd) = raw_input_window {
                    let _ = DestroyWindow(hwnd);
                }
                if let Some(hwnd) = input_shield_window {
                    let _ = DestroyWindow(hwnd);
                }
                CAPTURE
                    .get_or_init(CaptureState::new)
                    .set_input_shield_window(None);
            }
            let state = CAPTURE.get_or_init(CaptureState::new);
            state.capture_thread_running.store(false, Ordering::Relaxed);
            state.block_keyboard.store(false, Ordering::Relaxed);
            state.block_mouse.store(false, Ordering::Relaxed);
            state.set_mouse_reference(None);
            state.update_input_shield(false);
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

fn create_raw_input_window() -> Result<HWND> {
    let class_name = wide_null("CrabpasteRawInputWindow");
    let window_name = wide_null("");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(raw_input_wnd_proc),
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };

    unsafe {
        let _ = RegisterClassW(&window_class);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(anyhow!("failed to create Raw Input message window"));
    }

    let devices = [
        RAWINPUTDEVICE {
            usUsagePage: RAW_MOUSE_USAGE_PAGE,
            usUsage: RAW_MOUSE_USAGE,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
        RAWINPUTDEVICE {
            usUsagePage: RAW_KEYBOARD_USAGE_PAGE,
            usUsage: RAW_KEYBOARD_USAGE,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        },
    ];
    let registered = unsafe {
        RegisterRawInputDevices(
            devices.as_ptr(),
            devices.len() as u32,
            size_of::<RAWINPUTDEVICE>() as u32,
        )
    };
    if registered == 0 {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return Err(anyhow!("failed to register Raw Input mouse device"));
    }

    Ok(hwnd)
}

fn create_input_shield_window() -> Result<HWND> {
    let class_name = wide_null("CrabpasteInputShieldWindow");
    let window_name = wide_null("");
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(input_shield_wnd_proc),
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };

    unsafe {
        let _ = RegisterClassW(&window_class);
    }

    let (x, y, width, height) = virtual_screen_rect().unwrap_or((0, 0, 1, 1));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            window_name.as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err(anyhow!("failed to create touchpad input shield window"));
    }

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    Ok(hwnd)
}

unsafe extern "system" fn raw_input_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_INPUT {
        handle_raw_input(lparam);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn input_shield_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = CAPTURE.get_or_init(CaptureState::new);
    if !state.should_block_mouse() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_MOUSEWHEEL | WM_POINTERWHEEL => {
            let delta_y = wheel_delta_from_wparam(wparam);
            send_shield_wheel(state, 0, delta_y);
            0
        }
        WM_MOUSEHWHEEL | WM_POINTERHWHEEL => {
            let delta_x = wheel_delta_from_wparam(wparam);
            send_shield_wheel(state, delta_x, 0);
            0
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP | WM_GESTURE
        | WM_GESTURENOTIFY => 0,
        WM_MOUSEACTIVATE => MA_NOACTIVATEANDEAT as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn handle_raw_input(lparam: LPARAM) {
    let state = CAPTURE.get_or_init(CaptureState::new);

    let mut data_size = 0_u32;
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let size_result = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            std::ptr::null_mut(),
            &mut data_size,
            header_size,
        )
    };
    if size_result == u32::MAX || data_size < size_of::<RAWINPUT>() as u32 {
        return;
    }

    let mut buffer = vec![0_u8; data_size as usize];
    let read = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            buffer.as_mut_ptr().cast(),
            &mut data_size,
            header_size,
        )
    };
    if read == u32::MAX || read != data_size {
        return;
    }

    let raw = unsafe { &*(buffer.as_ptr() as *const RAWINPUT) };
    match raw.header.dwType {
        RIM_TYPEMOUSE if USE_RAW_MOUSE_MOVE && state.should_block_mouse() => {
            let mouse = unsafe { raw.data.mouse };
            if mouse.usFlags & MOUSE_MOVE_ABSOLUTE != 0 {
                return;
            }

            let dx = mouse.lLastX;
            let dy = mouse.lLastY;
            if dx != 0 || dy != 0 {
                state.send(InputEvent::MouseMove { dx, dy }, None);
            }
        }
        RIM_TYPEKEYBOARD if USE_RAW_KEYBOARD_CAPTURE && state.should_block_keyboard() => {
            let keyboard = unsafe { raw.data.keyboard };
            let vk = keyboard.VKey as u32;
            if vk == 0 || vk == 0xFF {
                return;
            }

            let is_up = keyboard.Flags & RI_KEY_BREAK != 0;
            let key = key_name_from_vk(vk).unwrap_or_else(|| format!("VK{vk:02X}"));
            let scan_code = if keyboard.MakeCode == 0 {
                None
            } else {
                Some(keyboard.MakeCode)
            };
            let extended = keyboard.Flags & RI_KEY_E0 != 0;
            update_modifier_state(state, vk, !is_up);
            let event = if is_up {
                InputEvent::KeyUp {
                    key,
                    scan_code,
                    extended,
                }
            } else {
                InputEvent::KeyDown {
                    key,
                    scan_code,
                    extended,
                }
            };
            state.send(event, None);
        }
        _ => {}
    }
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn virtual_screen_rect() -> Option<(i32, i32, i32, i32)> {
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width > 0 && height > 0 {
        Some((x, y, width, height))
    } else {
        primary_screen_size().map(|size| (0, 0, size.width, size.height))
    }
}

fn parked_blocked_pointer_position(position: MousePosition) -> Option<MousePosition> {
    let (left, top, width, height) = virtual_screen_rect()?;
    let right = left + width - 1;
    let bottom = top + height - 1;
    let x_margin = BLOCKED_POINTER_EDGE_MARGIN.min((width - 1).max(0) / 2);
    let y_margin = BLOCKED_POINTER_EDGE_MARGIN.min((height - 1).max(0) / 2);

    let x = position.x.clamp(left, right);
    let y = position.y.clamp(top, bottom);
    let distance_left = (x - left).abs();
    let distance_right = (right - x).abs();
    let distance_top = (y - top).abs();
    let distance_bottom = (bottom - y).abs();
    let closest = distance_left
        .min(distance_right)
        .min(distance_top)
        .min(distance_bottom);

    let mut parked = MousePosition { x, y };
    if closest == distance_left {
        parked.x = left + x_margin;
    } else if closest == distance_right {
        parked.x = right - x_margin;
    } else if closest == distance_top {
        parked.y = top + y_margin;
    } else {
        parked.y = bottom - y_margin;
    }
    Some(parked)
}

fn wheel_delta_from_wparam(wparam: WPARAM) -> i32 {
    (((wparam >> 16) & 0xffff) as u16 as i16) as i32
}

fn send_shield_wheel(state: &CaptureState, delta_x: i32, delta_y: i32) {
    if delta_x == 0 && delta_y == 0 {
        return;
    }
    if state.should_skip_duplicate_wheel(delta_x, delta_y) {
        return;
    }

    state.send(
        InputEvent::MouseWheel { delta_x, delta_y },
        current_mouse_position(),
    );
}

pub fn set_remote_control_enabled(enabled: bool) {
    if !enabled {
        if let Ok(mut latch) = CAPTURE.get_or_init(CaptureState::new).key_latch.lock() {
            *latch = [None; 256];
        }
    }
    set_input_blocking(enabled, enabled);
}

pub fn set_input_blocking(keyboard: bool, mouse: bool) {
    let state = CAPTURE.get_or_init(CaptureState::new);
    state.block_keyboard.store(keyboard, Ordering::Relaxed);
    state.block_mouse.store(mouse, Ordering::Relaxed);
    state.update_input_shield(mouse);
    if mouse && (!state.raw_mouse_available() || !USE_RAW_MOUSE_MOVE) {
        state.park_mouse_reference_near_edge();
    } else {
        state.set_mouse_reference(None);
    }
}

pub fn is_default_input_desktop_active() -> bool {
    input_desktop_name()
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case("Default"))
}

pub fn debug_snapshot() -> InputPlatformDebug {
    let state = CAPTURE.get_or_init(CaptureState::new);
    let input_desktop_name = input_desktop_name();
    InputPlatformDebug {
        capture_thread_running: state.capture_thread_running.load(Ordering::Relaxed),
        block_keyboard: state.block_keyboard.load(Ordering::Relaxed),
        block_mouse: state.block_mouse.load(Ordering::Relaxed),
        raw_mouse_available: state.raw_mouse_available.load(Ordering::Relaxed),
        raw_keyboard_available: state.raw_keyboard_available.load(Ordering::Relaxed),
        input_shield_visible: state.input_shield_visible.load(Ordering::Relaxed),
        ctrl_down: state.ctrl_down.load(Ordering::Relaxed),
        alt_down: state.alt_down.load(Ordering::Relaxed),
        shift_down: state.shift_down.load(Ordering::Relaxed),
        win_down: state.win_down.load(Ordering::Relaxed),
        input_desktop_is_default: input_desktop_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("Default")),
        input_desktop_name,
        current_mouse_position: current_mouse_position().map(|position| InputDebugMousePosition {
            x: position.x,
            y: position.y,
        }),
    }
}

fn input_desktop_name() -> Option<String> {
    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desktop.is_null() {
        return None;
    }

    let mut needed = 0;
    unsafe {
        let _ = GetUserObjectInformationW(
            desktop as HANDLE,
            UOI_NAME,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed == 0 {
        unsafe {
            let _ = CloseDesktop(desktop);
        }
        return None;
    }

    let mut buffer = vec![0u16; needed.div_ceil(2) as usize];
    let ok = unsafe {
        GetUserObjectInformationW(
            desktop as HANDLE,
            UOI_NAME,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    unsafe {
        let _ = CloseDesktop(desktop);
    }
    if ok == 0 {
        return None;
    }

    let len = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

pub fn primary_screen_size() -> Option<ScreenSize> {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if width > 0 && height > 0 {
        Some(ScreenSize { width, height })
    } else {
        None
    }
}

pub fn screen_bounds() -> Option<ScreenBounds> {
    virtual_screen_rect().map(|(x, y, width, height)| ScreenBounds {
        x,
        y,
        width,
        height,
    })
}

pub fn current_mouse_position() -> Option<MousePosition> {
    let mut point = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut point) } == 0 {
        None
    } else {
        Some(MousePosition {
            x: point.x,
            y: point.y,
        })
    }
}

pub fn set_mouse_position(position: MousePosition) -> bool {
    CAPTURE
        .get_or_init(CaptureState::new)
        .suppress_next_mouse_move_to(position);
    unsafe { SetCursorPos(position.x, position.y) != 0 }
}

pub fn inject_event(event: &InputEvent) -> Result<()> {
    match event {
        InputEvent::KeyDown {
            key,
            scan_code,
            extended,
        } => send_key(key, *scan_code, *extended, false),
        InputEvent::KeyUp {
            key,
            scan_code,
            extended,
        } => send_key(key, *scan_code, *extended, true),
        InputEvent::MouseMove { dx, dy } => {
            send_mouse(*dx, *dy, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE)
        }
        InputEvent::MouseButtonDown { button } => send_mouse_button(button, false),
        InputEvent::MouseButtonUp { button } => send_mouse_button(button, true),
        InputEvent::MouseWheel { delta_x, delta_y } => {
            if *delta_y != 0 {
                send_mouse(0, 0, *delta_y, MOUSEEVENTF_WHEEL)?;
            }
            if *delta_x != 0 {
                send_mouse(0, 0, *delta_x, MOUSEEVENTF_HWHEEL)?;
            }
            Ok(())
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    let info = &*(lparam as *const KBDLLHOOKSTRUCT);
    let state = CAPTURE.get_or_init(CaptureState::new);
    let injected = info.flags & LLKHF_INJECTED != 0;
    if injected && info.dwExtraInfo == CRABPASTE_INJECTION_TAG {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    if !injected {
        let is_down = wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN;
        let is_up = wparam as u32 == WM_KEYUP || wparam as u32 == WM_SYSKEYUP;

        if is_down || is_up {
            update_modifier_state(state, info.vkCode, is_down);
            let swallow = state.latch_key(info.vkCode, is_down);
            let key =
                key_name_from_vk(info.vkCode).unwrap_or_else(|| format!("VK{:02X}", info.vkCode));
            let scan_code = if info.scanCode == 0 {
                None
            } else {
                Some(info.scanCode as u16)
            };
            let extended = info.flags & LLKHF_EXTENDED != 0;
            let event = if is_down {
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
            };
            state.send_with(event, None, swallow);
            return if swallow {
                1
            } else {
                CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
            };
        }
    }

    if state.should_block_keyboard() {
        1
    } else {
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }

    let info = &*(lparam as *const MSLLHOOKSTRUCT);
    let state = CAPTURE.get_or_init(CaptureState::new);
    if info.flags & LLMHF_INJECTED != 0 && info.dwExtraInfo == CRABPASTE_INJECTION_TAG {
        return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
    }
    let should_block_mouse = state.should_block_mouse();
    let raw_mouse_available = state.raw_mouse_available();

    if info.flags & LLMHF_INJECTED == 0 {
        let position = MousePosition {
            x: info.pt.x,
            y: info.pt.y,
        };
        match wparam as u32 {
            WM_MOUSEMOVE => {
                if state.take_suppressed_mouse_move(position) {
                    state.set_mouse_reference(Some(position));
                    return if should_block_mouse {
                        1
                    } else {
                        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
                    };
                }

                if !should_block_mouse || !raw_mouse_available || !USE_RAW_MOUSE_MOVE {
                    let previous = state.mouse_reference().unwrap_or(position);
                    let dx = position.x - previous.x;
                    let dy = position.y - previous.y;
                    if dx != 0 || dy != 0 {
                        state.send(InputEvent::MouseMove { dx, dy }, Some(position));
                    }
                    if should_block_mouse {
                        state.park_mouse_reference_near_edge();
                    } else {
                        state.set_mouse_reference(Some(position));
                    }
                }
            }
            WM_LBUTTONDOWN => state.send(
                InputEvent::MouseButtonDown {
                    button: MouseButton::Left,
                },
                Some(position),
            ),
            WM_LBUTTONUP => state.send(
                InputEvent::MouseButtonUp {
                    button: MouseButton::Left,
                },
                Some(position),
            ),
            WM_RBUTTONDOWN => state.send(
                InputEvent::MouseButtonDown {
                    button: MouseButton::Right,
                },
                Some(position),
            ),
            WM_RBUTTONUP => state.send(
                InputEvent::MouseButtonUp {
                    button: MouseButton::Right,
                },
                Some(position),
            ),
            WM_MBUTTONDOWN => state.send(
                InputEvent::MouseButtonDown {
                    button: MouseButton::Middle,
                },
                Some(position),
            ),
            WM_MBUTTONUP => state.send(
                InputEvent::MouseButtonUp {
                    button: MouseButton::Middle,
                },
                Some(position),
            ),
            WM_MOUSEWHEEL => {
                let delta_y = ((info.mouseData >> 16) as i16) as i32;
                state.record_hook_wheel(0, delta_y, info.time);
                state.send(
                    InputEvent::MouseWheel {
                        delta_x: 0,
                        delta_y,
                    },
                    Some(position),
                );
            }
            WM_MOUSEHWHEEL => {
                let delta_x = ((info.mouseData >> 16) as i16) as i32;
                state.record_hook_wheel(delta_x, 0, info.time);
                state.send(
                    InputEvent::MouseWheel {
                        delta_x,
                        delta_y: 0,
                    },
                    Some(position),
                );
            }
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let button = match info.mouseData >> 16 {
                    XBUTTON1_DATA => MouseButton::Extra1,
                    XBUTTON2_DATA => MouseButton::Extra2,
                    _ => return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam),
                };
                let event = if wparam as u32 == WM_XBUTTONDOWN {
                    InputEvent::MouseButtonDown { button }
                } else {
                    InputEvent::MouseButtonUp { button }
                };
                state.send(event, Some(position));
            }
            _ => {}
        }
    }

    if should_block_mouse {
        1
    } else {
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }
}

fn update_modifier_state(state: &CaptureState, vk: u32, is_down: bool) {
    match vk as u16 {
        VK_CONTROL | VK_LCONTROL_CODE | VK_RCONTROL_CODE => {
            state.ctrl_down.store(is_down, Ordering::Relaxed)
        }
        VK_MENU | VK_LMENU | VK_RMENU_CODE => state.alt_down.store(is_down, Ordering::Relaxed),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT_CODE => state.shift_down.store(is_down, Ordering::Relaxed),
        VK_LWIN | VK_RWIN_CODE => state.win_down.store(is_down, Ordering::Relaxed),
        _ => {}
    }
}

fn send_key(key: &str, scan_code: Option<u16>, extended: bool, key_up: bool) -> Result<()> {
    let mut flags = if key_up { KEYEVENTF_KEYUP } else { 0 };
    if let Some(vk) = sided_vk(key, scan_code, extended) {
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        // The original scan code rides along so apps reading it (games, IME)
        // see the same physical key.
        return send_keyboard_input(vk, scan_code.unwrap_or(0), flags);
    }

    if let Some(scan_code) = scan_code {
        flags |= KEYEVENTF_SCANCODE;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        return send_keyboard_input(0, scan_code, flags);
    }

    let mapped_scan_code = key
        .strip_prefix("SC")
        .and_then(|hex| u16::from_str_radix(hex, 16).ok())
        .or_else(|| {
            vk_from_key_name(key)
                .map(|vk| unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX) } as u16)
        })
        .ok_or_else(|| anyhow!("unsupported key: {key}"))?;
    if mapped_scan_code != 0 {
        flags |= KEYEVENTF_SCANCODE;
        return send_keyboard_input(0, mapped_scan_code, flags);
    }

    Err(anyhow!("unsupported key: {key}"))
}

/// Key names do not carry the side; restore it from the scan code / E0 flag
/// so right Shift/Ctrl/Alt/Win (right Alt = Han/Eng on some layouts) stay
/// right-hand keys on the receiver.
fn sided_vk(key: &str, scan_code: Option<u16>, extended: bool) -> Option<u16> {
    match key {
        "Shift" if scan_code == Some(SCAN_RSHIFT) => Some(VK_RSHIFT_CODE),
        "Control" if extended => Some(VK_RCONTROL_CODE),
        "Control" => Some(VK_LCONTROL_CODE),
        "Alt" if extended => Some(VK_RMENU_CODE),
        "Alt" => Some(VK_LMENU),
        "Meta" if scan_code == Some(SCAN_RWIN) => Some(VK_RWIN_CODE),
        _ => vk_from_key_name(key),
    }
}

fn send_keyboard_input(vk: u16, scan_code: u16, flags: u32) -> Result<()> {
    let mut input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan_code,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: CRABPASTE_INJECTION_TAG,
            },
        },
    };

    send_input(&mut input)
}

fn screen_center_position() -> Option<MousePosition> {
    primary_screen_size().map(|size| MousePosition {
        x: size.width / 2,
        y: size.height / 2,
    })
}

fn send_mouse(dx: i32, dy: i32, mouse_data: i32, flags: u32) -> Result<()> {
    let mut input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: CRABPASTE_INJECTION_TAG,
            },
        },
    };

    send_input(&mut input)
}

fn send_mouse_button(button: &MouseButton, key_up: bool) -> Result<()> {
    let flags = match (button, key_up) {
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEUP,
        (MouseButton::Extra1, false) => {
            return send_mouse(0, 0, XBUTTON1_DATA as i32, MOUSEEVENTF_XDOWN)
        }
        (MouseButton::Extra1, true) => {
            return send_mouse(0, 0, XBUTTON1_DATA as i32, MOUSEEVENTF_XUP)
        }
        (MouseButton::Extra2, false) => {
            return send_mouse(0, 0, XBUTTON2_DATA as i32, MOUSEEVENTF_XDOWN)
        }
        (MouseButton::Extra2, true) => {
            return send_mouse(0, 0, XBUTTON2_DATA as i32, MOUSEEVENTF_XUP)
        }
    };

    send_mouse(0, 0, 0, flags)
}

fn send_input(input: &mut INPUT) -> Result<()> {
    let sent = unsafe { SendInput(1, input, size_of::<INPUT>() as i32) };
    if sent == 1 {
        Ok(())
    } else {
        let code = unsafe { GetLastError() };
        Err(anyhow!("SendInput failed with Windows error {code}"))
    }
}

fn key_name_from_vk(vk: u32) -> Option<String> {
    match vk as u16 {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()),
        VK_RETURN => Some("Enter".to_string()),
        VK_ESCAPE => Some("Escape".to_string()),
        VK_TAB => Some("Tab".to_string()),
        VK_BACK => Some("Backspace".to_string()),
        VK_SPACE => Some("Space".to_string()),
        VK_LEFT => Some("ArrowLeft".to_string()),
        VK_RIGHT => Some("ArrowRight".to_string()),
        VK_UP => Some("ArrowUp".to_string()),
        VK_DOWN => Some("ArrowDown".to_string()),
        VK_INSERT => Some("Insert".to_string()),
        VK_DELETE => Some("Delete".to_string()),
        VK_HOME => Some("Home".to_string()),
        VK_END => Some("End".to_string()),
        VK_PRIOR => Some("PageUp".to_string()),
        VK_NEXT => Some("PageDown".to_string()),
        VK_CONTROL | VK_LCONTROL_CODE | VK_RCONTROL_CODE => Some("Control".to_string()),
        VK_MENU | VK_LMENU | VK_RMENU_CODE => Some("Alt".to_string()),
        VK_LSHIFT | VK_RSHIFT_CODE => Some("Shift".to_string()),
        VK_LWIN | VK_RWIN_CODE => Some("Meta".to_string()),
        VK_SNAPSHOT_CODE => Some("PrintScreen".to_string()),
        VK_HANGUL_CODE => Some("HangulMode".to_string()),
        VK_HANJA_CODE => Some("HanjaMode".to_string()),
        VK_F1 => Some("F1".to_string()),
        VK_F2 => Some("F2".to_string()),
        VK_F3 => Some("F3".to_string()),
        VK_F4 => Some("F4".to_string()),
        VK_F5 => Some("F5".to_string()),
        VK_F6 => Some("F6".to_string()),
        VK_F7 => Some("F7".to_string()),
        VK_F8 => Some("F8".to_string()),
        VK_F9 => Some("F9".to_string()),
        VK_F10 => Some("F10".to_string()),
        VK_F11 => Some("F11".to_string()),
        VK_F12 => Some("F12".to_string()),
        _ => None,
    }
}

fn vk_from_key_name(key: &str) -> Option<u16> {
    if key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_alphanumeric() {
            return Some(u16::from(byte.to_ascii_uppercase()));
        }
    }

    match key {
        "Enter" => Some(VK_RETURN),
        "Escape" => Some(VK_ESCAPE),
        "Tab" => Some(VK_TAB),
        "Backspace" => Some(VK_BACK),
        "Space" => Some(VK_SPACE),
        "ArrowLeft" => Some(VK_LEFT),
        "ArrowRight" => Some(VK_RIGHT),
        "ArrowUp" => Some(VK_UP),
        "ArrowDown" => Some(VK_DOWN),
        "Insert" => Some(VK_INSERT),
        "Delete" => Some(VK_DELETE),
        "Home" => Some(VK_HOME),
        "End" => Some(VK_END),
        "PageUp" => Some(VK_PRIOR),
        "PageDown" => Some(VK_NEXT),
        "Control" => Some(VK_CONTROL),
        "Alt" => Some(VK_MENU),
        "Shift" => Some(VK_LSHIFT),
        "Meta" => Some(VK_LWIN),
        "PrintScreen" => Some(VK_SNAPSHOT_CODE),
        "HangulMode" => Some(VK_HANGUL_CODE),
        "HanjaMode" => Some(VK_HANJA_CODE),
        "F1" => Some(VK_F1),
        "F2" => Some(VK_F2),
        "F3" => Some(VK_F3),
        "F4" => Some(VK_F4),
        "F5" => Some(VK_F5),
        "F6" => Some(VK_F6),
        "F7" => Some(VK_F7),
        "F8" => Some(VK_F8),
        "F9" => Some(VK_F9),
        "F10" => Some(VK_F10),
        "F11" => Some(VK_F11),
        "F12" => Some(VK_F12),
        _ => key
            .strip_prefix("VK")
            .and_then(|hex| u16::from_str_radix(hex, 16).ok()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangul_press_without_release_does_not_pin_later_presses() {
        let state = CaptureState::new();
        // Pressed while typing locally; the key never reports KeyUp.
        assert!(!state.latch_key(VK_HANGUL_CODE as u32, true));
        // Now controlling a peer: the next press must be swallowed.
        state.block_keyboard.store(true, Ordering::Relaxed);
        assert!(state.latch_key(VK_HANGUL_CODE as u32, true));
        // Ordinary keys still keep their press decision for the release.
        assert!(state.latch_key(0x41, true));
        state.block_keyboard.store(false, Ordering::Relaxed);
        assert!(state.latch_key(0x41, false));
    }
}
