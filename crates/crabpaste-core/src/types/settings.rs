use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareSettings {
    pub share_clipboard: bool,
    pub share_keyboard: bool,
    pub share_mouse: bool,
    #[serde(default)]
    pub input_mode: InputShareMode,
    pub pause_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputShareMode {
    Off,
    #[default]
    Full,
    KeyboardOnly,
    MouseOnly,
}

impl Default for ShareSettings {
    fn default() -> Self {
        Self {
            share_clipboard: true,
            share_keyboard: false,
            share_mouse: false,
            input_mode: InputShareMode::Full,
            pause_all: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceUpdate {
    pub device_name: Option<String>,
    pub poll_interval_ms: Option<u64>,
    pub allow_images: Option<bool>,
    pub mouse_speed_percent: Option<u32>,
    pub share_clipboard: Option<bool>,
    pub share_keyboard: Option<bool>,
    pub share_mouse: Option<bool>,
    pub input_mode: Option<InputShareMode>,
    pub pause_all: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenPosition {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenLayout {
    pub device_id: String,
    pub device_name: String,
    pub position: ScreenPosition,
    pub width: u32,
    pub height: u32,
    pub dpi_scale: f32,
    pub is_primary: bool,
}
