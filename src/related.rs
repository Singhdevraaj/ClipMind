//! Pure-Rust local intelligence for suggesting collections and grouping related clipboard items.
//!
//! Privacy & safety guarantees:
//! - 100% offline deterministic heuristics (no network calls, no model downloads).
//! - Never modifies, merges, or deletes original clipboard entries.
//! - Never assumes items are related solely because they were copied close together in time.

use std::collections::{HashMap, HashSet};

use crate::classifier::{self, AutoTag};
use crate::models::{ClipItem, ClipKind, Collection};

/// A suggested mapping between an existing item and a recommended collection name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSuggestion {
    pub item_id: i64,
    pub collection_name: String,
    pub reason: String,
}

/// A suggested cluster of potentially related clipboard entries (never merges originals).
#[derive(Debug, Clone)]
pub struct RelatedCluster {
    pub title: String,
    pub reason: String,
    pub item_ids: Vec<i64>,
    pub score: u32,
}

/// Suggests an appropriate collection name for a clipboard item based on its content
/// classification and source metadata. Returns `None` when there is no strong signal.
pub fn suggest_collection_name(item: &ClipItem) -> Option<(&'static str, &'static str)> {
    let app_lower = item
        .source_app
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let url_lower = item
        .source_url
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let title_lower = item
        .source_title
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = item.text_content.as_deref().unwrap_or("");
    let ocr = item.ocr_text.as_deref().unwrap_or("");

    // Strong development signals
    if matches!(
        app_lower.as_str(),
        "code" | "visual studio code" | "xcode" | "cursor" | "terminal" | "iterm2" | "warp"
            | "zed" | "intellij idea" | "pycharm" | "webstorm" | "antigravity"
    ) || url_lower.contains("github.com")
        || url_lower.contains("stackoverflow.com")
        || url_lower.contains("docs.rs")
        || url_lower.contains("crates.io")
        || url_lower.contains("developer.apple.com")
    {
        return Some(("Development", "From developer tool or technical docs"));
    }

    if item.kind == ClipKind::Text {
        let cls = classifier::classify_text(text);
        if matches!(cls.tag, Some(AutoTag::Code | AutoTag::Json)) {
            return Some(("Development", "Detected code or JSON snippet"));
        }
        if cls.secret.is_some() {
            return Some(("Important", "Detected sensitive key or credential"));
        }
        if cls.tag == Some(AutoTag::Email) {
            return Some(("Work", "Detected email address"));
        }
    }

    // Shopping signals
    let combined_meta = format!("{url_lower} {title_lower}");
    if [
        "amazon.", "flipkart.", "ebay.", "etsy.", "shopify", "cart", "checkout", "order #",
        "price", "wishlist",
    ]
    .iter()
    .any(|kw| combined_meta.contains(kw))
    {
        return Some(("Shopping", "Matched shopping site or order context"));
    }

    // Research signals
    if [
        "wikipedia.org",
        "arxiv.org",
        "medium.com",
        "scholar.google",
        "docs.",
        "notion.so",
        "research",
        "paper",
        "guide",
        "tutorial",
    ]
    .iter()
    .any(|kw| combined_meta.contains(kw))
    {
        return Some(("Research", "From documentation, article, or research source"));
    }

    // Work / communication signals
    if [
        "slack", "mail", "outlook", "gmail", "teams", "zoom", "calendar", "jira", "linear",
        "figma", "notion",
    ]
    .iter()
    .any(|kw| app_lower.contains(kw) || url_lower.contains(kw))
    {
        return Some(("Work", "From workplace or collaboration app"));
    }

    // OCR-based dev/error detection for screenshots
    if item.kind == ClipKind::Image && !ocr.trim().is_empty() {
        let ocr_l = ocr.to_ascii_lowercase();
        if [
            "error",
            "exception",
            "traceback",
            "panic",
            "mongodb",
            "sqlite",
            "cargo ",
            "npm ",
            "func ",
            "const ",
            "import ",
        ]
        .iter()
        .any(|kw| ocr_l.contains(kw))
        {
            return Some(("Development", "Screenshot OCR contains code or error text"));
        }
    }

    if item.pinned {
        return Some(("Important", "Pinned item"));
    }

    None
}

