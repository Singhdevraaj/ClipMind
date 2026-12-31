# ClipMind

A lightweight, privacy-first clipboard history manager for macOS built in **100% pure Rust**.

ClipMind runs quietly in the background, saves your copied text and images locally in SQLite, floats cleanly above fullscreen apps with a customizable global shortcut, and ships as a compact **~9.1 MB** native macOS app (**~4.9 MB** compressed `.dmg`).

> New to ClipMind? Check out the step-by-step **[User Guide](USER_GUIDE.md)** for walkthroughs, shortcuts, tips, and troubleshooting.

---

## What's New in ClipMind 1.3

- **Custom Clipboard Workflows (`src/workflows.rs` + `Settings → Custom Workflows`):** Create reusable multi-step pipelines from offline utilities (`Trim Whitespace`, `Clean URL`, `Format JSON`, `Minify JSON`, `Title Case`, `Quick Summary`) and optional AI steps. Enable/disable, reorder steps (`↑`/`↓`), delete, and run via card **`⋯ → Run Workflow`**. Results always open in a **Preview** before copying — copied code is never executed automatically.
- **Contextual Quick Actions (`⋯` menu):** Shows only relevant actions per content type (`Clean URL` for links; `Format / Minify / Validate JSON` for JSON; `Trim Whitespace / Title Case / Quick Summary` for text; `Copy OCR / Open Source` for images).
- **Advanced Bundle Export:** Select multiple items in `Recent` and click **`Export`** in the Bundle Bar to save ordered files (`001_image.png`, `002_text.txt`, …) plus an `index.md` manifest into a local folder.
- **Encrypted Local Backup & Restore (`src/backup.rs` + `Settings → Encrypted Backup & Restore`):** Exports your SQLite DB (items, collections, groups, notes, workflows, exclusions, settings) and `images/` into an authenticated **AES-256-CBC + PBKDF2 + HMAC-SHA256** (`.cmbackup`) archive using macOS built-in `openssl` and `tar` with zero new crates. Verifies integrity tag & `PRAGMA integrity_check` before applying, requires explicit **`Confirm Restore`**, and keeps a `clipmind.db.pre-restore` safety copy.

---

## What's New in ClipMind 1.2

- **Offline Natural Language Search (`src/nl_search.rs`):** Deterministic local parser turns phrases like *"Show images copied yesterday"*, *"Find code from VS Code"*, *"Find the screenshot containing MongoDB error"*, or *"Show pinned URLs from last week"* into structured filters with visible **Understood:** chips (zero online AI required; falls back cleanly to FTS5 search).
- **Advanced Screenshot Intelligence (`src/screenshot_intel.rs`):**
  - Offline category badges (**ERROR**, **CODE**, **RECEIPT**, **DIAGRAM**, **WEBSITE**, **DOCUMENT**, **UI**) derived from existing Vision OCR output and source metadata.
  - **Exact duplicate detection** (SHA-256) with a **Side-by-Side Compare Duplicates** view inside `Images`.
  - **OCR failure tracking & Retry** (`ocr_failures` table + **`Retry Failed OCR`** button) alongside manual OCR rescan and sensitive OCR text masking.
- **Clipboard-to-Notes (`Notes` tab):** Select multiple clips in `Recent` and click **`Create Note`** to generate structured Markdown preserving text, URLs, screenshot refs, source app, and timestamps — edit, save locally in SQLite, append more selected clips, delete, or export as **`.md`** / **`.txt`**.

---

## What's New in ClipMind 1.1

