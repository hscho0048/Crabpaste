use crate::types::InputEvent;

#[derive(Debug, Clone, Copy, Default)]
pub struct MousePosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScreenSize {
    pub width: i32,
    pub height: i32,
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
    pub mouse_position: Option<MousePosition>,
    pub modifiers: InputModifiers,
}

#[cfg(windows)]
mod platform;

#[cfg(not(windows))]
mod platform {
    use super::{CapturedInput, InputEvent, MousePosition, ScreenSize};
    use anyhow::Result;
    use tokio::sync::mpsc::UnboundedSender;

    pub struct InputCaptureHandle;

    pub fn start_capture(_tx: UnboundedSender<CapturedInput>) -> Result<InputCaptureHandle> {
        Ok(InputCaptureHandle)
    }

    pub fn set_remote_control_enabled(_enabled: bool) {}

    pub fn set_input_blocking(_keyboard: bool, _mouse: bool) {}

    pub fn inject_event(_event: &InputEvent) -> Result<()> {
        Ok(())
    }

    pub fn primary_screen_size() -> Option<ScreenSize> {
        None
    }

    pub fn current_mouse_position() -> Option<MousePosition> {
        None
    }

    pub fn set_mouse_position(_position: MousePosition) -> bool {
        false
    }
}

pub use platform::{
    current_mouse_position, inject_event, primary_screen_size, set_input_blocking,
    set_mouse_position, set_remote_control_enabled, start_capture, InputCaptureHandle,
};
