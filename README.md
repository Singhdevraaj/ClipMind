# ClipMind for Windows

A lightweight, privacy-first clipboard history manager for **Windows 10 & Windows 11**, built in **100% pure Rust**.

This is the standalone Windows edition of **ClipMind**, using native Win32 APIs (`GetClipboardSequenceNumber`, `CF_HDROP` multi-file copy/paste, `HKCU\...\Run` auto-start, `HWND_TOPMOST` fullscreen overlay, and `explorer.exe`).

---

## Features

- **Text & Image History:** Automatically captures plain text and images (including Snipping Tool `Win + Shift + S`) up to **10 MB** per item.
- **Zero-copy Windows monitoring:** Uses Win32 `GetClipboardSequenceNumber()` for near-0% CPU idle polling (`150 ms` visible / `250 ms` hidden) with retry protection for lazy clipboard writers.
- **Persistent SQLite storage:** Stores history & settings in `%APPDATA%\clipmind\app\data\clipmind.db` (WAL mode).
- **Pin text & images:** Pinned items stay at the top, survive the 100-item limit (adjustable 10–500), and survive **Clear All**.
- **Ordered Multi-Select (`1 → 2 → 3`):**
  - **`Bundle Copy (N)`** uses native Win32 **`CF_HDROP`** for images/mixed selections so **`Ctrl + V`** pastes all selected files in order in File Explorer, WhatsApp, Slack, Teams, Discord, Mail, and browsers.
  - **`Step Copy (1/N)`** loads items one by one in order for single-paste apps.
- **Preview, Edit & Crop:**
  - Full editable monospace **Text Preview** (`Save`, `Save & Copy`, `Revert`).
  - Full-resolution **Image Preview** with zoom (`25%`–`400%`) and non-destructive **Crop** presets (`Full`, `80%`, `16:9`, `4:3`, `1:1`).
- **Global Shortcut:** Default **`Ctrl + Alt + V`** (customizable in **Settings → Global Shortcut**).
- **Floats over fullscreen apps:** Uses Win32 `HWND_TOPMOST` + `SetForegroundWindow`.
- **Dark, Light & Auto themes** with high-contrast text.
- **No console window:** Built with `windows_subsystem = "windows"`.
- **Auto-start at login:** Uses `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ClipMind` with `--background`.
- **100% private & local:** Zero network calls, zero cloud sync, zero clipboard logging.

---

## How to Build `ClipMind.exe`

### Option A — Build locally on a Windows 10/11 PC
1. Install Rust via [rustup.rs](https://rustup.rs/) (with the MSVC / Visual Studio C++ Build Tools option).
2. Open **PowerShell** inside `clipmind-windows/` and run:
   ```powershell
   .\scripts\build_windows.ps1
   ```
3. You'll get **`dist\ClipMind-1.0.0-windows-x64.zip`** containing **`ClipMind.exe`**.

### Option B — Build automatically on GitHub Actions (no Windows PC needed!)
1. Push this `clipmind-windows/` folder to a GitHub repository (for example `ClipMind-Windows`).
2. Open the **Actions** tab → **Build Windows App**.
3. Wait ~3 minutes, then download the **`ClipMind-Windows-x64`** artifact (`ClipMind-1.0.0-windows-x64.zip`).

---

## Quick Usage
- **Toggle open / hide:** **`Ctrl + Alt + V`**
- **Screenshot to clipboard:** **`Win + Shift + S`**
- **Keep saving in background:** Click **`Hide`** (or **`×`** / **`Esc`**) — only **System Tray → Quit ClipMind (Stops Saving)** stops monitoring.
- **Pause temporarily (e.g. passwords):** Click **`● Live`** in the header or use the system tray menu.
- **Start automatically at login:** Enable **Settings → Startup & Behavior → Start automatically in background when Windows starts**.

---

## Project Structure

```text
clipmind-windows/
├── Cargo.toml
├── .github/workflows/build-windows.yml   # Free Windows CI build -> ClipMind.exe zip
├── assets/icon_256.png                   # App, taskbar & Alt+Tab icon
├── scripts/build_windows.ps1             # Local Windows PowerShell build & zip script
└── src/
    ├── main.rs          # Entry point (windows_subsystem = "windows")
    ├── platform.rs      # Native Win32 backend (CF_HDROP, sequence#, Registry, HWND_TOPMOST, tray)
    ├── models.rs        # Shared types, limits (10 MB), Windows shortcut formatting (Ctrl/Alt/Win)
    ├── database.rs      # SQLite schema, migrations, cached queries & pruning
    ├── image_store.rs   # SHA-256 PNG storage, thumbnails & safe cleanup
    ├── clipboard.rs     # Text & image clipboard reader/writer
    ├── history.rs       # Retries, dedup, pinning, edit, crop & ordered bundle copy
    ├── shortcuts.rs     # GlobalHotKeyManager wrapper & egui key mapping
    └── ui.rs            # eframe/egui UI (Dark/Light/Auto, Preview/Edit/Crop, Bundle Bar)
```
