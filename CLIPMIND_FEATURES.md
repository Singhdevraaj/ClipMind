# ClipMind — Complete Feature & Architecture Reference

> **A lightweight, local-first, privacy-first clipboard history manager built in pure Rust for macOS (with a standalone Windows port).**

| Metric | Value |
|---|---|
| **Installed macOS App** | `/Applications/ClipMind.app` (`9.9 MB`, Apple Silicon `arm64`, ad-hoc signed) |
| **Shareable macOS DMG** | `dist/ClipMind-1.0.0-arm64.dmg` (`5.3 MB`, checksum verified) |
| **Source Code (macOS)** | `clipmind/src/` — **18 Rust modules** (`15,568` lines) + `native/ocr_macos.m` |
| **Automated Tests** | **29 passed, 0 failed** (macOS) · **25 passed, 0 failed** (Windows shared modules) |
| **Network Calls (Default)** | **Zero** — 100% offline unless you explicitly enable optional AI |
| **Data Directory** | `~/Library/Application Support/com.clipmind.app/` (`0700` owner-only) |
| **Default Global Shortcut** | `Cmd + Shift + V` (macOS) · `Ctrl + Alt + V` (Windows) |
| **Repository** | `https://github.com/Singhdevraaj/ClipMind.git` (`main` = macOS, `windows` = Windows) |

---

## Table of Contents

