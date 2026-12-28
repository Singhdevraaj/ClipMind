use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use directories::ProjectDirs;

use crate::classifier;
use crate::clipboard::{ClipboardContent, ReadOutcome, SystemClipboard};
use crate::database::Database;
use crate::image_store::{sha256_bytes, sha256_text, ImageStore};
use crate::macos::ensure_private_dir;
use crate::models::{AppSettings, ClipItem, ClipKind, HistoryFilter, StorageStats};
use crate::screenshot_source::{self, SourceContext};

pub enum PollResult {
    None,
    SavedText(i64),
    SavedImage(i64, PathBuf),
    SkippedSecret,
}

pub enum BundleCopyOutcome {
    Files(usize),
    TextJoined(usize),
}

const MAX_PASTEBOARD_RETRIES: u8 = 5;

/// Central manager tying together SQLite history, local image files, and the clipboard.
pub struct HistoryManager {
    pub data_dir: PathBuf,
    db: Database,
    images: ImageStore,
    last_change_count: isize,
    pending_change_count: Option<isize>,
    pending_retries: u8,
}

impl HistoryManager {
    pub fn open_default() -> Result<Self, String> {
        let proj = ProjectDirs::from("com", "clipmind", "app")
            .ok_or_else(|| "Could not locate macOS Application Support directory".to_string())?;
        let data_dir = proj.data_dir().to_path_buf();
        Self::open_at(data_dir)
    }

