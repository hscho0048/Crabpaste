use super::{CapturedInput, InputModifiers, MousePosition, ScreenSize};
use crate::types::{InputEvent, MouseButton};
use anyhow::{anyhow, Result};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4,
    VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, GetSystemMetrics, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    SM_CXSCREEN, SM_CYSCREEN, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
    WM_XBUTTONUP,
};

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
const XBUTTON1_DATA: u32 = 0x0001;
const XBUTTON2_DATA: u32 = 0x0002;

static CAPTURE: OnceLock<CaptureState> = OnceLock::new();

struct CaptureState {
    tx: Mutex<Option<UnboundedSender<CapturedInput>>>,
    block_keyboard: AtomicBool,
    block_mouse: AtomicBool,
    ctrl_down: AtomicBool,
    alt_down: AtomicBool,
    shift_down: AtomicBool,
    win_down: AtomicBool,
    last_mouse_position: Mutex<Option<MousePosition>>,
}

impl CaptureState {
    fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            block_keyboard: AtomicBool::new(false),
            block_mouse: AtomicBool::new(false),
            ctrl_down: AtomicBool::new(false),
            alt_down: AtomicBool::new(false),
            shift_down: AtomicBool::new(false),
            win_down: AtomicBool::new(false),
            last_mouse_position: Mutex::new(None),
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
        if let Some(tx) = self.tx.lock().ok().and_then(|guard| guard.clone()) {
            let _ = tx.send(CapturedInput {
                event,
                mouse_position,
                modifiers: self.modifiers(),
            });
        }
    }

    fn should_block_keyboard(&self) -> bool {
        self.block_keyboard.load(Ordering::Relaxed)
    }

    fn should_block_mouse(&self) -> bool {
        self.block_mouse.load(Ordering::Relaxed)
    }
}

pub struct InputCaptureHandle {
    shutdown_tx: mpsc::Sender<()>,
    thread_id: u32,
    thread: Option<thread::JoinHandle<()>>,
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
            let thread_id = unsafe { GetCurrentThreadId() };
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
                let _ = thread_id_tx.send(Err(anyhow!("failed to install Windows input hooks")));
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
            }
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
    set_input_blocking(enabled, enabled);
}

pub fn set_input_blocking(keyboard: bool, mouse: bool) {
    let state = CAPTURE.get_or_init(CaptureState::new);
    state.block_keyboard.store(keyboard, Ordering::Relaxed);
    state.block_mouse.store(mouse, Ordering::Relaxed);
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

pub fn inject_event(event: &InputEvent) -> Result<()> {
    match event {
        InputEvent::KeyDown { key } => send_key(key, false),
        InputEvent::KeyUp { key } => send_key(key, true),
        InputEvent::MouseMove { dx, dy } => send_mouse(*dx, *dy, 0, MOUSEEVENTF_MOVE),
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

    if info.flags & LLKHF_INJECTED == 0 {
        let is_down = wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN;
        let is_up = wparam as u32 == WM_KEYUP || wparam as u32 == WM_SYSKEYUP;

        if is_down || is_up {
            update_modifier_state(state, info.vkCode, is_down);
            if let Some(key) = key_name_from_vk(info.vkCode) {
                let event = if is_down {
                    InputEvent::KeyDown { key }
                } else {
                    InputEvent::KeyUp { key }
                };
                state.send(event, None);
            }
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

    if info.flags & LLMHF_INJECTED == 0 {
        let position = MousePosition {
            x: info.pt.x,
            y: info.pt.y,
        };
        match wparam as u32 {
            WM_MOUSEMOVE => {
                if let Ok(mut guard) = state.last_mouse_position.lock() {
                    let previous = *guard;
                    *guard = Some(position);
                    let dx = previous.map(|p| position.x - p.x).unwrap_or_default();
                    let dy = previous.map(|p| position.y - p.y).unwrap_or_default();
                    if dx != 0 || dy != 0 {
                        state.send(InputEvent::MouseMove { dx, dy }, Some(position));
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

    if state.should_block_mouse() {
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
        VK_LSHIFT | VK_RSHIFT_CODE => state.shift_down.store(is_down, Ordering::Relaxed),
        VK_LWIN | VK_RWIN_CODE => state.win_down.store(is_down, Ordering::Relaxed),
        _ => {}
    }
}

fn send_key(key: &str, key_up: bool) -> Result<()> {
    let vk = vk_from_key_name(key).ok_or_else(|| anyhow!("unsupported key: {key}"))?;
    let flags = if key_up { KEYEVENTF_KEYUP } else { 0 };
    let mut input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };

    send_input(&mut input)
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
                dwExtraInfo: 0,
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
        Err(anyhow!("SendInput failed"))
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
        _ => None,
    }
}