/// Computes actionable collection suggestions for items not already assigned to that collection
/// and not explicitly dismissed by the user.
pub fn compute_collection_suggestions(
    items: &[ClipItem],
    collections: &[Collection],
    memberships: &HashMap<i64, HashSet<i64>>,
    dismissed: &HashSet<(i64, String)>,
    limit: usize,
) -> Vec<CollectionSuggestion> {
    let col_by_lower: HashMap<String, i64> = collections
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c.id))
        .collect();

    let mut out = Vec::new();
    for item in items {
        let Some((suggested_name, reason)) = suggest_collection_name(item) else {
            continue;
        };
        let key_name = suggested_name.to_ascii_lowercase();
        if dismissed.contains(&(item.id, key_name.clone())) {
            continue;
        }
        if let Some(&col_id) = col_by_lower.get(&key_name) {
            if memberships
                .get(&col_id)
                .is_some_and(|set| set.contains(&item.id))
            {
                continue;
            }
        }
        out.push(CollectionSuggestion {
            item_id: item.id,
            collection_name: suggested_name.to_string(),
            reason: reason.to_string(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Finds a pairwise relatedness score and human-readable reason between two distinct items.
///
/// Explicitly requires **semantic or metadata evidence** (matching URL, domain + title overlap,
/// shared OCR/text terms, or matching content classification inside the same source context).
/// Timestamp proximity alone NEVER produces a positive score.
pub fn relatedness_score(a: &ClipItem, b: &ClipItem) -> Option<(u32, String)> {
    if a.id == b.id {
        return None;
    }

    let mut score: u32 = 0;
    let mut reasons: Vec<&'static str> = Vec::new();

    // 1. Exact URL match (highest confidence)
    if let (Some(ua), Some(ub)) = (normalized_url(a), normalized_url(b)) {
        if ua == ub {
            score += 6;
            reasons.push("same URL");
        } else if extract_domain(&ua).is_some() && extract_domain(&ua) == extract_domain(&ub) {
            score += 3;
            reasons.push("same website");
        }
    }

    // 2. Link domain matches source domain (e.g. copied URL + screenshot of that site)
    if score == 0 {
        if let (Some(da), Some(db)) = (a.link_domain(), b.link_domain()) {
            if da.eq_ignore_ascii_case(&db) {
                score += 4;
                reasons.push("same domain");
            }
        }
    }

    // 3. Browser page title overlap
    let title_tokens_a = significant_tokens(a.source_title.as_deref().unwrap_or(""));
    let title_tokens_b = significant_tokens(b.source_title.as_deref().unwrap_or(""));
    let shared_title = overlap_count(&title_tokens_a, &title_tokens_b);
    if shared_title >= 2 {
        score += 4;
        reasons.push("matching page title");
    }

    // 4. Content / OCR keyword similarity (ignore tiny generic words)
    let content_tokens_a = item_content_tokens(a);
    let content_tokens_b = item_content_tokens(b);
    let shared_content = overlap_count(&content_tokens_a, &content_tokens_b);
    let min_len = content_tokens_a.len().min(content_tokens_b.len());
    if min_len >= 2 && shared_content >= 2 {
        let ratio = shared_content as f32 / min_len as f32;
        if shared_content >= 4 || ratio >= 0.35 {
            score += 4;
            reasons.push("similar text/OCR");
        } else if shared_content >= 3 {
            score += 2;
            reasons.push("shared keywords");
        }
    }

    // 5. Same source app + same classification acts only as a reinforcing signal (never alone!)
    if score > 0 {
        if let (Some(app_a), Some(app_b)) = (a.source_app.as_deref(), b.source_app.as_deref()) {
            if !app_a.is_empty() && app_a.eq_ignore_ascii_case(app_b) {
                score += 1;
            }
        }
        if a.kind == ClipKind::Text && b.kind == ClipKind::Text {
            let ca = classifier::classify_text(a.text_content.as_deref().unwrap_or(""));
            let cb = classifier::classify_text(b.text_content.as_deref().unwrap_or(""));
            if ca.tag.is_some() && ca.tag == cb.tag {
                score += 1;
            }
        }
    }

    // Require strong semantic/metadata evidence (≥ 4) so accidental proximity never triggers.
    if score >= 4 {
        let reason = if reasons.is_empty() {
            "related metadata".to_string()
        } else {
            reasons.join(" • ")
        };
        Some((score, reason))
    } else {
        None
    }
}

/// Discovers candidate groups of related items among recent history (excluding already grouped
/// exact pairs when desired). Uses connected components bounded to compact, useful sizes.
pub fn find_related_clusters(items: &[ClipItem], max_clusters: usize) -> Vec<RelatedCluster> {
    let sample_len = items.len().min(120);
    let slice = &items[..sample_len];
    let mut adj: HashMap<usize, Vec<(usize, u32, String)>> = HashMap::new();

    for i in 0..slice.len() {
        for j in (i + 1)..slice.len() {
            if let Some((score, reason)) = relatedness_score(&slice[i], &slice[j]) {
                adj.entry(i).or_default().push((j, score, reason.clone()));
                adj.entry(j).or_default().push((i, score, reason));
            }
        }
    }

    let mut visited = HashSet::new();
    let mut clusters = Vec::new();

    for start in 0..slice.len() {
        if visited.contains(&start) || !adj.contains_key(&start) {
            continue;
        }
        let mut stack = vec![start];
        let mut component = Vec::new();
        let mut best_score = 0u32;
        let mut best_reason = String::new();

        while let Some(node) = stack.pop() {
            if !visited.insert(node) {
                continue;
            }
            component.push(node);
            if let Some(neighbors) = adj.get(&node) {
                for &(next, score, ref reason) in neighbors {
                    if score > best_score {
                        best_score = score;
                        best_reason = reason.clone();
                    }
                    if !visited.contains(&next) && component.len() < 12 {
                        stack.push(next);
                    }
                }
            }
        }

        if component.len() >= 2 {
            component.sort_unstable();
            let item_ids: Vec<i64> = component.iter().map(|&idx| slice[idx].id).collect();
            let title = derive_cluster_title(component.iter().map(|&idx| &slice[idx]));
            clusters.push(RelatedCluster {
                title,
                reason: best_reason,
                item_ids,
                score: best_score,
            });
        }
    }

    clusters.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| b.item_ids.len().cmp(&a.item_ids.len())));
    clusters.truncate(max_clusters);
    clusters
}

fn derive_cluster_title<'a>(items: impl Iterator<Item = &'a ClipItem>) -> String {
    let mut fallback: Option<String> = None;
    for item in items {
        if let Some(t) = item.source_title.as_deref() {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(44).collect();
            }
        }
        if fallback.is_none() {
            if let Some(domain) = item.link_domain() {
                fallback = Some(domain);
            } else if let Some(app) = item.source_app.as_deref() {
                fallback = Some(format!("{app} group"));
            }
        }
    }
    fallback.unwrap_or_else(|| "Related items".to_string())
}

