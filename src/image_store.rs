use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageFormat, RgbaImage};
use sha2::{Digest, Sha256};

use crate::macos::ensure_private_dir;
use crate::models::MAX_ITEM_BYTES;

const THUMB_MAX_WIDTH: u32 = 280;
const THUMB_MAX_HEIGHT: u32 = 160;

pub struct StoredImage {
    pub hash: String,
    pub width: u32,
    pub height: u32,
    pub png_byte_size: usize,
}

/// Manages content-addressed PNG images and thumbnails on the local filesystem.
/// Using the SHA-256 hash as the filename guarantees duplicate images are stored only once.
pub struct ImageStore {
    images_dir: PathBuf,
    thumbs_dir: PathBuf,
}

impl ImageStore {
    pub fn new(base_dir: &Path) -> std::io::Result<Self> {
        let images_dir = base_dir.join("images");
        let thumbs_dir = base_dir.join("thumbnails");
        ensure_private_dir(&images_dir)?;
        ensure_private_dir(&thumbs_dir)?;
        cleanup_stale_tmp_files(&images_dir);
        cleanup_stale_tmp_files(&thumbs_dir);
        Ok(Self {
            images_dir,
            thumbs_dir,
        })
    }

    pub fn image_path(&self, hash: &str) -> PathBuf {
        self.images_dir.join(format!("{hash}.png"))
    }

    pub fn thumb_path(&self, hash: &str) -> PathBuf {
        self.thumbs_dir.join(format!("{hash}.png"))
    }

    /// Computes a deterministic SHA-256 hash of raw RGBA bytes + dimensions.
    pub fn hash_rgba(width: u32, height: u32, rgba: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(width.to_le_bytes());
        hasher.update(height.to_le_bytes());
        hasher.update(rgba);
        bytes_to_hex(&hasher.finalize())
    }

    /// Saves already-encoded PNG bytes directly from macOS `NSPasteboard` with zero re-encoding.
    /// Much faster and lower-RAM for Retina screenshots than decoding to RGBA and re-encoding.
    pub fn save_png_bytes(&self, png_bytes: &[u8]) -> Result<StoredImage, String> {
        if png_bytes.len() > MAX_ITEM_BYTES {
            return Err(format!(
                "Image exceeds the {} MB limit",
                MAX_ITEM_BYTES / (1024 * 1024)
            ));
        }

        let hash = sha256_bytes(png_bytes);
        let full_path = self.image_path(&hash);
        let thumb_path = self.thumb_path(&hash);

        let full_ok = fs::metadata(&full_path).is_ok_and(|m| m.len() > 0);
        let thumb_ok = fs::metadata(&thumb_path).is_ok_and(|m| m.len() > 0);

        // Fast path: when both PNG and thumbnail already exist, read dimensions
        // directly from the 24-byte IHDR header with zero full-image decode.
        if full_ok && thumb_ok {
            if let Some((width, height)) = read_png_dimensions(png_bytes) {
                return Ok(StoredImage {
                    hash,
                    width,
                    height,
                    png_byte_size: png_bytes.len(),
                });
            }
        }

        let decoded = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
            .map_err(|e| format!("Failed to decode pasteboard PNG: {e}"))?;
        let width = decoded.width();
        let height = decoded.height();

        if !full_ok {
            write_atomic(&full_path, png_bytes)?;
        }
        if !thumb_ok {
            let thumb = decoded.thumbnail(THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT);
            let mut thumb_bytes = Vec::new();
            if thumb
                .write_to(&mut Cursor::new(&mut thumb_bytes), ImageFormat::Png)
                .is_ok()
            {
                let _ = write_atomic(&thumb_path, &thumb_bytes);
            }
        }

        Ok(StoredImage {
            hash,
            width,
            height,
            png_byte_size: png_bytes.len(),
        })
    }

    /// Saves the full PNG image and a small thumbnail if not already stored.
    /// Encodes in memory once and enforces the 10 MB per-item saved file size limit.
    /// Takes ownership of `rgba` so no extra pixel buffer clone is needed.
    pub fn save_rgba(&self, width: u32, height: u32, rgba: Vec<u8>) -> Result<StoredImage, String> {
        let hash = Self::hash_rgba(width, height, &rgba);
        let full_path = self.image_path(&hash);
        let thumb_path = self.thumb_path(&hash);

        let existing_size = fs::metadata(&full_path)
            .ok()
            .map(|m| m.len() as usize)
            .filter(|&len| len > 0);
        if let Some(size) = existing_size {
            let thumb_ok = fs::metadata(&thumb_path).is_ok_and(|m| m.len() > 0);
            if !thumb_ok {
                if let Some(img) = RgbaImage::from_raw(width, height, rgba) {
                    let thumb =
                        DynamicImage::ImageRgba8(img).thumbnail(THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT);
                    let mut thumb_bytes = Vec::new();
                    if thumb
                        .write_to(&mut Cursor::new(&mut thumb_bytes), ImageFormat::Png)
                        .is_ok()
                    {
                        let _ = write_atomic(&thumb_path, &thumb_bytes);
                    }
                }
            }
            return Ok(StoredImage {
                hash,
                width,
                height,
                png_byte_size: size,
            });
        }

        let img = RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| "Invalid RGBA image buffer dimensions".to_string())?;
        let dynamic = DynamicImage::ImageRgba8(img);

