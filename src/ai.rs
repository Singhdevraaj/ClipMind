//! Optional AI assistant (Ollama local, Gemini API, OpenAI-compatible API)
//! plus instant 0-MB pure-Rust text transformations.
//!
//! Privacy guarantee:
//! - AI is **Off** by default — zero network calls ever happen unless explicitly configured and clicked.
//! - API keys are stored in macOS Keychain (never in SQLite) or session memory on non-macOS systems.

use std::time::Duration;
use std::process::Command;

use serde_json::{json, Value};

use crate::macos::run_command_with_timeout;
use crate::models::AiProvider;

const MAX_AI_INPUT_CHARS: usize = 16_000;
const KEYCHAIN_SERVICE: &str = "com.clipmind.app.ai";

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn curl_bin() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    }
}

/// Performs an HTTP GET returning parsed JSON using the OS built-in `curl`
/// (zero TLS/CMake crate bloat; uses native OS certificates).
fn http_get_json(url: &str, timeout_secs: u32) -> Result<Value, String> {
    let mut cmd = Command::new(curl_bin());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = run_command_with_timeout(
        cmd.args([
            "-sS",
            "--max-time",
            &timeout_secs.to_string(),
            url,
        ]),
        None,
        Duration::from_secs(u64::from(timeout_secs).saturating_add(5)),
    )
    .map_err(|e| format!("Failed to run curl: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Network request failed: {}", err.trim()));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("Invalid JSON response: {e}"))
}

