/// What sits under the cursor, sampled cheaply at event time. The sample must
/// happen when the drop occurs — the cursor keeps moving while the slow
/// folder resolution runs.
#[derive(Debug, Clone, Copy)]
pub enum DropTarget {
    Desktop,
    Window(isize),
}

#[cfg(windows)]
mod platform {
    use super::DropTarget;
    use anyhow::{Context, Result};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, WindowFromPoint, GA_ROOT,
    };

    const CREATE_NO_WINDOW: u32 = 0x08000000;

    type Hwnd = *mut core::ffi::c_void;

    fn class_name(hwnd: Hwnd) -> String {
        let mut buffer = [0_u16; 256];
        let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..len.max(0) as usize])
    }

    fn is_desktop_class(class: &str) -> bool {
        matches!(class, "Progman" | "WorkerW" | "SHELLDLL_DefView")
    }

    fn desktop_dir() -> Option<PathBuf> {
        directories::UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(Path::to_path_buf))
    }

    /// Cheap Win32 sampling of the window under the cursor right now. Safe on
    /// the input path: a handful of user32 calls, no process spawn.
    pub fn sample_drop_target() -> Option<DropTarget> {
        let mut point = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut point) } == 0 {
            return None;
        }
        let hwnd = unsafe { WindowFromPoint(point) };
        if hwnd.is_null() {
            return None;
        }
        let (root, is_desktop) = root_and_is_desktop(hwnd);
        if is_desktop {
            return Some(DropTarget::Desktop);
        }
        Some(DropTarget::Window(root as isize))
    }

    /// Slow resolution of a sampled target to a folder. Spawns PowerShell for
    /// Explorer windows; call from spawn_blocking.
    pub fn resolve_drop_dir(target: DropTarget) -> Option<PathBuf> {
        match target {
            DropTarget::Desktop => desktop_dir(),
            DropTarget::Window(root) => run_powershell_string(&folder_script(root as i64))
                .ok()
                .flatten()
                .filter(|path| !path.trim().is_empty())
                .map(PathBuf::from),
        }
    }

    pub fn current_explorer_drop_dir() -> Option<PathBuf> {
        sample_drop_target().and_then(resolve_drop_dir)
    }

    pub fn selected_explorer_files() -> Result<Vec<PathBuf>> {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.is_null() {
            return Ok(Vec::new());
        }
        let (root, include_desktop) = root_and_is_desktop(foreground);
        let script = selection_script(foreground as i64, root as i64, include_desktop);
        run_powershell_paths(&script)
    }

    fn root_and_is_desktop(
        hwnd: windows_sys::Win32::Foundation::HWND,
    ) -> (windows_sys::Win32::Foundation::HWND, bool) {
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        let root = if root.is_null() { hwnd } else { root };
        let is_desktop = is_desktop_class(&class_name(hwnd)) || is_desktop_class(&class_name(root));
        (root, is_desktop)
    }

    /// COM-only script (no Add-Type: the C# compile step costs hundreds of
    /// milliseconds and multiple seconds on cold machines).
    pub(super) fn folder_script(root_hwnd: i64) -> String {
        format!(
            r#"$ErrorActionPreference = 'SilentlyContinue'
$shell = New-Object -ComObject Shell.Application
foreach ($window in @($shell.Windows())) {{
    if ([int64]$window.HWND -eq {root_hwnd}) {{
        $path = $window.Document.Folder.Self.Path
        if ($path -and (Test-Path -LiteralPath $path -PathType Container)) {{
            ConvertTo-Json -InputObject $path -Compress
            break
        }}
    }}
}}
"#
        )
    }

    pub(super) fn selection_script(
        foreground_hwnd: i64,
        root_hwnd: i64,
        include_desktop: bool,
    ) -> String {
        let desktop_branch = if include_desktop {
            r#"if ($paths.Count -eq 0) {
    $desktop = [Environment]::GetFolderPath('Desktop')
    foreach ($window in @($shell.Windows())) {
        $folder = $window.Document.Folder.Self.Path
        if ($folder -and $folder -ieq $desktop) {
            Collect-Selected $window
        }
    }
}
"#
        } else {
            ""
        };
        format!(
            r#"$ErrorActionPreference = 'SilentlyContinue'
$paths = @()
function Collect-Selected($w) {{
    foreach ($item in @($w.Document.SelectedItems())) {{
        $path = $item.Path
        if ($path -and (Test-Path -LiteralPath $path -PathType Leaf)) {{ $script:paths += $path }}
    }}
}}
$shell = New-Object -ComObject Shell.Application
foreach ($window in @($shell.Windows())) {{
    $hwnd = [int64]$window.HWND
    if ($hwnd -eq {foreground_hwnd} -or $hwnd -eq {root_hwnd}) {{
        Collect-Selected $window
    }}
}}
{desktop_branch}if ($paths.Count -eq 0) {{ '[]' }} else {{ ConvertTo-Json -InputObject @($paths) -Compress }}
"#
        )
    }

    fn run_powershell_paths(script: &str) -> Result<Vec<PathBuf>> {
        let output = run_powershell(script)?;
        if output.trim().is_empty() {
            return Ok(Vec::new());
        }
        if let Ok(paths) = serde_json::from_str::<Vec<String>>(&output) {
            return Ok(paths.into_iter().map(PathBuf::from).collect());
        }
        let path =
            serde_json::from_str::<String>(&output).context("invalid PowerShell path JSON")?;
        Ok(vec![PathBuf::from(path)])
    }

    fn run_powershell_string(script: &str) -> Result<Option<String>> {
        let output = run_powershell(script)?;
        let trimmed = output.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        serde_json::from_str::<String>(trimmed)
            .map(Some)
            .context("invalid PowerShell string JSON")
    }

    fn run_powershell(script: &str) -> Result<String> {
        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("failed to run PowerShell shell integration")?;
        if !output.status.success() {
            return Err(anyhow::anyhow!(
                "PowerShell shell integration failed with status {}",
                output.status
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

#[cfg(not(windows))]
mod platform {
    use super::DropTarget;
    use anyhow::Result;
    use std::path::PathBuf;

    pub fn sample_drop_target() -> Option<DropTarget> {
        None
    }

    pub fn resolve_drop_dir(_target: DropTarget) -> Option<PathBuf> {
        None
    }

    pub fn current_explorer_drop_dir() -> Option<PathBuf> {
        None
    }

    pub fn selected_explorer_files() -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
}

pub use platform::{
    current_explorer_drop_dir, resolve_drop_dir, sample_drop_target, selected_explorer_files,
};

pub trait ShellDropBackend: Send + Sync {
    fn sample_drop_target(&self) -> Option<DropTarget>;
    fn resolve_drop_dir(&self, target: DropTarget) -> Option<std::path::PathBuf>;
    fn current_explorer_drop_dir(&self) -> Option<std::path::PathBuf>;
    fn selected_explorer_files(&self) -> anyhow::Result<Vec<std::path::PathBuf>>;
}

#[derive(Debug, Default)]
pub struct SystemShellDropBackend;

impl ShellDropBackend for SystemShellDropBackend {
    fn sample_drop_target(&self) -> Option<DropTarget> {
        platform::sample_drop_target()
    }

    fn resolve_drop_dir(&self, target: DropTarget) -> Option<std::path::PathBuf> {
        platform::resolve_drop_dir(target)
    }

    fn current_explorer_drop_dir(&self) -> Option<std::path::PathBuf> {
        platform::current_explorer_drop_dir()
    }

    fn selected_explorer_files(&self) -> anyhow::Result<Vec<std::path::PathBuf>> {
        platform::selected_explorer_files()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::platform::{folder_script, selection_script};

    #[test]
    fn scripts_embed_sampled_hwnds_and_avoid_addtype() {
        let selection = selection_script(1234, 5678, true);
        assert!(selection.contains("1234"));
        assert!(selection.contains("5678"));
        assert!(!selection.contains("Add-Type"));
        assert!(selection.contains("GetFolderPath('Desktop')"));

        let selection_no_desktop = selection_script(1234, 5678, false);
        assert!(!selection_no_desktop.contains("GetFolderPath"));

        let folder = folder_script(4321);
        assert!(folder.contains("4321"));
        assert!(!folder.contains("Add-Type"));
    }
}