### Smart Clipboard Memory & Productivity Upgrade
- **Smart Collections (`Collections` tab):** Create, rename, and delete collections (`Development`, `Research`, `Work`, `Personal`, `Shopping`, `Important`, or custom). Assign one entry to multiple collections via `⋯ → Add to Collection`, search within collections, export any collection to local **Markdown (`.md`)**, and review **local collection suggestions** (`Accept` / `Dismiss`). Deleting a collection never deletes original entries.
- **Related Clipboard Items:** Offline similarity engine (`src/related.rs`) detects potentially related entries using exact URLs, matching domains, browser page titles, and text/OCR keyword overlap — never by timestamp proximity alone. Users explicitly create groups or remove members without merging or deleting originals.
- **Advanced FTS5 Search:** Built-in SQLite **FTS5** index (`items_fts`) searches clipboard text, Vision OCR text, URLs, page titles, source apps, file paths, and collection names with **BM25 relevance ranking**, highlighted matching snippets, substring fallback, and structured filters (**Date**, **Source App**, **Collection**, **Content Type**).
- **Activity Timeline (`Timeline` tab):** Chronological view grouped by **Today**, **Yesterday**, and **Previous Days**, with search, **Jump to Date (`YYYY-MM-DD`)**, content-type/app filters, live OCR status badges, and one-click **Restore** / **Preview**.
- **Application Exclusion Rules (`Settings → Excluded Applications`):** Native macOS frontmost-app detection checks exclusions *before* reading or saving clipboard content or file-saved screenshots (includes quick-add presets for `1Password`, `Bitwarden`, `Keychain Access`, `KeePassXC`, and `Passwords`).
- **Automatic Retention Policies (`Settings → Automatic Retention`):** Separate expiration rules (`Forever`, `1 day`, `7 days`, `30 days`, `90 days`) for **All unpinned**, **Text**, **Images**, and **Sensitive keys**. **Pinned items are always protected.**
- **Compact Spotlight-Style UI:** SF Pro / SF Mono typography, hidden titlebar with native shadow/rounded corners, drag grip, `~140 ms` fade-in, `All` / `Text` / `Images` / `Files` / `Links` / `Pinned` tabs, hover/`⋯` card actions, and keyboard navigation (`↑`/`↓`, `↵`, `⌘↵`, `⌘Y`, `⌘⇧P`, `⌘⌫`, `⌘F`, `Esc`).

---

## Features

### Clipboard Monitoring
- **Text & Images:** Automatically captures plain text and images (including screenshots via `Cmd + Ctrl + Shift + 4`) up to **10 MB** per item.
- **Native macOS PNG fast path:** Reads `NSPasteboardTypePNG` directly from `NSPasteboard` with zero decode/re-encode overhead, falling back to `arboard::get_image()` for non-PNG formats (such as TIFF/bitmaps).
- **Retry protection:** Retries transient empty pasteboard reads (up to 5 polls) so slow/lazy macOS screenshot writers aren't dropped.
- **Low CPU idle polling:** Checks `NSPasteboard::changeCount()` every `150 ms` when visible and `250 ms` when hidden.
- **Smart deduplication:** Skips unchanged clipboard content and consecutive duplicates using SHA-256 hashing.
- **Startup sync:** Immediately checks the current clipboard on launch (unless paused or already saved) so copies made before opening ClipMind aren't missed.
- **Pause / Resume:** Click the **`● Live`** status pill in the header or use the menu bar dropdown to pause monitoring temporarily (e.g., before copying passwords).

### History, Pinning & Search
- **Persistent SQLite storage:** Preserves clipboard history and settings across app restarts (WAL mode, flushed cleanly on exit).
- **Configurable limit:** Keeps the last **100** unpinned items by default (adjustable from **10** to **500** in Settings). Oldest unpinned items and any unreferenced image/thumbnail files are removed automatically.
- **Pin text & images:** Pinned items always stay at the top, display a `PINNED` badge and amber highlight, survive pruning past the item limit, and remain protected when clicking **Clear All**.
- **Search & filters:** Live text search plus **All**, **Pinned**, **Text**, and **Images** filter pills.
- **Per-card actions:** Dedicated **`Copy`**, **`Preview`**, **`Pin` / `Unpin`**, and **`Delete`** buttons, plus click-on-body to copy.