/// Performs an HTTP POST with JSON body piped over **stdin** (`--data-binary @-`)
/// so clipboard text and prompts never appear in OS process argument lists.
fn http_post_json(
    url: &str,
    payload: &Value,
    auth_header: Option<&str>,
    timeout_secs: u32,
) -> Result<Value, String> {
    let body_bytes =
        serde_json::to_vec(payload).map_err(|e| format!("Failed to encode request JSON: {e}"))?;

    let mut cmd = Command::new(curl_bin());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut args = vec![
        "-sS".to_string(),
        "--max-time".to_string(),
        timeout_secs.to_string(),
        "-X".to_string(),
        "POST".to_string(),
        "-H".to_string(),
        "Content-Type: application/json".to_string(),
        "--data-binary".to_string(),
        "@-".to_string(),
        url.to_string(),
    ];

    // Pass Authorization header via temp curl config file or header arg?
    // Even safer: write curl config line to stdin only when needed; for simplicity,
    // use a temporary 0600 config file only when an auth header is present, deleted on return!
    let temp_cfg_path = if let Some(auth) = auth_header {
        let path = std::env::temp_dir().join(format!(
            "clipmind-hdr-{}-{}.cfg",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let escaped = auth.replace('\\', "\\\\").replace('"', "\\\"");
        std::fs::write(&path, format!("header = \"{escaped}\"\n"))
            .map_err(|e| format!("Failed to prepare auth header: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        args.push("-K".to_string());
        args.push(path.to_string_lossy().to_string());
        Some(path)
    } else {
        None
    };

    let output = run_command_with_timeout(
        cmd.args(&args),
        Some(&body_bytes),
        Duration::from_secs(u64::from(timeout_secs).saturating_add(5)),
    )
    .map_err(|e| format!("Failed to run curl: {e}"));
    if let Some(p) = temp_cfg_path {
        let _ = std::fs::remove_file(p);
    }
    let output = output?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Request failed: {}", err.trim()));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("Invalid JSON response: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAction {
    Summarize,
    Rewrite,
    FixGrammar,
    ExplainCode,
}

impl AiAction {
    pub fn label(self) -> &'static str {
        match self {
            AiAction::Summarize => "Summarize",
            AiAction::Rewrite => "Rewrite",
            AiAction::FixGrammar => "Fix Grammar",
            AiAction::ExplainCode => "Explain Code",
        }
    }

    fn system_prompt(self) -> &'static str {
        match self {
            AiAction::Summarize => {
                "Summarize the following text concisely into clear bullet points. Return only the summary."
            }
            AiAction::Rewrite => {
                "Rewrite the following text to be clearer, tighter, and well-structured while keeping the original meaning. Return only the rewritten text."
            }
            AiAction::FixGrammar => {
                "Fix spelling, grammar, and punctuation in the following text without changing its meaning or tone. Return only the corrected text."
            }
            AiAction::ExplainCode => {
                "Explain what the following code or error snippet does in clear, simple language. Mention key steps and any obvious bugs or risks."
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiRequestConfig {
    pub provider: AiProvider,
    pub model: String,
    pub base_url: String,
    pub api_key: String,
}

impl AiRequestConfig {
    pub fn effective_model(&self) -> &str {
        let trimmed = self.model.trim();
        if trimmed.is_empty() {
            self.provider.default_model()
        } else {
            trimmed
        }
    }

    pub fn effective_base_url(&self) -> &str {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            self.provider.default_base_url()
        } else {
            trimmed
        }
    }
}

/// Returns true when a request leaves the local machine (cloud APIs or non-loopback Ollama URL).
pub fn is_cloud_request(provider: AiProvider, base_url: &str) -> bool {
    match provider {
        AiProvider::Off => false,
        AiProvider::Gemini => true,
        AiProvider::OpenAi | AiProvider::Ollama => {
            let url = if base_url.trim().is_empty() {
                provider.default_base_url()
            } else {
                base_url.trim()
            };
            !is_loopback_url(url)
        }
    }
}

fn is_loopback_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
        .unwrap_or(&lower);
    let host_port = rest.split('/').next().unwrap_or(rest);
    if host_port.starts_with('[') {
        return host_port.starts_with("[::1]");
    }
    let host = host_port.split(':').next().unwrap_or(host_port);
    matches!(host, "localhost" | "127.0.0.1")
}

/// Redacts detected secrets before sending text to cloud AI endpoints unless
/// `include_secrets` is explicitly `true` for that action.
/// Returns `(prepared_text, was_redacted)`.
pub fn prepare_ai_input(
    text: &str,
    provider: AiProvider,
    base_url: &str,
    include_secrets: bool,
) -> (String, bool) {
    if !include_secrets && is_cloud_request(provider, base_url) {
        if let Some(redacted) = crate::classifier::redact_if_secret(text) {
            return (redacted, true);
        }
    }
    (text.to_string(), false)
}

/// Runs an AI action synchronously (call on a background thread so UI never blocks).
pub fn run_ai_action(
    cfg: &AiRequestConfig,
    action: AiAction,
    input_text: &str,
) -> Result<String, String> {
    if cfg.provider == AiProvider::Off {
        return Err("AI is turned off. Configure Ollama or an API key in Settings → AI.".to_string());
    }
    let trimmed = input_text.trim();
    if trimmed.is_empty() {
        return Err("No text available to process.".to_string());
    }

    let clipped: String = trimmed.chars().take(MAX_AI_INPUT_CHARS).collect();
    let prompt = format!("{}\n\n---\n{}", action.system_prompt(), clipped);

    match cfg.provider {
        AiProvider::Off => Err("AI is disabled.".to_string()),
        AiProvider::Ollama => call_ollama(cfg.effective_base_url(), cfg.effective_model(), &prompt),
        AiProvider::Gemini => call_gemini(cfg.effective_model(), &cfg.api_key, &prompt),
        AiProvider::OpenAi => call_openai_compatible(
            cfg.effective_base_url(),
            cfg.effective_model(),
            &cfg.api_key,
            action.system_prompt(),
            &clipped,
        ),
    }
}

/// Lightweight connectivity check for Settings → AI → Test Connection.
pub fn test_connection(cfg: &AiRequestConfig) -> Result<String, String> {
    match cfg.provider {
        AiProvider::Off => Err("Select a provider first (Ollama, Gemini, or OpenAI).".to_string()),
        AiProvider::Ollama => {
            let url = format!("{}/api/tags", cfg.effective_base_url());
            let body = http_get_json(&url, 8)
                .map_err(|e| format!("Could not reach Ollama at {url}: {e}"))?;
            let count = body["models"].as_array().map_or(0, Vec::len);
            Ok(format!("Connected to Ollama ({count} local model(s) installed)"))
        }
        AiProvider::Gemini | AiProvider::OpenAi => {
            let out = run_ai_action(cfg, AiAction::FixGrammar, "ClipMind connection ok.")?;
            let preview: String = out.chars().take(60).collect();
            Ok(format!("Connected! Response: {preview}"))
        }
    }
}

fn call_ollama(base_url: &str, model: &str, prompt: &str) -> Result<String, String> {
    let url = format!("{base_url}/api/generate");
    let payload = json!({
        "model": model,
        "prompt": prompt,
        "stream": false,
        "options": {
            "temperature": 0.2
        }
    });
    let resp = http_post_json(&url, &payload, None, 90)
        .map_err(|e| format!("Ollama request failed ({url}, model '{model}'): {e}"))?;

    if let Some(err) = resp["error"].as_str() {
        return Err(format!("Ollama error: {err}"));
    }
    resp["response"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Ollama returned an empty response.".to_string())
}

fn call_gemini(model: &str, api_key: &str, prompt: &str) -> Result<String, String> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err("Enter your Gemini API key in Settings → AI first.".to_string());
    }
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    );
    let header = format!("x-goog-api-key: {key}");
    let payload = json!({
        "contents": [{
            "parts": [{ "text": prompt }]
        }]
    });
    let resp = http_post_json(&url, &payload, Some(&header), 60)
        .map_err(|e| format!("Gemini request failed: {e}"))?;

    if let Some(msg) = resp["error"]["message"].as_str() {
        return Err(format!("Gemini error: {msg}"));
    }
    resp["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Gemini returned an empty response.".to_string())
}

fn call_openai_compatible(
    base_url: &str,
    model: &str,
    api_key: &str,
    system_prompt: &str,
    user_text: &str,
) -> Result<String, String> {
    let url = if base_url.ends_with("/chat/completions") {
        base_url.to_string()
    } else {
        format!("{base_url}/chat/completions")
    };
    let payload = json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_text }
        ]
    });

    let key = api_key.trim();
    let header = (!key.is_empty()).then(|| format!("Authorization: Bearer {key}"));
    let resp = http_post_json(&url, &payload, header.as_deref(), 60)
        .map_err(|e| format!("API request failed ({url}): {e}"))?;

    if let Some(msg) = resp["error"]["message"].as_str() {
        return Err(format!("API error: {msg}"));
    }
    resp["choices"][0]["message"]["content"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "API returned an empty response.".to_string())
}

