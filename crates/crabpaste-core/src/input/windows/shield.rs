use super::display::{current_mouse_position, virtual_screen_rect};
use super::{CaptureState, CAPTURE};
use crate::types::InputEvent;
use crate::util::wide_null;
use anyhow::{anyhow, Result};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PostMessageW, RegisterClassW, SetCursor,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, HWND_TOPMOST, LWA_ALPHA,
    MA_NOACTIVATEANDEAT, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP,
    WM_GESTURE, WM_GESTURENOTIFY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_POINTERHWHEEL,
    WM_POINTERWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_XBUTTONDOWN, WM_XBUTTONUP,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_APP_UPDATE_SHIELD: u32 = WM_APP + 1;

pub(super) struct WindowGuard(pub(super) HWND);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

pub(super) fn create_input_shield_window() -> Result<WindowGuard> {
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
    Ok(WindowGuard(hwnd))
}

/// Asks the shield thread to re-sync with the current blocking flag. The
/// message carries no value: posts from concurrent `set_input_blocking` calls
/// can arrive out of order, so the handler reads the latest flag instead.
pub(super) fn post_input_shield_update(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_UPDATE_SHIELD, 0, 0);
    }
}

fn apply_input_shield_visibility(hwnd: HWND, visible: bool, state: &CaptureState) {
    if hwnd.is_null() {
        return;
    }

    if visible {
        if let Some((x, y, width, height)) = virtual_screen_rect() {
            unsafe {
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
            state.input_shield_visible.store(true, Ordering::Relaxed);
        }
    } else if state.input_shield_visible.swap(false, Ordering::Relaxed) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

unsafe extern "system" fn input_shield_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = CAPTURE.get_or_init(CaptureState::new);
    if msg == WM_APP_UPDATE_SHIELD {
        apply_input_shield_visibility(hwnd, state.should_block_mouse(), state);
        return 0;
    }
    if !state.should_block_mouse() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        // The shared cursor is on another machine; show none here.
        WM_SETCURSOR => {
            SetCursor(std::ptr::null_mut());
            1
        }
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
