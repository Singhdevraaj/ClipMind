# ClipMind — User Guide

A quick, practical guide to everything ClipMind can do and how to get the most out of it on your Mac.

---

## 1. Getting Started

### First Launch
1. Open **`ClipMind.app`** from **Applications** (or press **`Ctrl + Option + V`**).
   *(If this is your first time opening it from a downloaded DMG, right-click `ClipMind.app` → **Open → Open**.)*
2. Turn on auto-start so ClipMind quietly saves your copies even after restarting your Mac:
   - Open **Settings → Startup & Behavior**.
   - Check **Start automatically in background when Mac starts**.
3. Click **Hide** (or press **`Esc`** / click the red **`×`** button) to tuck ClipMind away — it keeps saving every copy in the background.

> **Tip:** Look for the clipboard icon in your top-right macOS **menu bar** for quick access anytime.

---

## 2. Opening & Closing ClipMind

| Action | How | Keeps saving copies? |
|---|---|---|
| **Open / Hide from any app** | Press **`Ctrl + Option + V`** (or your custom shortcut) | Yes |
| **Open over a fullscreen app** | Press **`Ctrl + Option + V`** — floats right on top without leaving fullscreen | Yes |
| **Hide window** | Click **`Hide`**, press **`Esc`**, or click red **`×`** | Yes |
| **Reopen when hidden** | Click the **Dock icon**, **`/Applications/ClipMind.app`**, or **Menu Bar → Show ClipMind** | Yes |
| **Pause temporarily (e.g. passwords)** | Click **`● Live`** pill in header (or **Menu Bar → Pause Monitoring**) | No (until resumed) |
| **Quit completely** | **Menu Bar → Quit ClipMind (Stops Saving)** | No (until reopened) |

---

## 3. Core Features

### Automatic Copy Saving (Text & Screenshots)
- Copy any text (`Cmd + C`) or take a screenshot (`Cmd + Ctrl + Shift + 4`) — ClipMind captures it within a fraction of a second.
- **Max item size:** Up to **10 MB** per copied text snippet or compressed PNG image.
- **No duplicate clutter:** Copying the exact same thing twice in a row won't create duplicate entries.
- **Fast startup sync:** Anything on your clipboard right before ClipMind opens is automatically synced on launch (unless paused).

### Copying an Item Back
- Click the blue **`Copy`** button on any card, **or**
- Click anywhere on the card's text or image preview body below the header.
- By default, ClipMind copies the item and hides itself so you can immediately press **`Cmd + V`** in the app you were using. *(Toggle this off in **Settings → Startup & Behavior → Hide window automatically after copying**.)*

### Searching & Filtering History
- **Search bar:** Type any word to instantly filter your saved text snippets (press **`Esc`** or click **`×`** to clear).
- **Filter pills:**
  - **`All (N)`** — Everything saved (pinned items appear first, then newest first).
  - **`Pinned (N)`** — Only your pinned text and images.
  - **`Text (N)`** — Only text snippets.
  - **`Images (N)`** — Only screenshots and copied images.

### Pinning Important Items
Keep frequently used snippets (email, address, code, template screenshot) safe at the top:
1. Click **`Pin`** on any text or image card.
2. Pinned items get an amber **`PINNED`** badge and stay pinned to the top.
3. Pinned items **never get deleted** when history exceeds your limit (default `100`) or when you click **`Clear All`**.
4. Click **`Unpin`** anytime to return an item to normal history order.

### Deleting & Clearing History
- **Delete one item:** Click the red **`Delete`** button on that card. Unused image and thumbnail files are removed from disk automatically.
- **Clear unpinned history:** Click **`Clear All`** in the bottom-right footer → click **`Confirm Clear`**. Pinned items stay safe.

---

## 4. Preview, Edit Text & Crop Images

Click **`Preview`** on any card to open the full view. Press **`Back`** or **`Esc`** to return.

### Text Preview & Editing
- Read the full, untruncated text in a scrollable monospace view.
- **Edit directly** inside the preview box — live character, byte, and line counts update as you type.
- When you make a change, an amber **`● Unsaved changes`** badge appears:
  - **`Save`** — Updates the saved history item in place (keeps its pin status and position).
  - **`Save & Copy`** — Saves your edits **and** copies the updated text straight to your clipboard.
  - **`Revert`** — Discards unsaved changes back to the saved version.
- Clicking **`Copy`** copies what's currently in the editor.

### Image Preview: Zoom & Crop
- **Zoom In / Out:** Click **`−`** / **`+`**, click **`Fit`** (`25%`–`400%`), or use **trackpad pinch / `Cmd + Scroll`**.
- **Crop (non-destructive):**
  1. Click **`Crop`** to turn crop mode on (`Crop: ON`).
  2. **Drag directly across the image** to draw a crop box — or pick a quick preset:
     - **`Full`** — Reset to entire image
     - **`80%`** — Trim 10% off each edge
     - **`16:9`**, **`4:3`**, **`1:1`** — Centered aspect-ratio crops
  3. Check the live pixel dimensions (`Selection: W × H px`).
  4. Click **`Save Crop`** (saves a **new copy** without touching the original) or **`Crop & Copy`** (saves and immediately puts the cropped image on your clipboard).

