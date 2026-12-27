use std::path::Path;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn clipmind_ocr_recognize_file(utf8_path: *const std::ffi::c_char) -> *mut std::ffi::c_char;
    fn clipmind_ocr_free(ptr: *mut std::ffi::c_char);
}

/// Runs native on-device OCR on a local image file.
/// - macOS: Apple Vision (`VNRecognizeTextRequest`, accurate level, 100% offline).
#[cfg(target_os = "macos")]
pub fn extract_text_from_image(path: &Path) -> Option<String> {
    use std::ffi::{CStr, CString};

    let path_str = path.to_str()?;
    let c_path = CString::new(path_str).ok()?;
    let raw = unsafe { clipmind_ocr_recognize_file(c_path.as_ptr()) };
    if raw.is_null() {
        return None;
    }
    let result = unsafe { CStr::from_ptr(raw) }
        .to_string_lossy()
        .trim()
        .to_string();
    unsafe { clipmind_ocr_free(raw) };

    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn extract_text_from_image(_path: &Path) -> Option<String> {
    None
}