fn normalized_url(item: &ClipItem) -> Option<String> {
    let raw = item
        .source_url
        .as_deref()
        .or_else(|| {
            let txt = item.text_content.as_deref()?.trim();
            (txt.starts_with("http://") || txt.starts_with("https://")).then_some(txt)
        })?;
    let trimmed = raw.trim().trim_end_matches('/');
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_fragment.split('?').next().unwrap_or(without_fragment);
    (!without_query.is_empty()).then(|| without_query.to_ascii_lowercase())
}

fn extract_domain(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches("www.");
    (!host.is_empty()).then(|| host.to_string())
}

fn item_content_tokens(item: &ClipItem) -> HashSet<String> {
    let mut tokens = HashSet::new();
    if let Some(t) = item.text_content.as_deref() {
        tokens.extend(significant_tokens(t));
    }
    if let Some(o) = item.ocr_text.as_deref() {
        tokens.extend(significant_tokens(o));
    }
    if let Some(t) = item.source_title.as_deref() {
        tokens.extend(significant_tokens(t));
    }
    tokens
}

fn significant_tokens(text: &str) -> HashSet<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "your", "have", "will", "into",
        "http", "https", "www", "com", "org", "net", "html", "page", "copy", "text", "image",
        "screenshot", "true", "false", "null", "none", "self", "return", "const", "let", "var",
    ];
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|w| w.to_ascii_lowercase())
        .filter(|w| w.len() >= 4 && !STOP.contains(&w.as_str()))
        .take(64)
        .collect()
}