### Ordered Multi-Select & Bundle Paste
- Click **`+`** on any cards to select them in exact order (**`1`**, **`2`**, **`3`…**). Deselecting automatically renumbers the rest.
- **`Bundle Copy (N)`**:
  - **Images or mixed images + text:** Stages ordered files (`001_clipmind_image.png`, `002_clipmind_text.txt`, …) via hard links in a private `bundle/` folder and writes them natively as `NSURL` objects to `NSPasteboard` for multi-file `Cmd + V` paste in Finder, Messages, WhatsApp, Slack, Mail, Notes, and browsers.
  - **Text-only:** Joins selected snippets in order with blank lines for universal `Cmd + V` paste.
- **`Step Copy (1/N)`**: Loads selected items onto your clipboard one by one in order — useful for apps that accept only a single pasted image at a time.

### Preview, Edit & Crop
- **Text Preview:** Full, scrollable monospace editor with live **character, byte, and line** counts, **`● Unsaved changes`** indicator, **`Save`**, **`Save & Copy`**, and **`Revert`**.
- **Image Preview:** Loads full-resolution PNGs on demand (freed immediately on close), with:
  - **Zoom:** **`−`**, percentage readout, **`+`**, **`Fit`** (`25%`–`400%`), plus trackpad pinch / `Cmd + Scroll`.
  - **Non-destructive Crop:** Click **`Crop`**, drag across the image (or use **`Full`**, **`80%`**, **`16:9`**, **`4:3`**, **`1:1`** presets), then **`Save Crop`** or **`Crop & Copy`**.

### macOS Integration & UI
- **Global shortcut:** Default **`Cmd + Shift + V`** (`⌘ ⇧ V`) using native Carbon `RegisterEventHotKey` (no Accessibility permission required).
- **Custom shortcut recorder:** Click **Settings → Global Shortcut → Record New Shortcut**, press any modifier + key combo, or choose from 1-click presets (`⌘ ⇧ V`, `⌃ ⌥ V`, `⌘ ⇧ Space`, `⌥ Space`). Saves persistently and rolls back automatically if a combo is already reserved.
- **Fullscreen overlay:** Configured with `CanJoinAllSpaces`, `FullScreenAuxiliary`, `Stationary`, and `NSStatusWindowLevel` so ClipMind floats above fullscreen apps without switching Spaces or dismissing focus unexpectedly.
- **Dark & Light modes:** **`Auto`** (follows macOS appearance), **`Light`**, and **`Dark`** with high-contrast semantic colors.
- **Menu bar & Dock:** Matching ClipMind icon in the Dock, Cmd + Tab, Launchpad, Spotlight, and Applications, plus a native macOS menu bar dropdown (`Show ClipMind`, `Pause/Resume Monitoring`, `Settings…`, `Clear History`, `Quit ClipMind (Stops Saving)`).
- **Auto-start at login:** Uses a macOS LaunchAgent (`~/Library/LaunchAgents/com.clipmind.app.plist`) with `--background` so ClipMind launches silently on login.

---

## Privacy & Security

- **100% local:** Zero network requests, zero telemetry, zero cloud sync.
- **No sensitive logging:** Clipboard contents are never printed to terminal logs.
- **Owner-only storage permissions (`0700`):** Data lives strictly in:
  ```text
  ~/Library/Application Support/com.clipmind.app/
  ├── clipmind.db      # SQLite database (history + settings, WAL mode)
  ├── images/          # Content-addressed SHA-256 PNG files
  ├── thumbnails/      # 280 × 160 PNG thumbnails for fast previews
  └── bundle/          # Temporary ordered staging folder for Bundle Copy
  ```
- **Clear user control:** Click **Hide** (or **`×`** / **`Esc`** / **`Ctrl + Option + V`**) to keep saving in the background, **Pause** to stop capture temporarily, or **Quit ClipMind (Stops Saving)** from the menu bar to exit completely.

---

## Requirements

- **OS:** macOS **13.0 (Ventura)** or newer
- **Chip:** Native **Apple Silicon (`arm64` — M1, M2, M3, M4, M5)**
  *(Intel `x86_64` requires building with `rustup target add x86_64-apple-darwin`.)*

---

## Installing from the DMG