---

## 5. Multi-Select & Bundle Paste (1 → 2 → 3)

Select multiple images and/or text items in a specific order and paste them together:

1. Click **`+`** on the left side of the first card — it becomes **`1`**.
2. Click **`+`** on the second card — it becomes **`2`**, the third becomes **`3`**, and so on.
   *(Click a numbered badge to remove it; remaining items renumber automatically.)*
3. Use the blue **Bundle Bar** that appears above the list:
   - **`Bundle Copy (N)`** — Copies **all selected items together** in `1 → 2 → 3` order:
     - **Images or mixed images + text:** Press **`Cmd + V`** in **Finder, Messages, WhatsApp, Slack, Mail, Notes, Preview, or browsers** to paste all files in exact order (`001_clipmind_image.png`, `002_clipmind_text.txt`, …).
     - **Text only:** Pastes all selected text snippets in order, separated by blank lines.
   - **`Step Copy (1/N)`** — Loads item `#1` to your clipboard and advances to `2/N`, `3/N`… on each click. Perfect for apps/websites that only let you paste one image at a time.
   - **`Clear`** — Clears your selection.

---

## 6. Settings Reference

Open **Settings** from the top-right header (or **Menu Bar → Settings…**):

- **Appearance:**
  - **`Auto`** — Follows macOS Light/Dark appearance automatically.
  - **`Light`** / **`Dark`** — Lock to your preferred theme.
  - *(Shortcut: click the **`Auto` / `Light` / `Dark`** button directly in the header!)*
- **Global Shortcut:**
  - Click **`Record New Shortcut`** and press any modifier (`⌃`, `⌥`, `⇧`, `⌘`) + key combination (`Esc` cancels).
  - Or click a quick preset: **`⌃ ⌥ V`**, **`⌘ ⇧ Space`**, **`⌥ Space`**, **`⌘ ⌥ C`**.
  - Click **`Reset Default`** or **`Disable`** anytime.
  - If macOS or another app already uses that combo, ClipMind warns you and keeps your previous shortcut active.
- **Startup & Behavior:**
  - **Start automatically in background when Mac starts** — Toggle login auto-start (LaunchAgent).
  - **Hide window automatically after copying** — Choose whether ClipMind hides after clicking `Copy`.
  - **Max history items** — Slide between **10** and **500** unpinned items (default **100**).
- **Storage & Privacy:**
  - Shows total saved count (`pinned`, `text`, `images`) and disk usage.
  - **`Open Data Folder`** — Opens `~/Library/Application Support/com.clipmind.app/` in Finder.
  - **`Copy Folder Path`** — Copies the local folder path to your clipboard.

---

## 7. Keyboard & Mouse Shortcuts

| Shortcut / Action | What It Does |
|---|---|
| **`Ctrl + Option + V`** (default) | Toggle ClipMind open/hidden from any app (including fullscreen) |
| **`Esc`** | Closes Preview → clears Search → hides ClipMind |
| **`Cmd + C`** | Saves copied text/image to ClipMind automatically |
| **`Cmd + Ctrl + Shift + 4`** | Takes a screenshot to clipboard — saved automatically |
| **Pinch / `Cmd + Scroll`** (in Image Preview) | Zoom in or out (`25%`–`400%`) |
| **Drag on image** (when `Crop: ON`) | Select crop region |

---

## 8. Privacy Tips

- **Copying a password or secret?** Click **`● Live`** in the header (or **Menu Bar → Pause Monitoring**) first, copy/paste your password, then click **`Paused`** to resume. Copies made while paused are **not** saved when you resume.
- **Everything stays on your Mac:** ClipMind never connects to the internet, never syncs to the cloud, and never prints clipboard contents to logs.
- **Sharing the app is safe:** Sending `ClipMind.app` or the `.dmg` never includes your clipboard history.

---

## 9. Quick Troubleshooting

- **App won't open the first time on a new Mac:** Right-click `ClipMind.app` in Applications → **Open → Open** (or run `xattr -dr com.apple.quarantine /Applications/ClipMind.app`).
- **A copy wasn't saved after I quit ClipMind:** Make sure you click **`Hide`** (or **`×`** / **`Esc`**), not **Menu Bar → Quit ClipMind (Stops Saving)**. Also verify the top status pill says **`● Live`**, not **`Paused`**.
- **My custom shortcut won't register:** Another macOS feature or app may already reserve it (for example `⌘ Space` is Spotlight). Try **`⌃ ⌥ V`** or **`⌘ ⇧ Space`** instead.
- **Need to start completely fresh?** Quit ClipMind from the menu bar, delete `~/Library/Application Support/com.clipmind.app/`, and reopen ClipMind.
- **Screenshots not showing up:** Confirm the screenshot is under **10 MB** (PNG size) and ClipMind is **`● Live`**.
