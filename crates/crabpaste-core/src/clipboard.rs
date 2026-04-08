use crate::types::ClipItem;
use anyhow::{anyhow, Context, Result};
use arboard::{Clipboard, ImageData};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{DynamicImage, ImageFormat, RgbaImage};
use std::borrow::Cow;
use std::io::Cursor;
use std::sync::mpsc::{self, Sender};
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
    Apply { item: ClipItem },
}

#[derive(Clone)]
pub struct ClipboardWorkerHandle {
    pub apply_tx: Sender<ClipboardCommand>,
}

pub fn start_worker(
    poll_interval: Duration,
    allow_images: bool,
    out_tx: UnboundedSender<ClipboardObserved>,
) -> Result<ClipboardWorkerHandle> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<ClipboardCommand>();

    thread::Builder::new()
        .name("crabpaste-clipboard".to_string())
        .spawn(move || {
            let mut clipboard = loop {
                match Clipboard::new() {
                    Ok(clipboard) => break clipboard,
                    Err(err) => {
                        eprintln!("crabpaste: clipboard init failed: {err}");
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            };

            let mut suppress_once: Option<String> = None;
            let mut last_seen = read_clipboard(&mut clipboard, allow_images)
                .ok()
                .map(|item| fingerprint_item(&item));

            loop {
                while let Ok(command) = cmd_rx.try_recv() {
                    match command {
                        ClipboardCommand::Apply { item } => {
                            let fp = fingerprint_item(&item);
                            match apply_clipboard(&mut clipboard, &item) {
                                Ok(()) => {
                                    suppress_once = Some(fp.clone());
                                    last_seen = Some(fp);
                                }
                                Err(err) => {
                                    eprintln!(
                                        "crabpaste: failed to apply remote clipboard item: {err}"
                                    );
                                }
                            }
                        }
                    }
                }

                if let Ok(item) = read_clipboard(&mut clipboard, allow_images) {
                    let fp = fingerprint_item(&item);
                    if last_seen.as_deref() != Some(fp.as_str()) {
                        let is_suppressed = suppress_once.as_deref() == Some(fp.as_str());
                        last_seen = Some(fp.clone());
                        if is_suppressed {
                            suppress_once = None;
                        } else {
                            let _ = out_tx.send(ClipboardObserved {
                                item,
                                fingerprint: fp,
                            });
                        }
                    }
                }

                thread::sleep(poll_interval);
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

fn read_clipboard(clipboard: &mut Clipboard, allow_images: bool) -> Result<ClipItem> {
    if let Ok(text) = clipboard.get_text() {
        if !text.is_empty() {
            return Ok(ClipItem::Text { text });
        }
    }

    if allow_images {
        if let Ok(image) = clipboard.get_image() {
            return image_data_to_clip_item(image);
        }
    }

    Err(anyhow!("clipboard has no supported data"))
}

fn apply_clipboard(clipboard: &mut Clipboard, item: &ClipItem) -> Result<()> {
    match item {
        ClipItem::Text { text } => clipboard
            .set_text(text.clone())
            .context("failed to write text to clipboard"),
        ClipItem::ImagePng {
            png_base64,
            width,
            height,
        } => {
            let image = clip_item_to_image_data(png_base64, *width, *height)?;
            clipboard
                .set_image(image)
                .context("failed to write image to clipboard")
        }
    }
}

fn image_data_to_clip_item(image: ImageData<'static>) -> Result<ClipItem> {
    let width = image.width as u32;
    let height = image.height as u32;
    let bytes = image.bytes.into_owned();
    let rgba = RgbaImage::from_raw(width, height, bytes.to_vec())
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
            "decoded image size mismatch: expected {}x{}, got {}x{}",
            expected_width,
            expected_height,
            width,
            height
        ));
    }

    Ok(ImageData {
        width: width as usize,
        height: height as usize,
        bytes: Cow::Owned(rgba.into_raw()),
    })
}