1. Open `dist/ClipMind-1.0.0-arm64.dmg`.
2. Drag **`ClipMind.app`** into **`Applications`**.
3. **First launch** (ad-hoc signed, not Apple-notarized):
   - **Right-click `ClipMind.app` in Applications → Open → Open**, *or*
   - Run once in Terminal:
     ```bash
     xattr -dr com.apple.quarantine /Applications/ClipMind.app
     ```
4. Open **Settings → Startup & Behavior** and enable **Start automatically in background when Mac starts**.

> Sharing the `.dmg` or `.app` never includes your clipboard history — all personal data stays in `~/Library/Application Support/com.clipmind.app/`.

---

## Building from Source

### Prerequisites
- Rust toolchain (`rustup`):
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  source "$HOME/.cargo/env"
  ```
- Xcode Command Line Tools (`xcode-select --install`).

### Commands

```bash
# Run unit tests
cargo test

# Debug check
cargo check

# Build release binary, sign ClipMind.app, install to /Applications,
# and set up the login LaunchAgent
./scripts/package_macos.sh

# Create a verified drag-to-Applications DMG in dist/
./scripts/create_dmg.sh
```

---

## Project Structure

```text
clipmind/
├── Cargo.toml                 # Dependencies & size-optimized release profile (LTO + strip)
├── assets/
│   └── icon_256.png           # Embedded app icon used for Dock & Cmd + Tab
├── scripts/
│   ├── package_macos.sh       # Builds release binary, .icns icon, .app bundle, codesign & LaunchAgent
│   └── create_dmg.sh          # Packages & verifies ClipMind-<version>-<arch>.dmg
└── src/
    ├── main.rs                # Entry point, window options & embedded icon setup
    ├── models.rs              # Shared types, limits (10 MB), shortcuts & formatting
    ├── database.rs            # SQLite schema, migrations, cached queries & pruning
    ├── image_store.rs         # SHA-256 PNG storage, thumbnails & safe cleanup
    ├── clipboard.rs           # Text, native PNG & fallback RGBA clipboard reader/writer
    ├── history.rs             # Coordinator: retries, dedup, pinning, crop, edit & bundle copy
    ├── shortcuts.rs           # GlobalHotKeyManager wrapper & egui key mapping
    ├── macos.rs               # NSPasteboard, fullscreen overlay NSWindow, tray icon & LaunchAgent
    └── ui.rs                  # eframe/egui UI (History, Preview/Edit/Crop, Settings, Dark/Light)
```

---

## Tech Stack

| Crate | Purpose |
|---|---|
| `arboard` (`3.7`) | Cross-platform clipboard text & fallback image access |
| `rusqlite` (`0.44`, `bundled`) | Embedded SQLite database for history & settings |
| `image` (`0.25`, `png`) | PNG encoding/decoding, thumbnails & image cropping |
| `sha2` (`0.11`) | SHA-256 hashing for deduplication & content-addressed files |
| `chrono` (`0.4`) | Local timestamps and relative time formatting |
| `directories` (`6.0`) | Standard macOS Application Support path |
| `eframe` / `egui` (`0.38`) | Pure-Rust GPU-accelerated UI (`logic` background wakeup) |
| `tray-icon` (`0.29`) | Native macOS menu bar icon & dropdown menu |
| `global-hotkey` (`0.11`) | OS-level global shortcut via Carbon `RegisterEventHotKey` |
| `objc2`, `objc2-app-kit`, `objc2-foundation` | Native `NSPasteboard`, `NSWindow` fullscreen overlay & `NSURL` multi-file paste |

---

## Known Notes

- **Ad-hoc signing:** Distributing publicly without Gatekeeper prompts requires signing with an Apple Developer ID certificate and notarizing via `xcrun notarytool`.
- **Quitting vs Hiding:** Click **`Hide`** (or **`×`**, **`Esc`**, **`Ctrl + Option + V`**) to keep monitoring in the background. Choosing **Quit ClipMind (Stops Saving)** from the menu bar stops background capture until ClipMind is launched again.
- **Intel Macs:** Current prebuilt DMG targets `arm64` (M1–M5). For a Universal (`arm64` + `x86_64`) build, install `x86_64-apple-darwin` via `rustup` and combine both binaries with `lipo`.
