pub mod api;
pub mod debug;
pub mod peer;
pub mod protocol;
pub mod settings;

pub use api::*;
pub use debug::*;
pub use peer::*;
pub use protocol::*;
pub use settings::*;

#[cfg(test)]
mod tests {
    use super::{InputEvent, InputShareMode, PreferenceUpdate, ShareSettings};
    use serde_json::json;

    #[test]
    fn preference_update_accepts_camel_case_fields() {
        let update: PreferenceUpdate = serde_json::from_value(json!({
            "deviceName": "Desk",
            "pollIntervalMs": 250,
            "allowImages": false,
            "shareClipboard": false,
            "shareKeyboard": true,
            "shareMouse": true,
            "inputMode": "keyboard_only",
            "pauseAll": true
        }))
        .expect("preference update should deserialize");

        assert_eq!(update.device_name.as_deref(), Some("Desk"));
        assert_eq!(update.poll_interval_ms, Some(250));
        assert_eq!(update.allow_images, Some(false));
        assert_eq!(update.share_clipboard, Some(false));
        assert_eq!(update.share_keyboard, Some(true));
        assert_eq!(update.share_mouse, Some(true));
        assert_eq!(update.input_mode, Some(InputShareMode::KeyboardOnly));
        assert_eq!(update.pause_all, Some(true));
    }

    #[test]
    fn share_settings_defaults_missing_input_mode_to_full() {
        let settings: ShareSettings = serde_json::from_value(json!({
            "share_clipboard": true,
            "share_keyboard": true,
            "share_mouse": true,
            "pause_all": false
        }))
        .expect("share settings should keep old config compatibility");

        assert_eq!(settings.input_mode, InputShareMode::Full);
    }

    #[test]
    fn input_event_reports_keyboard_or_mouse_category() {
        assert!(InputEvent::KeyDown {
            key: "a".to_string(),
            scan_code: Some(0x1e),
            extended: false,
        }
        .is_keyboard());
        assert!(InputEvent::MouseMove { dx: 1, dy: -2 }.is_mouse());
    }
}
