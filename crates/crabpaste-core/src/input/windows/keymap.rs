use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12,
    VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HANGUL, VK_HANJA, VK_HOME,
    VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
    VK_SPACE, VK_TAB, VK_UP,
};

macro_rules! vk_key_table {
    (
        primary: [ $( ($vk:ident, $name:literal) ),* $(,)? ],
        aliases: [ $( ($alias_vk:ident, $alias_name:literal) ),* $(,)? ]
    ) => {
        pub(super) fn key_name_from_vk(vk: u32) -> Option<String> {
            match vk as u16 {
                0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()),
                $( $vk => Some($name.to_string()), )*
                $( $alias_vk => Some($alias_name.to_string()), )*
                _ => None,
            }
        }

        pub(super) fn vk_from_key_name(key: &str) -> Option<u16> {
            if key.len() == 1 {
                let byte = key.as_bytes()[0];
                if byte.is_ascii_alphanumeric() {
                    return Some(u16::from(byte.to_ascii_uppercase()));
                }
            }

            match key {
                $( $name => Some($vk), )*
                _ => key
                    .strip_prefix("VK")
                    .and_then(|hex| u16::from_str_radix(hex, 16).ok()),
            }
        }
    };
}

vk_key_table! {
    primary: [
        (VK_RETURN, "Enter"),
        (VK_ESCAPE, "Escape"),
        (VK_TAB, "Tab"),
        (VK_BACK, "Backspace"),
        (VK_SPACE, "Space"),
        (VK_LEFT, "ArrowLeft"),
        (VK_RIGHT, "ArrowRight"),
        (VK_UP, "ArrowUp"),
        (VK_DOWN, "ArrowDown"),
        (VK_INSERT, "Insert"),
        (VK_DELETE, "Delete"),
        (VK_HOME, "Home"),
        (VK_END, "End"),
        (VK_PRIOR, "PageUp"),
        (VK_NEXT, "PageDown"),
        (VK_CONTROL, "Control"),
        (VK_MENU, "Alt"),
        (VK_LSHIFT, "Shift"),
        (VK_LWIN, "Meta"),
        (VK_SNAPSHOT, "PrintScreen"),
        (VK_HANGUL, "HangulMode"),
        (VK_HANJA, "HanjaMode"),
        (VK_F1, "F1"),
        (VK_F2, "F2"),
        (VK_F3, "F3"),
        (VK_F4, "F4"),
        (VK_F5, "F5"),
        (VK_F6, "F6"),
        (VK_F7, "F7"),
        (VK_F8, "F8"),
        (VK_F9, "F9"),
        (VK_F10, "F10"),
        (VK_F11, "F11"),
        (VK_F12, "F12"),
    ],
    aliases: [
        (VK_LCONTROL, "Control"),
        (VK_RCONTROL, "Control"),
        (VK_LMENU, "Alt"),
        (VK_RMENU, "Alt"),
        (VK_SHIFT, "Shift"),
        (VK_RSHIFT, "Shift"),
        (VK_RWIN, "Meta"),
    ]
}
