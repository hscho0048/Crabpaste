//! A small label that travels with the cursor while files from another
//! machine are being dragged over this one.

use super::display::{current_mouse_position, monitors};
use crate::util::wide_null;
use std::sync::{mpsc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW,
    EndPaint, FillRect, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, SetWindowRgn, CLEARTYPE_QUALITY, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, FW_SEMIBOLD, HFONT, PAINTSTRUCT, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, PeekMessageW, PostThreadMessageW, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, GWLP_USERDATA,
    HWND_TOPMOST, LWA_ALPHA, MSG, PM_NOREMOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW,
    WM_PAINT, WM_QUIT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const FOLLOW_INTERVAL_MS: u32 = 10;
// COLORREF is 0x00BBGGRR.
const BACKGROUND: u32 = 0x002B_2420;
const FOREGROUND: u32 = 0x00FF_FFFF;

/// Thread that owns the visible badge.
static BADGE_THREAD: Mutex<Option<u32>> = Mutex::new(None);

struct Badge {
    text: Vec<u16>,
    font: HFONT,
}

pub fn show_drag_badge(text: Option<&str>) {
    let mut owner = BADGE_THREAD.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(thread_id) = owner.take() {
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
        }
    }
    let Some(text) = text.map(ToString::to_string) else {
        return;
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("crabpaste-drag-badge".to_string())
        .spawn(move || unsafe {
            let mut message = MSG::default();
            // Creates the message queue, so a quit posted right away arrives.
            let _ = PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            let _ = ready_tx.send(GetCurrentThreadId());
            run_badge(&text);
        });
    if spawned.is_ok() {
        *owner = ready_rx.recv_timeout(Duration::from_millis(500)).ok();
    }
}

unsafe fn run_badge(text: &str) {
    let scale = current_mouse_position()
        .and_then(|cursor| {
            monitors()
                .into_iter()
                .find(|monitor| monitor.contains(cursor.x, cursor.y))
        })
        .map_or(1.0, |monitor| monitor.scale);
    let px = |value: f32| (value * scale).round() as i32;

    let font = CreateFontW(
        -px(13.0),
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
        0,
        0,
        0,
        0,
        0,
        0,
        u32::from(CLEARTYPE_QUALITY),
        0,
        wide_null("Segoe UI").as_ptr(),
    );
    let badge = Box::new(Badge {
        text: text.encode_utf16().collect(),
        font,
    });

    let mut extent = SIZE::default();
    let screen = GetDC(std::ptr::null_mut());
    let previous = SelectObject(screen, font);
    GetTextExtentPoint32W(
        screen,
        badge.text.as_ptr(),
        badge.text.len() as i32,
        &mut extent,
    );
    SelectObject(screen, previous);
    ReleaseDC(std::ptr::null_mut(), screen);
    let (width, height) = (extent.cx + px(24.0), extent.cy + px(12.0));

    let class_name = wide_null("CrabpasteDragBadge");
    let instance = GetModuleHandleW(std::ptr::null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(badge_proc),
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    RegisterClassW(&class);
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        class_name.as_ptr(),
        std::ptr::null(),
        WS_POPUP,
        0,
        0,
        width,
        height,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        instance,
        std::ptr::null(),
    );
    if !hwnd.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const *badge) as isize);
        SetLayeredWindowAttributes(hwnd, 0, 235, LWA_ALPHA);
        let radius = px(14.0);
        SetWindowRgn(
            hwnd,
            CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius),
            0,
        );
        follow_cursor(hwnd);
        SetTimer(hwnd, 1, FOLLOW_INTERVAL_MS, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
    DeleteObject(font);
}

unsafe fn follow_cursor(hwnd: HWND) {
    if let Some(cursor) = current_mouse_position() {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            cursor.x + 18,
            cursor.y + 20,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
}

unsafe extern "system" fn badge_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => {
            follow_cursor(hwnd);
            0
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let badge = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Badge;
            if let Some(badge) = badge.as_ref() {
                let mut area = RECT::default();
                GetClientRect(hwnd, &mut area);
                let background = CreateSolidBrush(BACKGROUND);
                FillRect(dc, &area, background);
                DeleteObject(background);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, FOREGROUND);
                let previous = SelectObject(dc, badge.font);
                DrawTextW(
                    dc,
                    badge.text.as_ptr(),
                    badge.text.len() as i32,
                    &mut area,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                SelectObject(dc, previous);
            }
            EndPaint(hwnd, &paint);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}
