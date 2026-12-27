use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Ensures a directory exists (Windows `%APPDATA%` is already isolated per user account).
pub fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)
}

/// Fast, zero-copy Windows clipboard sequence counter.
/// Increments every time any application writes to the system clipboard.
#[cfg(target_os = "windows")]
pub fn pasteboard_change_count() -> isize {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    unsafe { GetClipboardSequenceNumber() as isize }
}

#[cfg(not(target_os = "windows"))]
pub fn pasteboard_change_count() -> isize {
    0
}

/// Placeholder for macOS native PNG fast path; on Windows `arboard::get_image()` handles PNG/DIB cleanly.
pub fn pasteboard_png_len() -> Option<usize> {
    None
}

pub fn read_pasteboard_png(_max_bytes: usize) -> Option<Vec<u8>> {
    None
}

#[cfg(target_os = "windows")]
fn find_clipmind_hwnd() -> windows_sys::Win32::Foundation::HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = "ClipMind\0".encode_utf16().collect();
    unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) }
}

/// Ensures ClipMind floats above fullscreen Windows apps and stays reachable on all virtual desktops.
#[cfg(target_os = "windows")]
pub fn configure_fullscreen_overlay() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    let hwnd = find_clipmind_hwnd();
    if !hwnd.is_null() {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn configure_fullscreen_overlay() {}

/// Brings ClipMind's window straight to the front, including over fullscreen apps.
#[cfg(target_os = "windows")]
pub fn bring_to_front_over_fullscreen() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE,
        SW_RESTORE, SW_SHOW,
    };
    let hwnd = find_clipmind_hwnd();
    if !hwnd.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn bring_to_front_over_fullscreen() {}

pub fn set_regular_policy() {}

#[cfg(target_os = "windows")]
pub fn is_app_active() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let hwnd = find_clipmind_hwnd();
    if hwnd.is_null() {
        return false;
    }
    unsafe { GetForegroundWindow() == hwnd }
}

#[cfg(not(target_os = "windows"))]
pub fn is_app_active() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn hide_app() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    let hwnd = find_clipmind_hwnd();
    if !hwnd.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn hide_app() {}

#[cfg(target_os = "windows")]
pub fn unhide_app() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOW};
    let hwnd = find_clipmind_hwnd();
    if !hwnd.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn unhide_app() {}

/// Opens a directory in Windows File Explorer.
pub fn reveal_folder(path: &Path) {
    let _ = Command::new("explorer.exe").arg(path).spawn();
}

#[cfg(target_os = "windows")]
const RUN_KEY_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(target_os = "windows")]
const RUN_VALUE_NAME: &str = "ClipMind";

#[cfg(target_os = "windows")]
pub fn is_launch_at_login_enabled() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    let subkey: Vec<u16> = format!("{RUN_KEY_PATH}\0").encode_utf16().collect();
    let value_name: Vec<u16> = format!("{RUN_VALUE_NAME}\0").encode_utf16().collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut data_len,
        );
        let _ = RegCloseKey(hkey);
        status == 0 && data_len > 0
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_launch_at_login_enabled() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    let subkey: Vec<u16> = format!("{RUN_KEY_PATH}\0").encode_utf16().collect();
    let value_name: Vec<u16> = format!("{RUN_VALUE_NAME}\0").encode_utf16().collect();
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        let open_status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if open_status != 0 {
            return Err(format!("Failed to open Windows Run registry key (code {open_status})"));
        }

        let result = if !enabled {
            let del = RegDeleteValueW(hkey, value_name.as_ptr());
            if del == 0 || del == 2 {
                // 0 = deleted, 2 = ERROR_FILE_NOT_FOUND (already removed)
                Ok(())
            } else {
                Err(format!("Failed to remove startup entry (code {del})"))
            }
        } else {
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    let _ = RegCloseKey(hkey);
                    return Err(format!("Failed to locate clipmind.exe: {e}"));
                }
            };
            let cmd: Vec<u16> = format!("\"{}\" --background\0", exe.to_string_lossy())
                .encode_utf16()
                .collect();
            let byte_len = (cmd.len() * std::mem::size_of::<u16>()) as u32;
            let set = RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                cmd.as_ptr().cast::<u8>(),
                byte_len,
            );
            if set == 0 {
                Ok(())
            } else {
                Err(format!("Failed to write startup entry (code {set})"))
            }
        };

        let _ = RegCloseKey(hkey);
        result
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_launch_at_login(_enabled: bool) -> Result<(), String> {
    Err("Windows Startup registry is only available on Windows".to_string())
}

