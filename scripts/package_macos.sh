#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

PROJECT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="ClipMind"
BUNDLE_DIR="$PROJECT_DIR/dist/${APP_NAME}.app"
CONTENTS_DIR="$BUNDLE_DIR/Contents"
MACOS_DIR="$CONTENTS_DIR/MacOS"
RESOURCES_DIR="$CONTENTS_DIR/Resources"
INSTALL_PATH="/Applications/${APP_NAME}.app"

cd "$PROJECT_DIR"

echo "==> Building release binary (optimized for size & low memory)..."
cargo build --release

echo "==> Creating macOS app bundle at $BUNDLE_DIR..."
rm -rf "$BUNDLE_DIR"
mkdir -p "$MACOS_DIR" "$RESOURCES_DIR"

cp "$PROJECT_DIR/target/release/clipmind" "$MACOS_DIR/clipmind"
chmod +x "$MACOS_DIR/clipmind"

# Generate AppIcon.icns using built-in Python (stdlib only) + macOS iconutil
ICONSET_DIR="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET_DIR"

python3 - "$ICONSET_DIR/icon_1024.png" <<'PYEOF'
import math, struct, sys, zlib

out_path = sys.argv[1]
size = 1024

def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)

def rounded_rect_sdf(x, y, cx, cy, hw, hh, r):
    dx = abs(x - cx) - (hw - r)
    dy = abs(y - cy) - (hh - r)
    return math.hypot(max(dx, 0.0), max(dy, 0.0)) + min(max(dx, dy), 0.0) - r

rows = []
for y in range(size):
    row = bytearray([0])  # filter type 0
    for x in range(size):
        # Outer macOS rounded square icon tile
        d_bg = rounded_rect_sdf(x, y, 512, 512, 440, 440, 196)
        if d_bg > 1.5:
            row.extend((0, 0, 0, 0))
            continue

        # Smooth diagonal slate-to-indigo gradient background
        t = (x + y) / (2.0 * size)
        r = int(24 + 26 * t)
        g = int(34 + 38 * t)
        b = int(68 + 90 * t)
        a = int(max(0.0, min(1.0, 1.5 - d_bg)) * 255)

        # Clipboard body
        d_body = rounded_rect_sdf(x, y, 512, 548, 224, 256, 48)
        d_body_in = rounded_rect_sdf(x, y, 512, 548, 178, 210, 26)
        if d_body <= 0.0:
            if d_body_in > 0.0:
                r, g, b = 235, 242, 255
            else:
                # Subtle inner card tint
                r, g, b = int(r * 0.65 + 20), int(g * 0.65 + 24), int(b * 0.65 + 36)

        # Top clip tab
        d_clip = rounded_rect_sdf(x, y, 512, 286, 108, 46, 26)
        if d_clip <= 0.0:
            r, g, b = 79, 140, 255

        # Three clean horizontal document lines
        for ly, hw in ((490, 112), (568, 112), (646, 74)):
            d_line = rounded_rect_sdf(x, y, 512 - (112 - hw), ly, hw, 18, 18)
            if d_line <= 0.0:
                r, g, b = (52, 211, 153) if ly == 646 else (225, 234, 252)

        row.extend((min(255, r), min(255, g), min(255, b), a))
    rows.append(bytes(row))

raw = b"".join(rows)
ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
with open(out_path, "wb") as f:
    f.write(png)
PYEOF

for sz in 16 32 128 256 512; do
  sips -z "$sz" "$sz" "$ICONSET_DIR/icon_1024.png" --out "$ICONSET_DIR/icon_${sz}x${sz}.png" >/dev/null
  double=$((sz * 2))
  sips -z "$double" "$double" "$ICONSET_DIR/icon_1024.png" --out "$ICONSET_DIR/icon_${sz}x${sz}@2x.png" >/dev/null
done
rm -f "$ICONSET_DIR/icon_1024.png"

iconutil -c icns "$ICONSET_DIR" -o "$RESOURCES_DIR/AppIcon.icns"
rm -rf "$(dirname "$ICONSET_DIR")"

cat > "$CONTENTS_DIR/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>ClipMind</string>
    <key>CFBundleExecutable</key>
    <string>clipmind</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.clipmind.app</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>ClipMind</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSUIElement</key>
    <false/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSAppleEventsUsageDescription</key>
    <string>ClipMind checks the active browser tab, Finder folder, or app title when you capture a screenshot so it can save the source link locally and embed Finder's "Where from" metadata.</string>
</dict>
</plist>
PLIST

echo "==> Ad-hoc code signing $BUNDLE_DIR..."
codesign --force --deep --sign - "$BUNDLE_DIR"

echo "==> Installing to $INSTALL_PATH..."
if [ -d "$INSTALL_PATH" ]; then
  rm -rf "$INSTALL_PATH"
fi
cp -R "$BUNDLE_DIR" "$INSTALL_PATH"

echo "==> Installing LaunchAgent for automatic background startup at login..."
LAUNCH_AGENTS_DIR="$HOME/Library/LaunchAgents"
PLIST_PATH="$LAUNCH_AGENTS_DIR/com.clipmind.app.plist"
mkdir -p "$LAUNCH_AGENTS_DIR"
cat > "$PLIST_PATH" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.clipmind.app</string>
    <key>ProgramArguments</key>
    <array>
        <string>${INSTALL_PATH}/Contents/MacOS/clipmind</string>
        <string>--background</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
</dict>
</plist>
PLIST

echo "==> Done! Installed at: $INSTALL_PATH"
du -sh "$INSTALL_PATH"
