//! Offline screenshot category classification, exact duplicate detection,
//! and structured Markdown note generation (zero network calls).

use std::collections::HashMap;

use crate::classifier;
use crate::models::{ClipItem, ClipKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenshotCategory {
    Error,
    Code,
    Receipt,
    Diagram,
    Website,
    Document,
    Ui,
}

impl ScreenshotCategory {
    pub fn label(self) -> &'static str {
        match self {
            ScreenshotCategory::Error => "ERROR",
            ScreenshotCategory::Code => "CODE",
            ScreenshotCategory::Receipt => "RECEIPT",
            ScreenshotCategory::Diagram => "DIAGRAM",
            ScreenshotCategory::Website => "WEBSITE",
            ScreenshotCategory::Document => "DOCUMENT",
            ScreenshotCategory::Ui => "UI",
        }
    }
}

/// Classifies an image item locally using its existing Apple Vision OCR text and source metadata.
pub fn classify_screenshot(item: &ClipItem) -> Option<ScreenshotCategory> {
    if item.kind != ClipKind::Image {
        return None;
    }
    let ocr = item.ocr_text.as_deref().unwrap_or("");
    let ocr_l = ocr.to_ascii_lowercase();
    let app_l = item
        .source_app
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let url_l = item
        .source_url
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. Error messages / crashes / compiler output
    if [
        "error[",
        "error:",
        "exception",
        "traceback",
        "panic",
        "failed",
        "cannot find",
        "unresolved",
        "timeout",
        "connection refused",
        "segmentation fault",
        "syntaxerror",
        "typeerror",
        "404 not found",
        "500 internal",
        "permission denied",
    ]
    .iter()
    .any(|kw| ocr_l.contains(kw))
    {
        return Some(ScreenshotCategory::Error);
    }

    // 2. Receipts / invoices / orders
    let receipt_hits = [
        "receipt",
        "invoice",
        "subtotal",
        "total due",
        "grand total",
        "order #",
        "order id",
        "gst",
        "tax",
        "paid",
        "payment",
        "visa",
        "mastercard",
        "$",
        "₹",
        "€",
    ]
    .iter()
    .filter(|kw| ocr_l.contains(**kw))
    .count();
    if receipt_hits >= 2 {
        return Some(ScreenshotCategory::Receipt);
    }

    // 3. Code / terminal screenshots
    let code_hits = [
        "fn ", "pub fn", "const ", "let ", "import ", "export ", "def ", "class ", "struct ",
        "impl ", "return ", "async ", "await ", "SELECT ", "cargo ", "git ", "npm ",
    ]
    .iter()
    .filter(|kw| ocr.contains(**kw))
    .count();
    if code_hits >= 2
        || matches!(
            app_l.as_str(),
            "terminal" | "iterm2" | "warp" | "visual studio code" | "code" | "xcode" | "cursor"
        )
    {
        return Some(ScreenshotCategory::Code);
    }

    // 4. Diagrams / charts / architecture flows
    if [
        "architecture",
        "flowchart",
        "sequence",
        "pipeline",
        "diagram",
        "microservice",
        "database",
        "workflow",
    ]
    .iter()
    .filter(|kw| ocr_l.contains(**kw))
    .count()
        >= 2
        || app_l.contains("excalidraw")
        || app_l.contains("miro")
        || app_l.contains("mermaid")
    {
        return Some(ScreenshotCategory::Diagram);
    }

    // 5. Website screenshots (browser URL captured)
    if url_l.starts_with("http://")
        || url_l.starts_with("https://")
        || ["chrome", "safari", "arc", "brave", "firefox", "edge"]
            .iter()
            .any(|b| app_l.contains(b))
    {
        return Some(ScreenshotCategory::Website);
    }

    // 6. Document screenshots (long dense OCR text or doc apps)
    let word_count = ocr.split_whitespace().count();
    if word_count >= 45
        || ["preview", "pages", "word", "acrobat", "pdf", "notion"]
            .iter()
            .any(|d| app_l.contains(d))
    {
        return Some(ScreenshotCategory::Document);
    }

    Some(ScreenshotCategory::Ui)
}

/// Returns true when extracted OCR text appears to contain an API key, token, or credential.
pub fn ocr_contains_secret(item: &ClipItem) -> bool {
    item.ocr_text
        .as_deref()
        .is_some_and(|ocr| classifier::classify_text(ocr).secret.is_some())
}

/// Groups exact duplicate screenshots sharing the same SHA-256 `content_hash` (groups of ≥ 2 items).
pub fn find_duplicate_screenshot_groups(items: &[ClipItem]) -> Vec<Vec<ClipItem>> {
    let mut by_hash: HashMap<&str, Vec<ClipItem>> = HashMap::new();
    for item in items {
        if item.kind == ClipKind::Image {
            by_hash
                .entry(item.content_hash.as_str())
                .or_default()
                .push(item.clone());
        }
    }
    let mut groups: Vec<Vec<ClipItem>> = by_hash
        .into_values()
        .filter(|g| g.len() >= 2)
        .collect();
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| b[0].id.cmp(&a[0].id)));
    groups
}