/// Writes an ordered list of local file paths onto the Windows clipboard as `CF_HDROP`
/// so Explorer, WhatsApp, Slack, Teams, Discord, Mail, and browsers accept multi-file Ctrl+V paste.
#[cfg(target_os = "windows")]
pub fn write_file_urls_to_pasteboard(paths: &[PathBuf]) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows_sys::Win32::System::Ole::CF_HDROP;
    use windows_sys::Win32::UI::Shell::DROPFILES;

    if paths.is_empty() {
        return Err("No files selected to copy".to_string());
    }

    // Build UTF-16 double-null-terminated path list: "path1\0path2\0\0"
    let mut wide_paths: Vec<u16> = Vec::new();
    for path in paths {
        wide_paths.extend(path.to_string_lossy().encode_utf16());
        wide_paths.push(0);
    }
    wide_paths.push(0);

    let header_size = std::mem::size_of::<DROPFILES>();
    let data_bytes = wide_paths.len() * std::mem::size_of::<u16>();
    let total_size = header_size + data_bytes;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_size);
        if hmem.is_null() {
            return Err("Failed to allocate global memory for CF_HDROP".to_string());
        }

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err("Failed to lock global memory for CF_HDROP".to_string());
        }

        let header = ptr.cast::<DROPFILES>();
        (*header).pFiles = header_size as u32;
        (*header).fWide = 1; // UTF-16

        let dest = ptr.cast::<u8>().add(header_size).cast::<u16>();
        std::ptr::copy_nonoverlapping(wide_paths.as_ptr(), dest, wide_paths.len());
        let _ = GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            let _ = GlobalFree(hmem);
            return Err("Could not open Windows clipboard (another app may hold it)".to_string());
        }

        EmptyClipboard();
        let set_res = SetClipboardData(CF_HDROP as u32, hmem);
        CloseClipboard();

        if set_res.is_null() {
            let _ = GlobalFree(hmem);
            return Err("Windows clipboard rejected CF_HDROP bundle".to_string());
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn write_file_urls_to_pasteboard(_paths: &[PathBuf]) -> Result<(), String> {
    Err("CF_HDROP multi-file copy is only supported on Windows".to_string())
}

/// Loads the embedded ClipMind app icon (256x256 RGBA) for window, taskbar & Alt+Tab.
pub fn load_app_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    const ICON_PNG: &[u8] = include_bytes!("../assets/icon_256.png");
    let img = image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// Generates a crisp 32x32 RGBA clipboard icon for the Windows system tray.
pub fn build_tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size: u32 = 32;
    let mut buf = vec![0u8; (size * size * 4) as usize];

    let set_px = |buf: &mut [u8], x: u32, y: u32, r: u8, g: u8, b: u8, a: u8| {
        if x < size && y < size {
            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = a;
        }
    };

    // Rounded navy tile background so tray icon pops cleanly on both dark & light Windows taskbars
    for y in 2..30 {
        for x in 2..30 {
            let corner = (x <= 4 || x >= 27) && (y <= 4 || y >= 27);
            if corner && ((x == 2 || x == 29) && (y == 2 || y == 29)) {
                continue;
            }
            set_px(&mut buf, x, y, 30, 42, 74, 255);
        }
    }

    // Clipboard body outline
    for y in 8..27 {
        for x in 8..24 {
            let on_edge = x == 8 || x == 9 || x == 22 || x == 23 || y == 8 || y == 9 || y == 25 || y == 26;
            if on_edge && !(y <= 9 && (12..20).contains(&x)) {
                set_px(&mut buf, x, y, 238, 244, 255, 255);
            }
        }
    }

    // Blue top clip tab
    for y in 5..10 {
        for x in 12..20 {
            set_px(&mut buf, x, y, 79, 140, 255, 255);
        }
    }

    // 3 horizontal lines (last one emerald green)
    for x in 12..20 {
        set_px(&mut buf, x, 13, 225, 234, 252, 255);
        set_px(&mut buf, x, 14, 225, 234, 252, 200);
        set_px(&mut buf, x, 17, 225, 234, 252, 255);
        set_px(&mut buf, x, 18, 225, 234, 252, 200);
    }
    for x in 12..17 {
        set_px(&mut buf, x, 21, 52, 211, 153, 255);
        set_px(&mut buf, x, 22, 52, 211, 153, 210);
    }

    (buf, size, size)
}
