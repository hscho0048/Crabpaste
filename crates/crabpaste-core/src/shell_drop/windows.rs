use super::DropTarget;
use crate::input::{current_mouse_position, inject_event};
use crate::types::{InputEvent, MouseButton};
use crate::util::wide_null;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, SHGetPathFromIDListEx,
    SID_STopLevelBrowser, ShellWindows, GPFIDL_DEFAULT,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowExW, GetAncestor, GetClassNameW, GetGUIThreadInfo, PeekMessageW, RegisterClassW,
    SetLayeredWindowAttributes, SetWindowPos, WindowFromPoint, GA_ROOT, GUITHREADINFO,
    HWND_TOPMOST, LWA_ALPHA, MSG, MSGFLT_ALLOW, PM_REMOVE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    WM_COPYDATA, WM_DROPFILES, WNDCLASSW, WS_EX_ACCEPTFILES, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Window class OLE captures the mouse with while a drag is running.
const OLE_DRAG_CAPTURE_CLASS: &str = "CLIPBRDWNDCLASS";
/// Undocumented companion of `WM_DROPFILES` that carries the file list from
/// apps running at a lower integrity level.
const WM_COPYGLOBALDATA: u32 = 0x0049;
const CATCHER_SIZE_PX: i32 = 80;
/// The dragging app needs a moment to notice the window under the cursor.
const CATCH_SETTLE: Duration = Duration::from_millis(15);
const CATCH_TIMEOUT: Duration = Duration::from_millis(400);
const LONG_PATH_CHARS: usize = 32_768;

static CAUGHT: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0_u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

pub fn is_file_drag_active() -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // Thread 0 = the foreground thread, which is the one dragging.
    let found = unsafe { GetGUIThreadInfo(0, &mut info) } != 0;
    found && !info.hwndCapture.is_null() && class_name(info.hwndCapture) == OLE_DRAG_CAPTURE_CLASS
}

