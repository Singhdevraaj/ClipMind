use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use directories::ProjectDirs;

use crate::classifier;
use crate::clipboard::{ClipboardContent, ReadOutcome, SystemClipboard};
use crate::database::Database;
use crate::image_store::{sha256_bytes, sha256_text, ImageStore};
use crate::macos::ensure_private_dir;
use crate::models::{
    AppSettings, ClipItem, ClipKind, Collection, ExcludedApp, HistoryFilter, ItemGroup, Note,
    RetentionPolicy, SearchFilters, SearchHit, StorageStats,
};
use crate::screenshot_source::{self, SourceContext};

pub enum PollResult {
    None,
    SavedText(i64),
    SavedImage(i64, PathBuf),
    SkippedSecret,
    SkippedExcludedApp(String),
    SkippedConcealed,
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
        // Apply any verified backup restore staged from the previous session BEFORE opening SQLite.
        let _ = crate::backup::apply_pending_restore_if_present(&data_dir);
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
        self.enforce_retention(settings.retention);
    }

    pub fn list(&self, filter: HistoryFilter, search: &str) -> Vec<ClipItem> {
        self.db.list_items(filter, search).unwrap_or_default()
    }

    pub fn search(&self, query: &str, filters: &SearchFilters) -> Vec<SearchHit> {
        self.db.search_items(query, filters).unwrap_or_default()
    }

    pub fn distinct_source_apps(&self) -> Vec<String> {
        self.db.distinct_source_apps().unwrap_or_default()
    }

    pub fn list_collections(&self) -> Vec<Collection> {
        self.db.list_collections().unwrap_or_default()
    }

    pub fn create_collection(&self, name: &str) -> Result<i64, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Collection name cannot be empty".to_string());
        }
        self.db
            .create_collection(trimmed, Utc::now().timestamp())
            .map_err(|e| format!("Could not create collection: {e}"))
    }

    pub fn ensure_collection_by_name(&self, name: &str) -> Result<i64, String> {
        self.db
            .ensure_collection_by_name(name, Utc::now().timestamp())
            .map_err(|e| format!("Could not open collection: {e}"))
    }

    pub fn rename_collection(&self, id: i64, new_name: &str) -> Result<(), String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err("Collection name cannot be empty".to_string());
        }
        self.db
            .rename_collection(id, trimmed)
            .map_err(|e| format!("Could not rename collection: {e}"))
    }

    pub fn delete_collection(&self, id: i64) {
        let _ = self.db.delete_collection(id);
    }

    pub fn add_item_to_collection(&self, collection_id: i64, item_id: i64) {
        let _ = self
            .db
            .add_item_to_collection(collection_id, item_id, Utc::now().timestamp());
    }

    /// Creates a permanent pinned text snippet directly inside a collection/board
    /// (email signatures, links, commands, prompts, addresses — protected from pruning & Clear All).
    pub fn add_snippet_to_collection(
        &self,
        collection_id: i64,
        text: &str,
    ) -> Result<i64, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Snippet cannot be empty".to_string());
        }
        if trimmed.len() > crate::models::MAX_ITEM_BYTES {
            return Err(format!(
                "Snippet exceeds the {} MB limit",
                crate::models::MAX_ITEM_BYTES / (1024 * 1024)
            ));
        }
        let now = Utc::now().timestamp();
        let hash = sha256_text(trimmed);
        let id = self
            .db
            .insert_text(trimmed, &hash, now)
            .map_err(|e| format!("Could not save snippet: {e}"))?;
        let _ = self.db.set_pinned(id, true);
        let _ = self.db.add_item_to_collection(collection_id, id, now);
        Ok(id)
    }

    pub fn remove_item_from_collection(&self, collection_id: i64, item_id: i64) {
        let _ = self.db.remove_item_from_collection(collection_id, item_id);
    }

    pub fn collection_memberships(&self) -> HashMap<i64, HashSet<i64>> {
        self.db.collection_memberships().unwrap_or_default()
    }

    pub fn dismiss_collection_suggestion(&self, item_id: i64, collection_name: &str) {
        let _ = self
            .db
            .dismiss_collection_suggestion(item_id, collection_name);
    }

    pub fn list_dismissed_suggestions(&self) -> HashSet<(i64, String)> {
        self.db.list_dismissed_suggestions().unwrap_or_default()
    }

    pub fn export_collection_to_file(
        &self,
        collection_id: i64,
        name: &str,
        include_secrets: bool,
    ) -> Result<PathBuf, String> {
        let md = self
            .db
            .export_collection_markdown(collection_id, include_secrets)
            .map_err(|e| format!("Export failed: {e}"))?
            .ok_or_else(|| "Collection not found".to_string())?;
        let exports_dir = self.data_dir.join("exports");
        ensure_private_dir(&exports_dir)
            .map_err(|e| format!("Could not create exports folder: {e}"))?;
        let safe_name: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let file = exports_dir.join(format!(
            "{}_{}.md",
            if safe_name.is_empty() { "collection" } else { &safe_name },
            Utc::now().format("%Y%m%d_%H%M%S")
        ));
        fs::write(&file, md).map_err(|e| format!("Could not write export file: {e}"))?;
        Ok(file)
    }

    pub fn list_groups(&self) -> Vec<ItemGroup> {
        self.db.list_groups().unwrap_or_default()
    }

    pub fn create_group(&self, name: &str, item_ids: &[i64]) -> Result<i64, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Group name cannot be empty".to_string());
        }
        self.db
            .create_group(trimmed, item_ids, Utc::now().timestamp())
            .map_err(|e| format!("Could not create group: {e}"))
    }

    pub fn remove_item_from_group(&self, group_id: i64, item_id: i64) {
        let _ = self.db.remove_item_from_group(group_id, item_id);
    }

    pub fn delete_group(&self, group_id: i64) {
        let _ = self.db.delete_group(group_id);
    }

    pub fn list_excluded_apps(&self) -> Vec<ExcludedApp> {
        self.db.list_excluded_apps().unwrap_or_default()
    }

    pub fn add_excluded_app(&self, pattern: &str, display_name: &str) -> Result<i64, String> {
        if pattern.trim().is_empty() {
            return Err("App name or bundle ID cannot be empty".to_string());
        }
        self.db
            .add_excluded_app(pattern, display_name, Utc::now().timestamp())
            .map_err(|e| format!("Could not add exclusion: {e}"))
    }

    pub fn remove_excluded_app(&self, id: i64) {
        let _ = self.db.remove_excluded_app(id);
    }

    pub fn enforce_retention(&self, policy: RetentionPolicy) -> usize {
        let now = Utc::now().timestamp();
        match self.db.prune_by_retention(policy, now) {
            Ok(orphans) => {
                let n = orphans.len();
                for hash in orphans {
                    self.images.delete(&hash);
                }
                n
            }
            Err(_) => 0,
        }
    }

    pub fn list_notes(&self) -> Vec<Note> {
        self.db.list_notes().unwrap_or_default()
    }

    pub fn create_note(&self, title: &str, body_markdown: &str) -> Result<i64, String> {
        let final_title = if title.trim().is_empty() {
            "ClipMind Note"
        } else {
            title.trim()
        };
        self.db
            .create_note(final_title, body_markdown, Utc::now().timestamp())
            .map_err(|e| format!("Failed to save note: {e}"))
    }

    pub fn update_note(&self, id: i64, title: &str, body_markdown: &str) -> Result<(), String> {
        let final_title = if title.trim().is_empty() {
            "ClipMind Note"
        } else {
            title.trim()
        };
        self.db
            .update_note(id, final_title, body_markdown, Utc::now().timestamp())
            .map_err(|e| format!("Failed to update note: {e}"))
    }

    pub fn delete_note(&self, id: i64) {
        let _ = self.db.delete_note(id);
    }

    pub fn export_note_to_file(&self, title: &str, markdown: &str, as_txt: bool) -> Result<PathBuf, String> {
        let exports_dir = self.data_dir.join("exports");
        ensure_private_dir(&exports_dir)
            .map_err(|e| format!("Could not create exports folder: {e}"))?;
        let safe_name: String = title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let (ext, content) = if as_txt {
            ("txt", crate::screenshot_intel::markdown_to_plain_text(markdown))
        } else {
            ("md", markdown.to_string())
        };
        let file = exports_dir.join(format!(
            "{}_{}.{ext}",
            if safe_name.is_empty() { "note" } else { &safe_name },
            Utc::now().format("%Y%m%d_%H%M%S")
        ));
        fs::write(&file, content).map_err(|e| format!("Could not export note: {e}"))?;
        Ok(file)
    }

    pub fn record_ocr_failure(&self, item_id: i64, err: &str) {
        let _ = self.db.record_ocr_failure(item_id, err);
    }

    pub fn clear_ocr_failure(&self, item_id: i64) {
        let _ = self.db.clear_ocr_failure(item_id);
    }

    pub fn failed_ocr_items(&self) -> Vec<(i64, PathBuf)> {
        self.db
            .list_failed_ocr_items()
            .unwrap_or_default()
            .into_iter()
            .map(|(id, hash, _)| (id, self.images.image_path(&hash)))
            .filter(|(_, p)| p.exists())
            .collect()
    }

    pub fn list_workflows(&self) -> Vec<crate::workflows::Workflow> {
        self.db.list_workflows().unwrap_or_default()
    }

    pub fn create_workflow(
        &self,
        name: &str,
        steps: &[crate::workflows::WorkflowStep],
    ) -> Result<i64, String> {
        if name.trim().is_empty() {
            return Err("Workflow name cannot be empty".to_string());
        }
        self.db
            .create_workflow(name, true, steps)
            .map_err(|e| format!("Failed creating workflow: {e}"))
    }

    pub fn update_workflow(
        &self,
        id: i64,
        name: &str,
        enabled: bool,
        steps: &[crate::workflows::WorkflowStep],
    ) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("Workflow name cannot be empty".to_string());
        }
        self.db
            .update_workflow(id, name, enabled, steps)
            .map_err(|e| format!("Failed updating workflow: {e}"))
    }

    pub fn delete_workflow(&self, id: i64) {
        let _ = self.db.delete_workflow(id);
    }

    /// Exports multiple selected items into a timestamped folder with ordered files + `index.md`.
    /// Redacts detected secrets by default unless `include_secrets` is explicitly `true`.
    pub fn export_bundle_to_folder(
        &self,
        ordered_ids: &[i64],
        include_secrets: bool,
    ) -> Result<PathBuf, String> {
        let mut items = Vec::with_capacity(ordered_ids.len());
        for &id in ordered_ids {
            if let Some(it) = self.get_item_by_id(id) {
                items.push(it);
            }
        }
        if items.is_empty() {
            return Err("No selected items to export".to_string());
        }
        let dir = self
            .data_dir
            .join("exports")
            .join(format!("bundle_{}", Utc::now().format("%Y%m%d_%H%M%S")));
        ensure_private_dir(&dir).map_err(|e| format!("Could not create export folder: {e}"))?;

        let mut index = format!(
            "# ClipMind Bundle Export\n\n{} items • {}\n\n---\n\n",
            items.len(),
            chrono::Local::now().format("%Y-%m-%d %I:%M %p")
        );
        for (i, item) in items.iter().enumerate() {
            let n = i + 1;
            match item.kind {
                ClipKind::Image => {
                    let src = self.images.image_path(&item.content_hash);
                    let fname = format!("{n:03}_image.png");
                    if src.exists() {
                        let _ = fs::copy(&src, dir.join(&fname));
                    }
                    index.push_str(&format!("## {n}. Image (`{fname}`)\n"));
                    if let Some(u) = item.source_url.as_deref() {
                        index.push_str(&format!("- Source: {u}\n"));
                    }
                    if let Some(ocr) = item.ocr_text.as_deref().filter(|s| !s.trim().is_empty()) {
                        let ocr_body = if include_secrets {
                            ocr.to_string()
                        } else {
                            classifier::redact_if_secret(ocr).unwrap_or_else(|| ocr.to_string())
                        };
                        index.push_str(&format!("\n> {ocr_body}\n"));
                    }
                    index.push('\n');
                }
                ClipKind::Text => {
                    let fname = format!("{n:03}_text.txt");
                    let raw = item.text_content.as_deref().unwrap_or("");
                    let body = if include_secrets {
                        raw.to_string()
                    } else {
                        classifier::redact_if_secret(raw).unwrap_or_else(|| raw.to_string())
                    };
                    let _ = fs::write(dir.join(&fname), &body);
                    index.push_str(&format!("## {n}. Text (`{fname}`)\n\n{body}\n\n"));
                }
            }
        }
        fs::write(dir.join("index.md"), index)
            .map_err(|e| format!("Could not write bundle index.md: {e}"))?;
        Ok(dir)
    }

    pub fn get_item_by_id(&self, id: i64) -> Option<ClipItem> {
        self.db.get_item_by_id(id).ok().flatten()
    }

    pub fn stats(&self) -> StorageStats {
        let (text_items, image_items, pinned_items, ocr_indexed_images, file_items, link_items) =
            self.db.count_stats().unwrap_or((0, 0, 0, 0, 0, 0));
        StorageStats {
            total_items: text_items + image_items,
            pinned_items,
            text_items,
            image_items,
            file_items,
            link_items,
            ocr_indexed_images,
            image_bytes_on_disk: self.images.total_disk_bytes(),
        }
    }

    pub fn image_path(&self, hash: &str) -> PathBuf {
        self.images.image_path(hash)
    }

    pub fn thumb_path(&self, hash: &str) -> PathBuf {
        self.images.thumb_path(hash)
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
        // Respect app-level exclusion rules *before* persisting screenshots to disk or SQLite.
        if let Some(app_name) = source.app_name.as_deref() {
            if self.db.is_app_excluded(app_name, source.bundle_id.as_deref()) {
                return Err(format!("Skipped screenshot from excluded app: {app_name}"));
            }
        }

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

        // Respect macOS pasteboard privacy/transient markers *before* reading content bytes
        // (prevents race leaks when copying in 1Password/Bitwarden and switching apps immediately).
        if crate::macos::pasteboard_has_concealed_marker() {
            self.last_change_count = current;
            self.pending_change_count = None;
            self.pending_retries = 0;
            return PollResult::SkippedConcealed;
        }

        // Check app-level exclusion rules *before* reading/persisting clipboard content!
        if let Some((app_name, bundle_id)) = crate::macos::frontmost_app_identity() {
            if self.db.is_app_excluded(&app_name, bundle_id.as_deref()) {
                self.last_change_count = current;
                self.pending_change_count = None;
                self.pending_retries = 0;
                return PollResult::SkippedExcludedApp(app_name);
            }
        }

        let content = match clipboard.read() {
            ReadOutcome::Content(c) => c,
            ReadOutcome::Oversized => {
                // Skip items over 10 MB immediately without retrying.
                self.mark_change_consumed(current);
                return PollResult::None;
            }
            ReadOutcome::NotReady => {
                self.record_retry_or_consume(current);
                return PollResult::None;
            }
        };

        self.persist_clipboard_content(content, current, max_items, auto_skip_secrets)
    }

    fn mark_change_consumed(&mut self, current: isize) {
        self.last_change_count = current;
        self.pending_change_count = None;
        self.pending_retries = 0;
    }

    fn record_retry_or_consume(&mut self, current: isize) {
        self.pending_retries = self.pending_retries.saturating_add(1);
        if self.pending_retries >= MAX_PASTEBOARD_RETRIES {
            self.mark_change_consumed(current);
        }
    }

    /// Persists read clipboard content atomically relative to `last_change_count`:
    /// - Advances `last_change_count` ONLY after DB save succeeds (or dedup / skip).
    /// - Retries transient DB/disk errors up to `MAX_PASTEBOARD_RETRIES`.
    /// - Rolls back any newly written PNG + thumbnail if the DB insert fails so no orphans leak.
    pub(crate) fn persist_clipboard_content(
        &mut self,
        content: ClipboardContent,
        current: isize,
        max_items: usize,
        auto_skip_secrets: bool,
    ) -> PollResult {
        let now = Utc::now().timestamp();
        let latest = self.db.latest_hash().ok().flatten();

        let result = match content {
            ClipboardContent::Text(text) => {
                if auto_skip_secrets && classifier::classify_text(&text).secret.is_some() {
                    self.mark_change_consumed(current);
                    return PollResult::SkippedSecret;
                }
                let hash = sha256_text(&text);
                if latest.as_deref() == Some(hash.as_str()) {
                    self.mark_change_consumed(current);
                    return PollResult::None;
                }
                match self.db.insert_text(&text, &hash, now) {
                    Ok(id) => {
                        self.mark_change_consumed(current);
                        PollResult::SavedText(id)
                    }
                    Err(_) => {
                        self.record_retry_or_consume(current);
                        return PollResult::None;
                    }
                }
            }
            ClipboardContent::ImagePng(png_bytes) => {
                let hash = sha256_bytes(&png_bytes);
                if latest.as_deref() == Some(hash.as_str()) {
                    self.mark_change_consumed(current);
                    return PollResult::None;
                }
                let existed_in_db = self.db.is_image_hash_referenced(&hash).unwrap_or(false);
                match self.images.save_png_bytes(&png_bytes) {
                    Ok(stored) => match self.db.insert_image(
                        &stored.hash,
                        stored.width,
                        stored.height,
                        stored.png_byte_size,
                        now,
                    ) {
                        Ok(id) => {
                            self.mark_change_consumed(current);
                            PollResult::SavedImage(id, self.images.image_path(&stored.hash))
                        }
                        Err(_) => {
                            if !existed_in_db {
                                self.images.delete(&stored.hash);
                            }
                            self.record_retry_or_consume(current);
                            return PollResult::None;
                        }
                    },
                    Err(_) => {
                        self.record_retry_or_consume(current);
                        return PollResult::None;
                    }
                }
            }
            ClipboardContent::Image {
                width,
                height,
                rgba,
            } => {
                let hash = ImageStore::hash_rgba(width, height, &rgba);
                if latest.as_deref() == Some(hash.as_str()) {
                    self.mark_change_consumed(current);
                    return PollResult::None;
                }
                let existed_in_db = self.db.is_image_hash_referenced(&hash).unwrap_or(false);
                match self.images.save_rgba(width, height, rgba) {
                    Ok(stored) => match self.db.insert_image(
                        &stored.hash,
                        stored.width,
                        stored.height,
                        stored.png_byte_size,
                        now,
                    ) {
                        Ok(id) => {
                            self.mark_change_consumed(current);
                            PollResult::SavedImage(id, self.images.image_path(&stored.hash))
                        }
                        Err(_) => {
                            if !existed_in_db {
                                self.images.delete(&stored.hash);
                            }
                            self.record_retry_or_consume(current);
                            return PollResult::None;
                        }
                    },
                    Err(_) => {
                        self.record_retry_or_consume(current);
                        return PollResult::None;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_persist_retries_and_rolls_back_orphan_image() {
        let dir = std::env::temp_dir().join(format!(
            "clipmind-hist-rollback-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mut hm = HistoryManager::open_at(dir.clone()).unwrap();
        let initial_cc = hm.last_change_count;

        // Build a small valid PNG.
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 40, 200, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let hash = sha256_bytes(&png);

        // Force a SQLite INSERT failure by holding an exclusive trigger error on items.
        hm.db.exec_for_test("CREATE TRIGGER fail_insert BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'disk full'); END;");

        let res = hm.persist_clipboard_content(
            ClipboardContent::ImagePng(png.clone()),
            initial_cc + 1,
            100,
            false,
        );
        assert!(matches!(res, PollResult::None));
        // Must NOT have consumed the changeCount on the first failure!
        assert_eq!(hm.last_change_count, initial_cc);
        // Must NOT leave an orphaned PNG or thumbnail behind!
        assert!(!hm.images.image_path(&hash).exists());
        assert!(!hm.images.thumb_path(&hash).exists());

        // Drop the trigger -> next retry saves cleanly and advances changeCount!
        hm.db.exec_for_test("DROP TRIGGER fail_insert;");
        let res2 = hm.persist_clipboard_content(
            ClipboardContent::ImagePng(png),
            initial_cc + 1,
            100,
            false,
        );
        assert!(matches!(res2, PollResult::SavedImage(_, _)));
        assert_eq!(hm.last_change_count, initial_cc + 1);
        assert!(hm.images.image_path(&hash).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stress_test_1000_copies_no_crash_and_exact_limit() {
        let dir = std::env::temp_dir().join(format!(
            "clipmind-stress-1000-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let mut hm = HistoryManager::open_at(dir.clone()).unwrap();
        let start_cc = hm.last_change_count;

        // Pin 3 items first -> must survive all 1,000 subsequent copies!
        let mut pinned_ids = Vec::new();
        for p in 0..3 {
            let res = hm.persist_clipboard_content(
                ClipboardContent::Text(format!("pinned important note #{p}")),
                start_cc + 1 + p,
                100,
                false,
            );
            if let PollResult::SavedText(id) = res {
                hm.set_pinned(id, true);
                pinned_ids.push(id);
            }
        }
        assert_eq!(pinned_ids.len(), 3);

        // Pump 1,000 unique copies through persist_clipboard_content with max_items = 100.
        for i in 0..1000isize {
            let text = format!("stress clipboard item #{i} payload data");
            let res = hm.persist_clipboard_content(
                ClipboardContent::Text(text),
                start_cc + 10 + i,
                100,
                false,
            );
            assert!(matches!(res, PollResult::SavedText(_)));
        }

        // Exact limit: 100 unpinned + 3 pinned = 103 total!
        let all = hm.list(HistoryFilter::All, "");
        assert_eq!(all.len(), 103);
        let pinned = hm.list(HistoryFilter::Pinned, "");
        assert_eq!(pinned.len(), 3);
        // Most recent copy (#999) must be preserved right after pinned items!
        assert_eq!(
            all[3].text_content.as_deref(),
            Some("stress clipboard item #999 payload data")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