// ---------------------------------------------------------------------------
// Secure API key storage (macOS Keychain; never written to SQLite!)
// ---------------------------------------------------------------------------

/// Formats an interactive `security -i` command line for stdin so API keys
/// never appear in OS process argument lists (`ps`).
fn format_security_add_command(service: &str, account: &str, key: &str) -> Result<String, String> {
    if key.contains('\n') || key.contains('\r') || key.contains('\0') {
        return Err("API key must not contain newline or NUL characters.".to_string());
    }
    let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!(
        "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"\n",
        escape(service),
        escape(account),
        escape(key)
    ))
}

#[cfg(target_os = "macos")]
pub fn load_api_key(provider: AiProvider) -> String {
    let account = provider.as_str();
    let mut cmd = std::process::Command::new("security");
    cmd.args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-a", account, "-w"]);
    match run_command_with_timeout(&mut cmd, None, Duration::from_secs(10)) {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => String::new(),
    }
}

#[cfg(not(target_os = "macos"))]
pub fn load_api_key(_provider: AiProvider) -> String {
    std::env::var("CLIPMIND_AI_KEY").unwrap_or_default()
}

#[cfg(target_os = "macos")]
pub fn save_api_key(provider: AiProvider, key: &str) -> Result<(), String> {
    let account = provider.as_str();
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return clear_api_key(provider);
    }
    let line = format_security_add_command(KEYCHAIN_SERVICE, account, trimmed)?;
    let mut cmd = std::process::Command::new("security");
    cmd.arg("-i");
    let output = run_command_with_timeout(&mut cmd, Some(line.as_bytes()), Duration::from_secs(10))
        .map_err(|e| format!("Failed to access macOS Keychain: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err("macOS Keychain rejected saving the API key.".to_string())
    }
}

