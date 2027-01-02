//! macOS screenshot folder watcher, active-source detector (browsers, Finder, System Settings, apps),
//! and native `com.apple.metadata:kMDItemWhereFroms` extended-attribute writer/reader.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{recommended_watcher, Event, EventKind, RecursiveMode, Watcher};

use crate::macos::run_command_with_timeout;

pub const XATTR_IS_SCREEN_CAPTURE: &str = "com.apple.metadata:kMDItemIsScreenCapture";
pub const XATTR_WHERE_FROMS: &str = "com.apple.metadata:kMDItemWhereFroms";

/// Metadata describing where a screenshot or clipboard copy originated.
#[derive(Debug, Clone, Default)]
pub struct SourceContext {
    pub app_name: Option<String>,
    pub bundle_id: Option<String>,
    pub url: Option<String>,
    pub title: Option<String>,
    /// Populated if macOS Automation permission denied querying a browser / Finder (`-1743`).
    pub permission_warning: Option<String>,
}

/// Event emitted when the FSEvents watcher detects a brand-new macOS screenshot file.
#[derive(Debug, Clone)]
pub struct CapturedFileScreenshot {
    pub file_path: PathBuf,
    pub source: SourceContext,
}

/// Resolves the user's configured macOS screenshot directory via
/// `defaults read com.apple.screencapture location`, falling back to `~/Desktop`.
pub fn resolve_screenshot_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;

    if cfg!(target_os = "macos") {
        let mut cmd = Command::new("defaults");
        cmd.args(["read", "com.apple.screencapture", "location"]);
        if let Ok(output) = run_command_with_timeout(&mut cmd, None, Duration::from_secs(2)) {
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !raw.is_empty() {
                    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
                        home.join(rest)
                    } else if raw == "~" {
                        home.clone()
                    } else {
                        PathBuf::from(&raw)
                    };
                    if expanded.is_dir() {
                        return Some(expanded);
                    }
                }
            }
        }
    }

    let desktop = home.join("Desktop");
    desktop.is_dir().then_some(desktop)
}

