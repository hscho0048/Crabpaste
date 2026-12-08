use crate::types::ClipItem;
use anyhow::{anyhow, Context, Result};
use arboard::{Clipboard, ImageData};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::borrow::Cow;
use std::io::Cursor;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone)]
pub struct ClipboardObserved {
    pub item: ClipItem,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
pub enum ClipboardCommand {
    Apply {
        item: ClipItem,
    },
    UpdateConfig {
        poll_interval: Duration,
        allow_images: bool,
    },
    Shutdown,
}

#[derive(Clone)]
pub struct ClipboardWorkerHandle {
    pub apply_tx: Sender<ClipboardCommand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawClipboardKey {
    Text(blake3::Hash),
    Image(blake3::Hash),
}

struct ClipboardWorkerState {
    clipboard: Clipboard,
    poll_interval: Duration,
    allow_images: bool,
    last_seen: Option<RawClipboardKey>,
}

impl ClipboardWorkerState {
    fn handle_command(&mut self, command: ClipboardCommand) -> bool {
        match command {
            ClipboardCommand::Apply { item } => match apply_clipboard(&mut self.clipboard, &item) {
                Ok(raw_key) => {
                    // Re-read the clipboard after writing so platform DIB
                    // normalization does not echo the applied image back out.
                    self.last_seen =
                        read_raw_key(&mut self.clipboard, self.allow_images).or(Some(raw_key));
                }
                Err(err) => {
                    tracing::warn!("failed to apply remote clipboard item: {err}");
                }
            },
            ClipboardCommand::UpdateConfig {
                poll_interval,
                allow_images,
            } => {
                self.poll_interval = poll_interval;
                self.allow_images = allow_images;
            }
            ClipboardCommand::Shutdown => return true,
        }
        false
    }
}

pub fn start_worker(
    mut poll_interval: Duration,
    mut allow_images: bool,
    out_tx: UnboundedSender<ClipboardObserved>,
) -> Result<ClipboardWorkerHandle> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<ClipboardCommand>();