    pub fn open_at(data_dir: PathBuf) -> Result<Self, String> {
        ensure_private_dir(&data_dir)
            .map_err(|e| format!("Failed to create ClipMind data directory: {e}"))?;
        let db = Database::open(&data_dir.join("clipmind.db"))
            .map_err(|e| format!("Failed to open SQLite database: {e}"))?;
        let images = ImageStore::new(&data_dir)
            .map_err(|e| format!("Failed to initialize image store: {e}"))?;

        // Start one behind the current changeCount so the latest item copied while ClipMind
        // was closed is immediately synced on launch (unless monitoring is paused or duplicate).
        let last_change_count = crate::macos::pasteboard_change_count().wrapping_sub(1);

        Ok(Self {
            data_dir,
            db,
            images,
            last_change_count,
            pending_change_count: None,
            pending_retries: 0,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn load_settings(&self) -> AppSettings {
        self.db.load_settings()
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        self.db.save_settings(settings);
        self.enforce_limit(settings.max_items);
    }

    pub fn list(&self, filter: HistoryFilter, search: &str) -> Vec<ClipItem> {
        self.db.list_items(filter, search).unwrap_or_default()
    }

    pub fn get_item_by_id(&self, id: i64) -> Option<ClipItem> {
        self.db.get_item_by_id(id).ok().flatten()
    }

    pub fn stats(&self) -> StorageStats {
        let (text_items, image_items, pinned_items, ocr_indexed_images) =
            self.db.count_stats().unwrap_or((0, 0, 0, 0));
        StorageStats {
            total_items: text_items + image_items,
            pinned_items,
            text_items,
            image_items,
            ocr_indexed_images,
            image_bytes_on_disk: self.images.total_disk_bytes(),
        }
    }

    pub fn image_path(&self, hash: &str) -> PathBuf {
        self.images.image_path(hash)
    }

    pub fn set_ocr_text(&self, id: i64, text: &str) {
        let _ = self.db.set_ocr_text(id, text);
    }

    /// Saves source context (app name, browser/Finder URL, page title) onto an item,
    /// and embeds `kMDItemWhereFroms` onto the stored PNG file when a URL is present.
    pub fn apply_source_to_item(&self, id: i64, source: &SourceContext, orig_path: Option<&Path>) {
        let file_path_str = orig_path.map(|p| p.to_string_lossy().to_string());
        let _ = self.db.set_item_source(
            id,
            source.app_name.as_deref(),
            source.url.as_deref(),
            source.title.as_deref(),
            file_path_str.as_deref(),
        );
        if let Some(item) = self.get_item_by_id(id) {
            if item.kind == ClipKind::Image {
                if let Some(url) = source.url.as_deref() {
                    let stored_png = self.images.image_path(&item.content_hash);
                    if stored_png.exists() {
                        let _ = screenshot_source::write_where_froms(&stored_png, url);
                    }
                }
            }
        }
    }

    /// Imports a verified macOS screenshot file detected by the FSEvents watcher,
    /// stores its source metadata in `screenshot_sources` and `items`, and embeds `kMDItemWhereFroms`.
    pub fn import_file_screenshot(
        &mut self,
        file_path: &Path,
        source: &SourceContext,
        max_items: usize,
    ) -> Result<(i64, PathBuf), String> {
        let now = Utc::now().timestamp();
        let file_str = file_path.to_string_lossy().to_string();
        let _ = self.db.record_screenshot_source(
            &file_str,
            source.app_name.as_deref(),
            source.title.as_deref(),
            source.url.as_deref(),
            now,
        );

        let raw_bytes = fs::read(file_path)
            .map_err(|e| format!("Failed to read screenshot file: {e}"))?;
        let is_png = file_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"));

        let stored = if is_png && raw_bytes.len() <= crate::models::MAX_ITEM_BYTES {
            self.images.save_png_bytes(&raw_bytes)?
        } else {
            let decoded = image::load_from_memory(&raw_bytes)
                .map_err(|e| format!("Failed to decode screenshot image: {e}"))?
                .to_rgba8();
            let (w, h) = decoded.dimensions();
            self.images.save_rgba(w, h, decoded.into_raw())?
        };

        let id = self
            .db
            .insert_image(
                &stored.hash,
                stored.width,
                stored.height,
                stored.png_byte_size,
                now,
            )
            .map_err(|e| format!("Failed to insert screenshot into history: {e}"))?;

        self.apply_source_to_item(id, source, Some(file_path));
        self.enforce_limit(max_items);
        Ok((id, self.images.image_path(&stored.hash)))
    }

    /// Returns `(id, full_png_path)` for images that have not been OCR-indexed yet.
    pub fn images_missing_ocr(&self, limit: usize) -> Vec<(i64, PathBuf)> {
        self.db
            .images_missing_ocr(limit)
            .unwrap_or_default()
            .into_iter()
            .map(|(id, hash)| (id, self.images.image_path(&hash)))
            .filter(|(_, p)| p.exists())
            .collect()
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) {
        let _ = self.db.set_pinned(id, pinned);
    }

    /// Updates the text content of an existing saved text item (enforces 10 MB limit).
    pub fn update_text_item(&self, id: i64, new_text: &str) -> Result<ClipItem, String> {
        if new_text.len() > crate::models::MAX_ITEM_BYTES {
            return Err(format!(
                "Text exceeds the {} MB limit",
                crate::models::MAX_ITEM_BYTES / (1024 * 1024)
            ));
        }
        let hash = sha256_text(new_text);
        self.db
            .update_text(id, new_text, &hash)
            .map_err(|e| format!("Failed to save text changes: {e}"))?;
        self.get_item_by_id(id)
            .ok_or_else(|| "Updated text item could not be reloaded".to_string())
    }

    pub fn load_thumb_rgba(&self, hash: &str) -> Result<(u32, u32, Vec<u8>), String> {
        self.images.load_thumb_rgba(hash)
    }

    /// Loads full-resolution image bytes on demand (used by the Preview modal).
    pub fn load_full_rgba(&self, hash: &str) -> Result<(u32, u32, Vec<u8>), String> {
        self.images.load_full_rgba(hash)
    }

    /// Crops a stored image non-destructively using normalized coordinates (`0.0..=1.0`),
    /// saves the cropped result as a new history item, enforces the item limit, and returns it.
    pub fn save_cropped_image(
        &mut self,
        source_hash: &str,
        x0_norm: f32,
        y0_norm: f32,
        x1_norm: f32,
        y1_norm: f32,
        max_items: usize,
    ) -> Result<ClipItem, String> {
        let (src_w, src_h, rgba) = self.images.load_full_rgba(source_hash)?;
        let img = image::RgbaImage::from_raw(src_w, src_h, rgba)
            .ok_or_else(|| "Invalid source image dimensions".to_string())?;

        let (min_x, max_x) = if x0_norm <= x1_norm {
            (x0_norm, x1_norm)
        } else {
            (x1_norm, x0_norm)
        };
        let (min_y, max_y) = if y0_norm <= y1_norm {
            (y0_norm, y1_norm)
        } else {
            (y1_norm, y0_norm)
        };

        let left = ((min_x.clamp(0.0, 1.0)) * src_w as f32).round() as u32;
        let top = ((min_y.clamp(0.0, 1.0)) * src_h as f32).round() as u32;
        let right = ((max_x.clamp(0.0, 1.0)) * src_w as f32).round() as u32;
        let bottom = ((max_y.clamp(0.0, 1.0)) * src_h as f32).round() as u32;

        let crop_w = right.saturating_sub(left).max(1).min(src_w.saturating_sub(left));
        let crop_h = bottom.saturating_sub(top).max(1).min(src_h.saturating_sub(top));
        if crop_w < 2 || crop_h < 2 {
            return Err("Crop region is too small (minimum 2 × 2 px)".to_string());
        }

        let cropped = image::imageops::crop_imm(&img, left, top, crop_w, crop_h).to_image();
        let (cw, ch) = cropped.dimensions();
        let stored = self.images.save_rgba(cw, ch, cropped.into_raw())?;

        let now = Utc::now().timestamp();
        let id = self
            .db
            .insert_image(
                &stored.hash,
                stored.width,
                stored.height,
                stored.png_byte_size,
                now,
            )
            .map_err(|e| format!("Failed to save cropped image to history: {e}"))?;

        self.enforce_limit(max_items);

        self.get_item_by_id(id)
            .ok_or_else(|| "Saved cropped image could not be reloaded".to_string())
    }

    /// Checks whether the macOS pasteboard changed and returns what happened.
    ///
    /// Retries transient empty reads (common with macOS screenshots & lazy pasteboard writers)
    /// up to `MAX_PASTEBOARD_RETRIES` times before marking a `changeCount` as consumed.
    pub fn poll_clipboard(
        &mut self,
        clipboard: &mut SystemClipboard,
        max_items: usize,
        auto_skip_secrets: bool,
    ) -> PollResult {
        let current = crate::macos::pasteboard_change_count();
        if current == self.last_change_count {
            self.pending_change_count = None;
            self.pending_retries = 0;
            return PollResult::None;
        }

        // Reset retry counter if a newer copy/screenshot arrived while retrying the previous one.
        if self.pending_change_count != Some(current) {
            self.pending_change_count = Some(current);
            self.pending_retries = 0;
        }

        let content = match clipboard.read() {
            ReadOutcome::Content(c) => {
                self.last_change_count = current;
                self.pending_change_count = None;
                self.pending_retries = 0;
                c
            }
            ReadOutcome::Oversized => {
                // Skip items over 10 MB immediately without retrying.
                self.last_change_count = current;
                self.pending_change_count = None;
                self.pending_retries = 0;
                return PollResult::None;
            }
            ReadOutcome::NotReady => {
                self.pending_retries = self.pending_retries.saturating_add(1);
                if self.pending_retries >= MAX_PASTEBOARD_RETRIES {
                    self.last_change_count = current;
                    self.pending_change_count = None;
                    self.pending_retries = 0;
                }
                return PollResult::None;
            }
        };

        let now = Utc::now().timestamp();
        let latest = self.db.latest_hash().ok().flatten();

        let result = match content {
            ClipboardContent::Text(text) => {
                if auto_skip_secrets && classifier::classify_text(&text).secret.is_some() {
                    return PollResult::SkippedSecret;
                }
                let hash = sha256_text(&text);
                if latest.as_deref() == Some(hash.as_str()) {
                    return PollResult::None;
                }
                match self.db.insert_text(&text, &hash, now) {
                    Ok(id) => PollResult::SavedText(id),
                    Err(_) => PollResult::None,
                }
            }
            ClipboardContent::ImagePng(png_bytes) => {
                let hash = sha256_bytes(&png_bytes);
                if latest.as_deref() == Some(hash.as_str()) {
                    return PollResult::None;
                }
                match self.images.save_png_bytes(&png_bytes) {
                    Ok(stored) => match self.db.insert_image(
                        &stored.hash,
                        stored.width,
                        stored.height,
                        stored.png_byte_size,
                        now,
                    ) {
                        Ok(id) => PollResult::SavedImage(id, self.images.image_path(&stored.hash)),
                        Err(_) => PollResult::None,
                    },
                    Err(_) => PollResult::None,
                }
            }
            ClipboardContent::Image {
                width,
                height,
                rgba,
            } => {
                let hash = ImageStore::hash_rgba(width, height, &rgba);
                if latest.as_deref() == Some(hash.as_str()) {
                    return PollResult::None;
                }
                match self.images.save_rgba(width, height, rgba) {
                    Ok(stored) => match self.db.insert_image(
                        &stored.hash,
                        stored.width,
                        stored.height,
                        stored.png_byte_size,
                        now,
                    ) {
                        Ok(id) => PollResult::SavedImage(id, self.images.image_path(&stored.hash)),
                        Err(_) => PollResult::None,
                    },
                    Err(_) => PollResult::None,
                }
            }
        };

        if matches!(
            result,
            PollResult::SavedText(_) | PollResult::SavedImage(_, _)
        ) {
            self.enforce_limit(max_items);
        }
        result
    }

    /// Updates baseline changeCount when resuming from pause so stale copies aren't grabbed unexpectedly.
    pub fn sync_change_count(&mut self) {
        self.last_change_count = crate::macos::pasteboard_change_count();
        self.pending_change_count = None;
        self.pending_retries = 0;
    }

    /// Flushes SQLite WAL changes to disk cleanly before exiting.
    pub fn flush(&self) {
        self.db.checkpoint();
    }

    /// Restores a saved text or image item back to the system clipboard.
    pub fn restore_item(
        &mut self,
        item: &ClipItem,
        clipboard: &mut SystemClipboard,
    ) -> Result<(), String> {
        let res = match item.kind {
            ClipKind::Text => {
                let text = item
                    .text_content
                    .as_deref()
                    .ok_or_else(|| "Text content missing".to_string())?;
                clipboard.write_text(text)
            }
            ClipKind::Image => {
                let (w, h, rgba) = self.images.load_full_rgba(&item.content_hash)?;
                clipboard.write_image(w, h, rgba)
            }
        };
        if res.is_ok() {
            // Sync changeCount immediately so our own write never triggers a duplicate capture
            // and never swallows the user's next real copy.
            self.sync_change_count();
        }
        res
    }

    /// Copies multiple selected items to the macOS clipboard in exact user-selected order (`1, 2, 3…`).
    ///
    /// - If all selected items are text, joins them with blank lines as plain text for universal `Cmd+V`.
    /// - If any selected item is an image (images-only or mixed), stages ordered files
    ///   (`001_clipmind_image.png`, `002_clipmind_text.txt`, …) inside a private `bundle/` directory
    ///   and writes them as macOS `NSURL` objects onto `NSPasteboard` so Finder/Slack/Messages/Mail
    ///   accept multi-file `Cmd+V` paste in exact order.
    pub fn bundle_copy(
        &mut self,
        ordered_ids: &[i64],
        clipboard: &mut SystemClipboard,
    ) -> Result<BundleCopyOutcome, String> {
        let mut items = Vec::with_capacity(ordered_ids.len());
        for &id in ordered_ids {
            if let Some(item) = self.get_item_by_id(id) {
                items.push(item);
            }
        }
        if items.is_empty() {
            return Err("No valid selected items found".to_string());
        }

        let has_image = items.iter().any(|i| i.kind == ClipKind::Image);
        if !has_image {
            let joined = items
                .iter()
                .filter_map(|i| i.text_content.as_deref())
                .collect::<Vec<_>>()
                .join("\n\n");
            clipboard.write_text(&joined)?;
            self.last_change_count = crate::macos::pasteboard_change_count();
            return Ok(BundleCopyOutcome::TextJoined(items.len()));
        }

        let bundle_dir = self.data_dir.join("bundle");
        ensure_private_dir(&bundle_dir)
            .map_err(|e| format!("Failed to prepare bundle folder: {e}"))?;
        if let Ok(entries) = fs::read_dir(&bundle_dir) {
            for entry in entries.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }

        let mut staged_paths = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let order = idx + 1;
            match item.kind {
                ClipKind::Image => {
                    let src = self.images.image_path(&item.content_hash);
                    if !src.exists() {
                        return Err(format!("Image file missing for item #{order}"));
                    }
                    let dest = bundle_dir.join(format!("{order:03}_clipmind_image.png"));
                    // Hard-link for instant zero-copy staging; fall back to file copy if needed.
                    if fs::hard_link(&src, &dest).is_err() {
                        fs::copy(&src, &dest)
                            .map_err(|e| format!("Failed to stage image #{order}: {e}"))?;
                    }
                    staged_paths.push(dest);
                }
                ClipKind::Text => {
                    let text = item.text_content.as_deref().unwrap_or("");
                    let dest = bundle_dir.join(format!("{order:03}_clipmind_text.txt"));
                    fs::write(&dest, text)
                        .map_err(|e| format!("Failed to stage text #{order}: {e}"))?;
                    staged_paths.push(dest);
                }
            }
        }

        crate::macos::write_file_urls_to_pasteboard(&staged_paths)?;
        self.last_change_count = crate::macos::pasteboard_change_count();
        Ok(BundleCopyOutcome::Files(staged_paths.len()))
    }

    pub fn delete_item(&mut self, id: i64) -> Option<String> {
        if let Ok(orphan_hash) = self.db.delete_item(id) {
            if let Some(hash) = orphan_hash {
                self.images.delete(&hash);
                return Some(hash);
            }
        }
        None
    }

    pub fn clear_unpinned(&mut self) -> usize {
        if let Ok(kept_hashes) = self.db.clear_unpinned() {
            self.images.clear_except(&kept_hashes);
            return kept_hashes.len();
        }
        0
    }

    fn enforce_limit(&self, max_items: usize) {
        if let Ok(orphans) = self.db.prune_to_limit(max_items) {
            for hash in orphans {
                self.images.delete(&hash);
            }
        }
    }
}