/// Checks whether a file has macOS's native `com.apple.metadata:kMDItemIsScreenCapture` xattr.
#[cfg(target_os = "macos")]
pub fn is_macos_screenshot(path: &Path) -> bool {
    match xattr::get(path, XATTR_IS_SCREEN_CAPTURE) {
        Ok(Some(bytes)) => !bytes.is_empty(),
        _ => false,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn is_macos_screenshot(_path: &Path) -> bool {
    false
}

/// Writes a URL into macOS's native binary-plist `com.apple.metadata:kMDItemWhereFroms` xattr
/// so Finder → Get Info → **Where from** shows a clickable link.
#[cfg(target_os = "macos")]
pub fn write_where_froms(path: &Path, url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let plist_val = plist::Value::Array(vec![plist::Value::String(trimmed.to_string())]);
    let mut buf = Vec::new();
    plist::to_writer_binary(&mut buf, &plist_val)
        .map_err(|e| format!("Failed to serialize WhereFroms plist: {e}"))?;
    xattr::set(path, XATTR_WHERE_FROMS, &buf)
        .map_err(|e| format!("Failed to set kMDItemWhereFroms xattr: {e}"))?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn write_where_froms(_path: &Path, _url: &str) -> Result<(), String> {
    Ok(())
}

/// Reads the first URL from `com.apple.metadata:kMDItemWhereFroms` on a local file.
#[cfg(target_os = "macos")]
pub fn read_where_froms(path: &Path) -> Result<Option<String>, String> {
    let Some(bytes) = xattr::get(path, XATTR_WHERE_FROMS)
        .map_err(|e| format!("Failed to read kMDItemWhereFroms xattr: {e}"))?
    else {
        return Ok(None);
    };
    let value: plist::Value = plist::from_bytes(&bytes)
        .or_else(|_| plist::Value::from_reader(Cursor::new(&bytes)))
        .map_err(|e| format!("Failed to parse WhereFroms plist: {e}"))?;

    if let Some(arr) = value.as_array() {
        for item in arr {
            if let Some(s) = item.as_string() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Ok(Some(trimmed.to_string()));
                }
            }
        }
    }
    Ok(None)
}

#[cfg(not(target_os = "macos"))]
pub fn read_where_froms(_path: &Path) -> Result<Option<String>, String> {
    Ok(None)
}

/// Reads `com.apple.metadata:kMDItemWhereFroms` from `file_path` and opens the URL
/// using the system default handler (`open` on macOS).
pub fn open_screenshot_source(file_path: &Path) -> Result<String, String> {
    let url = read_where_froms(file_path)?
        .ok_or_else(|| "No source URL ('Where from' metadata) found on this file.".to_string())?;
    open_url(&url)?;
    Ok(url)
}

/// Opens an `http(s)://` or `file://` URL safely with the OS default handler.
pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Empty URL.".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .spawn()
            .map_err(|e| format!("Failed to open source URL: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = trimmed;
        Err("Opening source URLs is only supported on macOS in this module.".to_string())
    }
}

/// Queries the currently frontmost macOS application via `NSWorkspace` and extracts
/// rich context (active tab URL + title for browsers, folder path for Finder, window title for Settings).
#[cfg(target_os = "macos")]
pub fn capture_active_source() -> SourceContext {
    use objc2_app_kit::NSWorkspace;

    let mut ctx = SourceContext::default();

    let (app_name, bundle_id) = {
        let ws = NSWorkspace::sharedWorkspace();
        match ws.frontmostApplication() {
            Some(app) => {
                let name = app.localizedName().map(|s| s.to_string());
                let bid = app.bundleIdentifier().map(|s| s.to_string());
                (name, bid)
            }
            None => (None, None),
        }
    };

    ctx.app_name = app_name.clone();
    ctx.bundle_id = bundle_id.clone();

    let bid_str = bundle_id.as_deref().unwrap_or("");
    let name_str = app_name.as_deref().unwrap_or("");

    // Skip querying ourselves if ClipMind is frontmost.
    if bid_str == "com.clipmind.app" {
        return ctx;
    }

    // Supported browsers: Chrome, Safari, Arc, Brave, Microsoft Edge
    let browser_script = match (bid_str, name_str) {
        ("com.google.Chrome", _) | (_, "Google Chrome") => Some(
            r#"tell application "Google Chrome" to if (count of windows) > 0 then (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
        ),
        ("com.apple.Safari", _) | (_, "Safari") => Some(
            r#"tell application "Safari" to if (count of windows) > 0 then (URL of front document) & linefeed & (name of front document)"#,
        ),
        ("company.thebrowser.Browser", _) | (_, "Arc") => Some(
            r#"tell application "Arc" to if (count of windows) > 0 then (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
        ),
        ("com.brave.Browser", _) | (_, "Brave Browser") => Some(
            r#"tell application "Brave Browser" to if (count of windows) > 0 then (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
        ),
        ("com.microsoft.edgemac", _) | (_, "Microsoft Edge") => Some(
            r#"tell application "Microsoft Edge" to if (count of windows) > 0 then (URL of active tab of front window) & linefeed & (title of active tab of front window)"#,
        ),
        _ => None,
    };

    if let Some(script) = browser_script {
        match run_osascript(script) {
            Ok(out) => {
                let mut lines = out.lines();
                let url = lines.next().map(str::trim).filter(|s| !s.is_empty());
                let title = lines.next().map(str::trim).filter(|s| !s.is_empty());
                if let Some(u) = url {
                    ctx.url = Some(u.to_string());
                }
                if let Some(t) = title {
                    ctx.title = Some(t.to_string());
                }
            }
            Err(err) => {
                if is_automation_permission_error(&err) {
                    ctx.permission_warning = Some(format!(
                        "Allow Automation permission for {} in System Settings → Privacy & Security → Automation to save browser source URLs.",
                        name_str
                    ));
                }
            }
        }
        return ctx;
    }

    // Finder: capture active folder path as a clickable `file://` URL and folder name as title.
    if bid_str == "com.apple.finder" || name_str == "Finder" {
        let finder_script = r#"tell application "Finder"
if (count of Finder windows) > 0 then
    set targetFolder to target of front Finder window as alias
    return POSIX path of targetFolder & linefeed & (name of front Finder window)
end if
end tell"#;
        match run_osascript(finder_script) {
            Ok(out) => {
                let mut lines = out.lines();
                if let Some(posix) = lines.next().map(str::trim).filter(|s| !s.is_empty()) {
                    ctx.url = Some(posix_path_to_file_url(posix));
                    let title = lines
                        .next()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(posix);
                    ctx.title = Some(format!("Finder: {title}"));
                }
            }
            Err(err) => {
                if is_automation_permission_error(&err) {
                    ctx.permission_warning = Some(
                        "Allow Automation permission for Finder in System Settings → Privacy & Security → Automation to capture folder paths."
                            .to_string(),
                    );
                }
            }
        }
        return ctx;
    }

    // System Settings: capture active window title (best-effort; falls back cleanly to app name).
    if bid_str == "com.apple.systempreferences" || name_str == "System Settings" {
        let settings_script = r#"tell application "System Settings"
if (count of windows) > 0 then return name of front window
end tell"#;
        if let Ok(out) = run_osascript(settings_script) {
            let title = out.trim();
            if !title.is_empty() {
                ctx.title = Some(format!("System Settings — {title}"));
            }
        }
        if ctx.title.is_none() {
            ctx.title = Some("System Settings".to_string());
        }
        return ctx;
    }

    ctx
}

#[cfg(not(target_os = "macos"))]
pub fn capture_active_source() -> SourceContext {
    SourceContext::default()
}

fn run_osascript(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("osascript");
    cmd.args(["-e", script]);
    let output = run_command_with_timeout(&mut cmd, None, Duration::from_secs(3))
        .map_err(|e| format!("Failed to invoke osascript: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn is_automation_permission_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("-1743")
        || lower.contains("not authorized to send apple events")
        || lower.contains("not permitted")
}

fn posix_path_to_file_url(path: &str) -> String {
    let mut encoded = String::from("file://");
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

fn is_candidate_image_file(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    // Skip hidden temporary files macOS writes before renaming the screenshot into place.
    if file_name.starts_with('.') {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
}

/// Starts a background FSEvents watcher on the user's configured screenshot folder.
/// Whenever a verified macOS screenshot (`kMDItemIsScreenCapture`) appears:
/// 1. Detects active app + browser URL / Finder folder / System Settings pane.
/// 2. Writes `com.apple.metadata:kMDItemWhereFroms` directly onto the screenshot file.
/// 3. Invokes `on_screenshot` so ClipMind indexes it in SQLite and runs Vision OCR.
pub fn spawn_screenshot_watcher<F>(on_screenshot: F) -> Option<PathBuf>
where
    F: Fn(CapturedFileScreenshot) + Send + 'static,
{
    let watch_dir = resolve_screenshot_dir()?;
    let watch_dir_clone = watch_dir.clone();

    std::thread::spawn(move || {
        let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
        let Ok(mut watcher) = recommended_watcher(tx) else {
            return;
        };
        if watcher
            .watch(&watch_dir_clone, RecursiveMode::NonRecursive)
            .is_err()
        {
            return;
        }

        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut last_seen_cleanup = Instant::now();

        for res in rx {
            let Ok(event) = res else {
                continue;
            };
            let is_new = matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
            );
            if !is_new {
                continue;
            }

            if last_seen_cleanup.elapsed() > Duration::from_secs(600) {
                seen.clear();
                last_seen_cleanup = Instant::now();
            }

            for path in event.paths {
                if !is_candidate_image_file(&path) || seen.contains(&path) {
                    continue;
                }

                // Wait briefly for macOS to finish flushing file bytes + kMDItemIsScreenCapture xattr.
                let mut verified = false;
                for _ in 0..8 {
                    if path.exists() && is_macos_screenshot(&path) {
                        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                            verified = true;
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                if !verified {
                    continue;
                }

                seen.insert(path.clone());
                let source = capture_active_source();

                if let Some(url) = source.url.as_deref() {
                    let _ = write_where_froms(&path, url);
                }

                on_screenshot(CapturedFileScreenshot {
                    file_path: path,
                    source,
                });
            }
        }
    });

    Some(watch_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_to_file_url_encodes_spaces() {
        assert_eq!(
            posix_path_to_file_url("/Users/dev/My Folder/file.png"),
            "file:///Users/dev/My%20Folder/file.png"
        );
    }

    #[test]
    fn candidate_filter_skips_hidden_temp_files() {
        assert!(!is_candidate_image_file(Path::new("/Users/dev/Desktop/.Screenshot 2026.png")));
        assert!(is_candidate_image_file(Path::new("/Users/dev/Desktop/Screenshot 2026.png")));
        assert!(is_candidate_image_file(Path::new("/Users/dev/Desktop/capture.jpg")));
        assert!(!is_candidate_image_file(Path::new("/Users/dev/Desktop/notes.txt")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn where_froms_binary_plist_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("clipmind-xattr-test-{}.png", std::process::id()));
        std::fs::write(&tmp, b"png").unwrap();

        let url = "https://github.com/Singhdevraaj/ClipMind";
        write_where_froms(&tmp, url).unwrap();
        let read_back = read_where_froms(&tmp).unwrap();
        assert_eq!(read_back.as_deref(), Some(url));

        let _ = std::fs::remove_file(tmp);
    }
}
