use super::super::MousePosition;
use super::{CaptureState, CAPTURE};
use crate::types::MonitorInfo;
use std::mem::size_of;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS, UOI_NAME,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClipCursor, GetCursorPos, GetSystemMetrics, SetCursorPos, MONITORINFOF_PRIMARY, SM_CXSCREEN,
    SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Displays rarely change, but the hot path asks on every mouse event.
const MONITOR_CACHE_TTL: Duration = Duration::from_millis(500);

static MONITORS: Mutex<Option<(Instant, Vec<MonitorInfo>)>> = Mutex::new(None);

pub fn monitors() -> Vec<MonitorInfo> {
    let mut cache = MONITORS.lock().unwrap_or_else(|err| err.into_inner());
    if let Some((read_at, monitors)) = cache.as_ref() {
        if read_at.elapsed() < MONITOR_CACHE_TTL {
            return monitors.clone();
        }
    }
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            (&raw mut monitors) as LPARAM,
        );
    }
    // Stable order, so an unchanged setup compares equal.
    monitors.sort_by_key(|monitor| (!monitor.is_primary, monitor.x, monitor.y));
    *cache = Some((Instant::now(), monitors.clone()));
    monitors
}

unsafe extern "system" fn collect_monitor(
    handle: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    out: LPARAM,
) -> i32 {
    let monitors = &mut *(out as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(handle, &mut info) == 0 {
        return 1;
    }
    let (mut dpi_x, mut dpi_y) = (0, 0);
    if GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 || dpi_x == 0 {
        dpi_x = 96;
    }
    let area = info.rcMonitor;
    monitors.push(MonitorInfo {
        x: area.left,
        y: area.top,
        width: area.right - area.left,
        height: area.bottom - area.top,
        scale: dpi_x as f32 / 96.0,
        is_primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
    });
    1
}

/// A game or full-screen app locked the cursor into part of the desktop.
pub fn cursor_confined() -> bool {
    let Some((left, top, width, height)) = virtual_screen_rect() else {
        return false;
    };
    let mut clip = RECT::default();
    if unsafe { GetClipCursor(&mut clip) } == 0 {
        return false;
    }
    clip.left > left || clip.top > top || clip.right < left + width || clip.bottom < top + height
}

pub(super) fn virtual_screen_rect() -> Option<(i32, i32, i32, i32)> {
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width > 0 && height > 0 {
        Some((x, y, width, height))
    } else {
        primary_screen_size().map(|(width, height)| (0, 0, width, height))
    }
}

pub(super) fn screen_center_position() -> Option<MousePosition> {
    primary_screen_size().map(|(width, height)| MousePosition {
        x: width / 2,
        y: height / 2,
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

fn primary_screen_size() -> Option<(i32, i32)> {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if width > 0 && height > 0 {
        Some((width, height))
    } else {
        None
    }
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
        .note_cursor_jump(current_mouse_position());
    unsafe { SetCursorPos(position.x, position.y) != 0 }
}
