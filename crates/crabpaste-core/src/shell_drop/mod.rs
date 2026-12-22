//! File drags as the Windows shell sees them: noticing one, taking its files,
//! and finding the folder under the cursor when files from another machine are
//! dropped here.

use std::path::PathBuf;

/// What sits under the cursor, sampled cheaply at the moment of the drop. The
/// cursor keeps moving while the folder is being looked up.
#[derive(Debug, Clone, Copy)]
pub enum DropTarget {
    Desktop,
    Window(isize),
}

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(not(windows))]
mod platform {
    use super::DropTarget;
    use std::path::PathBuf;

    pub fn is_file_drag_active() -> bool {
        false
    }

    pub fn catch_dragged_files() -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn sample_drop_target() -> Option<DropTarget> {
        None
    }

    pub fn resolve_drop_dir(_target: DropTarget) -> Option<PathBuf> {
        None
    }
}

pub trait ShellDropBackend: Send + Sync {
    /// An app on this machine is in the middle of a drag and drop.
    fn is_file_drag_active(&self) -> bool;
    /// Ends the running drag by dropping it on a window of ours; returns the
    /// dropped files and folders, or nothing for other drags. Blocks for some
    /// tens of milliseconds.
    fn catch_dragged_files(&self) -> Vec<PathBuf>;
    /// Cheap enough for the input path.
    fn sample_drop_target(&self) -> Option<DropTarget>;
    /// Folder shown by the sampled target. Blocking.
    fn resolve_drop_dir(&self, target: DropTarget) -> Option<PathBuf>;
}

#[derive(Debug, Default)]
pub struct SystemShellDropBackend;

impl ShellDropBackend for SystemShellDropBackend {
    fn is_file_drag_active(&self) -> bool {
        platform::is_file_drag_active()
    }

    fn catch_dragged_files(&self) -> Vec<PathBuf> {
        platform::catch_dragged_files()
    }

    fn sample_drop_target(&self) -> Option<DropTarget> {
        platform::sample_drop_target()
    }

    fn resolve_drop_dir(&self, target: DropTarget) -> Option<PathBuf> {
        platform::resolve_drop_dir(target)
    }
}
