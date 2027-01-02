//! Fast, zero-dependency, 100% local content classifier for auto-tags and secret detection.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoTag {
    Url,
    Email,
    Json,
    Color,
    Code,
}

impl AutoTag {
    pub fn label(self) -> &'static str {
        match self {
            AutoTag::Url => "URL",
            AutoTag::Email => "EMAIL",
            AutoTag::Json => "JSON",
            AutoTag::Color => "COLOR",
            AutoTag::Code => "CODE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    ApiKey,
    PrivateKey,
    Token,
    Credential,
}

impl SecretKind {
    pub fn label(self) -> &'static str {
        match self {
            SecretKind::ApiKey => "API KEY",
            SecretKind::PrivateKey => "PRIVATE KEY",
            SecretKind::Token => "SECRET TOKEN",
            SecretKind::Credential => "CREDENTIAL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextClassification {
    pub tag: Option<AutoTag>,
    pub secret: Option<SecretKind>,
    /// Parsed RGB swatch when `tag == Some(AutoTag::Color)` (hex `#RGB`/`#RRGGBB`/`#RRGGBBAA`).
    pub color_rgb: Option<[u8; 3]>,
}

/// Classifies text locally in microseconds without regex overhead or network calls.
pub fn classify_text(text: &str) -> TextClassification {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return TextClassification {
            tag: None,
            secret: None,
            color_rgb: None,
        };
    }

    let secret = detect_secret(trimmed);
    let color_rgb = parse_hex_color(trimmed);
    let tag = if color_rgb.is_some() {
        Some(AutoTag::Color)
    } else if is_single_url(trimmed) {
        Some(AutoTag::Url)
    } else if is_single_email(trimmed) {
        Some(AutoTag::Email)
    } else if looks_like_json(trimmed) {
        Some(AutoTag::Json)
    } else if looks_like_code(trimmed) {
        Some(AutoTag::Code)
    } else {
        None
    };

    TextClassification {
        tag,
        secret,
        color_rgb,
    }
}

/// Produces a safe masked preview so secrets aren't exposed over someone's shoulder.
pub fn mask_secret(text: &str) -> String {
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_string();
    }
    let prefix: String = chars.iter().take(6).collect();
    let suffix: String = chars.iter().rev().take(3).copied().collect::<Vec<_>>().into_iter().rev().collect();
    let hidden_count = chars.len().saturating_sub(9).clamp(6, 18);
    let dots: String = std::iter::repeat_n('•', hidden_count).collect();
    format!("{prefix}{dots}{suffix}")
}

/// Replaces content with a safe placeholder when a secret is detected,
/// returning `None` if no secret was found.
pub fn redact_if_secret(text: &str) -> Option<String> {
    classify_text(text)
        .secret
        .map(|kind| format!("[REDACTED {}]", kind.label()))
}

const MAX_SECRET_SCAN_BYTES: usize = 32 * 1024;
const MAX_CODE_SCAN_BYTES: usize = 16 * 1024;
const MAX_JSON_SCAN_BYTES: usize = 4 * 1024;

fn prefix_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn detect_secret(text: &str) -> Option<SecretKind> {
    let scan = prefix_at_char_boundary(text, MAX_SECRET_SCAN_BYTES);

    // Private PEM keys
    if scan.contains("-----BEGIN ") && scan.contains("PRIVATE KEY-----") {
        return Some(SecretKind::PrivateKey);
    }

    // Well-known API key prefixes (checked token-by-token so copied env snippets also match)
    for token in scan.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | ',' | ';' | ')' | '(')) {
        if token.len() >= 20 {
            if token.starts_with("sk-proj-")
                || token.starts_with("sk-ant-")
                || token.starts_with("sk-") && is_mostly_key_chars(&token[3..])
                || token.starts_with("AIza") && token.len() >= 35
                || token.starts_with("ghp_") && token.len() >= 36
                || token.starts_with("gho_") && token.len() >= 36
                || token.starts_with("ghu_") && token.len() >= 36
                || token.starts_with("ghs_") && token.len() >= 36
                || token.starts_with("github_pat_") && token.len() >= 40
                || token.starts_with("AKIA") && token.len() == 20 && token[4..].bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                || token.starts_with("xoxb-")
                || token.starts_with("xoxp-")
                || token.starts_with("xoxa-")
                || token.starts_with("hf_") && token.len() >= 30
                || token.starts_with("gsk_") && token.len() >= 30
                || token.starts_with("rk_live_")
                || token.starts_with("sk_live_")
            {
                return Some(SecretKind::ApiKey);
            }
        }

        // JWT token: three base64url segments starting with "eyJ"
        if token.starts_with("eyJ") && token.len() >= 40 {
            let mut parts = token.split('.');
            if let (Some(h), Some(p), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) {
                if h.len() >= 10 && p.len() >= 10 && s.len() >= 10 {
                    return Some(SecretKind::Token);
                }
            }
        }

        // Connection string with embedded password: scheme://user:password@host
        if let Some(scheme_end) = token.find("://") {
            let rest = &token[scheme_end + 3..];
            if let Some(at_pos) = rest.find('@') {
                let auth = &rest[..at_pos];
                if let Some(colon) = auth.find(':') {
                    let user = &auth[..colon];
                    let pass = &auth[colon + 1..];
                    if !user.is_empty() && !pass.is_empty() && !user.contains('/') {
                        return Some(SecretKind::Credential);
                    }
                }
            }
        }
    }

    // Key=value credential assignment lines (lowercase per short line, never cloning the whole string)
    for raw_line in scan.lines().take(20) {
        let l = prefix_at_char_boundary(raw_line.trim(), 512).to_ascii_lowercase();
        for key in ["api_key=", "apikey=", "secret_key=", "access_token=", "auth_token=", "password=", "db_password="] {
            if let Some(pos) = l.find(key) {
                let val = l[pos + key.len()..].trim().trim_matches(|c| c == '"' || c == '\'');
                if val.len() >= 8 && !matches!(val, "your_key" | "changeme" | "password" | "placeholder" | "xxxxxxxx") {
                    return Some(SecretKind::Credential);
                }
            }
        }
    }

    None
}

