//! Deterministic, 100% offline natural-language query parser for ClipMind search.
//!
//! Converts common everyday search phrases into structured filters without calling any
//! external AI API. Falls back cleanly to plain FTS5 search whenever no intent matches.
//!
//! Examples:
//! - "Show images copied yesterday"       -> Images + Yesterday
//! - "Find code from VS Code"             -> Text (Code) + app="VS Code"
//! - "Find the screenshot containing MongoDB error" -> Images + query="MongoDB error"
//! - "Show pinned URLs from last week"    -> Pinned + Links + Last7Days
//! - "Find the email address copied last week" -> Email tag + Last7Days

use crate::models::{DateFilter, HistoryFilter};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedNlQuery {
    /// Cleaned keyword remainder to send to FTS5.
    pub keywords: String,
    /// Detected content-type tab filter (if explicitly requested).
    pub filter: Option<HistoryFilter>,
    /// Detected date window (Today / Yesterday / Last7Days / Last30Days).
    pub date: Option<DateFilter>,
    /// Detected source application name matched against known apps or common names.
    pub app: Option<String>,
    /// True when at least one structured filter was parsed from natural language.
    pub is_nl: bool,
    /// Human-readable summary chips explaining what ClipMind parsed.
    pub chips: Vec<String>,
}

const KNOWN_APPS: &[(&str, &str)] = &[
    ("google chrome", "Google Chrome"),
    ("chrome", "Google Chrome"),
    ("safari", "Safari"),
    ("arc", "Arc"),
    ("brave", "Brave Browser"),
    ("microsoft edge", "Microsoft Edge"),
    ("edge", "Microsoft Edge"),
    ("firefox", "Firefox"),
    ("vs code", "Visual Studio Code"),
    ("vscode", "Visual Studio Code"),
    ("visual studio code", "Visual Studio Code"),
    ("xcode", "Xcode"),
    ("terminal", "Terminal"),
    ("iterm2", "iTerm2"),
    ("iterm", "iTerm2"),
    ("warp", "Warp"),
    ("cursor", "Cursor"),
    ("slack", "Slack"),
    ("finder", "Finder"),
    ("notes", "Notes"),
    ("mail", "Mail"),
    ("figma", "Figma"),
    ("notion", "Notion"),
    ("antigravity", "Antigravity"),
    ("system settings", "System Settings"),
];

