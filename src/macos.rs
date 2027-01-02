use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSPasteboard, NSPasteboardTypePNG,
    NSPasteboardWriting, NSStatusWindowLevel, NSWindowCollectionBehavior,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSString, NSURL};

pub const LAUNCH_AGENT_LABEL: &str = "com.clipmind.app";

/// Ensures a directory exists and restricts permissions to owner-only (0700) on Unix.
pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o700);
        let _ = fs::set_permissions(path, perms);
    }
    Ok(())
}

/// Fast, zero-copy macOS pasteboard change counter.
/// Increments every time any application writes to the system clipboard.
#[cfg(target_os = "macos")]
pub fn pasteboard_change_count() -> isize {
    let pb = NSPasteboard::generalPasteboard();
    pb.changeCount()
}

#[cfg(not(target_os = "macos"))]
pub fn pasteboard_change_count() -> isize {
    0
}

/// Reads native PNG bytes directly from the macOS pasteboard when available.
/// This avoids decoding huge Retina screenshots to raw RGBA and re-encoding them,
/// making screenshot capture ~10x faster with much lower RAM usage.
#[cfg(target_os = "macos")]
pub fn read_pasteboard_png(max_bytes: usize) -> Option<Vec<u8>> {
    let pb = NSPasteboard::generalPasteboard();
    let data = pb.dataForType(unsafe { NSPasteboardTypePNG })?;
    let len = data.len();
    if len == 0 || len > max_bytes {
        return None;
    }
    Some(data.to_vec())
}

#[cfg(not(target_os = "macos"))]
pub fn read_pasteboard_png(_max_bytes: usize) -> Option<Vec<u8>> {
    None
}

/// Checks whether the macOS pasteboard currently exposes PNG image data (even if > max_bytes).
#[cfg(target_os = "macos")]
pub fn pasteboard_png_len() -> Option<usize> {
    let pb = NSPasteboard::generalPasteboard();
    pb.dataForType(unsafe { NSPasteboardTypePNG }).map(|d| d.len())
}

#[cfg(not(target_os = "macos"))]
pub fn pasteboard_png_len() -> Option<usize> {
    None
}

/// Returns the PID of the currently active application if it is not ClipMind itself,
/// so we can restore focus back to it when the popup is dismissed.
#[cfg(target_os = "macos")]
pub fn capture_previous_frontmost_pid() -> Option<i32> {
    use objc2_app_kit::NSWorkspace;

    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let bid = app.bundleIdentifier().map(|s| s.to_string());
    let pid = app.processIdentifier();
    if pid == std::process::id() as i32 || bid.as_deref() == Some("com.clipmind.app") {
        return None;
    }
    Some(pid)
}

#[cfg(not(target_os = "macos"))]
pub fn capture_previous_frontmost_pid() -> Option<i32> {
    None
}