fn overlap_count(a: &HashSet<String>, b: &HashSet<String>) -> usize {
    if a.len() <= b.len() {
        a.iter().filter(|k| b.contains(*k)).count()
    } else {
        b.iter().filter(|k| a.contains(*k)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_text(id: i64, text: &str, app: Option<&str>, url: Option<&str>, title: Option<&str>, ts: i64) -> ClipItem {
        ClipItem {
            id,
            kind: ClipKind::Text,
            text_content: Some(text.to_string()),
            ocr_text: None,
            source_app: app.map(str::to_string),
            source_url: url.map(str::to_string),
            source_title: title.map(str::to_string),
            source_file_path: None,
            content_hash: format!("h{id}"),
            image_width: None,
            image_height: None,
            byte_size: text.len(),
            created_at: ts,
            pinned: false,
        }
    }

    fn mk_img(id: i64, ocr: &str, app: Option<&str>, url: Option<&str>, title: Option<&str>, ts: i64) -> ClipItem {
        ClipItem {
            id,
            kind: ClipKind::Image,
            text_content: None,
            ocr_text: Some(ocr.to_string()),
            source_app: app.map(str::to_string),
            source_url: url.map(str::to_string),
            source_title: title.map(str::to_string),
            source_file_path: None,
            content_hash: format!("img{id}"),
            image_width: Some(800),
            image_height: Some(600),
            byte_size: 1024,
            created_at: ts,
            pinned: false,
        }
    }

    #[test]
    fn does_not_group_unrelated_items_copied_close_together() {
        let a = mk_text(1, "buy organic apples and milk", Some("Notes"), None, None, 1000);
        let b = mk_text(2, "meeting agenda quarterly budget", Some("Slack"), None, None, 1002);
        assert!(relatedness_score(&a, &b).is_none());
        assert!(find_related_clusters(&[a, b], 5).is_empty());
    }

    #[test]
    fn groups_url_text_and_screenshot_from_same_context() {
        let url_item = mk_text(
            1,
            "https://docs.mongodb.com/drivers/node/connection-error",
            Some("Google Chrome"),
            Some("https://docs.mongodb.com/drivers/node/connection-error"),
            Some("MongoDB Connection Error Guide"),
            1000,
        );
        let note_item = mk_text(
            2,
            "Troubleshooting MongoDB connection timeout error in production cluster",
            Some("Google Chrome"),
            Some("https://docs.mongodb.com/drivers/node/connection-error"),
            Some("MongoDB Connection Error Guide"),
            1040,
        );
        let shot_item = mk_img(
            3,
            "MongoServerSelectionError connection timeout mongodb cluster",
            Some("Google Chrome"),
            Some("https://docs.mongodb.com/drivers/node/connection-error"),
            Some("MongoDB Connection Error Guide"),
            5000,
        );

        let clusters = find_related_clusters(&[url_item, note_item, shot_item], 5);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].item_ids, vec![1, 2, 3]);
    }

    #[test]
    fn suggests_expected_collections() {
        let code = mk_text(1, "fn main() { println!(\"hi\"); }", Some("VS Code"), None, None, 1);
        assert_eq!(suggest_collection_name(&code).unwrap().0, "Development");

        let shop = mk_text(2, "Wireless mouse", Some("Safari"), Some("https://www.amazon.in/dp/B0123"), Some("Amazon Cart"), 2);
        assert_eq!(suggest_collection_name(&shop).unwrap().0, "Shopping");

        let email = mk_text(3, "alice@company.com", Some("Notes"), None, None, 3);
        assert_eq!(suggest_collection_name(&email).unwrap().0, "Work");
    }
}