fn is_mostly_key_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_single_url(text: &str) -> bool {
    if text.contains(char::is_whitespace) || text.len() < 8 {
        return false;
    }
    if text.starts_with("https://") || text.starts_with("http://") {
        let host = text.split("://").nth(1).unwrap_or("");
        return host.contains('.') && !host.starts_with('.');
    }
    false
}

fn is_single_email(text: &str) -> bool {
    if text.contains(char::is_whitespace) || text.len() < 5 || text.len() > 254 {
        return false;
    }
    let mut parts = text.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain.len() >= 4
}

fn parse_hex_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some([r, g, b])
        }
        6 | 8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b])
        }
        _ => None,
    }
}

fn looks_like_json(text: &str) -> bool {
    if text.len() < 2 {
        return false;
    }
    let starts_obj = text.starts_with('{') && text.ends_with('}');
    let starts_arr = text.starts_with('[') && text.ends_with(']');
    if !(starts_obj || starts_arr) {
        return false;
    }
    let sample = prefix_at_char_boundary(text, MAX_JSON_SCAN_BYTES);
    // Lightweight structure sanity check: quotes + colon (for object) or comma/quotes (for array).
    if starts_obj {
        sample.contains('"') && sample.contains(':')
    } else {
        sample.contains('"')
            || sample.contains('{')
            || sample
                .bytes()
                .skip(1)
                .take(sample.len().saturating_sub(2))
                .all(|b| b.is_ascii_digit() || b.is_ascii_whitespace() || matches!(b, b',' | b'.' | b'-'))
    }
}

fn looks_like_code(text: &str) -> bool {
    let sample = prefix_at_char_boundary(text, MAX_CODE_SCAN_BYTES);
    let has_multiple_lines = sample.contains('\n');
    let indicators = [
        "fn ", "pub fn ", "impl ", "struct ", "let mut ", "println!(",
        "def ", "import ", "from ", "class ", "return ",
        "const ", "function ", "=>", "console.log(", "async ",
        "SELECT ", "INSERT ", "UPDATE ", "DELETE FROM ", "CREATE TABLE ",
        "#!/", "#include ", "package ", "func ", "<?php", "<!DOCTYPE", "<div", "</",
    ];
    let mut hits = 0usize;
    for kw in indicators {
        if sample.contains(kw) {
            hits += 1;
            if hits >= 2 {
                return true;
            }
        }
    }
    hits == 1 && (has_multiple_lines || sample.contains('{') || sample.contains(';'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_url_email_json_color_and_code() {
        assert_eq!(classify_text("https://github.com/Singhdevraaj/ClipMind").tag, Some(AutoTag::Url));
        assert_eq!(classify_text("hello@clipmind.app").tag, Some(AutoTag::Email));
        assert_eq!(classify_text(r#"{"name":"ClipMind","max":100}"#).tag, Some(AutoTag::Json));

        let color = classify_text("#3B82F6");
        assert_eq!(color.tag, Some(AutoTag::Color));
        assert_eq!(color.color_rgb, Some([0x3B, 0x82, 0xF6]));

        assert_eq!(classify_text("fn main() {\n    println!(\"hi\");\n}").tag, Some(AutoTag::Code));
    }

    #[test]
    fn detects_secrets_without_false_positives() {
        assert_eq!(
            classify_text("sk-proj-1234567890abcdefghijklmnop").secret,
            Some(SecretKind::ApiKey)
        );
        assert_eq!(
            classify_text("ghp_1234567890abcdefghijklmnopqrstuvwxyz").secret,
            Some(SecretKind::ApiKey)
        );
        assert_eq!(
            classify_text("postgres://admin:supersecret@localhost:5432/app").secret,
            Some(SecretKind::Credential)
        );
        assert_eq!(
            classify_text("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----").secret,
            Some(SecretKind::PrivateKey)
        );
        assert_eq!(
            classify_text("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U").secret,
            Some(SecretKind::Token)
        );

        // Normal sentences must NOT trigger secret warnings.
        assert_eq!(classify_text("Buy milk and eggs tomorrow").secret, None);
        assert_eq!(classify_text("Meeting at 10:30 AM").secret, None);
        assert_eq!(classify_text("ClipMind clipboard manager").secret, None);
    }

    #[test]
    fn mask_secret_hides_middle() {
        let masked = mask_secret("sk-proj-1234567890abcdefXYZ");
        assert!(masked.starts_with("sk-pro"));
        assert!(masked.ends_with("XYZ"));
        assert!(masked.contains('•'));
        assert!(!masked.contains("1234567890"));
    }

    #[test]
    fn classifies_large_text_quickly_and_accurately() {
        let big_plain = "Lorem ipsum dolor sit amet, consectetur adipiscing elit.\n".repeat(40_000);
        let t0 = std::time::Instant::now();
        let cls = classify_text(&big_plain);
        let elapsed = t0.elapsed();
        assert_eq!(cls.secret, None);
        assert!(
            elapsed < std::time::Duration::from_millis(15),
            "expected large text classify < 15ms, got {:?}",
            elapsed
        );

        let mut big_with_key = String::from("OPENAI_API_KEY=sk-proj-1234567890abcdefghijklmnop\n");
        big_with_key.push_str(&big_plain);
        assert_eq!(classify_text(&big_with_key).secret, Some(SecretKind::ApiKey));
    }
}
