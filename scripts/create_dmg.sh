#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$PROJECT_DIR/dist"
APP_BUNDLE="$DIST_DIR/ClipMind.app"
VERSION="${1:-1.0.0}"
ARCH="$(uname -m)"
DMG_NAME="ClipMind-${VERSION}-${ARCH}.dmg"
DMG_PATH="$DIST_DIR/$DMG_NAME"
STAGE_DIR="$(mktemp -d)"

trap 'rm -rf "$STAGE_DIR"' EXIT

if [ ! -d "$APP_BUNDLE" ]; then
  echo "ClipMind.app not found at $APP_BUNDLE — building first..."
  "$PROJECT_DIR/scripts/package_macos.sh"
fi

echo "==> Verifying code signature..."
codesign --verify --deep --strict "$APP_BUNDLE"

echo "==> Staging DMG contents..."
cp -R "$APP_BUNDLE" "$STAGE_DIR/ClipMind.app"
ln -s /Applications "$STAGE_DIR/Applications"

cat > "$STAGE_DIR/README.txt" <<'TXT'
ClipMind — Lightweight, Privacy-First Clipboard Manager for macOS
=================================================================

Requirements
- macOS 13.0 (Ventura) or newer
- Apple Silicon (arm64 — M1, M2, M3, M4, M5)

How to Install
1. Drag ClipMind.app into the Applications folder.
2. First launch (ad-hoc signed, not Apple-notarized):
   Right-click ClipMind.app in Applications -> Open -> Open.
   (Or run once in Terminal:
    xattr -dr com.apple.quarantine /Applications/ClipMind.app)

First-Time Setup
- Default global shortcut: Cmd + Shift + V (customizable in Settings).
  Works over normal apps and fullscreen spaces.
- Turn on "Settings -> Start automatically in background when Mac starts"
  so ClipMind keeps saving copies silently after every restart.
- Click "Hide" (or press Esc / close button / Cmd + Shift + V) to keep
  monitoring in the background. Choose "Quit ClipMind (Stops Saving)"
  from the menu bar icon to exit completely.

What's Included
- Fast, low-memory Rust app (~10 MB, ~0.2% idle CPU, ~42 MB background RAM)
- Text & image history up to 10 MB per item (SHA-256 dedup, atomic writes)
- Pin items, ordered multi-select Bundle Copy & Step Copy
- Image preview with zoom/crop, Text preview/editor & offline Apple Vision OCR
- Smart Collections, Activity Timeline, Notes, Custom Workflows & Natural
  Language Search (SQLite WAL + FTS5)
- Encrypted local backup & restore (AES-256-CBC + PBKDF2 + HMAC-SHA256)
  applied safely on next launch with a .pre-restore safety copy
- Dark, Light & Auto macOS themes

Quick Shortcuts
- Cmd + Shift + V   Toggle floating popup over any app
- Up / Down         Navigate history
- Enter             Copy selected item (Cmd + Enter keeps popup open)
- Cmd + Y           Preview / Edit / Crop / OCR / AI toolbar
- Cmd + Shift + P   Pin / Unpin selected item
- Cmd + Delete      Delete selected item
- Cmd + F           Focus search bar
- Esc               Clear search or hide popup

Privacy & Security
- Local-first on your Mac: zero telemetry, zero cloud sync.
  Optional AI assistant (Ollama / Gemini / OpenAI) is Off by default.
- Automatically skips concealed/transient copies from password managers
  (e.g., 1Password, Bitwarden, KeePassXC, Apple Passwords).
- Excluded apps can be added in Settings -> Excluded Applications.
- Detected secrets are excluded from search indexing and redacted by default
  in exports, Markdown notes, and cloud AI requests (per-action opt-in).
- API keys are stored in macOS Keychain via stdin (never in SQLite or args).
- All personal data lives privately (0700) in:
  ~/Library/Application Support/com.clipmind.app/
- Sharing this DMG never includes your clipboard history.

Optional Permissions
- Automation: Only prompted if you allow screenshot source-link detection
  for browsers (Chrome, Safari, Arc, Brave, Edge) or Finder.
- No Accessibility permission is required for the global shortcut.

How to Uninstall
1. Quit ClipMind from the menu bar icon.
2. Delete /Applications/ClipMind.app.
3. Optionally remove background login item & local data:
   rm -f ~/Library/LaunchAgents/com.clipmind.app.plist
   rm -rf ~/Library/Application\ Support/com.clipmind.app

More Docs & Source
https://github.com/Singhdevraaj/ClipMind
TXT

echo "==> Creating compressed DMG at $DMG_PATH..."
rm -f "$DMG_PATH"
hdiutil create \
  -volname "ClipMind" \
  -srcfolder "$STAGE_DIR" \
  -ov \
  -format UDZO \
  "$DMG_PATH"

echo "==> Verifying DMG integrity..."
hdiutil verify "$DMG_PATH"

echo "==> Done!"
ls -lh "$DMG_PATH"