/// Parses a user's search input locally into structured filters + remaining FTS5 keywords.
///
/// `available_apps` lets the parser match custom apps present in the user's own history.
pub fn parse_query(raw: &str, available_apps: &[String]) -> ParsedNlQuery {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedNlQuery::default();
    }

    let mut working = format!(" {} ", trimmed.to_ascii_lowercase());
    // Strip trailing punctuation often typed in sentences.
    working = working.replace(['.', '?', '!', ','], " ");

    let mut out = ParsedNlQuery::default();

    // 1. Date phrases (check multi-word phrases before single words)
    for (phrase, date_filter) in [
        ("copied yesterday", DateFilter::Yesterday),
        ("from yesterday", DateFilter::Yesterday),
        ("yesterday", DateFilter::Yesterday),
        ("copied today", DateFilter::Today),
        ("from today", DateFilter::Today),
        ("today", DateFilter::Today),
        ("from last week", DateFilter::Last7Days),
        ("copied last week", DateFilter::Last7Days),
        ("last week", DateFilter::Last7Days),
        ("past 7 days", DateFilter::Last7Days),
        ("last 7 days", DateFilter::Last7Days),
        ("this week", DateFilter::Last7Days),
        ("from last month", DateFilter::Last30Days),
        ("copied last month", DateFilter::Last30Days),
        ("last month", DateFilter::Last30Days),
        ("past 30 days", DateFilter::Last30Days),
        ("last 30 days", DateFilter::Last30Days),
    ] {
        let needle = format!(" {phrase} ");
        if working.contains(&needle) {
            out.date = Some(date_filter);
            out.chips.push(date_filter.label().to_string());
            working = working.replacen(&needle, " ", 1);
            out.is_nl = true;
            break;
        }
    }

    // 2. Application extraction ("from <app>" / "in <app>")
    for app_name in available_apps {
        let app_l = app_name.trim().to_ascii_lowercase();
        if app_l.len() < 2 {
            continue;
        }
        for prep in ["from", "in"] {
            let needle = format!(" {prep} {app_l} ");
            if working.contains(&needle) {
                out.app = Some(app_name.clone());
                out.chips.push(format!("App: {app_name}"));
                working = working.replacen(&needle, " ", 1);
                out.is_nl = true;
                break;
            }
        }
        if out.app.is_some() {
            break;
        }
    }
    if out.app.is_none() {
        for &(alias, canonical) in KNOWN_APPS {
            for prep in ["from", "in"] {
                let needle = format!(" {prep} {alias} ");
                if working.contains(&needle) {
                    out.app = Some(canonical.to_string());
                    out.chips.push(format!("App: {canonical}"));
                    working = working.replacen(&needle, " ", 1);
                    out.is_nl = true;
                    break;
                }
            }
            if out.app.is_some() {
                break;
            }
        }
    }

    // 3. Explicit pinned modifier
    let pinned_requested = working.contains(" pinned ");
    if pinned_requested {
        working = working.replacen(" pinned ", " ", 1);
        out.is_nl = true;
        out.chips.push("Pinned".to_string());
    }

    // 4. Content-type keywords (only trigger NL mode when accompanied by an NL verb/modifier
    //    or explicit plural/content cue so plain single-word searches like "code" or "image"
    //    still behave naturally as keyword searches unless framed as a query!).
    let has_nl_frame = out.is_nl
        || ["show ", "find ", "get ", "list ", "search "]
            .iter()
            .any(|v| trimmed.to_ascii_lowercase().starts_with(v));

    if has_nl_frame {
        for (phrase, filter, chip, keep_keyword) in [
            ("screenshots", HistoryFilter::Images, "Images", None),
            ("screenshot", HistoryFilter::Images, "Images", None),
            ("images", HistoryFilter::Images, "Images", None),
            ("image", HistoryFilter::Images, "Images", None),
            ("photos", HistoryFilter::Images, "Images", None),
            ("urls", HistoryFilter::Links, "Links", None),
            ("url", HistoryFilter::Links, "Links", None),
            ("links", HistoryFilter::Links, "Links", None),
            ("link", HistoryFilter::Links, "Links", None),
            ("websites", HistoryFilter::Links, "Links", None),
            ("website", HistoryFilter::Links, "Links", None),
            ("files", HistoryFilter::Files, "Files", None),
            ("file", HistoryFilter::Files, "Files", None),
            ("text", HistoryFilter::Text, "Text", None),
            ("snippets", HistoryFilter::Text, "Text", None),
            ("email address", HistoryFilter::Text, "Email", Some("@")),
            ("emails", HistoryFilter::Text, "Email", Some("@")),
            ("email", HistoryFilter::Text, "Email", Some("@")),
            ("json", HistoryFilter::Text, "JSON", Some("{")),
            ("code", HistoryFilter::Text, "Code", None),
        ] {
            let needle = format!(" {phrase} ");
            if working.contains(&needle) {
                if !pinned_requested {
                    out.filter = Some(filter);
                } else {
                    out.filter = Some(HistoryFilter::Pinned);
                }
                out.chips.push(chip.to_string());
                working = working.replacen(&needle, " ", 1);
                out.is_nl = true;
                if let Some(kw) = keep_keyword {
                    working.push(' ');
                    working.push_str(kw);
                }
                break;
            }
        }
    }

    if pinned_requested && out.filter.is_none() {
        out.filter = Some(HistoryFilter::Pinned);
    }

    // Only strip filler verbs when NL actually detected a structured filter.
    if out.is_nl {
        for filler in [
            "show me", "find me", "show", "find", "list", "get", "the", "all", "my",
            "containing", "with", "that", "copied", "saved", "from", "was", "were", "about",
            "items", "item", "entries", "entry", "clips", "clip", "address",
        ] {
            let needle = format!(" {filler} ");
            while working.contains(&needle) {
                working = working.replacen(&needle, " ", 1);
            }
        }
    } else {
        // Pure fallback: preserve original query untouched!
        return ParsedNlQuery {
            keywords: trimmed.to_string(),
            ..Default::default()
        };
    }

    // Preserve original casing for remaining keywords when possible.
    let kept_lower: Vec<String> = working
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if kept_lower.is_empty() {
        out.keywords = String::new();
    } else {
        out.keywords = kept_lower.join(" ");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_nl_queries() {
        let apps = vec!["Visual Studio Code".to_string(), "Google Chrome".to_string()];

        let q1 = parse_query("Show images copied yesterday", &apps);
        assert!(q1.is_nl);
        assert_eq!(q1.filter, Some(HistoryFilter::Images));
        assert_eq!(q1.date, Some(DateFilter::Yesterday));
        assert_eq!(q1.keywords, "");

        let q2 = parse_query("Find code from VS Code", &apps);
        assert!(q2.is_nl);
        assert_eq!(q2.filter, Some(HistoryFilter::Text));
        assert_eq!(q2.app.as_deref(), Some("Visual Studio Code"));

        let q3 = parse_query("Find the screenshot containing MongoDB error", &apps);
        assert!(q3.is_nl);
        assert_eq!(q3.filter, Some(HistoryFilter::Images));
        assert_eq!(q3.keywords, "mongodb error");

        let q4 = parse_query("Show pinned URLs from last week", &apps);
        assert!(q4.is_nl);
        assert_eq!(q4.filter, Some(HistoryFilter::Pinned));
        assert_eq!(q4.date, Some(DateFilter::Last7Days));

        // Plain keyword search falls back cleanly untouched.
        let plain = parse_query("useEffect dependency", &apps);
        assert!(!plain.is_nl);
        assert_eq!(plain.keywords, "useEffect dependency");
    }
}
