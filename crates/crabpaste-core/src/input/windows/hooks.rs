use super::super::MousePosition;
use super::keymap::key_name_from_vk;
use super::{CaptureState, CAPTURE, CRABPASTE_INJECTION_TAG};
use crate::types::{InputEvent, MouseButton};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLMHF_INJECTED, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

pub(super) struct HookGuard(HHOOK);

impl HookGuard {
    pub(super) fn install_keyboard() -> Option<Self> {
        let hook = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), std::ptr::null_mut(), 0)
        };
        (!hook.is_null()).then_some(Self(hook))
    }

    pub(super) fn install_mouse() -> Option<Self> {
        let hook =
            unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), std::ptr::null_mut(), 0) };
        (!hook.is_null()).then_some(Self(hook))
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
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
                let button = match (info.mouseData >> 16) as u16 {
                    XBUTTON1 => MouseButton::Extra1,
                    XBUTTON2 => MouseButton::Extra2,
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
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => state.ctrl_down.store(is_down, Ordering::Relaxed),
        VK_MENU | VK_LMENU | VK_RMENU => state.alt_down.store(is_down, Ordering::Relaxed),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => state.shift_down.store(is_down, Ordering::Relaxed),
        VK_LWIN | VK_RWIN => state.win_down.store(is_down, Ordering::Relaxed),
        _ => {}
    }
}
