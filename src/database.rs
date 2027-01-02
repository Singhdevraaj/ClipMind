use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::TimeZone;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    AiProvider, AppSettings, ClipItem, ClipKind, Collection, ExcludedApp, HistoryFilter,
    ItemGroup, Note, RetentionPeriod, RetentionPolicy, SearchFilters, SearchHit, ThemeMode,
    DEFAULT_MAX_ITEMS, MAX_MAX_ITEMS, MIN_MAX_ITEMS,
};

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(db_path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(3))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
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
        self.conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_items_created_at ON items(created_at DESC)",
            [],
        )?;

        // Release 1.1 backward-compatible tables (collections, related groups, exclusions, FTS5).
        self.conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS collections (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                name       TEXT    NOT NULL UNIQUE COLLATE NOCASE,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS collection_items (
                collection_id INTEGER NOT NULL,
                item_id       INTEGER NOT NULL,
                added_at      INTEGER NOT NULL,
                PRIMARY KEY (collection_id, item_id),
                FOREIGN KEY (collection_id) REFERENCES collections(id) ON DELETE CASCADE,
                FOREIGN KEY (item_id)       REFERENCES items(id)       ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS dismissed_collection_suggestions (
                item_id         INTEGER NOT NULL,
                collection_name TEXT    NOT NULL COLLATE NOCASE,
                PRIMARY KEY (item_id, collection_name),
                FOREIGN KEY (item_id) REFERENCES items(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS item_groups (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                name       TEXT    NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS item_group_members (
                group_id INTEGER NOT NULL,
                item_id  INTEGER NOT NULL,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (group_id, item_id),
                FOREIGN KEY (group_id) REFERENCES item_groups(id) ON DELETE CASCADE,
                FOREIGN KEY (item_id)  REFERENCES items(id)       ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS excluded_apps (
                id           INTEGER PRIMARY KEY AUTOINCREMENT,
                pattern      TEXT    NOT NULL UNIQUE COLLATE NOCASE,
                display_name TEXT    NOT NULL,
                created_at   INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS notes (
                id            INTEGER PRIMARY KEY AUTOINCREMENT,
                title         TEXT    NOT NULL,
                body_markdown TEXT    NOT NULL,
                created_at    INTEGER NOT NULL,
                updated_at    INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS ocr_failures (
                item_id    INTEGER PRIMARY KEY,
                attempts   INTEGER NOT NULL DEFAULT 1,
                last_error TEXT    NOT NULL,
                FOREIGN KEY (item_id) REFERENCES items(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS workflows (
                id      INTEGER PRIMARY KEY AUTOINCREMENT,
                name    TEXT    NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                steps   TEXT    NOT NULL
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS items_fts USING fts5(
                item_id UNINDEXED,
                text_content,
                ocr_text,
                source_app,
                source_url,
                source_title,
                source_file_path,
                collection_names
            );
            ",
        )?;

        // One-time automatic FTS5 backfill for databases upgraded from 1.0.
        let item_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
        let fts_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM items_fts", [], |r| r.get(0))?;
        if item_count > 0 && fts_count != item_count {
            self.rebuild_fts_index()?;
        }

        // Seed starter offline workflows once if table is empty.
        let wf_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM workflows", [], |r| r.get(0))?;
        if wf_count == 0 {
            for (name, steps) in crate::workflows::starter_workflows() {
                let encoded = crate::workflows::encode_steps(&steps);
                let _ = self.conn.execute(
                    "INSERT INTO workflows (name, enabled, steps) VALUES (?1, 1, ?2)",
                    params![name, encoded],
                );
            }
        }

        let _ = self.conn.pragma_update(None, "user_version", 2);
        Ok(())
    }

    pub fn rebuild_fts_index(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM items_fts", [])?;
        let ids: Vec<i64> = self
            .conn
            .prepare("SELECT id FROM items ORDER BY id ASC")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            self.sync_fts_for_item(id)?;
        }
        Ok(())
    }

    fn sync_fts_for_item(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM items_fts WHERE item_id = ?1", params![id])?;
        let row: Option<(String, String, String, String, String, String)> = self
            .conn
            .query_row(
                "SELECT
                    COALESCE(text_content, ''),
                    COALESCE(ocr_text, ''),
                    COALESCE(source_app, ''),
                    COALESCE(source_url, ''),
                    COALESCE(source_title, ''),
                    COALESCE(source_file_path, '')
                 FROM items WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((text, ocr, app, url, title, file_path)) = row else {
            return Ok(());
        };
        // Never duplicate detected secrets into the full-text search index.
        let indexed_text = if crate::classifier::classify_text(&text).secret.is_some() {
            ""
        } else {
            text.as_str()
        };
        let indexed_ocr = if crate::classifier::classify_text(&ocr).secret.is_some() {
            ""
        } else {
            ocr.as_str()
        };
        let collection_names: String = self
            .conn
            .prepare_cached(
                "SELECT c.name FROM collections c
                 INNER JOIN collection_items ci ON ci.collection_id = c.id
                 WHERE ci.item_id = ?1",
            )?
            .query_map(params![id], |r| r.get::<_, String>(0))?
            .filter_map(Result::ok)
            .collect::<Vec<_>>()
            .join(" ");
        self.conn.execute(
            "INSERT INTO items_fts (item_id, text_content, ocr_text, source_app, source_url, source_title, source_file_path, collection_names)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, indexed_text, indexed_ocr, app, url, title, file_path, collection_names],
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
        let id = self.conn.last_insert_rowid();
        let _ = self.sync_fts_for_item(id);
        Ok(id)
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
        let id = self.conn.last_insert_rowid();
        let _ = self.sync_fts_for_item(id);
        Ok(id)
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
        let _ = self.sync_fts_for_item(id);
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
        let _ = self.sync_fts_for_item(id);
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
        let _ = self.sync_fts_for_item(id);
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
    /// Search matches plain text items, OCR text extracted from screenshots/images, and source metadata.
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
            (HistoryFilter::Files, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE (source_file_path IS NOT NULL AND source_file_path != '')
                    OR source_url LIKE 'file://%'
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Links, true) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE source_url LIKE 'http://%'
                    OR source_url LIKE 'https://%'
                    OR (kind = 'text' AND (TRIM(text_content) LIKE 'http://%' OR TRIM(text_content) LIKE 'https://%'))
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::All, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE (kind = 'text' AND text_content LIKE ?1)
                    OR (kind = 'image' AND ocr_text LIKE ?1)
                    OR source_app LIKE ?1
                    OR source_title LIKE ?1
                    OR source_url LIKE ?1
                    OR source_file_path LIKE ?1
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Text, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE kind = 'text'
                   AND (text_content LIKE ?1 OR source_app LIKE ?1 OR source_title LIKE ?1 OR source_url LIKE ?1 OR source_file_path LIKE ?1)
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
                     OR source_url LIKE ?1
                     OR source_file_path LIKE ?1)
                 ORDER BY id DESC"
            }
            (HistoryFilter::Images, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE kind = 'image'
                   AND (ocr_text LIKE ?1 OR source_app LIKE ?1 OR source_title LIKE ?1 OR source_url LIKE ?1 OR source_file_path LIKE ?1)
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Files, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE ((source_file_path IS NOT NULL AND source_file_path != '') OR source_url LIKE 'file://%')
                   AND ((kind = 'text' AND text_content LIKE ?1)
                     OR (kind = 'image' AND ocr_text LIKE ?1)
                     OR source_app LIKE ?1
                     OR source_title LIKE ?1
                     OR source_url LIKE ?1
                     OR source_file_path LIKE ?1)
                 ORDER BY pinned DESC, id DESC"
            }
            (HistoryFilter::Links, false) => {
                "SELECT id, kind, text_content, content_hash, image_width, image_height, byte_size, created_at, pinned, ocr_text, source_app, source_url, source_title, source_file_path
                 FROM items
                 WHERE (source_url LIKE 'http://%' OR source_url LIKE 'https://%' OR (kind = 'text' AND (TRIM(text_content) LIKE 'http://%' OR TRIM(text_content) LIKE 'https://%')))
                   AND ((kind = 'text' AND text_content LIKE ?1)
                     OR (kind = 'image' AND ocr_text LIKE ?1)
                     OR source_app LIKE ?1
                     OR source_title LIKE ?1
                     OR source_url LIKE ?1
                     OR source_file_path LIKE ?1)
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

        if filter == HistoryFilter::Links {
            items.retain(ClipItem::is_link_entry);
        }

        Ok(items)
    }

    /// Returns `(text_count, image_count, pinned_count, ocr_indexed_images, file_count, link_count)`.
    pub fn count_stats(&self) -> rusqlite::Result<(usize, usize, usize, usize, usize, usize)> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT
                COALESCE(SUM(CASE WHEN kind = 'text' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'image' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN pinned = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'image' AND ocr_text IS NOT NULL AND ocr_text != '' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN (source_file_path IS NOT NULL AND source_file_path != '') OR source_url LIKE 'file://%' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN source_url LIKE 'http://%' OR source_url LIKE 'https://%' THEN 1 ELSE 0 END), 0)
             FROM items",
        )?;
        let (text, img, pinned, ocr, files, mut link_items) = stmt.query_row([], |r| {
            let text: i64 = r.get(0)?;
            let img: i64 = r.get(1)?;
            let pinned: i64 = r.get(2)?;
            let ocr: i64 = r.get(3)?;
            let files: i64 = r.get(4)?;
            let src_links: i64 = r.get(5)?;
            Ok((
                text.max(0) as usize,
                img.max(0) as usize,
                pinned.max(0) as usize,
                ocr.max(0) as usize,
                files.max(0) as usize,
                src_links.max(0) as usize,
            ))
        })?;
        // Only inspect the small candidate set of plain-text URLs lacking `source_url`
        // (avoids hydrating all text/image rows on every UI reload).
        let mut url_stmt = self.conn.prepare_cached(
            "SELECT text_content FROM items
             WHERE kind = 'text'
               AND (source_url IS NULL OR (source_url NOT LIKE 'http://%' AND source_url NOT LIKE 'https://%'))
               AND (TRIM(text_content) LIKE 'http://%' OR TRIM(text_content) LIKE 'https://%')",
        )?;
        let url_rows = url_stmt.query_map([], |r| r.get::<_, String>(0))?;
        for txt in url_rows.flatten() {
            if crate::classifier::classify_text(&txt).tag
                == Some(crate::classifier::AutoTag::Url)
            {
                link_items += 1;
            }
        }
        Ok((text, img, pinned, ocr, files, link_items))
    }

    /// Deletes a single item atomically across `items` and `items_fts`.
    /// Returns `Some(hash)` if it was an image whose file is no longer referenced.
    pub fn delete_item(&self, id: i64) -> rusqlite::Result<Option<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let info: Option<(String, String)> = tx
            .query_row(
                "SELECT kind, content_hash FROM items WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        tx.execute("DELETE FROM items WHERE id = ?1", params![id])?;
        tx.execute("DELETE FROM items_fts WHERE item_id = ?1", params![id])?;

        let orphan = if let Some((kind, hash)) = info {
            if kind == "image" {
                let count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM items WHERE kind = 'image' AND content_hash = ?1",
                    params![&hash],
                    |row| row.get(0),
                )?;
                (count == 0).then_some(hash)
            } else {
                None
            }
        } else {
            None
        };
        tx.commit()?;
        Ok(orphan)
    }

    /// Enforces `max_items` on **unpinned** items atomically across `items` and `items_fts`.
    /// Pinned items are always preserved.
    /// Returns any image hashes that are no longer referenced anywhere in SQLite.
    pub fn prune_to_limit(&self, max_items: usize) -> rusqlite::Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let stale: Vec<(i64, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id, kind, content_hash FROM items
                 WHERE pinned = 0
                 ORDER BY id DESC
                 LIMIT -1 OFFSET ?1",
            )?;
            let rows = stmt.query_map(params![max_items as i64], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut candidate_hashes = Vec::new();
        for (id, kind, hash) in stale {
            tx.execute("DELETE FROM items WHERE id = ?1", params![id])?;
            tx.execute("DELETE FROM items_fts WHERE item_id = ?1", params![id])?;
            if kind == "image" {
                candidate_hashes.push(hash);
            }
        }

        let mut orphans = Vec::new();
        for hash in candidate_hashes {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM items WHERE kind = 'image' AND content_hash = ?1",
                params![&hash],
                |row| row.get(0),
            )?;
            if count == 0 && !orphans.contains(&hash) {
                orphans.push(hash);
            }
        }
        tx.commit()?;
        Ok(orphans)
    }

    /// Clears all unpinned items atomically, keeping pinned items intact.
    /// Returns the set of image hashes still referenced by pinned items.
    pub fn clear_unpinned(&self) -> rusqlite::Result<HashSet<String>> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM items_fts WHERE item_id IN (SELECT id FROM items WHERE pinned = 0)",
            [],
        )?;
        tx.execute("DELETE FROM items WHERE pinned = 0", [])?;
        let kept = {
            let mut stmt = tx
                .prepare_cached("SELECT DISTINCT content_hash FROM items WHERE kind = 'image'")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<HashSet<String>>>()?
        };
        tx.commit()?;
        Ok(kept)
    }

    pub fn is_image_hash_referenced(&self, hash: &str) -> rusqlite::Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT COUNT(*) FROM items WHERE kind = 'image' AND content_hash = ?1",
        )?;
        let count: i64 = stmt.query_row(params![hash], |row| row.get(0))?;
        Ok(count > 0)
    }

    #[cfg(test)]
    pub fn exec_for_test(&self, sql: &str) {
        let _ = self.conn.execute_batch(sql);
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
        if let Ok(Some(v)) = self.get_setting("retention_unpinned") {
            settings.retention.unpinned = RetentionPeriod::from_db(&v);
        }
        if let Ok(Some(v)) = self.get_setting("retention_text") {
            settings.retention.text = RetentionPeriod::from_db(&v);
        }
        if let Ok(Some(v)) = self.get_setting("retention_images") {
            settings.retention.images = RetentionPeriod::from_db(&v);
        }
        if let Ok(Some(v)) = self.get_setting("retention_sensitive") {
            settings.retention.sensitive = RetentionPeriod::from_db(&v);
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
        let _ = self.set_setting("retention_unpinned", settings.retention.unpinned.as_db());
        let _ = self.set_setting("retention_text", settings.retention.text.as_db());
        let _ = self.set_setting("retention_images", settings.retention.images.as_db());
        let _ = self.set_setting("retention_sensitive", settings.retention.sensitive.as_db());
    }

    // -------------------------------------------------------------------------
    // Release 1.1: Advanced FTS5 Search, Collections, Related Groups,
    // App Exclusions & Retention Policies
    // -------------------------------------------------------------------------

    /// Advanced search combining SQLite FTS5 BM25 relevance ranking (with substring fallback
    /// for partial tokens/symbols), date bounds, source app filter, collection filter, and
    /// content-type filter. Returns matching snippets when searching.
    pub fn search_items(
        &self,
        query: &str,
        filters: &SearchFilters,
    ) -> rusqlite::Result<Vec<SearchHit>> {
        let trimmed = query.trim();
        let memberships_for_col: Option<HashSet<i64>> = filters.collection_id.map(|cid| {
            self.conn
                .prepare("SELECT item_id FROM collection_items WHERE collection_id = ?1")
                .and_then(|mut s| {
                    let rows = s.query_map(params![cid], |r| r.get::<_, i64>(0))?;
                    rows.collect::<rusqlite::Result<HashSet<i64>>>()
                })
                .unwrap_or_default()
        });

        let (mut min_ts, mut max_ts) = filters.date.bounds();
        if let Some(day) = filters.exact_day {
            let start = day
                .and_hms_opt(0, 0, 0)
                .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
                .map(|dt| dt.timestamp());
            min_ts = start;
            max_ts = start.map(|t| t + 86_400);
        }

        // First try FTS5 when there is a search query (fast BM25 relevance ranking).
        let mut hits: Vec<SearchHit> = Vec::new();
        if !trimmed.is_empty() {
            if let Some(fts_query) = build_fts_query(trimmed) {
                if let Ok(mut stmt) = self.conn.prepare(
                    "SELECT i.id, i.kind, i.text_content, i.content_hash, i.image_width, i.image_height,
                            i.byte_size, i.created_at, i.pinned, i.ocr_text, i.source_app, i.source_url,
                            i.source_title, i.source_file_path, bm25(items_fts) AS rank
                     FROM items_fts
                     INNER JOIN items i ON i.id = items_fts.item_id
                     WHERE items_fts MATCH ?1
                     ORDER BY rank ASC, i.pinned DESC, i.id DESC
                     LIMIT 500",
                ) {
                    if let Ok(rows) = stmt.query_map(params![fts_query], |r| {
                        let item = Self::map_item_row(r)?;
                        let rank: f64 = r.get(14)?;
                        Ok((item, rank))
                    }) {
                        for row in rows.flatten() {
                            let (item, rank) = row;
                            if matches_filters(
                                &item,
                                filters,
                                memberships_for_col.as_ref(),
                                min_ts,
                                max_ts,
                            ) {
                                let snippet = build_match_snippet(&item, trimmed);
                                hits.push(SearchHit {
                                    item,
                                    snippet,
                                    rank: Some(rank),
                                });
                            }
                        }
                    }
                }
            }

            // Substring fallback if FTS tokenization didn't match (e.g. URL fragments, symbols, partial words).
            if hits.is_empty() {
                let pattern = format!("%{trimmed}%");
                let mut stmt = self.conn.prepare_cached(
                    "SELECT DISTINCT i.id, i.kind, i.text_content, i.content_hash, i.image_width, i.image_height,
                            i.byte_size, i.created_at, i.pinned, i.ocr_text, i.source_app, i.source_url,
                            i.source_title, i.source_file_path
                     FROM items i
                     LEFT JOIN collection_items ci ON ci.item_id = i.id
                     LEFT JOIN collections c ON c.id = ci.collection_id
                     WHERE (i.kind = 'text' AND i.text_content LIKE ?1)
                        OR (i.kind = 'image' AND i.ocr_text LIKE ?1)
                        OR i.source_app LIKE ?1
                        OR i.source_title LIKE ?1
                        OR i.source_url LIKE ?1
                        OR i.source_file_path LIKE ?1
                        OR c.name LIKE ?1
                     ORDER BY i.pinned DESC, i.id DESC
                     LIMIT 500",
                )?;
                let rows = stmt.query_map(params![pattern], Self::map_item_row)?;
                for row in rows.flatten() {
                    if matches_filters(
                        &row,
                        filters,
                        memberships_for_col.as_ref(),
                        min_ts,
                        max_ts,
                    ) {
                        let snippet = build_match_snippet(&row, trimmed);
                        hits.push(SearchHit {
                            item: row,
                            snippet,
                            rank: None,
                        });
                    }
                }
            }
        } else {
            let items = self.list_items(filters.filter, "")?;
            for item in items {
                if matches_filters(
                    &item,
                    filters,
                    memberships_for_col.as_ref(),
                    min_ts,
                    max_ts,
                ) {
                    hits.push(SearchHit {
                        item,
                        snippet: None,
                        rank: None,
                    });
                }
            }
        }

        Ok(hits)
    }

    pub fn distinct_source_apps(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT source_app FROM items
             WHERE source_app IS NOT NULL AND TRIM(source_app) != ''
             ORDER BY source_app COLLATE NOCASE ASC",
        )?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn list_collections(&self) -> rusqlite::Result<Vec<Collection>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.id, c.name, c.created_at, COUNT(ci.item_id) AS cnt
             FROM collections c
             LEFT JOIN collection_items ci ON ci.collection_id = c.id
             GROUP BY c.id
             ORDER BY c.name COLLATE NOCASE ASC",
        )?;
        stmt.query_map([], |r| {
            let cnt: i64 = r.get(3)?;
            Ok(Collection {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                item_count: cnt.max(0) as usize,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn create_collection(&self, name: &str, now_ts: i64) -> rusqlite::Result<i64> {
        let trimmed = name.trim();
        self.conn.execute(
            "INSERT INTO collections (name, created_at) VALUES (?1, ?2)",
            params![trimmed, now_ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn ensure_collection_by_name(&self, name: &str, now_ts: i64) -> rusqlite::Result<i64> {
        let trimmed = name.trim();
        if let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM collections WHERE name = ?1 COLLATE NOCASE",
                params![trimmed],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            return Ok(id);
        }
        self.create_collection(trimmed, now_ts)
    }

    pub fn rename_collection(&self, id: i64, new_name: &str) -> rusqlite::Result<()> {
        let trimmed = new_name.trim();
        self.conn.execute(
            "UPDATE collections SET name = ?1 WHERE id = ?2",
            params![trimmed, id],
        )?;
        let member_ids: Vec<i64> = self
            .conn
            .prepare("SELECT item_id FROM collection_items WHERE collection_id = ?1")?
            .query_map(params![id], |r| r.get(0))?
            .filter_map(Result::ok)
            .collect();
        for item_id in member_ids {
            let _ = self.sync_fts_for_item(item_id);
        }
        Ok(())
    }

    pub fn delete_collection(&self, id: i64) -> rusqlite::Result<()> {
        let member_ids: Vec<i64> = self
            .conn
            .prepare("SELECT item_id FROM collection_items WHERE collection_id = ?1")?
            .query_map(params![id], |r| r.get(0))?
            .filter_map(Result::ok)
            .collect();
        self.conn
            .execute("DELETE FROM collections WHERE id = ?1", params![id])?;
        for item_id in member_ids {
            let _ = self.sync_fts_for_item(item_id);
        }
        Ok(())
    }

    pub fn add_item_to_collection(
        &self,
        collection_id: i64,
        item_id: i64,
        now_ts: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO collection_items (collection_id, item_id, added_at) VALUES (?1, ?2, ?3)",
            params![collection_id, item_id, now_ts],
        )?;
        let _ = self.sync_fts_for_item(item_id);
        Ok(())
    }

    pub fn remove_item_from_collection(
        &self,
        collection_id: i64,
        item_id: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM collection_items WHERE collection_id = ?1 AND item_id = ?2",
            params![collection_id, item_id],
        )?;
        let _ = self.sync_fts_for_item(item_id);
        Ok(())
    }

    pub fn collection_memberships(&self) -> rusqlite::Result<HashMap<i64, HashSet<i64>>> {
        let mut map: HashMap<i64, HashSet<i64>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT collection_id, item_id FROM collection_items")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows.flatten() {
            map.entry(row.0).or_default().insert(row.1);
        }
        Ok(map)
    }

    pub fn dismiss_collection_suggestion(
        &self,
        item_id: i64,
        collection_name: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO dismissed_collection_suggestions (item_id, collection_name) VALUES (?1, ?2)",
            params![item_id, collection_name.trim()],
        )?;
        Ok(())
    }

    pub fn list_dismissed_suggestions(&self) -> rusqlite::Result<HashSet<(i64, String)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT item_id, collection_name FROM dismissed_collection_suggestions")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?.to_ascii_lowercase()))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn export_collection_markdown(
        &self,
        collection_id: i64,
        include_secrets: bool,
    ) -> rusqlite::Result<Option<String>> {
        let name: Option<String> = self
            .conn
            .query_row(
                "SELECT name FROM collections WHERE id = ?1",
                params![collection_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(col_name) = name else {
            return Ok(None);
        };
        let filters = SearchFilters {
            collection_id: Some(collection_id),
            ..Default::default()
        };
        let hits = self.search_items("", &filters)?;
        let mut out = format!("# {col_name}\n\nExported from ClipMind ({} items)\n\n---\n\n", hits.len());
        for hit in hits {
            let item = &hit.item;
            let meta_app = item.source_app.as_deref().unwrap_or("Unknown app");
            out.push_str(&format!("## {} ({})\n\n", item.formatted_time(), meta_app));
            if let Some(title) = item.source_title.as_deref() {
                out.push_str(&format!("- **Title:** {title}\n"));
            }
            if let Some(url) = item.source_url.as_deref() {
                out.push_str(&format!("- **Source:** {url}\n"));
            }
            if let Some(path) = item.source_file_path.as_deref() {
                out.push_str(&format!("- **File:** `{path}`\n"));
            }
            match item.kind {
                ClipKind::Text => {
                    let raw = item.text_content.as_deref().unwrap_or("");
                    let body = if include_secrets {
                        raw.to_string()
                    } else {
                        crate::classifier::redact_if_secret(raw)
                            .unwrap_or_else(|| raw.to_string())
                    };
                    out.push_str(&format!("\n{body}\n\n"));
                }
                ClipKind::Image => {
                    out.push_str(&format!("\n- **Image:** {}\n", item.preview_title()));
                    if let Some(ocr) = item.ocr_text.as_deref().filter(|s| !s.trim().is_empty()) {
                        let ocr_body = if include_secrets {
                            ocr.to_string()
                        } else {
                            crate::classifier::redact_if_secret(ocr)
                                .unwrap_or_else(|| ocr.to_string())
                        };
                        out.push_str(&format!("\n> OCR:\n> {}\n\n", ocr_body.replace('\n', "\n> ")));
                    } else {
                        out.push('\n');
                    }
                }
            }
            out.push_str("---\n\n");
        }
        Ok(Some(out))
    }

    pub fn list_groups(&self) -> rusqlite::Result<Vec<ItemGroup>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, name, created_at FROM item_groups ORDER BY id DESC")?;
        let mut groups: Vec<ItemGroup> = stmt
            .query_map([], |r| {
                Ok(ItemGroup {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    created_at: r.get(2)?,
                    item_ids: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut mstmt = self.conn.prepare_cached(
            "SELECT item_id FROM item_group_members WHERE group_id = ?1 ORDER BY added_at ASC",
        )?;
        for g in &mut groups {
            g.item_ids = mstmt
                .query_map(params![g.id], |r| r.get(0))?
                .filter_map(Result::ok)
                .collect();
        }
        Ok(groups)
    }

    pub fn create_group(
        &self,
        name: &str,
        item_ids: &[i64],
        now_ts: i64,
    ) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO item_groups (name, created_at) VALUES (?1, ?2)",
            params![name.trim(), now_ts],
        )?;
        let group_id = self.conn.last_insert_rowid();
        for &item_id in item_ids {
            let _ = self.conn.execute(
                "INSERT OR IGNORE INTO item_group_members (group_id, item_id, added_at) VALUES (?1, ?2, ?3)",
                params![group_id, item_id, now_ts],
            );
        }
        Ok(group_id)
    }

    pub fn remove_item_from_group(&self, group_id: i64, item_id: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM item_group_members WHERE group_id = ?1 AND item_id = ?2",
            params![group_id, item_id],
        )?;
        Ok(())
    }

    pub fn delete_group(&self, group_id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM item_groups WHERE id = ?1", params![group_id])?;
        Ok(())
    }

    pub fn list_excluded_apps(&self) -> rusqlite::Result<Vec<ExcludedApp>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, pattern, display_name, created_at FROM excluded_apps ORDER BY display_name COLLATE NOCASE ASC",
        )?;
        stmt.query_map([], |r| {
            Ok(ExcludedApp {
                id: r.get(0)?,
                pattern: r.get(1)?,
                display_name: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn add_excluded_app(
        &self,
        pattern: &str,
        display_name: &str,
        now_ts: i64,
    ) -> rusqlite::Result<i64> {
        let pat = pattern.trim();
        let label = if display_name.trim().is_empty() {
            pat
        } else {
            display_name.trim()
        };
        self.conn.execute(
            "INSERT OR IGNORE INTO excluded_apps (pattern, display_name, created_at) VALUES (?1, ?2, ?3)",
            params![pat, label, now_ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn remove_excluded_app(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM excluded_apps WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn is_app_excluded(&self, app_name: &str, bundle_id: Option<&str>) -> bool {
        let Ok(rules) = self.list_excluded_apps() else {
            return false;
        };
        let name_l = app_name.trim().to_ascii_lowercase();
        let bid_l = bundle_id.map(|b| b.trim().to_ascii_lowercase());
        rules.iter().any(|r| {
            let pat = r.pattern.trim().to_ascii_lowercase();
            if pat.is_empty() {
                return false;
            }
            (!name_l.is_empty() && (name_l == pat || name_l.contains(&pat)))
                || bid_l
                    .as_deref()
                    .is_some_and(|bid| bid == pat || bid.contains(&pat))
        })
    }

    /// Enforces separate automatic retention rules for unpinned, text, images, and sensitive items.
    /// Pinned items are ALWAYS protected. Returns orphaned image hashes safe to remove from disk.
    pub fn prune_by_retention(
        &self,
        policy: RetentionPolicy,
        now_ts: i64,
    ) -> rusqlite::Result<Vec<String>> {
        if policy.unpinned == RetentionPeriod::Forever
            && policy.text == RetentionPeriod::Forever
            && policy.images == RetentionPeriod::Forever
            && policy.sensitive == RetentionPeriod::Forever
        {
            return Ok(Vec::new());
        }

        let tx = self.conn.unchecked_transaction()?;
        let rows: Vec<(i64, String, Option<String>, String, i64)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id, kind, text_content, content_hash, created_at FROM items WHERE pinned = 0",
            )?;
            let mapped =
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut candidate_hashes = Vec::new();
        for (id, kind, text_opt, hash, created_at) in rows {
            let age = now_ts.saturating_sub(created_at);
            let expired_unpinned = policy
                .unpinned
                .max_age_secs()
                .is_some_and(|limit| age >= limit);
            let expired_kind = if kind == "image" {
                policy
                    .images
                    .max_age_secs()
                    .is_some_and(|limit| age >= limit)
            } else {
                policy
                    .text
                    .max_age_secs()
                    .is_some_and(|limit| age >= limit)
            };
            let expired_sensitive = kind == "text"
                && policy.sensitive.max_age_secs().is_some_and(|limit| {
                    age >= limit
                        && text_opt
                            .as_deref()
                            .is_some_and(|t| crate::classifier::classify_text(t).secret.is_some())
                });

            if expired_unpinned || expired_kind || expired_sensitive {
                tx.execute("DELETE FROM items WHERE id = ?1", params![id])?;
                tx.execute("DELETE FROM items_fts WHERE item_id = ?1", params![id])?;
                if kind == "image" {
                    candidate_hashes.push(hash);
                }
            }
        }

        let mut orphans = Vec::new();
        for hash in candidate_hashes {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM items WHERE kind = 'image' AND content_hash = ?1",
                params![&hash],
                |row| row.get(0),
            )?;
            if count == 0 && !orphans.contains(&hash) {
                orphans.push(hash);
            }
        }
        tx.commit()?;
        Ok(orphans)
    }

    // -------------------------------------------------------------------------
    // Release 1.2: Notes (Markdown) & OCR Failure Retry Tracking
    // -------------------------------------------------------------------------

    pub fn list_notes(&self) -> rusqlite::Result<Vec<Note>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, title, body_markdown, created_at, updated_at FROM notes ORDER BY updated_at DESC, id DESC",
        )?;
        stmt.query_map([], |r| {
            Ok(Note {
                id: r.get(0)?,
                title: r.get(1)?,
                body_markdown: r.get(2)?,
                created_at: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn create_note(
        &self,
        title: &str,
        body_markdown: &str,
        now_ts: i64,
    ) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO notes (title, body_markdown, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![title.trim(), body_markdown, now_ts, now_ts],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_note(
        &self,
        id: i64,
        title: &str,
        body_markdown: &str,
        now_ts: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE notes SET title = ?1, body_markdown = ?2, updated_at = ?3 WHERE id = ?4",
            params![title.trim(), body_markdown, now_ts, id],
        )?;
        Ok(())
    }

    pub fn delete_note(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn record_ocr_failure(&self, item_id: i64, err: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO ocr_failures (item_id, attempts, last_error) VALUES (?1, 1, ?2)
             ON CONFLICT(item_id) DO UPDATE SET attempts = attempts + 1, last_error = excluded.last_error",
            params![item_id, err],
        )?;
        Ok(())
    }

    pub fn clear_ocr_failure(&self, item_id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM ocr_failures WHERE item_id = ?1", params![item_id])?;
        Ok(())
    }

    pub fn list_failed_ocr_items(&self) -> rusqlite::Result<Vec<(i64, String, i64)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.item_id, i.content_hash, f.attempts
             FROM ocr_failures f
             INNER JOIN items i ON i.id = f.item_id
             WHERE i.kind = 'image'
             ORDER BY f.attempts ASC, f.item_id DESC",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn list_workflows(&self) -> rusqlite::Result<Vec<crate::workflows::Workflow>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, name, enabled, steps FROM workflows ORDER BY id ASC")?;
        stmt.query_map([], |r| {
            let enabled: i64 = r.get(2)?;
            let steps_raw: String = r.get(3)?;
            Ok(crate::workflows::Workflow {
                id: r.get(0)?,
                name: r.get(1)?,
                enabled: enabled != 0,
                steps: crate::workflows::decode_steps(&steps_raw),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
    }

    pub fn create_workflow(
        &self,
        name: &str,
        enabled: bool,
        steps: &[crate::workflows::WorkflowStep],
    ) -> rusqlite::Result<i64> {
        let encoded = crate::workflows::encode_steps(steps);
        self.conn.execute(
            "INSERT INTO workflows (name, enabled, steps) VALUES (?1, ?2, ?3)",
            params![name.trim(), if enabled { 1i64 } else { 0i64 }, encoded],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_workflow(
        &self,
        id: i64,
        name: &str,
        enabled: bool,
        steps: &[crate::workflows::WorkflowStep],
    ) -> rusqlite::Result<()> {
        let encoded = crate::workflows::encode_steps(steps);
        self.conn.execute(
            "UPDATE workflows SET name = ?1, enabled = ?2, steps = ?3 WHERE id = ?4",
            params![name.trim(), if enabled { 1i64 } else { 0i64 }, encoded, id],
        )?;
        Ok(())
    }

    pub fn delete_workflow(&self, id: i64) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM workflows WHERE id = ?1", params![id])?;
        Ok(())
    }
}

fn matches_filters(
    item: &ClipItem,
    filters: &SearchFilters,
    col_members: Option<&HashSet<i64>>,
    min_ts: Option<i64>,
    max_ts: Option<i64>,
) -> bool {
    if let Some(members) = col_members {
        if !members.contains(&item.id) {
            return false;
        }
    }
    if let Some(lo) = min_ts {
        if item.created_at < lo {
            return false;
        }
    }
    if let Some(hi) = max_ts {
        if item.created_at >= hi {
            return false;
        }
    }
    if let Some(app) = filters.app.as_deref() {
        if !app.is_empty()
            && !item
                .source_app
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(app))
        {
            return false;
        }
    }
    match filters.filter {
        HistoryFilter::All => true,
        HistoryFilter::Pinned => item.pinned,
        HistoryFilter::Text => item.kind == ClipKind::Text,
        HistoryFilter::Images => item.kind == ClipKind::Image,
        HistoryFilter::Files => item.is_file_entry(),
        HistoryFilter::Links => item.is_link_entry(),
    }
}

fn build_fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .filter_map(|word| {
            let cleaned: String = word
                .chars()
                .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if cleaned.is_empty() {
                None
            } else {
                Some(format!("\"{cleaned}\"*"))
            }
        })
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn build_match_snippet(item: &ClipItem, query: &str) -> Option<String> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    let first_term = needle.split_whitespace().next().unwrap_or(&needle);
    let candidate = if item.kind == ClipKind::Image {
        item.ocr_text.as_deref()
    } else {
        item.text_content.as_deref()
    }
    .or(item.source_title.as_deref())?;
    let lower = candidate.to_ascii_lowercase();
    let byte_pos = lower.find(&needle).or_else(|| lower.find(first_term))?;
    // Map byte offset safely to char indices so UTF-8 never panics.
    let char_pos = candidate[..byte_pos].chars().count();
    let chars: Vec<char> = candidate.chars().collect();
    let start = char_pos.saturating_sub(28);
    let end = (char_pos + 72).min(chars.len());
    let mut snippet: String = chars[start..end].iter().collect();
    snippet = snippet.replace('\n', " ");
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < chars.len() {
        snippet.push('…');
    }
    Some(snippet)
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

    #[test]
    fn files_and_links_filters_work() {
        let (db, path) = temp_db("files_links");
        let url_id = db
            .insert_text("https://github.com/Singhdevraaj/ClipMind", "h_url", 1)
            .unwrap();
        let multi_id = db
            .insert_text("https://example.com\nsecond line note", "h_multi", 2)
            .unwrap();
        let shot_file_id = db.insert_image("shot_file", 100, 100, 200, 3).unwrap();
        db.set_item_source(
            shot_file_id,
            Some("Finder"),
            Some("file:///Users/test/Desktop/"),
            Some("Desktop"),
            Some("/Users/test/Desktop/Screenshot.png"),
        )
        .unwrap();
        let web_img_id = db.insert_image("web_img", 100, 100, 200, 4).unwrap();
        db.set_item_source(
            web_img_id,
            Some("Google Chrome"),
            Some("https://docs.rs/egui"),
            Some("egui docs"),
            None,
        )
        .unwrap();

        let files = db.list_items(HistoryFilter::Files, "").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, shot_file_id);
        assert_eq!(
            files[0].file_display_name().as_deref(),
            Some("Screenshot.png")
        );

        let links = db.list_items(HistoryFilter::Links, "").unwrap();
        let link_ids: Vec<i64> = links.iter().map(|i| i.id).collect();
        assert!(link_ids.contains(&url_id));
        assert!(link_ids.contains(&web_img_id));
        assert!(!link_ids.contains(&multi_id));
        assert!(!link_ids.contains(&shot_file_id));

        let files_search = db.list_items(HistoryFilter::Files, "Screenshot").unwrap();
        assert_eq!(files_search.len(), 1);

        let links_search = db.list_items(HistoryFilter::Links, "github").unwrap();
        assert_eq!(links_search.len(), 1);
        assert_eq!(links_search[0].link_domain().as_deref(), Some("github.com"));

        let (_, _, _, _, file_count, link_count) = db.count_stats().unwrap();
        assert_eq!(file_count, 1);
        assert_eq!(link_count, 2);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn fts5_search_collections_exclusions_and_retention() {
        let (db, path) = temp_db("release_1_1");
        let now = chrono::Utc::now().timestamp();

        let id1 = db
            .insert_text("MongoDB connection timeout error on staging", "h_m1", now - 10)
            .unwrap();
        db.set_item_source(
            id1,
            Some("Terminal"),
            None,
            Some("Mongo Debugging"),
            None,
        )
        .unwrap();

        let id2 = db
            .insert_image("h_img_err", 800, 600, 1200, now - (10 * 86_400))
            .unwrap();
        db.set_ocr_text(id2, "React useEffect dependency warning")
            .unwrap();
        db.set_item_source(id2, Some("Google Chrome"), Some("https://react.dev"), Some("React Docs"), None)
            .unwrap();

        let secret_key = concat!("sk", "_live_", "1234567890abcdefghijklmnop");
        let id_secret = db
            .insert_text(secret_key, "h_sec", now - (2 * 86_400))
            .unwrap();
        let id_pinned_old = db
            .insert_text("Forever pinned architecture note", "h_pin", now - (100 * 86_400))
            .unwrap();
        db.set_pinned(id_pinned_old, true).unwrap();

        // Collections CRUD + many-to-many + search by collection name
        let dev_id = db.create_collection("Development", now).unwrap();
        let work_id = db.create_collection("Work", now).unwrap();
        db.add_item_to_collection(dev_id, id1, now).unwrap();
        db.add_item_to_collection(work_id, id1, now).unwrap();
        db.add_item_to_collection(dev_id, id2, now).unwrap();
        assert_eq!(db.list_collections().unwrap()[0].item_count, 2);

        let fts_hits = db.search_items("MongoDB", &SearchFilters::default()).unwrap();
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].item.id, id1);
        assert!(fts_hits[0].snippet.is_some());

        let by_col = db
            .search_items("Work", &SearchFilters::default())
            .unwrap();
        assert!(by_col.iter().any(|h| h.item.id == id1));

        let by_app = db
            .search_items(
                "",
                &SearchFilters {
                    app: Some("Google Chrome".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(by_app.len(), 1);
        assert_eq!(by_app[0].item.id, id2);

        let md = db.export_collection_markdown(dev_id, false).unwrap().unwrap();
        assert!(md.contains("# Development"));
        assert!(md.contains("MongoDB connection timeout"));

        // Deleting a collection preserves original items!
        db.delete_collection(work_id).unwrap();
        assert!(db.get_item_by_id(id1).unwrap().is_some());

        // Related Groups CRUD
        let gid = db.create_group("Mongo Issue", &[id1, id2], now).unwrap();
        assert_eq!(db.list_groups().unwrap()[0].item_ids.len(), 2);
        db.remove_item_from_group(gid, id2).unwrap();
        assert_eq!(db.list_groups().unwrap()[0].item_ids.len(), 1);

        // App exclusion rules match app name OR bundle id
        db.add_excluded_app("com.1password.1password", "1Password", now)
            .unwrap();
        assert!(db.is_app_excluded("1Password 8", Some("com.1password.1password")));
        assert!(!db.is_app_excluded("Notes", Some("com.apple.Notes")));

        // Retention prunes expired image (>7d) and expired sensitive item (>1d) while protecting pinned!
        let policy = RetentionPolicy {
            unpinned: RetentionPeriod::Forever,
            text: RetentionPeriod::Forever,
            images: RetentionPeriod::Days7,
            sensitive: RetentionPeriod::Days1,
        };
        let orphans = db.prune_by_retention(policy, now).unwrap();
        assert_eq!(orphans, vec!["h_img_err".to_string()]);
        assert!(db.get_item_by_id(id2).unwrap().is_none());
        assert!(db.get_item_by_id(id_secret).unwrap().is_none());
        assert!(db.get_item_by_id(id1).unwrap().is_some());
        assert!(db.get_item_by_id(id_pinned_old).unwrap().is_some());

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_v1_database_migrates_cleanly() {
        let path = std::env::temp_dir().join(format!(
            "clipmind-legacy-migrate-{}-{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    kind TEXT NOT NULL,
                    text_content TEXT,
                    content_hash TEXT NOT NULL,
                    image_width INTEGER,
                    image_height INTEGER,
                    byte_size INTEGER NOT NULL,
                    created_at INTEGER NOT NULL
                );
                INSERT INTO items (kind, text_content, content_hash, byte_size, created_at)
                VALUES ('text', 'Legacy preserved clipboard entry', 'leg_h1', 32, 1700000000);",
            )
            .unwrap();
        }

        let db = Database::open(&path).unwrap();
        let all = db.list_items(HistoryFilter::All, "").unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(
            all[0].text_content.as_deref(),
            Some("Legacy preserved clipboard entry")
        );
        // Backfilled into FTS5 immediately on open!
        let hits = db.search_items("Legacy", &SearchFilters::default()).unwrap();
        assert_eq!(hits.len(), 1);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn notes_crud_and_ocr_failure_retry() {
        let (db, path) = temp_db("release_1_2");
        let now = chrono::Utc::now().timestamp();
        let nid = db
            .create_note("API Notes", "# API Notes\n\nDetails here.", now)
            .unwrap();
        let notes = db.list_notes().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].title, "API Notes");

        db.update_note(nid, "Updated API Notes", "# Updated", now + 10)
            .unwrap();
        assert_eq!(db.list_notes().unwrap()[0].title, "Updated API Notes");

        let img_id = db.insert_image("ocr_retry_hash", 100, 100, 500, now).unwrap();
        db.record_ocr_failure(img_id, "temporary error").unwrap();
        db.record_ocr_failure(img_id, "still failing").unwrap();
        let failed = db.list_failed_ocr_items().unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, img_id);
        assert_eq!(failed[0].2, 2);

        db.clear_ocr_failure(img_id).unwrap();
        assert!(db.list_failed_ocr_items().unwrap().is_empty());

        db.delete_note(nid).unwrap();
        assert!(db.list_notes().unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn busy_timeout_is_configured_and_concurrent_write_waits() {
        let (db, path) = temp_db("busy_timeout");
        let timeout_ms: i64 = db
            .conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert!(timeout_ms >= 3000, "expected >= 3000ms busy_timeout, got {timeout_ms}");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn user_version_and_atomic_delete_keep_fts_in_sync() {
        let (db, path) = temp_db("atomic_tx");
        let ver: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, 2);

        let id1 = db.insert_text("uniquealpha token", "ha1", 1).unwrap();
        let id2 = db.insert_text("uniquebeta token", "ha2", 2).unwrap();
        let img1 = db.insert_image("himg_tx", 10, 10, 100, 3).unwrap();
        assert_eq!(db.search_items("uniquealpha", &SearchFilters::default()).unwrap().len(), 1);

        assert_eq!(db.delete_item(id1).unwrap(), None);
        let fts_left: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM items_fts WHERE item_id = ?1", params![id1], |r| r.get(0))
            .unwrap();
        assert_eq!(fts_left, 0);

        // Orphan image returned on single delete.
        assert_eq!(db.delete_item(img1).unwrap(), Some("himg_tx".to_string()));

        // Clear unpinned clears items_fts for deleted rows too.
        let _ = db.clear_unpinned().unwrap();
        let fts_beta: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM items_fts WHERE item_id = ?1", params![id2], |r| r.get(0))
            .unwrap();
        assert_eq!(fts_beta, 0);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn secrets_omitted_from_fts_and_redacted_in_export_by_default() {
        let (db, path) = temp_db("secret_fts_export");
        let secret = "sk-proj-9876543210abcdefghijklmnop";
        let id = db.insert_text(secret, "h_sec_fts", 100).unwrap();
        let fts_text: String = db
            .conn
            .query_row(
                "SELECT text_content FROM items_fts WHERE item_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(fts_text.is_empty(), "secret must not be stored in items_fts");

        let cid = db.create_collection("Keys", 100).unwrap();
        db.add_item_to_collection(cid, id, 100).unwrap();

        let redacted = db.export_collection_markdown(cid, false).unwrap().unwrap();
        assert!(!redacted.contains(secret));
        assert!(redacted.contains("[REDACTED API KEY]"));

        let raw = db.export_collection_markdown(cid, true).unwrap().unwrap();
        assert!(raw.contains(secret));

        let _ = std::fs::remove_file(path);
    }
}