    thread::Builder::new()
        .name("crabpaste-clipboard".to_string())
        .spawn(move || {
            let clipboard = loop {
                match Clipboard::new() {
                    Ok(clipboard) => break clipboard,
                    Err(err) => {
                        tracing::warn!("clipboard init failed: {err}");
                        match cmd_rx.recv_timeout(Duration::from_secs(1)) {
                            Ok(ClipboardCommand::Shutdown)
                            | Err(RecvTimeoutError::Disconnected) => return,
                            Ok(ClipboardCommand::UpdateConfig {
                                poll_interval: new_interval,
                                allow_images: new_allow_images,
                            }) => {
                                poll_interval = new_interval;
                                allow_images = new_allow_images;
                            }
                            Ok(ClipboardCommand::Apply { .. }) | Err(RecvTimeoutError::Timeout) => {
                            }
                        }
                    }
                }
            };

            let mut state = ClipboardWorkerState {
                clipboard,
                poll_interval,
                allow_images,
                last_seen: None,
            };
            state.last_seen = read_raw_key(&mut state.clipboard, state.allow_images);

            loop {
                while let Ok(command) = cmd_rx.try_recv() {
                    if state.handle_command(command) {
                        return;
                    }
                }

                if let Some((raw_key, observed)) =
                    poll_clipboard(&mut state.clipboard, state.allow_images, state.last_seen)
                {
                    state.last_seen = Some(raw_key);
                    let _ = out_tx.send(observed);
                }

                match cmd_rx.recv_timeout(state.poll_interval) {
                    Ok(command) => {
                        if state.handle_command(command) {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .context("failed to start clipboard worker thread")?;

    Ok(ClipboardWorkerHandle { apply_tx: cmd_tx })
}

pub fn fingerprint_item(item: &ClipItem) -> String {
    let hash = match item {
        ClipItem::Text { text } => blake3::hash(text.as_bytes()),
        ClipItem::ImagePng { png_base64, .. } => blake3::hash(png_base64.as_bytes()),
    };
    hash.to_hex().to_string()
}

fn raw_image_hash(width: usize, height: usize, bytes: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(width as u64).to_le_bytes());
    hasher.update(&(height as u64).to_le_bytes());
    hasher.update(bytes);
    hasher.finalize()
}

fn read_raw_key(clipboard: &mut Clipboard, allow_images: bool) -> Option<RawClipboardKey> {
    if let Ok(text) = clipboard.get_text() {
        if !text.is_empty() {
            return Some(RawClipboardKey::Text(blake3::hash(text.as_bytes())));
        }
    }

    if allow_images {
        if let Ok(image) = clipboard.get_image() {
            return Some(RawClipboardKey::Image(raw_image_hash(
                image.width,
                image.height,
                &image.bytes,
            )));
        }
    }

    None
}

fn poll_clipboard(
    clipboard: &mut Clipboard,
    allow_images: bool,
    last_seen: Option<RawClipboardKey>,
) -> Option<(RawClipboardKey, ClipboardObserved)> {
    if let Ok(text) = clipboard.get_text() {
        if !text.is_empty() {
            let hash = blake3::hash(text.as_bytes());
            let key = RawClipboardKey::Text(hash);
            if last_seen == Some(key) {
                return None;
            }
            let item = ClipItem::Text { text };
            let fingerprint = hash.to_hex().to_string();
            return Some((key, ClipboardObserved { item, fingerprint }));
        }
    }

    if allow_images {
        if let Ok(image) = clipboard.get_image() {
            let key =
                RawClipboardKey::Image(raw_image_hash(image.width, image.height, &image.bytes));
            if last_seen == Some(key) {
                return None;
            }
            if let Ok(item) = image_data_to_clip_item(image) {
                let fingerprint = fingerprint_item(&item);
                return Some((key, ClipboardObserved { item, fingerprint }));
            }
        }
    }

    None
}

fn apply_clipboard(clipboard: &mut Clipboard, item: &ClipItem) -> Result<RawClipboardKey> {
    match item {
        ClipItem::Text { text } => {
            clipboard
                .set_text(text.clone())
                .context("failed to write text to clipboard")?;
            Ok(RawClipboardKey::Text(blake3::hash(text.as_bytes())))
        }
        ClipItem::ImagePng {
            png_base64,
            width,
            height,
        } => {
            let image = clip_item_to_image_data(png_base64, *width, *height)?;
            let key =
                RawClipboardKey::Image(raw_image_hash(image.width, image.height, &image.bytes));
            clipboard
                .set_image(image)
                .context("failed to write image to clipboard")?;
            Ok(key)
        }
    }
}

fn image_data_to_clip_item(image: ImageData<'static>) -> Result<ClipItem> {
    let width = image.width as u32;
    let height = image.height as u32;
    let bytes = image.bytes.into_owned();
    let rgba = RgbaImage::from_raw(width, height, bytes)
        .ok_or_else(|| anyhow!("clipboard image buffer shape mismatch"))?;
    let dyn_img = DynamicImage::ImageRgba8(rgba);
    let mut cursor = Cursor::new(Vec::new());
    dyn_img
        .write_to(&mut cursor, ImageFormat::Png)
        .context("failed to encode clipboard image as PNG")?;
    Ok(ClipItem::ImagePng {
        png_base64: STANDARD.encode(cursor.into_inner()),
        width,
        height,
    })
}

fn clip_item_to_image_data(
    png_base64: &str,
    expected_width: u32,
    expected_height: u32,
) -> Result<ImageData<'static>> {
    let png_bytes = STANDARD
        .decode(png_base64)
        .context("failed to decode base64 PNG payload")?;
    let rgba = image::load_from_memory_with_format(&png_bytes, ImageFormat::Png)
        .context("failed to decode PNG payload")?
        .to_rgba8();

    let (width, height) = rgba.dimensions();
    if width != expected_width || height != expected_height {
        return Err(anyhow!(
            "decoded image size mismatch: expected {expected_width}x{expected_height}, got {width}x{height}"
        ));
    }

    Ok(ImageData {
        width: width as usize,
        height: height as usize,
        bytes: Cow::Owned(rgba.into_raw()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_image_hash_changes_with_dimensions_or_pixels() {
        let a = raw_image_hash(2, 2, &[1, 2, 3, 4]);
        let b = raw_image_hash(2, 2, &[1, 2, 3, 5]);
        let c = raw_image_hash(4, 1, &[1, 2, 3, 4]);
        assert_ne!(a, b);
        assert_ne!(a, c);
    }
}