1. [Core Clipboard Engine](#1-core-clipboard-engine)
2. [Window Modes, Global Shortcut & Animations](#2-window-modes-global-shortcut--animations)
3. [Search & Filtering (`Recent` Tab)](#3-search--filtering-recent-tab)
4. [Offline Natural Language Search](#4-offline-natural-language-search)
5. [Content Classification & Sensitive-Data Guard](#5-content-classification--sensitive-data-guard)
6. [Smart Boards & Reusable Pinboards (`Collections` Tab)](#6-smart-boards--reusable-pinboards-collections-tab)
7. [Activity Timeline (`Timeline` Tab)](#7-activity-timeline-timeline-tab)
8. [On-Device OCR & Screenshot Intelligence](#8-on-device-ocr--screenshot-intelligence)
9. [Screenshot Source Tracking (Browser, Finder, System Settings)](#9-screenshot-source-tracking)
10. [Ordered Multi-Select, Bundle Copy & Bundle Export](#10-ordered-multi-select-bundle-copy--bundle-export)
11. [Preview, Text Editor, Zoom & Non-Destructive Crop](#11-preview-text-editor-zoom--non-destructive-crop)
12. [Clipboard-to-Notes (`Notes` Tab)](#12-clipboard-to-notes-notes-tab)
13. [Custom Workflows & Contextual Quick Actions](#13-custom-workflows--contextual-quick-actions)
14. [Built-in 0-MB Text Utilities & Optional AI Toolbar](#14-built-in-0-mb-text-utilities--optional-ai-toolbar)
15. [Privacy, Security & Retention Controls](#15-privacy-security--retention-controls)
16. [Encrypted Local Backup & Restore](#16-encrypted-local-backup--restore)
17. [Complete Keyboard Shortcuts Reference](#17-complete-keyboard-shortcuts-reference)
18. [UI, Themes & Typography](#18-ui-themes--typography)
19. [Settings Reference](#19-settings-reference)
20. [Database Schema & On-Disk Storage Layout](#20-database-schema--on-disk-storage-layout)
21. [Architecture & Module Map](#21-architecture--module-map)
22. [Dependencies](#22-dependencies)
23. [Windows Standalone Edition (`clipmind-windows/`)](#23-windows-standalone-edition)
24. [Known Limitations & Product Review Notes](#24-known-limitations--product-review-notes)

---

## 1. Core Clipboard Engine

**Source:** `src/clipboard.rs`, `src/history.rs`, `src/image_store.rs`

- **Supported content:** Plain text and images (including screenshots).
- **Item size limits:** Up to **10 MB** per copied text or encoded PNG (`MAX_ITEM_BYTES`); raw decoded RGBA safety cap of **128 MB** (`MAX_RAW_IMAGE_BYTES`) to prevent OOM on massive bitmaps.
- **Native macOS PNG fast path:** Reads `NSPasteboardTypePNG` directly from `NSPasteboard` without decoding and re-encoding RGBA, falling back to `arboard::get_image()` for non-PNG clipboard bitmaps (TIFF, etc.).
- **Lazy pasteboard retry:** Retries transient empty pasteboard reads up to **5 polls** (`ReadOutcome::NotReady`) so screenshots aren't dropped while macOS finishes writing them.
- **Low-CPU change polling:** Checks `NSPasteboard::changeCount()` every **150 ms** when visible and **250 ms** when hidden.
- **SHA-256 deduplication:** Skips unchanged clipboard content and consecutive duplicates; identical images share one stored PNG file on disk (reference-counted orphan cleanup on delete/prune).
- **Thumbnails:** Generates **280 × 160** PNG thumbnails in `thumbnails/` so the list stays fast and low-RAM; full-resolution images load only when Preview opens and are freed on close.
- **Startup sync:** Starts `last_change_count` at `changeCount - 1` so the latest item copied while ClipMind was closed is synced automatically on launch (unless paused or duplicate).
- **Configurable history limit:** **10–500** unpinned items (default `100`). Oldest unpinned items are pruned automatically; **pinned items are always protected**.
- **Pause / Resume:** Click the live status pill in the header or use the menu bar tray item to pause capture temporarily.
- **Launch at login:** Installs a macOS LaunchAgent (`~/Library/LaunchAgents/com.clipmind.app.plist`) with `--background` and `LimitLoadToSessionType = Aqua`.
- **Hide vs Quit:** Clicking `Hide`, `Esc`, `×`, or closing the window keeps ClipMind saving in the background (`orderOut(None)`). Only **Menu Bar → Quit ClipMind (Stops Saving)** exits the app.

---

## 2. Window Modes, Global Shortcut & Animations

**Source:** `src/macos.rs`, `src/shortcuts.rs`, `src/main.rs`, `src/ui.rs`

- **Global shortcut:** Default **`Cmd + Shift + V`** via Carbon `RegisterEventHotKey` (no Accessibility permission required). Fully customizable via key recorder or presets (`Cmd+Shift+V`, `Ctrl+Option+V`, `Cmd+Shift+Space`, `Option+Space`).
- **Two seamless window modes:**
  - **Quick Recent Popup (`460 × 480`):** Opens via global shortcut or top menu bar tray click. Focuses straight on **`Recent`**, floats **over fullscreen apps & across all Spaces** (`NSStatusWindowLevel` + `CanJoinAllSpaces | FullScreenAuxiliary | Stationary | IgnoresCycle`), auto-hides after copying (restoring previous app focus), and dismisses on click-outside or `Esc`.
  - **Full App Window (`580 × 620`):** Normal desktop window (`NSNormalWindowLevel`) with all tabs (**`Recent`**, **`Collections`**, **`Timeline`**, **`Notes`**, **`Settings`**). Switch anytime via **`⤢ Full App` ↔ `⤡ Quick`**, Dock icon, or tray **`Open Full App`**.
- **Native chrome:** `FullSizeContentView`, hidden titlebar and traffic lights, native macOS rounded corners & drop shadow, and a slim top drag grip that never steals clicks from Search or buttons.
- **Lightweight animations (zero idle CPU):**
  - **Open:** `130 ms` ease-out cubic fade (`0.05 → 1.0`) + `10 px` upward glide.
  - **Close:** `100 ms` ease-in fade (`1.0 → 0.0`) + `8 px` downward glide before `orderOut`.
  - **Mode resize:** Hardware-accelerated Core Animation (`setFrame:display:animate:`).
  - **Hover/selection accent bar:** `120 ms` smooth glide via `ctx.animate_bool_with_time`.
- **Menu bar tray icon:** Template-style clipboard icon with dropdown (`Show ClipMind`, `Open Full App`, `Pause/Resume Monitoring`, `Settings…`, `Clear History`, `Quit ClipMind (Stops Saving)`).
- **Consistent Dock icon:** Embedded `assets/icon_256.png` matching `/Applications/ClipMind.app`.

---

## 3. Search & Filtering (`Recent` Tab)

**Source:** `src/database.rs`, `src/models.rs`, `src/ui.rs`

- **SQLite FTS5 search index (`items_fts`):** Indexes `text_content`, `ocr_text`, `source_app`, `source_url`, `source_title`, `source_file_path`, and `collection_names`. Automatically synced on insert/update/OCR/source/collection changes and backfilled on database upgrade.
- **BM25 relevance ranking + fallback:** Ranks FTS5 matches by relevance, with automatic `LIKE` substring fallback for partial tokens, symbols, or URL fragments.
- **Highlighted snippets:** Renders matching query terms with a soft highlight background inside cards.
- **Content filter tabs (wrapped, responsive):**
  - **`All`** — everything
  - **`Text`** — `kind = 'text'`
  - **`Images`** — `kind = 'image'`
  - **`Files`** — items with non-empty `source_file_path` (file-saved screenshots) **or** `source_url` starting with `file://` (captured while Finder was active)
  - **`Links`** — items whose `source_url` starts with `http://`/`https://` **or** whose copied text is a single URL (`AutoTag::Url`)
  - **`Pinned`** — pinned items protected from pruning and `Clear All`
- **Collapsible `▾ Filters` strip:**
  - **Date:** `Any Date`, `Today`, `Yesterday`, `7 Days`, `30 Days`
  - **Source App:** Dynamic list of captured apps
  - **Collection / Board:** Filter `Recent` to any custom board
  - **`Reset Filters`** one-click button

---

## 4. Offline Natural Language Search

**Source:** `src/nl_search.rs`

- **100% deterministic & offline:** Parses everyday queries locally — zero online AI calls.
- **Examples:**
  - `"Show images copied yesterday"` → `Images` + `Yesterday`
  - `"Find code from VS Code"` → `Text` + `App: Visual Studio Code`
  - `"Find the screenshot containing MongoDB error"` → `Images` + FTS5 `"mongodb error"`
  - `"Show pinned URLs from last week"` → `Pinned` + `7 Days`
  - `"Find the email address copied last week"` → `Text` (`@`) + `7 Days`
- **Transparency chips:** Shows **`Understood:`** pills directly under the Search bar so you see the exact filters applied.
- **Safe fallback:** Any query without a recognized natural-language pattern goes straight to standard FTS5 search untouched.

---

## 5. Content Classification & Sensitive-Data Guard

**Source:** `src/classifier.rs`

Zero-dependency local classifier (microseconds per item, no regex engine overhead):

- **Auto-tags:**
  - `URL` — single non-whitespace `http://` or `https://` string (`≥ 8` chars with valid `.` in host)
  - `EMAIL` — single `local@domain` address
  - `JSON` — valid/likely JSON object or array
  - `COLOR` — hex colors (`#RGB`, `#RRGGBB`, `#RRGGBBAA`) rendered with a **live RGB color swatch**
  - `CODE` — code snippets based on syntax/keyword cues
- **Sensitive-data detection:**
  - `API KEY`, `PRIVATE KEY` (PEM headers), `SECRET TOKEN`, `CREDENTIAL`
  - **Masking:** Enabled by default (`mask_secrets = true`) — hides middle characters in history cards, Smart Boards, Timeline, and OCR previews.
  - **Privacy Guard:** Optional (`auto_skip_secrets = false` by default) — skips saving detected secrets entirely with a toast warning.

---

## 6. Smart Boards & Reusable Pinboards (`Collections` Tab)

**Source:** `src/ui.rs`, `src/history.rs`, `src/related.rs`, `src/database.rs`

Redesigned into two high-value sections (zero DB migration required for Smart Boards):

### Auto-Populated Smart Boards (zero setup)
- **`Code & JSON`** — code snippets, JSON, and code screenshots
- **`URLs`** — strictly **actual copied URLs** (`AutoTag::Url`, excludes random text copied from Chrome)
- **`Emails`** — copied email addresses
- **`Colors`** — **visual hex swatch grid** (click any tile to copy its hex instantly)
- **`Errors`** — error screenshots (OCR) and error/exception text
- **`Receipts`** — receipt/invoice screenshots
- **`Sensitive`** — detected keys/tokens (masked safely)

### Custom Boards (Pinboards & Permanent Snippets)
- **Create, rename, delete** boards (deleting a board never deletes original clipboard entries).
- **`+ Pin Here`:** Add reusable text snippets directly inside a board (email signatures, links, commands, prompts, addresses) — automatically **pinned** so they survive pruning & `Clear All`.
- **1-click `Quick add:`** pills for your latest 4 un-added items.
- **Bulk `+ Board`** menu inside `Recent`'s Sticky Bundle Bar to add multiple selected clips at once.
- **Per-board productivity actions:**
  - **`Copy All`** — bundle-copies every item on the board
  - **`Save as Note`** — turns the board into an editable Markdown note
  - **`Export .md`** — writes Markdown to `exports/` and reveals it in Finder
  - **In-board search** + click-row-to-copy + `Copy`, `View`, `Pin`, `×`
- **Collapsible `▾ Suggestions & Related Groups` drawer** (collapsed by default) powered by `src/related.rs`:
  - Suggests collections based on content/metadata (never moves items automatically; requires `Accept` / `Dismiss`).
  - Clusters related items via **exact URL, domain, page title, or text/OCR similarity** — **never** timestamp proximity alone.

---

## 7. Activity Timeline (`Timeline` Tab)

**Source:** `src/ui.rs`, `src/database.rs`

- Chronological view grouped by **`Today`**, **`Yesterday`**, and formatted **`Previous Days`**.
- Filters: timeline search, **Jump to Date (`YYYY-MM-DD`)**, content-type pills, and source app chips.
- Displays time, type badge, source app, page title, masked preview snippet, OCR status (`OCR ✓` / `OCR empty` / `OCR pending`), and **`Restore`** / **`Preview`** buttons.
- *(See [Section 24](#24-known-limitations--product-review-notes) — overlaps heavily with `Recent` and is a candidate for simplifying.)*

---

## 8. On-Device OCR & Screenshot Intelligence

**Source:** `native/ocr_macos.m`, `build.rs`, `src/ocr.rs`, `src/screenshot_intel.rs`

- **Apple Vision OCR:** Native `VNRecognizeTextRequest` (`accurate` recognition level + language correction), compiled with `clang` against `Vision.framework`. **100% offline.**
- **Background indexing & backfill:** Runs automatically for every new image and backfills older images missing OCR. Shows live **`OCR (n)…`** count while running.
- **Failure tracking & Retry:** `ocr_failures` SQLite table + `extract_text_checked()` distinguishes missing/unreadable files from blank images; shows **`Retry Failed OCR (N)`** button whenever any job fails.
- **Screenshot categories** (computed locally from OCR + metadata):
  - `ERROR` · `CODE` · `RECEIPT` · `DIAGRAM` · `WEBSITE` · `DOCUMENT` · `UI`
- **Sensitive OCR masking:** Automatically masks keys/tokens detected inside screenshot OCR text (`OCR ⚠ MASKED`).
- **Exact duplicate detection & comparison:** Groups screenshots sharing identical SHA-256 hashes; **`Compare Duplicates (N)`** inside `Images` opens a side-by-side comparison (`Copy A` vs `Copy B`) with metadata and **`Remove This Copy`**.
- **Manual controls:** **`Copy OCR Text`** and **`Rescan OCR`** inside Preview / `⋯` menu.

---

## 9. Screenshot Source Tracking

**Source:** `src/screenshot_source.rs`

- **Resolves macOS screenshot folder:** Reads `defaults read com.apple.screencapture location` (falls back to `~/Desktop`).
- **FSEvents watcher (`notify`):** Monitors for new `.png`/`.jpg` files and verifies native `com.apple.metadata:kMDItemIsScreenCapture` via `xattr`.
- **Active app & URL capture:** Uses `NSWorkspace::sharedWorkspace().frontmostApplication()` + lightweight `osascript` to capture:
  - **Browsers** (Google Chrome, Safari, Arc, Brave, Microsoft Edge): active tab URL + page title
  - **Finder:** open folder `file://` URL
  - **System Settings:** active window title
  - **Other apps:** app name + bundle ID
- **Native macOS `Where from` metadata:** Serializes URLs into binary plist `com.apple.metadata:kMDItemWhereFroms` via `plist` + `xattr`, so Finder **Get Info → Where from** displays a clickable link.
- **Open Original Source:** Reads `kMDItemWhereFroms` or stored `source_url` and opens it with macOS `open`.
- **Permission handling:** Gracefully handles macOS Automation `-1743` errors with an in-app warning banner (`NSAppleEventsUsageDescription` declared in `Info.plist`).

---

## 10. Ordered Multi-Select, Bundle Copy & Bundle Export

**Source:** `src/history.rs`, `src/macos.rs`, `src/ui.rs`

- Click **`+`** on any cards (revealed on hover/selection) to number them in exact order: **`1`**, **`2`**, **`3`…** (deselecting auto-renumbers).
- Sticky **Bundle Bar** appears with:
  - **`Bundle Copy (N)`** — **images/mixed:** stages ordered files (`001_clipmind_image.png`, `002_clipmind_text.txt`, …) via zero-copy hard links inside `bundle/` and writes `NSURL` objects to `NSPasteboard` for multi-file `Cmd + V` in Finder, Slack, WhatsApp, Messages, Mail, Notes, and browsers. **Text-only:** joins snippets with blank lines.
  - **`Step Copy (1/N)`** — loads items one at a time in order for single-paste apps.
  - **`Create Note`** — drafts a structured Markdown note in `Notes`.
  - **`Export`** — saves ordered files + `index.md` manifest into `exports/bundle_<timestamp>/`.
  - **`+ Board`** — adds all selected items to a custom board in one click.
  - **`Clear`** — clears selection.

---

## 11. Preview, Text Editor, Zoom & Non-Destructive Crop

**Source:** `src/ui.rs`, `src/history.rs`

- **Text Preview:** Full scrollable monospace editor with live character, byte, and line counts, unsaved-change indicator, **`Save`**, **`Save & Copy`**, and **`Revert`**.
- **Image Preview:** Loads full-resolution PNG on demand:
  - **Zoom:** `25%`–`400%` (`−`, percentage, `+`, `Fit`, trackpad pinch, `Cmd + Scroll`).
  - **Non-destructive Crop:** Click `Crop`, drag selection (or presets: `Full`, `80%`, `16:9`, `4:3`, `1:1`), then **`Save Crop`** (saves as a new history item without modifying original) or **`Crop & Copy`**.
  - **OCR & Source:** View/copy/rescan OCR text and open original source URL.

---

## 12. Clipboard-to-Notes (`Notes` Tab)

**Source:** `src/screenshot_intel.rs`, `src/database.rs`, `src/history.rs`, `src/ui.rs`

- Create structured Markdown notes from selected clipboard items (**`Create Note`** in Bundle Bar), from any board (**`Save as Note`**), or blank inside `Notes`.
- Preserves copied text, original URLs, page titles, source apps, capture dates, screenshot hashes/dimensions, and OCR excerpts.
- Full local editor: edit title & Markdown, **`+ Append N Selected`**, **`Save Note`** (stored in SQLite `notes` table), **`Copy`**, **`Delete`** (with confirmation), **`New Blank`**.
- Local export as **`.md`** or **`.txt`** (strips Markdown headings/blockquotes) to `exports/` and reveals in Finder.

---

## 13. Custom Workflows & Contextual Quick Actions

**Source:** `src/workflows.rs`, `src/database.rs`, `src/ui.rs`

- **Starter workflows** (auto-seeded once): **`Clean URL`**, **`Format JSON`**, **`Clean & Title Case`**, **`Quick Summary`**.
- **Available steps:** `Trim Whitespace`, `Clean URL`, `Format JSON`, `Minify JSON`, `Title Case`, `Quick Summary (0 MB)`, plus optional AI steps (`AI: Summarize`, `AI: Rewrite`, `AI: Fix Grammar`, `AI: Explain Code`).
- **Workflow manager (`Settings → Custom Workflows`):** Create custom workflows, add/remove/reorder steps (`↑`/`↓`), enable/disable, or delete.
- **Preview-before-copy safety:** Running any workflow opens a dedicated editable Preview before touching the clipboard. **Copied code is never executed automatically.**
- **Contextual Quick Actions (`⋯` card menu):** Shows only relevant actions per item type:
  - **URL:** `Clean URL (Preview)`
  - **JSON:** `Format JSON`, `Minify JSON`, `Validate JSON`
  - **Code:** `Trim Whitespace`
  - **Text:** `Trim Whitespace`, `Title Case`, `Quick Summary (0 MB)`
  - **Image:** `Copy OCR Text`, `Open Original Source`, `Preview & Crop`

---

## 14. Built-in 0-MB Text Utilities & Optional AI Toolbar

**Source:** `src/ai.rs`

- **Instant 0-MB local Rust utilities:** `format_json`, `minify_json`, `clean_url` (strips `utm_*`, tracking params), `trim_whitespace`, `to_title_case`, `quick_summary`.
- **Optional AI Toolbar (Off by default):**
  - Providers: **`Ollama (Local)`** (default `qwen2.5:1.5b` @ `localhost:11434`), **`Gemini API`** (`gemini-2.5-flash`), **`OpenAI / Compatible`** (`gpt-4o-mini`).
  - Actions: **Summarize**, **Rewrite**, **Fix Grammar**, **Explain Code**.
  - Only runs when you explicitly click a button.
  - Uses macOS built-in `/usr/bin/curl` (zero TLS crate bloat); JSON body piped over stdin (never in process args); API keys stored in **macOS Keychain** (`com.clipmind.app.ai`), never in SQLite.
  - Includes **`Test Connection`** button in Settings.

---

## 15. Privacy, Security & Retention Controls

**Source:** `src/database.rs`, `src/macos.rs`, `src/history.rs`

- **100% local by default** — zero telemetry, zero cloud sync, zero clipboard logging.
- **Owner-only storage permissions (`0700`)** for data directory, `exports/`, and `bundle/`.
- **Application Exclusion Rules (`Settings → Excluded Applications`):**
  - Checks `NSWorkspace::sharedWorkspace().frontmostApplication()` (`localizedName` + `bundleIdentifier`) **before** reading/persisting clipboard content or importing screenshots.
  - One-click presets: **`1Password`**, **`Bitwarden`**, **`Keychain Access`**, **`KeePassXC`**, **`Passwords`**, plus custom app name or bundle ID rules.
- **Automatic Retention Policies (`Settings → Automatic Retention`):**
  - Separate rules (`Forever`, `1 day`, `7 days`, `30 days`, `90 days`) for:
    - **All unpinned**
    - **Text items**
    - **Images**
    - **Sensitive keys**
  - Enforced on startup, on save, every 60 s, and via **`Run Cleanup Now`**.
  - **Pinned items are always protected** from retention pruning and `Clear All`.

---

## 16. Encrypted Local Backup & Restore

**Source:** `src/backup.rs`

- **Encrypt-then-MAC format (`CLIPMIND_BK1`, `.cmbackup`):**
  - Snapshots live WAL database atomically via SQLite **`VACUUM INTO`** (includes items, collections, groups, notes, workflows, exclusions, settings) + `images/` folder.
  - Packs via built-in `/usr/bin/tar`.
  - Encrypts via built-in `/usr/bin/openssl enc -aes-256-cbc -pbkdf2 -iter 100000` with random 8-byte salt and `0600` ephemeral password file (never passed in process args).
  - Authenticates with pure-Rust **HMAC-SHA256** (10,000-round key derivation) verified in constant time **before** decrypting.
  - Atomic `.tmp` write + rename prevents partial/corrupt files.
- **Safe Restore:** Verifies password & MAC → extracts to temp dir → runs **`PRAGMA integrity_check == "ok"`** → requires explicit **`Confirm Restore`** → saves previous DB as `clipmind.db.pre-restore`.

---

## 17. Complete Keyboard Shortcuts Reference

| Shortcut | Context | Action |
|---|---|---|
| `Cmd + Shift + V` | Global (any app / fullscreen) | Toggle ClipMind popup |
| `↑` / `↓` | `Recent` list | Navigate items (auto-scrolls) |
| `Enter` | `Recent` list | Copy selected item (hides in Quick mode) |
| `Cmd + Enter` | `Recent` list | Copy selected item & keep open |
| `Cmd + Y` | `Recent` list | Open Preview (edit / zoom / crop) |
| `Cmd + Shift + P` | `Recent` list | Pin / Unpin selected item |
| `Cmd + Backspace` | `Recent` list | Delete selected item |
| `Cmd + F` | `Recent` list | Focus Search bar |
| `Esc` | Anywhere | Close Preview/Panel → clear Search → hide popup |

---

## 18. UI, Themes & Typography

- **Fonts:** Loads native macOS **`SFNS.ttf` (SF Pro)** and **`SFNSMono.ttf` (SF Mono)** at runtime from `/System/Library/Fonts/` (0 extra binary bytes; safe fallback to built-in fonts).
- **Themes:** `Auto (System)`, `Light`, and `Dark` with high-contrast semantic palettes (`Palette`).
- **Scrollbars & Shadows:** Floating `6 px` scrollbars, crisp card borders, subtle menu popup shadows, responsive wrapping on narrow widths (`min 460 × 400`).
- **Feedback states:** Brief emerald `✓ COPIED` highlight + footer toast, distinct empty states per tab/filter/paused/search, `OCR (n)…` progress badge, wrapped error labels.

---

## 19. Settings Reference

1. **Appearance:** `System` / `Light` / `Dark`
2. **Global Shortcut:** Current keycaps, `Record New Shortcut`, presets, `Disable`
3. **Startup & Behavior:** Start automatically at login (`LaunchAgent`), hide after copy, max history items slider (`10–500`)
4. **AI Assistant (Optional):** `Off` / `Ollama (Local)` / `Gemini API` / `OpenAI / Compatible`, model, base URL, Keychain API key, `Test Connection`
5. **Storage & Privacy:** Live stats (items, pinned, text, images, OCR count, disk size), watched screenshot folder, Automation warning, mask secrets, Privacy Guard auto-skip, `Open Data Folder`, `Copy Folder Path`
6. **Excluded Applications:** Quick presets + custom app name/bundle ID rules
7. **Automatic Retention:** Per-category rules (`Unpinned`, `Text`, `Images`, `Sensitive`) + `Run Cleanup Now`
8. **Custom Workflows:** Create, reorder steps, enable/disable, delete
9. **Encrypted Backup & Restore:** Password-protected `.cmbackup` creation, integrity verification, and safe confirmed restore

---

## 20. Database Schema & On-Disk Storage Layout

### On-Disk Layout (`0700`)
```text
~/Library/Application Support/com.clipmind.app/
├── clipmind.db              # SQLite database (WAL mode)
├── clipmind.db.pre-restore  # Safety copy created on backup restore
├── images/                  # SHA-256 content-addressed PNG files
├── thumbnails/              # 280 × 160 PNG thumbnails
├── bundle/                  # Temporary hard-linked multi-file staging dir
├── exports/                 # Markdown/TXT notes, boards & bundle folder exports
└── backups/                 # Encrypted .cmbackup archives
```

### SQLite Tables
| Table | Purpose |
|---|---|
| `items` | Core history (`id`, `kind`, `text_content`, `content_hash`, `image_width`, `image_height`, `byte_size`, `created_at`, `pinned`, `ocr_text`, `source_app`, `source_url`, `source_title`, `source_file_path`) |
| `items_fts` | SQLite **FTS5** virtual index for fast BM25 search across content, OCR, source metadata & collection names |
| `screenshot_sources` | Index mapping screenshot file paths → source app, page title, URL, timestamp |
| `collections` | User-created boards/collections (`name` unique case-insensitive) |
| `collection_items` | Many-to-many join (`ON DELETE CASCADE`) |
| `dismissed_collection_suggestions` | Remembers rejected suggestions |
| `item_groups` / `item_group_members` | Manual related-item groups |
| `excluded_apps` | App exclusion patterns (name or bundle ID) |
| `notes` | Local Markdown notes (`title`, `body_markdown`, timestamps) |
| `ocr_failures` | Tracks failed OCR items & attempt count for retry |
| `workflows` | Saved custom workflows (`name`, `enabled`, comma-encoded `steps`) |
| `settings` | Key/value persistent app settings & retention policies |

All migrations are **backward-compatible** (tested directly against legacy v1 schemas).

---

## 21. Architecture & Module Map

```mermaid
flowchart LR
  UI["ui.rs (eframe / egui)"] --> HM["history.rs (HistoryManager)"]
  HM --> CB["clipboard.rs (NSPasteboard + arboard)"]
  HM --> DB["database.rs (SQLite WAL + FTS5)"]
  HM --> IMG["image_store.rs (SHA-256 PNGs + thumbs)"]
  HM --> CLS["classifier.rs (Auto-tags + Secrets)"]
  UI --> NL["nl_search.rs (Offline NL parser)"]
  UI --> REL["related.rs (Suggestions + Clusters)"]
  UI --> SI["screenshot_intel.rs (Categories + Dups + Notes)"]
  UI --> WF["workflows.rs (Pipelines)"]
  UI --> AI["ai.rs (0-MB tools + Optional curl AI)"]
  UI --> BK["backup.rs (AES-256 + HMAC-SHA256)"]
  UI --> SC["shortcuts.rs (Carbon HotKey)"]
  UI --> OCR["ocr.rs + native/ocr_macos.m (Apple Vision)"]
  UI --> SS["screenshot_source.rs (FSEvents + osascript + xattr/plist)"]
  UI --> MAC["macos.rs (AppKit window, tray, LaunchAgent)"]
```

| File | Lines | Responsibility |
|---|---|---|
| `src/main.rs` | 55 | Entry point, viewport setup, embedded icon |
| `src/models.rs` | 833 | Shared structs, enums, shortcut parser, `is_link_entry` / `is_file_entry` |
| `src/clipboard.rs` | 97 | Text/PNG/RGBA reading, 10 MB caps, retry outcome |
| `src/image_store.rs` | 240 | SHA-256 content-addressed storage, thumbnails, orphan cleanup |
| `src/database.rs` | 1,879 | SQLite WAL, FTS5 search, migrations, CRUD for all tables |
| `src/history.rs` | 894 | Orchestration, dedup, exclusion gate, retention, bundle copy/export |
| `src/classifier.rs` | 314 | Local auto-tags (`URL`, `EMAIL`, `JSON`, `COLOR`, `CODE`) & secret detection |
| `src/ocr.rs` | 50 | Rust FFI bridge to native Apple Vision OCR |
| `native/ocr_macos.m` | 61 | Objective-C `VNRecognizeTextRequest` (accurate, offline) |
| `src/screenshot_source.rs` | 461 | FSEvents watcher, browser/Finder/Settings URL capture, `kMDItemWhereFroms` |
| `src/screenshot_intel.rs` | 332 | Screenshot categories, duplicate detection, Markdown/TXT note builder |
| `src/nl_search.rs` | 271 | Deterministic offline natural-language query parser |
| `src/related.rs` | 519 | Collection suggestions & semantic related-item clustering |
| `src/workflows.rs` | 218 | Reusable offline/AI transformation pipelines |
| `src/ai.rs` | 595 | 0-MB text utilities + opt-in Ollama/Gemini/OpenAI via `curl` + Keychain |
| `src/backup.rs` | 436 | `VACUUM INTO` + `openssl` AES-256-CBC + pure-Rust HMAC-SHA256 backup/restore |
| `src/shortcuts.rs` | 177 | Carbon global hotkey registration & egui key recorder |
| `src/macos.rs` | 631 | AppKit overlays, focus restore, animations, LaunchAgent, tray/app icons |
| `src/ui.rs` | 7,566 | Complete UI (Quick Popup, Full App, Preview, Boards, Timeline, Notes, Settings) |

---

## 22. Dependencies

Zero bloat — no TLS crates, no regex crate, no heavy HTTP client:

- `arboard 3.7` — cross-platform clipboard fallback
- `chrono 0.4` — timestamps & local date buckets
- `directories 6.0` — standard OS app data directory
- `eframe 0.38` — lightweight immediate-mode GUI
- `global-hotkey 0.11` — global hotkey registration (Carbon on macOS)
- `image 0.25` (`png` only) — PNG decode/encode, thumbnailing, cropping
- `notify 9` — FSEvents screenshot directory watcher
- `plist 1.11` — binary plist encoding for `kMDItemWhereFroms`
- `rusqlite 0.44` (`bundled`) — SQLite with built-in **FTS5**
- `serde_json 1.0` — JSON validation/formatting & AI payloads
- `sha2 0.11` — SHA-256 dedup & HMAC-SHA256 backup authentication
- `tray-icon 0.29` — native menu bar / system tray icon
- `xattr 1.7` — macOS extended attributes (`kMDItemIsScreenCapture`, `kMDItemWhereFroms`)
- `objc2 0.6`, `objc2-app-kit 0.3`, `objc2-foundation 0.3` — native macOS APIs

**Build profile (`release`):** `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = true`.

---

## 23. Windows Standalone Edition

**Location:** `clipmind-windows/` (`windows` branch) · **25 shared-module tests passing**

- Reuses the exact shared pure-Rust logic (`models`, `database`, `history`, `classifier`, `ai`, `nl_search`, `related`, `screenshot_intel`, `workflows`).
- Native Win32 (`windows-sys 0.61`): `GetClipboardSequenceNumber`, `CF_HDROP` multi-file copy/paste, `HWND_TOPMOST`, `GetForegroundWindow` + `GetWindowTextW` (active app exclusions), `HKCU\...\Run` auto-start, `explorer.exe`, `Windows.Media.Ocr`, `windows_subsystem = "windows"`.
- Fonts: `Segoe UI` / `Consolas`. Default shortcut: `Ctrl + Alt + V`.
- GitHub Actions workflow builds `ClipMind.exe` automatically on push.
- **Differences from macOS:** Does not include macOS `xattr`/`kMDItemWhereFroms` screenshot folder watcher; backup uses local atomic SQLite snapshot folders rather than OpenSSL `.cmbackup` encryption.

---

## 24. Known Limitations & Product Review Notes

Items worth considering for cleanup/simplification:

1. **`Timeline` tab overlaps `Recent`:** Both show newest-first history with search/type/app filters. Simplifying by removing `Timeline` and adding `Today` / `Yesterday` dividers inside `Recent` would reduce top nav to 4 clean tabs (`Recent`, `Boards`, `Notes`, `Settings`).
2. **`Links` filter includes browser-sourced text & images:** Rule 1 checks `source_url`, so non-URL snippets copied in Chrome also appear under `Links`. *(In `Collections → URLs` Smart Board, only actual copied URLs are shown.)*
3. **`Files` filter does not capture arbitrary Finder-copied files** (PDFs, ZIPs, docs) — it currently tracks file-saved screenshots and items copied while Finder is open.
4. **Saved Related Groups UI:** Helper functions (`delete_group`, `remove_item_from_group`) still exist in `database.rs`/`history.rs` (3 harmless dead-code warnings) after collapsing the Suggestions drawer inside `Collections`.
5. **Ad-hoc code signing:** DMG installs cleanly via right-click → Open or `xattr -cr /Applications/ClipMind.app`; distributing widely without Gatekeeper warnings requires an Apple Developer ID + notarization.
6. **macOS OS limits:** Exclusive fullscreen games, some DRM videos, and Secure Input password fields can block global hotkeys/overlays at the OS level.
7. **Uncommitted local changes:** Releases 1.1–1.3, UI polish, Smart Boards redesign, and Windows 2.0 parity are saved locally and have not been committed or pushed to GitHub.
