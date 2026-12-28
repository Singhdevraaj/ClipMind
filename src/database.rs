use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AiProvider, AppSettings, ClipItem, ClipKind, HistoryFilter, ThemeMode, DEFAULT_MAX_ITEMS,
    MAX_MAX_ITEMS, MIN_MAX_ITEMS,
};

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(db_path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS items (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                kind          TEXT    NOT NULL,
                text_content  TEXT,
                content_hash  TEXT    NOT NULL,
                image_width   INTEGER,
                image_height  INTEGER,
                byte_size     INTEGER NOT NULL,
                created_at       INTEGER NOT NULL,
                pinned           INTEGER NOT NULL DEFAULT 0,
                ocr_text         TEXT,
                source_app       TEXT,
                source_url       TEXT,
                source_title     TEXT,
                source_file_path TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_items_hash ON items(content_hash);

            CREATE TABLE IF NOT EXISTS screenshot_sources (
                file_path   TEXT PRIMARY KEY,
                source_app  TEXT,
                page_title  TEXT,
                url         TEXT,
                captured_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        // Migrate existing databases created before `pinned`, `ocr_text`, and source columns were added.
        let cols: HashSet<String> = self
            .conn
            .prepare("PRAGMA table_info(items)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        for (col, ddl) in [
            ("pinned", "ALTER TABLE items ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0"),
            ("ocr_text", "ALTER TABLE items ADD COLUMN ocr_text TEXT"),
            ("source_app", "ALTER TABLE items ADD COLUMN source_app TEXT"),
            ("source_url", "ALTER TABLE items ADD COLUMN source_url TEXT"),
            ("source_title", "ALTER TABLE items ADD COLUMN source_title TEXT"),
            ("source_file_path", "ALTER TABLE items ADD COLUMN source_file_path TEXT"),
        ] {
            if !cols.contains(col) {
                self.conn.execute(ddl, [])?;
            }
        }
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_items_pinned_id ON items(pinned DESC, id DESC)",
            [],
        )?;
        Ok(())
    }

    /// Returns the content hash of the most recent item (used for consecutive dedup).
    pub fn latest_hash(&self) -> rusqlite::Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT content_hash FROM items ORDER BY id DESC LIMIT 1")?;
        stmt.query_row([], |row| row.get(0)).optional()
    }

    pub fn insert_text(
        &self,
        text: &str,
        hash: &str,
        created_at: i64,
    ) -> rusqlite::Result<i64> {
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO items (kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned)
             VALUES ('text', ?1, ?2, NULL, NULL, ?3, ?4, 0)",
        )?;
        stmt.execute(params![text, hash, text.len() as i64, created_at])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn insert_image(
        &self,
        hash: &str,
        width: u32,
        height: u32,
        byte_size: usize,
        created_at: i64,
    ) -> rusqlite::Result<i64> {
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO items (kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned)
             VALUES ('image', NULL, ?1, ?2, ?3, ?4, ?5, 0)",
        )?;
        stmt.execute(params![hash, width as i64, height as i64, byte_size as i64, created_at])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn get_item_by_id(&self, id: i64) -> rusqlite::Result<Option<ClipItem>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
             FROM items WHERE id = ?1",
        )?;
        stmt.query_row(params![id], Self::map_item_row).optional()
    }

    fn map_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipItem> {
        let kind_str: String = row.get(1)?;
        let w: Option<i64> = row.get(4)?;
        let h: Option<i64> = row.get(5)?;
        let byte_size: i64 = row.get(6)?;
        let pinned: i64 = row.get(8)?;
        let ocr_text: Option<String> = row.get(9)?;
        let source_app: Option<String> = row.get(10)?;
        let source_url: Option<String> = row.get(11)?;
        let source_title: Option<String> = row.get(12)?;
        let source_file_path: Option<String> = row.get(13)?;
        Ok(ClipItem {
            id: row.get(0)?,
            kind: ClipKind::from_db(&kind_str),
            text_content: row.get(2)?,
            ocr_text,
            source_app,
            source_url,
            source_title,
            source_file_path,
            content_hash: row.get(3)?,
            image_width: w.map(|v| v as u32),
            image_height: h.map(|v| v as u32),
            byte_size: byte_size.max(0) as usize,
            created_at: row.get(7)?,
            pinned: pinned != 0,
        })
    }

    pub fn set_item_source(
        &self,
        id: i64,
        app_name: Option<&str>,
        url: Option<&str>,
        title: Option<&str>,
        file_path: Option<&str>,
    ) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE items SET source_app = ?1, source_url = ?2, source_title = ?3, source_file_path = COALESCE(?4, source_file_path) WHERE id = ?5",
        )?;
        stmt.execute(params![app_name, url, title, file_path, id])?;
        Ok(())
    }

    pub fn record_screenshot_source(
        &self,
        file_path: &str,
        source_app: Option<&str>,
        page_title: Option<&str>,
        url: Option<&str>,
        captured_at: i64,
    ) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO screenshot_sources (file_path, source_app, page_title, url, captured_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(file_path) DO UPDATE SET
               source_app = excluded.source_app,
               page_title = excluded.page_title,
               url = excluded.url,
               captured_at = excluded.captured_at",
        )?;
        stmt.execute(params![file_path, source_app, page_title, url, captured_at])?;
        Ok(())
    }

    pub fn set_ocr_text(&self, id: i64, ocr_text: &str) -> rusqlite::Result<()> {
        let mut stmt = self
            .conn
            .prepare_cached("UPDATE items SET ocr_text = ?1 WHERE id = ?2 AND kind = 'image'")?;
        stmt.execute(params![ocr_text, id])?;
        Ok(())
    }

    /// Returns `(id, content_hash)` for images that have not been OCR-indexed yet (`ocr_text IS NULL`).
    pub fn images_missing_ocr(&self, limit: usize) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, content_hash FROM items
             WHERE kind = 'image' AND ocr_text IS NULL
             ORDER BY pinned DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    pub fn update_text(&self, id: i64, text: &str, hash: &str) -> rusqlite::Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE items SET text_content = ?1, content_hash = ?2, byte_size = ?3 WHERE id = ?4 AND kind = 'text'",
        )?;
        stmt.execute(params![text, hash, text.len() as i64, id])?;
        Ok(())
    }

    pub fn set_pinned(&self, id: i64, pinned: bool) -> rusqlite::Result<()> {
        let mut stmt = self
            .conn
            .prepare_cached("UPDATE items SET pinned = ?1 WHERE id = ?2")?;
        stmt.execute(params![if pinned { 1i64 } else { 0i64 }, id])?;
        Ok(())
    }

    /// Lists items with pinned items first, then newest first, filtered by tab and optional search query.
    /// Search matches BOTH plain text items AND OCR text extracted from screenshots/images!
    pub fn list_items(&self, filter: HistoryFilter, search: &str) -> rusqlite::Result<Vec<ClipItem>> {
        let query = search.trim();
        let mut items = Vec::new();

        let sql = match (filter, query.is_empty()) {
            (HistoryFilter::All, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Pinned, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items WHERE pinned = 1 ORDER BY id DESC"
            }
            (HistoryFilter::Text, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items WHERE kind = 'text' ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Images, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items WHERE kind = 'image' ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::All, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE (kind = 'text' AND text_content LIKE ?1)
                    OR (kind = 'image' AND ocr_text LIKE ?1)
                    OR source_app LIKE ?1
                    OR source_title LIKE ?1
                    OR source_url LIKE ?1
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Text, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE kind = 'text'
                   AND (text_content LIKE ?1 OR source_app LIKE ?1 OR source_title LIKE ?1 OR source_url LIKE ?1)
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Pinned, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE pinned = 1
                   AND ((kind = 'text' AND text_content LIKE ?1)
                     OR (kind = 'image' AND ocr_text LIKE ?1)
                     OR source_app LIKE ?1
                     OR source_title LIKE ?1
                     OR source_url LIKE ?1)
                 ORDER BY id DESC"
            }
            (HistoryFilter::Images, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE kind = 'image'
                   AND (ocr_text LIKE ?1 OR source_app LIKE ?1 OR source_title LIKE ?1 OR source_url LIKE ?1)
                 ORDER BY pinned DESC, id DESC"
            }
        };

        let mut stmt = self.conn.prepare_cached(sql)?;
        if query.is_empty() {
            let rows = stmt.query_map([], Self::map_item_row)?;
            for row in rows {
                items.push(row?);
            }
        } else {
            let pattern = format!("%{query}%");
            let rows = stmt.query_map(params![pattern], Self::map_item_row)?;
            for row in rows {
                items.push(row?);
            }
        }

        Ok(items)
    }

    /// Returns `(text_count, image_count, pinned_count, ocr_indexed_images)` in a single fast scan.
    pub fn count_stats(&self) -> rusqlite::Result<(usize, usize, usize, usize)> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT
                COALESCE(SUM(CASE WHEN kind = 'text' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'image' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN pinned = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'image' AND ocr_text IS NOT NULL AND ocr_text != '' THEN 1 ELSE 0 END), 0)
             FROM items",
        )?;
        stmt.query_row([], |r| {
            let text: i64 = r.get(0)?;
            let img: i64 = r.get(1)?;
            let pinned: i64 = r.get(2)?;
            let ocr: i64 = r.get(3)?;
            Ok((
                text.max(0) as usize,
                img.max(0) as usize,
                pinned.max(0) as usize,
                ocr.max(0) as usize,
            ))
        })
    }

    /// Deletes a single item. Returns `Some(hash)` if it was an image whose file is no longer referenced.
    pub fn delete_item(&self, id: i64) -> rusqlite::Result<Option<String>> {
        let info: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT kind, content_hash FROM items WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        self.conn
            .execute("DELETE FROM items WHERE id = ?1", params![id])?;

        if let Some((kind, hash)) = info {
            if kind == "image" && !self.is_image_hash_referenced(&hash)? {
                return Ok(Some(hash));
            }
        }
        Ok(None)
    }

    /// Enforces `max_items` on **unpinned** items by deleting the oldest unpinned rows.
    /// Pinned items are always preserved.
    /// Returns any image hashes that are no longer referenced anywhere in SQLite.
    pub fn prune_to_limit(&self, max_items: usize) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, content_hash FROM items
             WHERE pinned = 0
             ORDER BY id DESC
             LIMIT -1 OFFSET ?1",
        )?;
        let stale: Vec<(i64, String, String)> = stmt
            .query_map(params![max_items as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut candidate_hashes = Vec::new();
        for (id, kind, hash) in stale {
            self.conn
                .execute("DELETE FROM items WHERE id = ?1", params![id])?;
            if kind == "image" {
                candidate_hashes.push(hash);
            }
        }

        let mut orphans = Vec::new();
        for hash in candidate_hashes {
            if !self.is_image_hash_referenced(&hash)? && !orphans.contains(&hash) {
                orphans.push(hash);
            }
        }
        Ok(orphans)
    }

    /// Clears all unpinned items, keeping pinned items intact.
    /// Returns the set of image hashes still referenced by pinned items.
    pub fn clear_unpinned(&self) -> rusqlite::Result<HashSet<String>> {
        self.conn.execute("DELETE FROM items WHERE pinned = 0", [])?;
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT content_hash FROM items WHERE kind = 'image'")?;
        let kept = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<String>>>()?;
        Ok(kept)
    }

    fn is_image_hash_referenced(&self, hash: &str) -> rusqlite::Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT COUNT(*) FROM items WHERE kind = 'image' AND content_hash = ?1",
        )?;
        let count: i64 = stmt.query_row(params![hash], |row| row.get(0))?;
        Ok(count > 0)
    }

    pub fn get_setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn checkpoint(&self) {
        let _ = self.conn.pragma_update(None, "wal_checkpoint", "PASSIVE");
    }

    pub fn load_settings(&self) -> AppSettings {
        let mut settings = AppSettings::default();
        if let Ok(Some(v)) = self.get_setting("monitoring_paused") {
            settings.monitoring_paused = v == "true";
        }
        if let Ok(Some(v)) = self.get_setting("max_items") {
            if let Ok(n) = v.parse::<usize>() {
                settings.max_items = n.clamp(MIN_MAX_ITEMS, MAX_MAX_ITEMS);
            } else {
                settings.max_items = DEFAULT_MAX_ITEMS;
            }
        }
        if let Ok(Some(v)) = self.get_setting("hide_after_copy") {
            settings.hide_after_copy = v != "false";
        }
        if let Ok(Some(v)) = self.get_setting("shortcut") {
            settings.shortcut = if v.trim().is_empty() { None } else { Some(v) };
        }
        if let Ok(Some(v)) = self.get_setting("theme_mode") {
            settings.theme = ThemeMode::from_db(&v);
        }
        if let Ok(Some(v)) = self.get_setting("mask_secrets") {
            settings.mask_secrets = v != "false";
        }
        if let Ok(Some(v)) = self.get_setting("auto_skip_secrets") {
            settings.auto_skip_secrets = v == "true";
        }
        if let Ok(Some(v)) = self.get_setting("ai_provider") {
            settings.ai_provider = AiProvider::from_db(&v);
        }
        if let Ok(Some(v)) = self.get_setting("ai_model") {
            settings.ai_model = v;
        }
        if let Ok(Some(v)) = self.get_setting("ai_base_url") {
            settings.ai_base_url = v;
        }
        settings
    }

    pub fn save_settings(&self, settings: &AppSettings) {
        let _ = self.set_setting(
            "monitoring_paused",
            if settings.monitoring_paused {
                "true"
            } else {
                "false"
            },
        );
        let _ = self.set_setting("max_items", &settings.max_items.to_string());
        let _ = self.set_setting(
            "hide_after_copy",
            if settings.hide_after_copy {
                "true"
            } else {
                "false"
            },
        );
        let shortcut_val = settings.shortcut.as_deref().unwrap_or("");
        let _ = self.set_setting("shortcut", shortcut_val);
        let _ = self.set_setting("theme_mode", settings.theme.as_str());
        let _ = self.set_setting(
            "mask_secrets",
            if settings.mask_secrets {
                "true"
            } else {
                "false"
            },
        );
        let _ = self.set_setting(
            "auto_skip_secrets",
            if settings.auto_skip_secrets {
                "true"
            } else {
                "false"
            },
        );
        let _ = self.set_setting("ai_provider", settings.ai_provider.as_str());
        let _ = self.set_setting("ai_model", &settings.ai_model);
        let _ = self.set_setting("ai_base_url", &settings.ai_base_url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_db(name: &str) -> (Database, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "clipmind-test-{}-{}-{name}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let db = Database::open(&path).unwrap();
        (db, path)
    }

    #[test]
    fn prune_limit_and_orphan_image_hashes() {
        let (db, path) = temp_db("prune");
        let h_old_unique = "old_unique_img";
        let h_shared = "shared_img";

        db.insert_image(h_old_unique, 10, 10, 100, 1).unwrap();
        db.insert_image(h_shared, 20, 20, 200, 2).unwrap();
        for i in 0..99 {
            db.insert_text(&format!("item {i}"), &format!("hash_{i}"), 10 + i)
                .unwrap();
        }
        // Duplicate reference to h_shared near the top
        db.insert_image(h_shared, 20, 20, 200, 200).unwrap();

        let orphans = db.prune_to_limit(100).unwrap();
        assert_eq!(orphans, vec![h_old_unique.to_string()]);
        assert_eq!(db.list_items(HistoryFilter::All, "").unwrap().len(), 100);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn search_and_settings_roundtrip() {
        let (db, path) = temp_db("search");
        db.insert_text("Rust clipboard manager", "h1", 1).unwrap();
        db.insert_text("Grocery list", "h2", 2).unwrap();
        db.insert_image("img1", 32, 32, 50, 3).unwrap();

        let matches = db.list_items(HistoryFilter::All, "clipboard").unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches[0].text_content.as_deref(),
            Some("Rust clipboard manager")
        );

        let mut settings = db.load_settings();
        settings.monitoring_paused = true;
        settings.max_items = 50;
        settings.shortcut = Some("Cmd+Shift+Space".to_string());
        db.save_settings(&settings);

        let loaded = db.load_settings();
        assert!(loaded.monitoring_paused);
        assert_eq!(loaded.max_items, 50);
        assert_eq!(loaded.shortcut.as_deref(), Some("Cmd+Shift+Space"));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn pinned_items_survive_prune_and_clear_unpinned() {
        let (db, path) = temp_db("pinned");
        let pinned_img_id = db.insert_image("pinned_img_hash", 64, 64, 512, 1).unwrap();
        let pinned_txt_id = db.insert_text("Important snippet", "h_imp", 2).unwrap();
        db.set_pinned(pinned_img_id, true).unwrap();
        db.set_pinned(pinned_txt_id, true).unwrap();

        for i in 0..15 {
            db.insert_text(&format!("temp {i}"), &format!("th_{i}"), 10 + i)
                .unwrap();
        }

        // Enforce limit of 5 unpinned items -> both pinned items must survive + float to top.
        let orphans = db.prune_to_limit(5).unwrap();
        assert!(orphans.is_empty());

        let all = db.list_items(HistoryFilter::All, "").unwrap();
        assert_eq!(all.len(), 7);
        assert!(all[0].pinned && all[1].pinned);

        let pinned_only = db.list_items(HistoryFilter::Pinned, "").unwrap();
        assert_eq!(pinned_only.len(), 2);

        // Clearing unpinned keeps both pinned items and protects the pinned image hash.
        let kept_hashes = db.clear_unpinned().unwrap();
        assert!(kept_hashes.contains("pinned_img_hash"));
        assert_eq!(db.list_items(HistoryFilter::All, "").unwrap().len(), 2);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn ocr_text_search_inside_images() {
        let (db, path) = temp_db("ocr_search");
        let img_id = db.insert_image("shot_hash_1", 1280, 720, 4096, 10).unwrap();
        let _img2_id = db.insert_image("shot_hash_2", 800, 600, 2048, 11).unwrap();
        db.insert_text("unrelated note", "h_txt", 12).unwrap();

        // Missing OCR queue returns both images initially.
        assert_eq!(db.images_missing_ocr(10).unwrap().len(), 2);

        db.set_ocr_text(img_id, "Error E0432 unresolved import GlobalFree")
            .unwrap();

        // Search inside Images filter finds the matching screenshot!
        let found_in_images = db.list_items(HistoryFilter::Images, "GlobalFree").unwrap();
        assert_eq!(found_in_images.len(), 1);
        assert_eq!(found_in_images[0].id, img_id);

        // Search inside All filter also finds the screenshot.
        let found_in_all = db.list_items(HistoryFilter::All, "E0432").unwrap();
        assert_eq!(found_in_all.len(), 1);

        // Only 1 image still missing OCR.
        assert_eq!(db.images_missing_ocr(10).unwrap().len(), 1);

        let _ = std::fs::remove_file(path);
    }
}
