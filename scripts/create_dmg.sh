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

How to Install
1. Drag ClipMind.app into the Applications folder.
2. First launch (ad-hoc signed build):
   Right-click ClipMind.app in Applications -> Open -> Open.
   (Or run once in Terminal:
    xattr -dr com.apple.quarantine /Applications/ClipMind.app)

First-Time Setup
- Default global shortcut: Cmd + Shift + V (customizable in Settings).
- Turn on "Settings -> Start automatically in background when Mac starts"
  so ClipMind keeps saving copies silently after every restart.
- Click "Hide" (or press Esc / close button) to keep saving in the background.

Privacy & Safety
- Local-first on your Mac (zero cloud sync; optional AI is Off by default).
- Skips concealed/transient copies from password managers automatically.
- Redacts detected secrets by default in exports, notes, and cloud AI requests.
- Data is stored privately in ~/Library/Application Support/com.clipmind.app/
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
