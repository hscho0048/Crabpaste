use super::super::{MousePosition, ScreenBounds, ScreenSize};
use super::{CaptureState, CAPTURE};
use windows_sys::Win32::Foundation::{HANDLE, POINT};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SetCursorPos, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

const BLOCKED_POINTER_EDGE_MARGIN: i32 = 64;

pub(super) fn virtual_screen_rect() -> Option<(i32, i32, i32, i32)> {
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

pub(super) fn parked_blocked_pointer_position(current: MousePosition) -> Option<MousePosition> {
    let (left, top, width, height) = virtual_screen_rect()?;
    if width <= 2 || height <= 2 {
        return None;
    }

    let right = left + width - 1;
    let bottom = top + height - 1;
    let margin_x = BLOCKED_POINTER_EDGE_MARGIN.min((width - 1) / 2);
    let margin_y = BLOCKED_POINTER_EDGE_MARGIN.min((height - 1) / 2);
    let min_x = left + margin_x;
    let max_x = right - margin_x;
    let min_y = top + margin_y;
    let max_y = bottom - margin_y;

    Some(MousePosition {
        x: current.x.clamp(min_x, max_x.max(min_x)),
        y: current.y.clamp(min_y, max_y.max(min_y)),
    })
}

pub(super) fn screen_center_position() -> Option<MousePosition> {
    primary_screen_size().map(|size| MousePosition {
        x: size.width / 2,
        y: size.height / 2,
    })
}

pub fn is_default_input_desktop_active() -> bool {
    input_desktop_name()
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case("Default"))
}

pub(super) fn input_desktop_name() -> Option<String> {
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

pub(super) fn park_cursor_at(position: MousePosition) {
    unsafe {
        let _ = SetCursorPos(position.x, position.y);
    }
}
