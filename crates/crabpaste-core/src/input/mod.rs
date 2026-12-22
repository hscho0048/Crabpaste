use crate::types::{InputEvent, InputPlatformDebug, InputShareMode, MonitorInfo, ShareSettings};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MousePosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InputModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone)]
pub struct CapturedInput {
    pub event: InputEvent,
    /// For motion: where the cursor would go if the desktop had no edges.
    pub mouse_position: Option<MousePosition>,
    pub modifiers: InputModifiers,
    /// The hook kept this event from reaching the local OS. For keys it is
    /// latched at KeyDown and reused for repeats and the KeyUp, so a press
    /// and its release are always decided the same way.
    pub swallowed: bool,
}

pub fn keyboard_enabled(settings: &ShareSettings) -> bool {
    settings.share_keyboard
        && matches!(
            settings.input_mode,
            InputShareMode::Full | InputShareMode::KeyboardOnly
        )
}

pub fn mouse_enabled(settings: &ShareSettings) -> bool {
    settings.share_mouse
        && matches!(
            settings.input_mode,
            InputShareMode::Full | InputShareMode::MouseOnly
        )
}

#[cfg(windows)]
#[path = "windows/mod.rs"]
mod platform;

#[cfg(not(windows))]
mod platform {
    use super::{CapturedInput, InputEvent, MousePosition};
    use crate::types::{InputPlatformDebug, MonitorInfo};
    use anyhow::Result;
    use tokio::sync::mpsc::UnboundedSender;

    pub struct InputCaptureHandle;

    impl InputCaptureHandle {
        pub fn is_finished(&self) -> bool {
            false
        }
    }

    pub fn start_capture(_tx: UnboundedSender<CapturedInput>) -> Result<InputCaptureHandle> {
        Ok(InputCaptureHandle)
    }

    pub fn set_remote_control_enabled(_enabled: bool) {}

    pub fn set_input_blocking(_keyboard: bool, _mouse: bool) {}

    pub fn is_default_input_desktop_active() -> bool {
        true
    }

    pub fn debug_snapshot() -> InputPlatformDebug {
        InputPlatformDebug {
            input_desktop_name: Some("Default".to_string()),
            input_desktop_is_default: true,
            ..InputPlatformDebug::default()
        }
    }

    pub fn inject_event(_event: &InputEvent) -> Result<()> {
        Ok(())
    }

    pub fn current_mouse_position() -> Option<MousePosition> {
        None
    }

    pub fn set_mouse_position(_position: MousePosition) -> bool {
        false
    }

    pub fn monitors() -> Vec<MonitorInfo> {
        Vec::new()
    }

    pub fn cursor_confined() -> bool {
        false
    }

    pub fn show_drag_badge(_text: Option<&str>) {}

    pub fn prepare_process() {}

    pub fn repair_silent_hooks() -> bool {
        false
    }
}

pub use platform::{
    current_mouse_position, cursor_confined, debug_snapshot, inject_event,
    is_default_input_desktop_active, monitors, prepare_process, repair_silent_hooks,
    set_input_blocking, set_mouse_position, set_remote_control_enabled, show_drag_badge,
    start_capture, InputCaptureHandle,
};

pub trait InputBackend: Send + Sync {
    fn set_remote_control_enabled(&self, enabled: bool);
    fn set_input_blocking(&self, keyboard: bool, mouse: bool);
    fn inject_event(&self, event: &InputEvent) -> Result<()>;
    /// Physical displays of this machine.
    fn monitors(&self) -> Vec<MonitorInfo>;
    fn current_mouse_position(&self) -> Option<MousePosition>;
    fn set_mouse_position(&self, position: MousePosition) -> bool;
    fn debug_snapshot(&self) -> InputPlatformDebug;

    /// An app holds the cursor inside part of the desktop (games).
    fn cursor_confined(&self) -> bool {
        false
    }

    /// Shows or hides a small label that follows the cursor.
    fn show_drag_badge(&self, _text: Option<&str>) {}
}

#[derive(Debug, Default)]
pub struct SystemInputBackend;

impl InputBackend for SystemInputBackend {
    fn set_remote_control_enabled(&self, enabled: bool) {
        platform::set_remote_control_enabled(enabled);
    }

    fn set_input_blocking(&self, keyboard: bool, mouse: bool) {
        platform::set_input_blocking(keyboard, mouse);
    }

    fn inject_event(&self, event: &InputEvent) -> Result<()> {
        platform::inject_event(event)
    }

    fn current_mouse_position(&self) -> Option<MousePosition> {
        platform::current_mouse_position()
    }

    fn set_mouse_position(&self, position: MousePosition) -> bool {
        platform::set_mouse_position(position)
    }

    fn debug_snapshot(&self) -> InputPlatformDebug {
        platform::debug_snapshot()
    }

    fn monitors(&self) -> Vec<MonitorInfo> {
        platform::monitors()
    }

    fn cursor_confined(&self) -> bool {
        platform::cursor_confined()
    }

    fn show_drag_badge(&self, text: Option<&str>) {
        platform::show_drag_badge(text);
    }
}

#[cfg(test)]
mod tests {
    use super::{keyboard_enabled, mouse_enabled};
    use crate::types::{InputShareMode, ShareSettings};

    fn settings(input_mode: InputShareMode) -> ShareSettings {
        ShareSettings {
            share_keyboard: true,
            share_mouse: true,
            input_mode,
            ..ShareSettings::default()
        }
    }

    #[test]
    fn input_mode_routes_keyboard_and_mouse_channels() {
        let full = settings(InputShareMode::Full);
        assert!(keyboard_enabled(&full));
        assert!(mouse_enabled(&full));

        let keyboard_only = settings(InputShareMode::KeyboardOnly);
        assert!(keyboard_enabled(&keyboard_only));
        assert!(!mouse_enabled(&keyboard_only));

        let mouse_only = settings(InputShareMode::MouseOnly);
        assert!(!keyboard_enabled(&mouse_only));
        assert!(mouse_enabled(&mouse_only));

        let off = settings(InputShareMode::Off);
        assert!(!keyboard_enabled(&off));
        assert!(!mouse_enabled(&off));
    }
}