#[cfg(not(target_os = "macos"))]
pub fn save_api_key(_provider: AiProvider, _key: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn clear_api_key(provider: AiProvider) -> Result<(), String> {
    let account = provider.as_str();
    let mut cmd = std::process::Command::new("security");
    cmd.args(["delete-generic-password", "-s", KEYCHAIN_SERVICE, "-a", account]);
    let _ = run_command_with_timeout(&mut cmd, None, Duration::from_secs(10));
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn clear_api_key(_provider: AiProvider) -> Result<(), String> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Instant 0-MB pure-Rust text transformations (run in < 1 ms, zero network)
// ---------------------------------------------------------------------------

pub fn format_json(input: &str) -> Result<String, String> {
    let val: Value =
        serde_json::from_str(input.trim()).map_err(|e| format!("Invalid JSON: {e}"))?;
    serde_json::to_string_pretty(&val).map_err(|e| format!("Failed to format JSON: {e}"))
}

pub fn minify_json(input: &str) -> Result<String, String> {
    let val: Value =
        serde_json::from_str(input.trim()).map_err(|e| format!("Invalid JSON: {e}"))?;
    serde_json::to_string(&val).map_err(|e| format!("Failed to minify JSON: {e}"))
}

/// Strips common tracking query params (`utm_*`, `fbclid`, `gclid`, `igshid`, `mc_cid`, `mc_eid`).
pub fn clean_url(input: &str) -> String {
    let trimmed = input.trim();
    let (without_frag, frag) = match trimmed.split_once('#') {
        Some((before, f)) => (before, Some(f)),
        None => (trimmed, None),
    };
    let Some((base, query)) = without_frag.split_once('?') else {
        return trimmed.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !(key.is_empty()
                || key.starts_with("utm_")
                || matches!(
                    key.as_str(),
                    "fbclid" | "gclid" | "dclid" | "igshid" | "mc_cid" | "mc_eid" | "si" | "ref_src"
                ))
        })
        .collect();
    let mut out = if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Normalizes CRLF, trims trailing whitespace per line, and collapses 3+ blank lines.
pub fn trim_whitespace(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Vec::new();
    let mut blank_run = 0usize;
    for line in normalized.lines() {
        let t = line.trim_end();
        if t.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out.push("");
            }
        } else {
            blank_run = 0;
            out.push(t);
        }
    }
    out.join("\n").trim().to_string()
}

pub fn to_title_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut capitalize_next = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            if capitalize_next {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                capitalize_next = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        } else {
            capitalize_next = true;
            out.push(ch);
        }
    }
    out
}