        // Encode once into memory so we can enforce MAX_ITEM_BYTES (10 MB) before touching disk.
        let mut png_bytes = Vec::new();
        dynamic
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .map_err(|e| format!("Failed to encode PNG image: {e}"))?;

        if png_bytes.len() > MAX_ITEM_BYTES {
            return Err(format!(
                "Image exceeds the {} MB limit",
                MAX_ITEM_BYTES / (1024 * 1024)
            ));
        }

        write_atomic(&full_path, &png_bytes)?;

        let thumb_ok = fs::metadata(&thumb_path).is_ok_and(|m| m.len() > 0);
        if !thumb_ok {
            let thumb = dynamic.thumbnail(THUMB_MAX_WIDTH, THUMB_MAX_HEIGHT);
            let mut thumb_bytes = Vec::new();
            if thumb
                .write_to(&mut Cursor::new(&mut thumb_bytes), ImageFormat::Png)
                .is_ok()
            {
                let _ = write_atomic(&thumb_path, &thumb_bytes);
            }
        }

        Ok(StoredImage {
            hash,
            width,
            height,
            png_byte_size: png_bytes.len(),
        })
    }

    /// Loads the full-resolution RGBA image bytes to restore to the clipboard.
    pub fn load_full_rgba(&self, hash: &str) -> Result<(u32, u32, Vec<u8>), String> {
        let path = self.image_path(hash);
        load_png_rgba(&path)
    }

    /// Loads the small thumbnail RGBA bytes for fast UI previews.
    pub fn load_thumb_rgba(&self, hash: &str) -> Result<(u32, u32, Vec<u8>), String> {
        let path = self.thumb_path(hash);
        if path.exists() {
            load_png_rgba(&path)
        } else {
            self.load_full_rgba(hash)
        }
    }

    /// Safely deletes the full image and thumbnail for an unused hash.
    pub fn delete(&self, hash: &str) {
        let _ = fs::remove_file(self.image_path(hash));
        let _ = fs::remove_file(self.thumb_path(hash));
    }

    /// Deletes all stored images and thumbnails except hashes currently pinned in SQLite.
    pub fn clear_except(&self, keep_hashes: &HashSet<String>) {
        clear_dir_except(&self.images_dir, keep_hashes);
        clear_dir_except(&self.thumbs_dir, keep_hashes);
    }

    /// Calculates total disk usage across `images/` and `thumbnails/`.
    pub fn total_disk_bytes(&self) -> u64 {
        dir_size(&self.images_dir) + dir_size(&self.thumbs_dir)
    }
}

pub fn sha256_bytes(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    bytes_to_hex(&digest)
}

pub fn sha256_text(text: &str) -> String {
    sha256_bytes(text.as_bytes())
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn read_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

pub fn load_png_rgba_from_path(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    load_png_rgba(path)
}

fn load_png_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let decoded = image::open(path)
        .map_err(|e| format!("Failed to decode stored image: {e}"))?
        .to_rgba8();
    let (w, h) = decoded.dimensions();
    Ok((w, h, decoded.into_raw()))
}

fn clear_dir_except(dir: &Path, keep_hashes: &HashSet<String>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let keep = path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| keep_hashes.contains(stem));
            if !keep {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("png.tmp");
    {
        let mut f = fs::File::create(&tmp)
            .map_err(|e| format!("Failed to create temp image file: {e}"))?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("Failed to write temp image file: {e}")
            })?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to finalize image file: {e}")
    })
}

fn cleanup_stale_tmp_files(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext == "tmp")
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_image_write_repairs_zero_byte_and_cleans_stale_tmp() {
        let base = std::env::temp_dir().join(format!(
            "clipmind-imgstore-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _store = ImageStore::new(&base).unwrap();
        let stale_tmp = base.join("images").join("leftover.png.tmp");
        fs::write(&stale_tmp, b"partial").unwrap();

        // Re-opening cleans up stale `.tmp` files.
        let store = ImageStore::new(&base).unwrap();
        assert!(!stale_tmp.exists());

        // Build a valid 2x2 PNG.
        let img = RgbaImage::from_pixel(2, 2, image::Rgba([10, 120, 220, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let hash = sha256_bytes(&png);

        // Simulate a prior crash leaving a 0-byte truncated file at the final hash path.
        fs::write(store.image_path(&hash), b"").unwrap();
        fs::write(store.thumb_path(&hash), b"").unwrap();

        let stored = store.save_png_bytes(&png).unwrap();
        assert_eq!(stored.width, 2);
        assert_eq!(stored.height, 2);
        assert_eq!(fs::read(store.image_path(&hash)).unwrap(), png);
        assert!(fs::metadata(store.thumb_path(&hash)).unwrap().len() > 0);
        assert!(!store.image_path(&hash).with_extension("png.tmp").exists());
        assert_eq!(read_png_dimensions(&png), Some((2, 2)));
        assert_eq!(read_png_dimensions(b"not a png"), None);

        let _ = fs::remove_dir_all(&base);
    }
}
