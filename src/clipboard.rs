use std::borrow::Cow;

use arboard::{Clipboard, Error, ImageData};

use crate::models::{MAX_ITEM_BYTES, MAX_RAW_IMAGE_BYTES};

pub enum ClipboardContent {
    Text(String),
    /// Native macOS PNG bytes straight from `NSPasteboard` (zero re-encoding).
    ImagePng(Vec<u8>),
    /// Fallback raw RGBA pixels (e.g. TIFF/bitmap clipboard images).
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

pub enum ReadOutcome {
    Content(ClipboardContent),
    /// Present on clipboard, but exceeds `MAX_ITEM_BYTES` (do not retry).
    Oversized,
    /// Empty or still being finalized by the source app (eligible for retry).
    NotReady,
}

pub struct SystemClipboard {
    inner: Clipboard,
}

impl SystemClipboard {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            inner: Clipboard::new()?,
        })
    }

    /// Reads plain text, native PNG bytes, or fallback raw image from the clipboard.
    /// Text is checked first because many apps place both text and a snapshot preview.
    pub fn read(&mut self) -> ReadOutcome {
        if let Ok(text) = self.inner.get_text() {
            if !text.is_empty() {
                return if text.len() <= MAX_ITEM_BYTES {
                    ReadOutcome::Content(ClipboardContent::Text(text))
                } else {
                    ReadOutcome::Oversized
                };
            }
        }

        // Fast path on macOS: read native PNG bytes directly (no RGBA decode/re-encode!).
        if let Some(png_len) = crate::platform::pasteboard_png_len() {
            if png_len > MAX_ITEM_BYTES {
                return ReadOutcome::Oversized;
            }
            if png_len > 0 {
                if let Some(bytes) = crate::platform::read_pasteboard_png(MAX_ITEM_BYTES) {
                    return ReadOutcome::Content(ClipboardContent::ImagePng(bytes));
                }
            }
        }

        // Fallback path for non-PNG clipboard images (e.g., TIFF / Preview / older apps).
        if let Ok(img) = self.inner.get_image() {
            if img.width > 0 && img.height > 0 && !img.bytes.is_empty() {
                return if img.bytes.len() <= MAX_RAW_IMAGE_BYTES {
                    ReadOutcome::Content(ClipboardContent::Image {
                        width: img.width as u32,
                        height: img.height as u32,
                        rgba: img.bytes.into_owned(),
                    })
                } else {
                    ReadOutcome::Oversized
                };
            }
        }

        ReadOutcome::NotReady
    }

    pub fn write_text(&mut self, text: &str) -> Result<(), String> {
        self.inner
            .set_text(text.to_owned())
            .map_err(|e| format!("Failed to restore text to clipboard: {e}"))
    }

    pub fn write_image(&mut self, width: u32, height: u32, rgba: Vec<u8>) -> Result<(), String> {
        let img = ImageData {
            width: width as usize,
            height: height as usize,
            bytes: Cow::Owned(rgba),
        };
        self.inner
            .set_image(img)
            .map_err(|e| format!("Failed to restore image to clipboard: {e}"))
    }
}