/// Returns `(localized_name, bundle_identifier)` for the currently frontmost macOS app,
/// used to enforce app-level clipboard exclusion rules *before* saving any copied content.
#[cfg(target_os = "macos")]
pub fn frontmost_app_identity() -> Option<(String, Option<String>)> {
    use objc2_app_kit::NSWorkspace;

    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let name = app
        .localizedName()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let bundle_id = app.bundleIdentifier().map(|s| s.to_string());
    if name.is_empty() && bundle_id.is_none() {
        None
    } else {
        Some((name, bundle_id))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn frontmost_app_identity() -> Option<(String, Option<String>)> {
    None
}

/// Restores keyboard focus to the application that was active before the popup opened.
#[cfg(target_os = "macos")]
pub fn restore_previous_app(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

    if pid <= 0 || pid == std::process::id() as i32 {
        return;
    }
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        #[allow(deprecated)]
        let _ = app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn restore_previous_app(_pid: i32) {}

/// Positions the floating popup near the mouse cursor on the active monitor,
/// clamped cleanly inside that screen's visible frame (similar to Windows Win + V).
#[cfg(target_os = "macos")]
pub fn position_window_near_cursor() {
    use objc2_app_kit::{NSEvent, NSScreen};
    use objc2_foundation::NSPoint;

    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    let Some(window) = windows.iter().next() else {
        return;
    };

    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let target_screen = screens
        .iter()
        .find(|s| {
            let f = s.frame();
            mouse.x >= f.origin.x
                && mouse.x <= f.origin.x + f.size.width
                && mouse.y >= f.origin.y
                && mouse.y <= f.origin.y + f.size.height
        })
        .or_else(|| screens.iter().next());

    let Some(screen) = target_screen else {
        return;
    };

    let visible = screen.visibleFrame();
    let win_frame = window.frame();
    let w = win_frame.size.width.max(300.0);
    let h = win_frame.size.height.max(300.0);

    // Center horizontally around cursor, place slightly below cursor (clamped to visible screen).
    let mut x = mouse.x - (w * 0.5);
    let mut y = mouse.y - h + 32.0;

    let min_x = visible.origin.x + 12.0;
    let max_x = (visible.origin.x + visible.size.width - w - 12.0).max(min_x);
    let min_y = visible.origin.y + 12.0;
    let max_y = (visible.origin.y + visible.size.height - h - 12.0).max(min_y);

    x = x.clamp(min_x, max_x);
    y = y.clamp(min_y, max_y);

    window.setFrameOrigin(NSPoint::new(x, y));
}

#[cfg(not(target_os = "macos"))]
pub fn position_window_near_cursor() {}

/// Applies compact Spotlight/Raycast-style native macOS chrome while preserving
/// native rounded corners, drop shadow, resize handles, and fullscreen overlay support.
#[cfg(target_os = "macos")]
pub fn apply_compact_chrome() {
    use objc2_app_kit::{NSWindowStyleMask, NSWindowTitleVisibility};

    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        for window in app.windows().iter() {
            let current = window.styleMask();
            let desired = current | NSWindowStyleMask::FullSizeContentView;
            if desired != current {
                window.setStyleMask(desired);
            }
            window.setTitlebarAppearsTransparent(true);
            window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
            window.setHasShadow(true);
            window.setMovableByWindowBackground(false);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn apply_compact_chrome() {}

/// Smoothly adjusts window opacity (`0.0..=1.0`) for subtle popup open/close fade animations.
#[cfg(target_os = "macos")]
pub fn set_window_alpha(alpha: f64) {
    let clamped = alpha.clamp(0.0, 1.0);
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        for window in app.windows().iter() {
            window.setAlphaValue(clamped);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_window_alpha(_alpha: f64) {}

/// Returns the current macOS window origin `(x, y)` (bottom-left coordinates).
#[cfg(target_os = "macos")]
pub fn get_window_origin() -> Option<(f64, f64)> {
    let mtm = objc2::MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let window = app.windows().iter().next()?;
    let origin = window.frame().origin;
    Some((origin.x, origin.y))
}

#[cfg(not(target_os = "macos"))]
pub fn get_window_origin() -> Option<(f64, f64)> {
    None
}

/// Moves the macOS window origin `(x, y)` instantaneously (used for tiny 10px glide animations).
#[cfg(target_os = "macos")]
pub fn set_window_origin(x: f64, y: f64) {
    use objc2_foundation::NSPoint;
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        if let Some(window) = app.windows().iter().next() {
            window.setFrameOrigin(NSPoint::new(x, y));
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_window_origin(_x: f64, _y: f64) {}

/// Hardware-accelerated native macOS resize transition between Quick Popup and Full App modes.
/// Uses zero extra CPU or RAM via Core Animation (`setFrame:display:animate:`).
#[cfg(target_os = "macos")]
pub fn set_window_size_animated(width: f64, height: f64, center_on_screen: bool, animate: bool) {
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = app.windows().iter().next() else {
        return;
    };

    let current = window.frame();
    let target_screen = window.screen().or_else(|| NSScreen::mainScreen(mtm));
    let (mut x, mut y) = if center_on_screen {
        if let Some(ref scr) = target_screen {
            let v = scr.visibleFrame();
            (
                v.origin.x + (v.size.width - width) * 0.5,
                v.origin.y + (v.size.height - height) * 0.5,
            )
        } else {
            (current.origin.x, current.origin.y)
        }
    } else {
        // Keep top edge pinned smoothly so Quick Popup stays anchored below cursor/menu bar.
        let top = current.origin.y + current.size.height;
        (current.origin.x, top - height)
    };

    if let Some(ref scr) = target_screen {
        let v = scr.visibleFrame();
        let min_x = v.origin.x + 12.0;
        let max_x = (v.origin.x + v.size.width - width - 12.0).max(min_x);
        let min_y = v.origin.y + 12.0;
        let max_y = (v.origin.y + v.size.height - height - 12.0).max(min_y);
        x = x.clamp(min_x, max_x);
        y = y.clamp(min_y, max_y);
    }

    let target = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
    window.setFrame_display_animate(target, true, animate);
}

#[cfg(not(target_os = "macos"))]
pub fn set_window_size_animated(_width: f64, _height: f64, _center_on_screen: bool, _animate: bool) {}

/// Configures ClipMind as a normal desktop window for Full App mode (non-fullscreen-overlay).
#[cfg(target_os = "macos")]
pub fn configure_normal_window() {
    use objc2_app_kit::NSNormalWindowLevel;

    apply_compact_chrome();
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        for window in app.windows().iter() {
            window.setCollectionBehavior(NSWindowCollectionBehavior::Default);
            window.setLevel(NSNormalWindowLevel);
            window.setHidesOnDeactivate(false);
            window.makeKeyAndOrderFront(None);
        }
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn configure_normal_window() {}

/// Configures ClipMind's macOS window(s) to appear across all Spaces and float
/// cleanly on top of fullscreen apps (Chrome, VS Code, Antigravity, videos, etc.)
/// without kicking you out of fullscreen.
#[cfg(target_os = "macos")]
pub fn configure_fullscreen_overlay() {
    apply_compact_chrome();
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let behavior = NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle;
        let windows = app.windows();
        for window in windows.iter() {
            window.setCollectionBehavior(behavior);
            window.setLevel(NSStatusWindowLevel);
            window.setHidesOnDeactivate(false);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn configure_fullscreen_overlay() {}

/// Brings ClipMind's window straight to the front directly over any fullscreen app Space.
#[cfg(target_os = "macos")]
pub fn bring_to_front_over_fullscreen() {
    apply_compact_chrome();
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let behavior = NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle;
        let windows = app.windows();
        for window in windows.iter() {
            window.setCollectionBehavior(behavior);
            window.setLevel(NSStatusWindowLevel);
            window.setHidesOnDeactivate(false);
            window.makeKeyAndOrderFront(None);
            window.orderFrontRegardless();
        }
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn bring_to_front_over_fullscreen() {}

/// Sets ClipMind's macOS activation policy.
#[cfg(target_os = "macos")]
pub fn set_regular_policy() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_regular_policy() {}

/// Returns true if macOS currently considers ClipMind the active (frontmost) application.
#[cfg(target_os = "macos")]
pub fn is_app_active() -> bool {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        return app.isActive();
    }
    false
}

#[cfg(not(target_os = "macos"))]
pub fn is_app_active() -> bool {
    false
}

/// Hides the window cleanly using `orderOut` (instead of `NSApplication::hide`)
/// so reopening over a fullscreen Space never forces macOS to switch back to Desktop 1.
#[cfg(target_os = "macos")]
pub fn hide_app() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        for window in app.windows().iter() {
            window.orderOut(None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn hide_app() {}

/// Shows ClipMind's window on the current active Space (including over fullscreen apps).
#[cfg(target_os = "macos")]
pub fn unhide_app() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let behavior = NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle;
        for window in app.windows().iter() {
            window.setCollectionBehavior(behavior);
            window.setLevel(NSStatusWindowLevel);
            window.setHidesOnDeactivate(false);
            window.makeKeyAndOrderFront(None);
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn unhide_app() {}

/// Opens a directory in Finder.
pub fn reveal_folder(path: &Path) {
    let _ = Command::new("open").arg(path).spawn();
}

/// Path to the user's macOS LaunchAgent plist for ClipMind.
pub fn launch_agent_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist")),
    )
}

pub fn is_launch_at_login_enabled() -> bool {
    launch_agent_path().is_some_and(|p| p.exists())
}

pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let path = launch_agent_path().ok_or_else(|| "Could not determine HOME directory".to_string())?;
    if !enabled {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("Failed to remove LaunchAgent: {e}"))?;
        }
        return Ok(());
    }

    let parent = path
        .parent()
        .ok_or_else(|| "Invalid LaunchAgents path".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create LaunchAgents dir: {e}"))?;

    // Prefer the installed /Applications bundle path so LaunchAgent stays valid across rebuilds.
    let installed_exe = PathBuf::from("/Applications/ClipMind.app/Contents/MacOS/clipmind");
    let exe = if installed_exe.exists() {
        installed_exe
    } else {
        std::env::current_exe().map_err(|e| format!("Failed to find executable path: {e}"))?
    };
    let exe_str = exe.to_string_lossy();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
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
"#,
        escape_xml(&exe_str)
    );
    fs::write(&path, plist).map_err(|e| format!("Failed to write LaunchAgent plist: {e}"))?;
    Ok(())
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Writes an ordered list of local file URLs to the macOS pasteboard so Finder,
/// Messages, WhatsApp, Slack, Mail, Notes, Preview, and browsers accept multi-file Cmd+V paste.
#[cfg(target_os = "macos")]
pub fn write_file_urls_to_pasteboard(paths: &[PathBuf]) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;

    if paths.is_empty() {
        return Err("No files selected to copy".to_string());
    }

    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();

    let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
        Vec::with_capacity(paths.len());
    for path in paths {
        let path_str = path.to_string_lossy();
        let ns_path = NSString::from_str(&path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        objects.push(ProtocolObject::from_retained(url));
    }

    let array = NSArray::from_retained_slice(&objects);
    if pb.writeObjects(&array) {
        Ok(())
    } else {
        Err("macOS pasteboard rejected the bundled files".to_string())
    }
}

#[cfg(not(target_os = "macos"))]
pub fn write_file_urls_to_pasteboard(_paths: &[PathBuf]) -> Result<(), String> {
    Err("Multi-file pasteboard bundle copy is only supported on macOS".to_string())
}

/// Loads the embedded ClipMind app icon (256x256 RGBA) so the Dock & Cmd+Tab icon
/// matches `/Applications/ClipMind.app` identically.
pub fn load_app_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    const ICON_PNG: &[u8] = include_bytes!("../assets/icon_256.png");
    let img = image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// Generates a crisp 22x22 RGBA clipboard icon for the macOS menu bar tray (template-style).
pub fn build_tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size: u32 = 32;
    let mut buf = vec![0u8; (size * size * 4) as usize];

    let set_px = |buf: &mut [u8], x: u32, y: u32, a: u8| {
        if x < size && y < size {
            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = 240;
            buf[idx + 1] = 244;
            buf[idx + 2] = 255;
            buf[idx + 3] = a;
        }
    };

    // Draw clipboard body outline (rounded rect)
    for y in 7..27 {
        for x in 7..25 {
            let on_left = x == 7 || x == 8;
            let on_right = x == 23 || x == 24;
            let on_top = y == 7 || y == 8;
            let on_bottom = y == 25 || y == 26;

            // Skip outer corners for rounded look
            let corner = (x <= 8 || x >= 23) && (y <= 8 || y >= 25);
            if corner && ((x == 7 || x == 24) && (y == 7 || y == 26)) {
                continue;
            }
            if on_left || on_right || on_top || on_bottom {
                // Make gap at top center for clip
                if on_top && (12..20).contains(&x) {
                    continue;
                }
                set_px(&mut buf, x, y, 255);
            }
        }
    }

    // Draw top clip tab
    for y in 4..10 {
        for x in 12..20 {
            if y == 4 || y == 5 || y == 8 || y == 9 || x == 12 || x == 13 || x == 18 || x == 19 {
                let corner = (x == 12 || x == 19) && (y == 4 || y == 9);
                if !corner {
                    set_px(&mut buf, x, y, 255);
                }
            }
        }
    }

    // Draw 3 clean lines inside clipboard
    for x in 12..20 {
        set_px(&mut buf, x, 13, 235);
        set_px(&mut buf, x, 14, 180);
        set_px(&mut buf, x, 17, 235);
        set_px(&mut buf, x, 18, 180);
    }
    for x in 12..17 {
        set_px(&mut buf, x, 21, 235);
        set_px(&mut buf, x, 22, 180);
    }

    (buf, size, size)
}

/// Returns true when the pasteboard carries a macOS privacy/transient marker type
/// (`nspasteboard.org` conventions used by 1Password, Bitwarden, KeePassXC, Apple Passwords, etc.).
pub fn has_concealed_or_transient_marker(types: &[String]) -> bool {
    const PRIVACY_TYPES: &[&str] = &[
        "org.nspasteboard.concealedtype",
        "org.nspasteboard.transienttype",
        "org.nspasteboard.autogeneratedtype",
        "com.agilebits.onepassword",
        "de.petermaurer.transientpasteboardtype",
        "com.typeit4me.clipping",
    ];
    types.iter().any(|t| {
        let lower = t.trim().to_ascii_lowercase();
        PRIVACY_TYPES.contains(&lower.as_str())
    })
}

/// Checks the live macOS `NSPasteboard` for concealed/transient marker types
/// *before* reading or storing clipboard contents.
#[cfg(target_os = "macos")]
pub fn pasteboard_has_concealed_marker() -> bool {
    let pb = NSPasteboard::generalPasteboard();
    let Some(types) = pb.types() else {
        return false;
    };
    let names: Vec<String> = types.iter().map(|t| t.to_string()).collect();
    has_concealed_or_transient_marker(&names)
}

#[cfg(not(target_os = "macos"))]
pub fn pasteboard_has_concealed_marker() -> bool {
    false
}

/// Runs a subprocess with optional stdin payload and a hard wall-clock timeout.
/// Drains stdout and stderr concurrently so large outputs can never deadlock pipes,
/// and kills the child process if it exceeds `timeout`.
pub fn run_command_with_timeout(
    cmd: &mut Command,
    stdin_bytes: Option<&[u8]>,
    timeout: std::time::Duration,
) -> Result<std::process::Output, String> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::time::Instant;

    cmd.stdin(if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn subprocess: {e}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stdout_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = stderr_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
            let _ = stdin.flush();
        }
    }

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return Err(format!(
                        "Command timed out after {:.1}s",
                        timeout.as_secs_f32()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(format!("Failed waiting for subprocess: {e}"));
            }
        }
    };

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_timeout_kills_hung_process_and_pipes_stdin() {
        let mut hung = Command::new("/bin/sleep");
        hung.arg("5");
        let t0 = std::time::Instant::now();
        let res = run_command_with_timeout(&mut hung, None, std::time::Duration::from_millis(150));
        assert!(res.is_err());
        assert!(t0.elapsed() < std::time::Duration::from_secs(2));

        let mut echo_cmd = Command::new("/bin/cat");
        let out = run_command_with_timeout(
            &mut echo_cmd,
            Some(b"hello-stdin"),
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"hello-stdin");
    }

    #[test]
    fn concealed_and_transient_pasteboard_markers_detected() {
        assert!(has_concealed_or_transient_marker(&[
            "public.utf8-plain-text".to_string(),
            "org.nspasteboard.ConcealedType".to_string(),
        ]));
        assert!(has_concealed_or_transient_marker(&[
            "org.nspasteboard.TransientType".to_string(),
        ]));
        assert!(has_concealed_or_transient_marker(&[
            "org.nspasteboard.AutoGeneratedType".to_string(),
        ]));
        assert!(has_concealed_or_transient_marker(&[
            "com.agilebits.onepassword".to_string(),
        ]));
        assert!(has_concealed_or_transient_marker(&[
            "de.petermaurer.TransientPasteboardType".to_string(),
        ]));
        assert!(!has_concealed_or_transient_marker(&[
            "public.utf8-plain-text".to_string(),
            "public.html".to_string(),
            "public.png".to_string(),
        ]));
        assert!(!has_concealed_or_transient_marker(&[]));
    }
}
