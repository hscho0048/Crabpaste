use super::display::{current_mouse_position, cursor_confined, monitors, virtual_screen_rect};
use super::keymap::vk_from_key_name;
use super::CRABPASTE_INJECTION_TAG;
use crate::layout::clamp_to_monitors;
use crate::types::{InputEvent, MouseButton};
use anyhow::{anyhow, Result};
use std::mem::size_of;
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};

use windows_sys::Win32::UI::WindowsAndMessaging::{XBUTTON1, XBUTTON2};

const SCAN_RSHIFT: u16 = 0x36;
const SCAN_RWIN: u16 = 0x5C;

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
        InputEvent::MouseMove { dx, dy } => move_cursor_by(*dx, *dy),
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

/// Moves the cursor by exactly this many pixels. The sender's motion already
/// went through its pointer speed and acceleration; injected as relative
/// motion, Windows would accelerate it a second time.
fn move_cursor_by(dx: i32, dy: i32) -> Result<()> {
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE;
    let target = current_mouse_position().and_then(|from| {
        let (left, top, width, height) = virtual_screen_rect()?;
        let (x, y) = clamp_to_monitors(
            &monitors(),
            from.x.saturating_add(dx),
            from.y.saturating_add(dy),
        );
        Some((normalized(x - left, width), normalized(y - top, height)))
    });
    match target {
        // Games that lock the cursor read relative motion instead.
        Some((x, y)) if !cursor_confined() => send_mouse(
            x,
            y,
            0,
            flags | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        ),
        _ => send_mouse(dx, dy, 0, flags),
    }
}

/// Pixel offset as the 0..65536 range SendInput expects; the extra unit makes
/// Windows round back to the same pixel.
fn normalized(offset: i32, extent: i32) -> i32 {
    (i64::from(offset) * 65_536 / i64::from(extent.max(1)) + 1) as i32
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
        .ok_or_else(|| anyhow!("unsupported key: {key}"))?;
    if mapped_scan_code != 0 {
        flags |= KEYEVENTF_SCANCODE;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        return send_keyboard_input(0, mapped_scan_code, flags);
    }

    Err(anyhow!("unsupported key: {key}"))
}

/// Key names do not carry the side; restore it from the scan code / E0 flag
/// so right Shift/Ctrl/Alt/Win (right Alt = Han/Eng on some layouts) stay
/// right-hand keys on the receiver.
fn sided_vk(key: &str, scan_code: Option<u16>, extended: bool) -> Option<u16> {
    match key {
        "Shift" if scan_code == Some(SCAN_RSHIFT) => Some(VK_RSHIFT),
        "Control" if extended => Some(VK_RCONTROL),
        "Control" => Some(VK_LCONTROL),
        "Alt" if extended => Some(VK_RMENU),
        "Alt" => Some(VK_LMENU),
        "Meta" if scan_code == Some(SCAN_RWIN) => Some(VK_RWIN),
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
            return send_mouse(0, 0, XBUTTON1 as i32, MOUSEEVENTF_XDOWN)
        }
        (MouseButton::Extra1, true) => return send_mouse(0, 0, XBUTTON1 as i32, MOUSEEVENTF_XUP),
        (MouseButton::Extra2, false) => {
            return send_mouse(0, 0, XBUTTON2 as i32, MOUSEEVENTF_XDOWN)
        }
        (MouseButton::Extra2, true) => return send_mouse(0, 0, XBUTTON2 as i32, MOUSEEVENTF_XUP),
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