pub fn catch_dragged_files() -> Vec<PathBuf> {
    // One drag at a time per machine; a poisoned lock only holds old paths.
    static CATCHING: Mutex<()> = Mutex::new(());
    let _guard = CATCHING.lock().unwrap_or_else(|err| err.into_inner());
    let Some(cursor) = current_mouse_position() else {
        return Vec::new();
    };
    *caught() = None;
    let Some(catcher) = Catcher::new() else {
        return Vec::new();
    };
    catcher.cover(cursor.x, cursor.y);

    let started = Instant::now();
    let mut released = false;
    let mut message = MSG::default();
    while started.elapsed() < CATCH_TIMEOUT {
        unsafe {
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
        if !released && started.elapsed() >= CATCH_SETTLE {
            released = true;
            // Our input shield may have been raised above it meanwhile.
            catcher.cover(cursor.x, cursor.y);
            let _ = inject_event(&InputEvent::MouseMove { dx: 1, dy: 0 });
            let _ = inject_event(&InputEvent::MouseButtonUp {
                button: MouseButton::Left,
            });
        }
        if let Some(files) = caught().take() {
            return files;
        }
        if released && !is_file_drag_active() && started.elapsed() > CATCH_SETTLE * 8 {
            // The drag is over and carried no files (text, an image, ...).
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Vec::new()
}

fn caught() -> std::sync::MutexGuard<'static, Option<Vec<PathBuf>>> {
    CAUGHT.lock().unwrap_or_else(|err| err.into_inner())
}

/// Nearly invisible drop target placed under the cursor.
struct Catcher(HWND);

impl Catcher {
    fn new() -> Option<Self> {
        unsafe {
            let class_name = wide_null("CrabpasteDragCatcher");
            let instance = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(catcher_proc),
                hInstance: instance,
                lpszClassName: class_name.as_ptr(),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_ACCEPTFILES,
                class_name.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                CATCHER_SIZE_PX,
                CATCHER_SIZE_PX,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            for message in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
                ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, std::ptr::null_mut());
            }
            SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
            Some(Self(hwnd))
        }
    }

    fn cover(&self, x: i32, y: i32) {
        unsafe {
            SetWindowPos(
                self.0,
                HWND_TOPMOST,
                x - CATCHER_SIZE_PX / 2,
                y - CATCHER_SIZE_PX / 2,
                CATCHER_SIZE_PX,
                CATCHER_SIZE_PX,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
}

impl Drop for Catcher {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn catcher_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DROPFILES {
        let drop = wparam as HDROP;
        let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
        let files = (0..count)
            .filter_map(|index| {
                let len = DragQueryFileW(drop, index, std::ptr::null_mut(), 0);
                let mut buffer = vec![0_u16; len as usize + 1];
                let copied = DragQueryFileW(drop, index, buffer.as_mut_ptr(), buffer.len() as u32);
                (copied > 0).then(|| path_from_wide(&buffer[..copied as usize]))
            })
            .collect();
        DragFinish(drop);
        *caught() = Some(files);
        return 0;
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

fn path_from_wide(chars: &[u16]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_wide(chars))
}

pub fn sample_drop_target() -> Option<DropTarget> {
    let cursor = current_mouse_position()?;
    let hwnd = unsafe {
        WindowFromPoint(POINT {
            x: cursor.x,
            y: cursor.y,
        })
    };
    if hwnd.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let root = if root.is_null() { hwnd } else { root };
    let is_desktop = [hwnd, root].into_iter().any(|hwnd| {
        matches!(
            class_name(hwnd).as_str(),
            "Progman" | "WorkerW" | "SHELLDLL_DefView"
        )
    });
    Some(if is_desktop {
        DropTarget::Desktop
    } else {
        DropTarget::Window(root as isize)
    })
}

pub fn resolve_drop_dir(target: DropTarget) -> Option<PathBuf> {
    match target {
        DropTarget::Desktop => {
            directories::UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
        }
        DropTarget::Window(root) => {
            let _com = ComGuard::new()?;
            explorer_folder(root as HWND).filter(|path| path.is_dir())
        }
    }
}

struct ComGuard;

impl ComGuard {
    fn new() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
            .is_ok()
            .then_some(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Folder of the Explorer window `root`; with several tabs, of the one shown.
fn explorer_folder(root: HWND) -> Option<PathBuf> {
    // Tabs are siblings; the visible one is on top and therefore found first.
    let active_tab = unsafe {
        FindWindowExW(
            root,
            std::ptr::null_mut(),
            wide_null("ShellTabWindowClass").as_ptr(),
            std::ptr::null(),
        )
    };
    let mut fallback = None;
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        for index in 0..windows.Count().ok()? {
            let Some(browser) = windows
                .Item(&index.into())
                .ok()
                .and_then(|window| window.cast::<IServiceProvider>().ok())
                .and_then(|provider| {
                    provider
                        .QueryService::<IShellBrowser>(&SID_STopLevelBrowser)
                        .ok()
                })
            else {
                continue;
            };
            let Ok(tab) = browser.GetWindow() else {
                continue;
            };
            if GetAncestor(tab.0, GA_ROOT) != root {
                continue;
            }
            let folder = browser_folder(&browser);
            if tab.0 == active_tab {
                return folder;
            }
            fallback = fallback.or(folder);
        }
    }
    fallback
}

unsafe fn browser_folder(browser: &IShellBrowser) -> Option<PathBuf> {
    let view = browser.QueryActiveShellView().ok()?;
    let folder: IPersistFolder2 = view.cast::<IFolderView>().ok()?.GetFolder().ok()?;
    let id_list = folder.GetCurFolder().ok()?;
    let mut buffer = vec![0_u16; LONG_PATH_CHARS];
    let found = SHGetPathFromIDListEx(id_list, &mut buffer, GPFIDL_DEFAULT).as_bool();
    CoTaskMemFree(Some(id_list.cast_const().cast()));
    let len = buffer.iter().position(|ch| *ch == 0)?;
    (found && len > 0).then(|| path_from_wide(&buffer[..len]))
}
