use super::{DeviceCard, ScreenPosition};
use serde::{Deserialize, Serialize};

/// 8: everything between paired machines is encrypted. Older versions cannot
/// connect any more.
pub const PROTOCOL_VERSION: u32 = 8;

/// A cursor position in the *receiving* machine's desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CursorPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipItem {
    Text {
        text: String,
    },
    ImagePng {
        png_base64: String,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardMessage {
    pub message_id: String,
    pub origin_device_id: String,
    pub created_at_epoch_s: u64,
    pub item: ClipItem,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferFile {
    pub relative_path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferStart {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub created_at_epoch_s: u64,
    pub files: Vec<FileTransferFile>,
    /// Folders without any file in them, so a dragged tree arrives complete.
    #[serde(default)]
    pub empty_directories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferChunk {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub relative_path: String,
    pub offset: u64,
    /// Travels next to the JSON, not in it.
    #[serde(skip)]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferComplete {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
}

/// Receiver's verdict on a transfer, so the sender never reports "done" for
/// files that were only queued.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferResult {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub ok: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferCancel {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
}

/// Tells the sender how much has been written, which also paces it: only a
/// little data is ever in flight, so mouse motion never queues behind files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferProgress {
    pub transfer_id: String,
    pub source_device_id: String,
    pub target_device_id: String,
    pub received_bytes: u64,
}

/// "The cursor arriving on your screen is carrying these files of mine."
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDragOffer {
    pub source_device_id: String,
    pub target_device_id: String,
    /// Dragged items (a folder counts once).
    pub items: usize,
    /// Name of the first item, for the badge next to the cursor.
    pub label: String,
}

/// "Your files were dropped on my screen; send them."
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDragRelease {
    pub source_device_id: String,
    pub target_device_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Extra1,
    Extra2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputEvent {
    KeyDown {
        key: String,
        #[serde(default)]
        scan_code: Option<u16>,
        #[serde(default)]
        extended: bool,
    },
    KeyUp {
        key: String,
        #[serde(default)]
        scan_code: Option<u16>,
        #[serde(default)]
        extended: bool,
    },
    MouseMove {
        dx: i32,
        dy: i32,
    },
    MouseButtonDown {
        button: MouseButton,
    },
    MouseButtonUp {
        button: MouseButton,
    },
    MouseWheel {
        delta_x: i32,
        delta_y: i32,
    },
}

impl InputEvent {
    pub fn is_keyboard(&self) -> bool {
        matches!(self, Self::KeyDown { .. } | Self::KeyUp { .. })
    }

    pub fn is_mouse(&self) -> bool {
        !self.is_keyboard()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputPacket {
    pub source_device_id: String,
    pub target_device_id: String,
    pub event: InputEvent,
    pub sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsEnvelope {
    Hello {
        device: DeviceCard,
        /// Sender's keyboard destination Lamport epoch, so a restarted peer
        /// (back at 0) catches up before its first claim.
        #[serde(default)]
        keyboard_epoch: u64,
    },
    Clipboard {
        message: ClipboardMessage,
    },
    FileTransferStart {
        transfer: FileTransferStart,
    },
    FileTransferChunk {
        chunk: FileTransferChunk,
    },
    FileTransferComplete {
        complete: FileTransferComplete,
    },
    FileTransferResult {
        result: FileTransferResult,
    },
    FileTransferProgress {
        progress: FileTransferProgress,
    },
    FileTransferCancel {
        cancel: FileTransferCancel,
    },
    FileDragOffer {
        offer: FileDragOffer,
    },
    FileDragRelease {
        release: FileDragRelease,
    },
    Input {
        packet: InputPacket,
    },
    ControlHandoff {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
        /// Where the cursor enters the receiver's desktop. Absent when
        /// control was handed over by a button.
        #[serde(default)]
        entry: Option<CursorPoint>,
    },
    ControlHandoffAck {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
    },
    ControlReturn {
        source_device_id: String,
        target_device_id: String,
        boundary: ScreenPosition,
        /// Where the shared keyboard destination now lives: the sender's id
        /// ("focus stays with me") or the receiver's id ("the cursor came
        /// home to you"). Empty (legacy peers) is treated as the receiver.
        #[serde(default)]
        destination_device_id: String,
        /// Lamport epoch of the keyboard destination decision this message
        /// carries. A claim (destination == sender) is applied only if
        /// `(keyboard_epoch, sender)` is >= the receiver's latest, so
        /// concurrent claims converge. 0 (legacy peers) is always applied.
        #[serde(default)]
        keyboard_epoch: u64,
        /// Where the cursor re-enters the receiver's desktop.
        #[serde(default)]
        entry: Option<CursorPoint>,
    },
    ControlCancel {
        source_device_id: String,
        reason: String,
    },
    Ping {
        ts: u64,
    },
    Pong {
        ts: u64,
    },
    Unpair,
}
