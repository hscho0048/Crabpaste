#[cfg(windows)]
mod platform {
    use anyhow::{anyhow, Context, Result};
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub fn ensure_admin_or_exit() {
        if is_admin() {
            return;
        }

        if let Err(err) = relaunch_as_admin() {
            eprintln!("failed to relaunch Crabpaste as administrator: {err:#}");
            std::process::exit(1);
        } else {
            std::process::exit(0);
        }
    }

    fn is_admin() -> bool {
        unsafe { IsUserAnAdmin() != 0 }
    }

    fn relaunch_as_admin() -> Result<()> {
        let exe = std::env::current_exe().context("failed to resolve current executable")?;
        let args = std::env::args_os().skip(1).collect::<Vec<_>>();
        let params = args
            .iter()
            .map(quote_command_arg)
            .collect::<Vec<_>>()
            .join(" ");
        let workdir = exe.parent().unwrap_or_else(|| Path::new(""));

        let operation = wide_null("runas");
        let exe_w = wide_os(exe.as_os_str());
        let params_w = wide_null(&params);
        let workdir_w = wide_os(workdir.as_os_str());
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut::<std::ffi::c_void>() as HWND,
                operation.as_ptr(),
                exe_w.as_ptr(),
                params_w.as_ptr(),
                workdir_w.as_ptr(),
                SW_SHOWNORMAL,
            )
        } as isize;

        if result <= 32 {
            Err(anyhow!("ShellExecuteW runas failed with code {result}"))
        } else {
            Ok(())
        }
    }

    fn quote_command_arg(arg: &OsString) -> String {
        let text = arg.to_string_lossy();
        if text.is_empty() {
            return "\"\"".to_string();
        }
        if !text.chars().any(|ch| ch.is_whitespace() || ch == '"') {
            return text.into_owned();
        }

        let mut quoted = String::from("\"");
        let mut backslashes = 0;
        for ch in text.chars() {
            match ch {
                '\\' => backslashes += 1,
                '"' => {
                    quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                    quoted.push('"');
                    backslashes = 0;
                }
                _ => {
                    quoted.push_str(&"\\".repeat(backslashes));
                    backslashes = 0;
                    quoted.push(ch);
                }
            }
        }
        quoted.push_str(&"\\".repeat(backslashes * 2));
        quoted.push('"');
        quoted
    }

    fn wide_null(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn wide_os(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[cfg(not(windows))]
mod platform {
    pub fn ensure_admin_or_exit() {}
}

pub use platform::ensure_admin_or_exit;
