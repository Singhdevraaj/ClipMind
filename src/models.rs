use chrono::{DateTime, Local, TimeZone};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};

pub const DEFAULT_MAX_ITEMS: usize = 100;
pub const MIN_MAX_ITEMS: usize = 10;
pub const MAX_MAX_ITEMS: usize = 500;
pub const DEFAULT_SHORTCUT: &str = "Ctrl+Option+V";
/// Maximum allowed saved size per copied text or encoded PNG image item (10 MB).
pub const MAX_ITEM_BYTES: usize = 10 * 1024 * 1024;
/// Safety cap for raw decoded RGBA bytes before PNG compression (avoids OOM on huge bitmaps).
pub const MAX_RAW_IMAGE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
}

impl ClipKind {
    pub fn from_db(value: &str) -> Self {
        match value {
            "image" => ClipKind::Image,
            _ => ClipKind::Text,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClipItem {
    pub id: i64,
    pub kind: ClipKind,
    pub text_content: Option<String>,
    pub ocr_text: Option<String>,
    pub source_app: Option<String>,
    pub source_url: Option<String>,
    pub source_title: Option<String>,
    pub source_file_path: Option<String>,
    pub content_hash: String,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub byte_size: usize,
    pub created_at: i64, // Unix timestamp (seconds)
    pub pinned: bool,
}

impl ClipItem {
    pub fn preview_title(&self) -> String {
        match self.kind {
            ClipKind::Text => {
                let raw = self.text_content.as_deref().unwrap_or("");
                let single_line = raw
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("(empty text)");
                truncate_chars(single_line, 90)
            }
            ClipKind::Image => match (self.image_width, self.image_height) {
                (Some(w), Some(h)) => format!("Image  •  {w} × {h} px"),
                _ => "Image".to_string(),
            },
        }
    }

    pub fn preview_body(&self) -> Option<String> {
        if self.kind != ClipKind::Text {
            return None;
        }
        let raw = self.text_content.as_deref()?;
        let lines: Vec<&str> = raw.lines().take(3).collect();
        let joined = lines.join("\n");
        let truncated = truncate_chars(&joined, 180);
        if truncated.trim().is_empty() {
            None
        } else {
            Some(truncated)
        }
    }

    pub fn formatted_time(&self) -> String {
        let Some(dt_utc) = DateTime::from_timestamp(self.created_at, 0) else {
            return String::new();
        };
        let dt = Local.from_utc_datetime(&dt_utc.naive_utc());
        let now = Local::now();
        let elapsed = now.signed_duration_since(dt);

        if elapsed.num_seconds() < 15 {
            "Just now".to_string()
        } else if elapsed.num_minutes() < 1 {
            format!("{}s ago", elapsed.num_seconds().max(1))
        } else if elapsed.num_hours() < 1 {
            format!("{}m ago", elapsed.num_minutes())
        } else if dt.date_naive() == now.date_naive() {
            dt.format("Today %I:%M %p").to_string()
        } else if dt.date_naive() == now.date_naive().pred_opt().unwrap_or(now.date_naive()) {
            dt.format("Yesterday %I:%M %p").to_string()
        } else {
            dt.format("%b %d, %I:%M %p").to_string()
        }
    }

    pub fn meta_badge(&self) -> String {
        match self.kind {
            ClipKind::Text => {
                let text = self.text_content.as_deref().unwrap_or("");
                let chars = text.chars().count();
                let lines = text.lines().count().max(1);
                if lines > 1 {
                    format!("{chars} chars • {lines} lines")
                } else {
                    format!("{chars} chars")
                }
            }
            ClipKind::Image => format_bytes(self.byte_size),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "dark" => ThemeMode::Dark,
            "light" => ThemeMode::Light,
            _ => ThemeMode::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiProvider {
    Off,
    Ollama,
    Gemini,
    OpenAi,
}

impl AiProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            AiProvider::Off => "off",
            AiProvider::Ollama => "ollama",
            AiProvider::Gemini => "gemini",
            AiProvider::OpenAi => "openai",
        }
    }

    pub fn from_db(value: &str) -> Self {
        match value {
            "ollama" => AiProvider::Ollama,
            "gemini" => AiProvider::Gemini,
            "openai" => AiProvider::OpenAi,
            _ => AiProvider::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AiProvider::Off => "Off",
            AiProvider::Ollama => "Ollama (Local)",
            AiProvider::Gemini => "Gemini API",
            AiProvider::OpenAi => "OpenAI / Compatible",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            AiProvider::Off => "",
            AiProvider::Ollama => "qwen2.5:1.5b",
            AiProvider::Gemini => "gemini-2.5-flash",
            AiProvider::OpenAi => "gpt-4o-mini",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            AiProvider::Off => "",
            AiProvider::Ollama => "http://localhost:11434",
            AiProvider::Gemini => "https://generativelanguage.googleapis.com",
            AiProvider::OpenAi => "https://api.openai.com/v1",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub monitoring_paused: bool,
    pub max_items: usize,
    pub hide_after_copy: bool,
    /// Stored string like "Ctrl+Option+V" or empty string when disabled.
    pub shortcut: Option<String>,
    pub theme: ThemeMode,
    /// Masks detected API keys / tokens / private keys in the history list.
    pub mask_secrets: bool,
    /// When enabled, refuses to save text detected as an API key / token / private key.
    pub auto_skip_secrets: bool,
    /// Optional AI provider (Off by default — zero network calls unless user opts in).
    pub ai_provider: AiProvider,
    pub ai_model: String,
    pub ai_base_url: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            monitoring_paused: false,
            max_items: DEFAULT_MAX_ITEMS,
            hide_after_copy: true,
            shortcut: Some(DEFAULT_SHORTCUT.to_string()),
            theme: ThemeMode::System,
            mask_secrets: true,
            auto_skip_secrets: false,
            ai_provider: AiProvider::Off,
            ai_model: String::new(),
            ai_base_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedShortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
    pub code: Code,
}

impl ParsedShortcut {
    pub fn to_hotkey(self) -> HotKey {
        let mut mods = Modifiers::empty();
        if self.ctrl {
            mods |= Modifiers::CONTROL;
        }
        if self.alt {
            mods |= Modifiers::ALT;
        }
        if self.shift {
            mods |= Modifiers::SHIFT;
        }
        if self.cmd {
            mods |= Modifiers::META;
        }
        let mods_opt = if mods.is_empty() { None } else { Some(mods) };
        HotKey::new(mods_opt, self.code)
    }

    pub fn display_string(self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Option");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.cmd {
            parts.push("Cmd");
        }
        parts.push(code_to_label(self.code));
        parts.join("+")
    }

    pub fn keycap_symbols(self) -> Vec<&'static str> {
        let mut caps = Vec::new();
        if self.ctrl {
            caps.push("⌃");
        }
        if self.alt {
            caps.push("⌥");
        }
        if self.shift {
            caps.push("⇧");
        }
        if self.cmd {
            caps.push("⌘");
        }
        caps.push(code_to_label(self.code));
        caps
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut cmd = false;
        let mut code = None;

        for token in trimmed.split('+').map(str::trim) {
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" | "option" | "opt" => alt = true,
                "shift" => shift = true,
                "cmd" | "command" | "super" | "meta" => cmd = true,
                other => {
                    code = label_to_code(other);
                }
            }
        }

        let code = code?;
        if !(ctrl || alt || shift || cmd) {
            return None;
        }
        Some(Self {
            ctrl,
            alt,
            shift,
            cmd,
            code,
        })
    }
}

pub fn code_to_label(code: Code) -> &'static str {
    match code {
        Code::KeyA => "A",
        Code::KeyB => "B",
        Code::KeyC => "C",
        Code::KeyD => "D",
        Code::KeyE => "E",
        Code::KeyF => "F",
        Code::KeyG => "G",
        Code::KeyH => "H",
        Code::KeyI => "I",
        Code::KeyJ => "J",
        Code::KeyK => "K",
        Code::KeyL => "L",
        Code::KeyM => "M",
        Code::KeyN => "N",
        Code::KeyO => "O",
        Code::KeyP => "P",
        Code::KeyQ => "Q",
        Code::KeyR => "R",
        Code::KeyS => "S",
        Code::KeyT => "T",
        Code::KeyU => "U",
        Code::KeyV => "V",
        Code::KeyW => "W",
        Code::KeyX => "X",
        Code::KeyY => "Y",
        Code::KeyZ => "Z",
        Code::Digit0 => "0",
        Code::Digit1 => "1",
        Code::Digit2 => "2",
        Code::Digit3 => "3",
        Code::Digit4 => "4",
        Code::Digit5 => "5",
        Code::Digit6 => "6",
        Code::Digit7 => "7",
        Code::Digit8 => "8",
        Code::Digit9 => "9",
        Code::Space => "Space",
        Code::Enter => "Enter",
        Code::Backquote => "`",
        Code::Minus => "-",
        Code::Equal => "=",
        Code::BracketLeft => "[",
        Code::BracketRight => "]",
        Code::Backslash => "\\",
        Code::Semicolon => ";",
        Code::Quote => "'",
        Code::Comma => ",",
        Code::Period => ".",
        Code::Slash => "/",
        Code::F1 => "F1",
        Code::F2 => "F2",
        Code::F3 => "F3",
        Code::F4 => "F4",
        Code::F5 => "F5",
        Code::F6 => "F6",
        Code::F7 => "F7",
        Code::F8 => "F8",
        Code::F9 => "F9",
        Code::F10 => "F10",
        Code::F11 => "F11",
        Code::F12 => "F12",
        _ => "?",
    }
}

pub fn label_to_code(label: &str) -> Option<Code> {
    match label {
        "a" => Some(Code::KeyA),
        "b" => Some(Code::KeyB),
        "c" => Some(Code::KeyC),
        "d" => Some(Code::KeyD),
        "e" => Some(Code::KeyE),
        "f" => Some(Code::KeyF),
        "g" => Some(Code::KeyG),
        "h" => Some(Code::KeyH),
        "i" => Some(Code::KeyI),
        "j" => Some(Code::KeyJ),
        "k" => Some(Code::KeyK),
        "l" => Some(Code::KeyL),
        "m" => Some(Code::KeyM),
        "n" => Some(Code::KeyN),
        "o" => Some(Code::KeyO),
        "p" => Some(Code::KeyP),
        "q" => Some(Code::KeyQ),
        "r" => Some(Code::KeyR),
        "s" => Some(Code::KeyS),
        "t" => Some(Code::KeyT),
        "u" => Some(Code::KeyU),
        "v" => Some(Code::KeyV),
        "w" => Some(Code::KeyW),
        "x" => Some(Code::KeyX),
        "y" => Some(Code::KeyY),
        "z" => Some(Code::KeyZ),
        "0" => Some(Code::Digit0),
        "1" => Some(Code::Digit1),
        "2" => Some(Code::Digit2),
        "3" => Some(Code::Digit3),
        "4" => Some(Code::Digit4),
        "5" => Some(Code::Digit5),
        "6" => Some(Code::Digit6),
        "7" => Some(Code::Digit7),
        "8" => Some(Code::Digit8),
        "9" => Some(Code::Digit9),
        "space" => Some(Code::Space),
        "enter" | "return" => Some(Code::Enter),
        "`" | "backquote" => Some(Code::Backquote),
        "-" | "minus" => Some(Code::Minus),
        "=" | "equal" => Some(Code::Equal),
        "[" => Some(Code::BracketLeft),
        "]" => Some(Code::BracketRight),
        "\\" => Some(Code::Backslash),
        ";" => Some(Code::Semicolon),
        "'" => Some(Code::Quote),
        "," => Some(Code::Comma),
        "." => Some(Code::Period),
        "/" => Some(Code::Slash),
        "f1" => Some(Code::F1),
        "f2" => Some(Code::F2),
        "f3" => Some(Code::F3),
        "f4" => Some(Code::F4),
        "f5" => Some(Code::F5),
        "f6" => Some(Code::F6),
        "f7" => Some(Code::F7),
        "f8" => Some(Code::F8),
        "f9" => Some(Code::F9),
        "f10" => Some(Code::F10),
        "f11" => Some(Code::F11),
        "f12" => Some(Code::F12),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFilter {
    All,
    Pinned,
    Text,
    Images,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTab {
    History,
    Settings,
}

#[derive(Debug, Clone, Default)]
pub struct StorageStats {
    pub total_items: usize,
    pub pinned_items: usize,
    pub text_items: usize,
    pub image_items: usize,
    pub ocr_indexed_images: usize,
    pub image_bytes_on_disk: u64,
}

pub fn format_bytes(bytes: usize) -> String {
    format_bytes_u64(bytes as u64)
}

pub fn format_bytes_u64(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{:.2} MB", bytes as f64 / MB)
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_parse_and_display() {
        let sc = ParsedShortcut::parse("Ctrl+Option+V").unwrap();
        assert!(sc.ctrl && sc.alt && !sc.shift && !sc.cmd);
        assert_eq!(sc.display_string(), "Ctrl+Option+V");
        assert_eq!(sc.keycap_symbols(), vec!["⌃", "⌥", "V"]);

        let cmd_space = ParsedShortcut::parse("cmd+shift+space").unwrap();
        assert_eq!(cmd_space.display_string(), "Shift+Cmd+Space");

        // Bare key without modifier must be rejected.
        assert!(ParsedShortcut::parse("V").is_none());
        assert!(ParsedShortcut::parse("").is_none());
    }
}