/// Generates a clean Markdown note from one or more selected clipboard items,
/// preserving original URLs, source apps, capture dates, and screenshot references.
/// Redacts detected secrets by default unless `include_secrets` is explicitly `true`.
pub fn build_note_markdown(
    title: &str,
    items: &[ClipItem],
    user_notes: &str,
    include_secrets: bool,
) -> String {
    let heading = if title.trim().is_empty() {
        "ClipMind Note"
    } else {
        title.trim()
    };
    let mut out = format!("# {heading}\n\n");
    if !user_notes.trim().is_empty() {
        out.push_str(user_notes.trim());
        out.push_str("\n\n---\n\n");
    }

    for (idx, item) in items.iter().enumerate() {
        let num = idx + 1;
        let app = item.source_app.as_deref().unwrap_or("Unknown app");
        out.push_str(&format!(
            "## {num}. {} — {} ({app})\n\n",
            match item.kind {
                ClipKind::Text => "Text",
                ClipKind::Image => "Screenshot",
            },
            item.formatted_time()
        ));
        if let Some(t) = item.source_title.as_deref() {
            out.push_str(&format!("- **Page Title:** {t}\n"));
        }
        if let Some(url) = item.source_url.as_deref() {
            out.push_str(&format!("- **Source URL:** {url}\n"));
        }
        if let Some(fp) = item.source_file_path.as_deref() {
            out.push_str(&format!("- **File:** `{fp}`\n"));
        }
        match item.kind {
            ClipKind::Text => {
                let raw = item.text_content.as_deref().unwrap_or("");
                if !raw.is_empty() {
                    let text = if include_secrets {
                        raw.to_string()
                    } else {
                        classifier::redact_if_secret(raw).unwrap_or_else(|| raw.to_string())
                    };
                    out.push_str(&format!("\n{text}\n\n"));
                }
            }
            ClipKind::Image => {
                let dims = match (item.image_width, item.image_height) {
                    (Some(w), Some(h)) => format!("{w} × {h} px"),
                    _ => "unknown dimensions".to_string(),
                };
                out.push_str(&format!("- **Image Ref:** `{}.png` ({dims})\n", item.content_hash));
                if let Some(ocr) = item.ocr_text.as_deref().filter(|s| !s.trim().is_empty()) {
                    let ocr_body = if include_secrets {
                        ocr.to_string()
                    } else {
                        classifier::redact_if_secret(ocr).unwrap_or_else(|| ocr.to_string())
                    };
                    out.push_str(&format!("\n> OCR Text:\n> {}\n\n", ocr_body.replace('\n', "\n> ")));
                } else {
                    out.push('\n');
                }
            }
        }
        out.push_str("---\n\n");
    }
    out
}

/// Converts a Markdown note into a clean plain-text export.
pub fn markdown_to_plain_text(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("### ") {
                rest
            } else if let Some(rest) = trimmed.strip_prefix("## ") {
                rest
            } else if let Some(rest) = trimmed.strip_prefix("# ") {
                rest
            } else if let Some(rest) = trimmed.strip_prefix("> ") {
                rest
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_shot(id: i64, hash: &str, ocr: &str, app: &str, url: Option<&str>) -> ClipItem {
        ClipItem {
            id,
            kind: ClipKind::Image,
            text_content: None,
            ocr_text: Some(ocr.to_string()),
            source_app: Some(app.to_string()),
            source_url: url.map(str::to_string),
            source_title: None,
            source_file_path: None,
            content_hash: hash.to_string(),
            image_width: Some(1280),
            image_height: Some(720),
            byte_size: 4096,
            created_at: 1700000000 + id,
            pinned: false,
        }
    }

    #[test]
    fn classifies_error_receipt_code_and_website_screenshots() {
        let err = mk_shot(1, "h1", "Error: connection refused to MongoDB", "Terminal", None);
        assert_eq!(classify_screenshot(&err), Some(ScreenshotCategory::Error));

        let rec = mk_shot(2, "h2", "Tax Invoice Subtotal $45.00 Total Due $50.00 Paid", "Preview", None);
        assert_eq!(classify_screenshot(&rec), Some(ScreenshotCategory::Receipt));

        let code = mk_shot(3, "h3", "pub fn main() { let x = 1; return x; }", "Visual Studio Code", None);
        assert_eq!(classify_screenshot(&code), Some(ScreenshotCategory::Code));

        let web = mk_shot(4, "h4", "Welcome to our homepage", "Google Chrome", Some("https://rust-lang.org"));
        assert_eq!(classify_screenshot(&web), Some(ScreenshotCategory::Website));
    }

    #[test]
    fn detects_exact_duplicate_screenshots() {
        let a = mk_shot(1, "dup_hash", "hi", "Preview", None);
        let b = mk_shot(2, "dup_hash", "hi", "Preview", None);
        let c = mk_shot(3, "unique_hash", "yo", "Preview", None);
        let groups = find_duplicate_screenshot_groups(&[a, b, c]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
    }

    #[test]
    fn generates_markdown_and_plain_text_note() {
        let shot = mk_shot(1, "abc", "Stack trace line 1", "Terminal", Some("https://example.com"));
        let md = build_note_markdown("Bug Notes", &[shot], "Look into this tomorrow.", false);
        assert!(md.contains("# Bug Notes"));
        assert!(md.contains("https://example.com"));
        assert!(md.contains("abc.png"));
        assert!(md.contains("Stack trace line 1"));
        let txt = markdown_to_plain_text(&md);
        assert!(!txt.starts_with("# "));
        assert!(txt.contains("Bug Notes"));

        let secret = "sk-proj-1234567890abcdefghijklmnop";
        let secret_item = ClipItem {
            id: 2,
            kind: ClipKind::Text,
            text_content: Some(secret.to_string()),
            ocr_text: None,
            source_app: None,
            source_url: None,
            source_title: None,
            source_file_path: None,
            content_hash: "sec".to_string(),
            image_width: None,
            image_height: None,
            byte_size: secret.len(),
            created_at: 1700000000,
            pinned: false,
        };
        let redacted = build_note_markdown("Keys", &[secret_item.clone()], "", false);
        assert!(!redacted.contains(secret));
        assert!(redacted.contains("[REDACTED API KEY]"));
        let included = build_note_markdown("Keys", &[secret_item], "", true);
        assert!(included.contains(secret));
    }
}
