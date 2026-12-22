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
            share_keyboard: true,
            share_mouse: true,
            input_mode: InputShareMode::Full,
            pause_all: false,
        }
    }
}

/// What makes this machine take the shared keyboard back from another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyboardFollow {
    /// Any deliberate use of this machine's mouse: movement, wheel, click.
    #[default]
    Motion,
    /// Only a click, so brushing a trackpad can never redirect typing.
    Click,
}

pub const EDGE_RESISTANCE_MAX_PX: u32 = 600;

/// How crossing between screens feels. Belongs to this machine only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputTuning {
    /// Extra outward motion needed before the cursor leaves this screen.
    pub edge_resistance_px: u32,
    /// Lets the cursor slip into a neighbouring screen even where the two
    /// edges do not line up (like Windows' "ease cursor movement").
    pub ease_edges: bool,
    /// Compensates for different display scaling, so the same hand motion
    /// covers the same apparent distance on both machines.
    pub match_display_scale: bool,
    pub keyboard_follow: KeyboardFollow,
}

impl Default for InputTuning {
    fn default() -> Self {
        Self {
            edge_resistance_px: 0,
            ease_edges: true,
            match_display_scale: true,
            keyboard_follow: KeyboardFollow::Motion,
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
    pub edge_resistance_px: Option<u32>,
    pub ease_edges: Option<bool>,
    pub match_display_scale: Option<bool>,
    pub keyboard_follow: Option<KeyboardFollow>,
    pub close_to_tray: Option<bool>,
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
    /// Exact spot chosen on the arrangement canvas. Without it (older
    /// settings) `position` alone centers the device on that side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<LayoutPlacement>,
    /// Decides which side's edit of this pair wins.
    #[serde(default)]
    pub updated_at_ms: u64,
}

/// Top-left corner of a device's desktop in the owner's desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayoutPlacement {
    pub x: i32,
    pub y: i32,
    /// Owner pixels per device pixel (differs with display scaling).
    pub scale: f32,
}

/// One physical display in its machine's virtual-desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// 1.0 = 100%.
    pub scale: f32,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}
