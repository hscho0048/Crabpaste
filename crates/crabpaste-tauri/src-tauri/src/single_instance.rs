/// Decides whether a new instance may keep launching. Exiting is only
/// correct when another healthy instance took focus; a stale background
/// process (mutex held, but no window to focus) must not block the user.
#[cfg_attr(not(windows), allow(dead_code))]
fn should_continue_startup(already_exists: bool, focused_existing: bool) -> bool {
    !already_exists || !focused_existing
}

#[cfg(windows)]
mod platform {
    use crabpaste_core::util::wide_null;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
        SW_SHOW,
    };

    pub struct SingleInstanceGuard(usize);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    CloseHandle(self.0 as HANDLE);
                }
            }
        }
    }

    pub fn acquire_or_focus_existing() -> Option<SingleInstanceGuard> {
        let mutex_name = wide_null("Local\\CrabpasteTauriSingleInstance");
        let handle = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
        if handle.is_null() {
            return Some(SingleInstanceGuard(0));
        }

        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let focused_existing = already_exists && focus_existing_window();
        if super::should_continue_startup(already_exists, focused_existing) {
            if already_exists {
                eprintln!(
                    "another crabpaste-tauri.exe holds the single-instance mutex but has no \
                     window; continuing startup (close the stale process in Task Manager)"
                );
            }
            return Some(SingleInstanceGuard(handle as usize));
        }

        unsafe {
            CloseHandle(handle);
        }
        None
    }

    /// Returns whether an existing Crabpaste window was found; focusing it is
    /// best effort (SetForegroundWindow may be denied by focus-stealing rules,
    /// which must not be mistaken for a stale process).
    fn focus_existing_window() -> bool {
        // The class keeps an Explorer window of a folder called Crabpaste from
        // being taken for the app.
        let class = wide_null("Tauri Window");
        let title = wide_null("Crabpaste");
        let hwnd = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
        if hwnd.is_null() {
            return false;
        }
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            // Closed to the tray.
            unsafe {
                ShowWindow(hwnd, SW_SHOW);
            }
        }
        if unsafe { IsIconic(hwnd) } != 0 {
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
            }
        }
        unsafe {
            SetForegroundWindow(hwnd);
        }
        true
    }
}

#[cfg(not(windows))]
mod platform {
    pub struct SingleInstanceGuard;

    pub fn acquire_or_focus_existing() -> Option<SingleInstanceGuard> {
        Some(SingleInstanceGuard)
    }
}

pub use platform::{acquire_or_focus_existing, SingleInstanceGuard};

#[cfg(test)]
mod tests {
    use super::should_continue_startup;

    #[test]
    fn startup_decision_covers_stale_and_healthy_instances() {
        // Fresh mutex: always continue.
        assert!(should_continue_startup(false, false));
        // Existing instance with a focusable window: exit quietly.
        assert!(!should_continue_startup(true, true));
        // Stale process without a window: continue instead of vanishing.
        assert!(should_continue_startup(true, false));
    }
}