/// Fast, 0-MB pure-Rust extractive summary (keeps top sentences using word-frequency scoring).
pub fn quick_summary(input: &str, max_sentences: usize) -> String {
    use std::collections::HashMap;

    let sentences: Vec<&str> = input
        .split_terminator(['.', '!', '?', '\n'])
        .map(str::trim)
        .filter(|s| s.len() >= 15)
        .collect();
    if sentences.is_empty() {
        return input.trim().to_string();
    }
    if sentences.len() <= max_sentences {
        return sentences
            .iter()
            .map(|s| format!("• {s}"))
            .collect::<Vec<_>>()
            .join("\n");
    }

    let mut freq: HashMap<String, usize> = HashMap::new();
    for s in &sentences {
        for word in s.split(|c: char| !c.is_alphanumeric()) {
            let w = word.to_ascii_lowercase();
            if w.len() >= 4
                && !matches!(
                    w.as_str(),
                    "that" | "this" | "with" | "from" | "have" | "will" | "your" | "what" | "when" | "there" | "their" | "about" | "which" | "into" | "just"
                )
            {
                *freq.entry(w).or_insert(0) += 1;
            }
        }
    }

    let mut scored: Vec<(usize, usize)> = sentences
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let score: usize = s
                .split(|c: char| !c.is_alphanumeric())
                .map(|w| freq.get(&w.to_ascii_lowercase()).copied().unwrap_or(0))
                .sum();
            (idx, score)
        })
        .collect();

    scored.sort_by(|a, b| b.1.cmp(&a.1));
    scored.truncate(max_sentences);
    scored.sort_by_key(|(idx, _)| *idx);

    scored
        .into_iter()
        .map(|(idx, _)| format!("• {}", sentences[idx]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_format_and_minify_roundtrip() {
        let pretty = format_json(r#"{"b":2,"a":1}"#).unwrap();
        assert!(pretty.contains('\n'));
        let mini = minify_json(&pretty).unwrap();
        assert_eq!(mini, r#"{"a":1,"b":2}"#);
    }

    #[test]
    fn clean_url_strips_tracking_params() {
        let cleaned = clean_url("https://example.com/post?id=42&utm_source=twitter&fbclid=xyz#top");
        assert_eq!(cleaned, "https://example.com/post?id=42#top");
        let bare = clean_url("https://example.com/?utm_medium=email");
        assert_eq!(bare, "https://example.com/");
    }

    #[test]
    fn whitespace_and_title_case() {
        assert_eq!(trim_whitespace("  hello   \r\n\r\n\r\nworld  \n"), "hello\n\nworld");
        assert_eq!(to_title_case("hello rust WORLD"), "Hello Rust World");
    }

    #[test]
    fn quick_summary_picks_top_sentences() {
        let sample = "ClipMind saves clipboard history locally. It never uploads clipboard data anywhere. ClipMind supports screenshots with offline OCR search. Cats enjoy napping in warm sunlight.";
        let sum = quick_summary(sample, 2);
        assert_eq!(sum.lines().count(), 2);
        assert!(sum.contains("ClipMind"));
    }

    #[test]
    fn format_security_add_command_escapes_and_rejects_newlines() {
        let cmd = format_security_add_command("svc", "gemini", "a\"b\\c").unwrap();
        assert_eq!(
            cmd,
            "add-generic-password -U -s \"svc\" -a \"gemini\" -w \"a\\\"b\\\\c\"\n"
        );
        assert!(format_security_add_command("svc", "gemini", "bad\nkey").is_err());
        assert!(format_security_add_command("svc", "gemini", "bad\rkey").is_err());
    }

    #[test]
    fn cloud_ai_redacts_secrets_by_default_while_local_ollama_keeps_text() {
        let secret = "sk-proj-1234567890abcdefghijklmnop";

        // Cloud Gemini redacts by default, allows opt-in per action.
        let (redacted, did_redact) = prepare_ai_input(secret, AiProvider::Gemini, "", false);
        assert!(did_redact);
        assert!(!redacted.contains(secret));
        assert!(redacted.contains("[REDACTED API KEY]"));

        let (raw, did_redact_opt_in) = prepare_ai_input(secret, AiProvider::Gemini, "", true);
        assert!(!did_redact_opt_in);
        assert_eq!(raw, secret);

        // Cloud OpenAI redacts by default.
        let (oa_red, oa_flag) =
            prepare_ai_input(secret, AiProvider::OpenAi, "https://api.openai.com/v1", false);
        assert!(oa_flag);
        assert!(!oa_red.contains(secret));

        // Localhost Ollama stays on-device and keeps text unchanged.
        let (local, local_flag) =
            prepare_ai_input(secret, AiProvider::Ollama, "http://localhost:11434", false);
        assert!(!local_flag);
        assert_eq!(local, secret);

        // Remote Ollama URL is treated as cloud and redacted by default.
        let (remote, remote_flag) =
            prepare_ai_input(secret, AiProvider::Ollama, "https://ollama.example.com", false);
        assert!(remote_flag);
        assert!(!remote.contains(secret));
    }
}
