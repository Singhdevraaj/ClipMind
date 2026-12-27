use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::GlobalHotKeyManager;

use crate::models::ParsedShortcut;

/// Manages the active OS-level global shortcut for showing/hiding ClipMind.
pub struct ShortcutController {
    manager: GlobalHotKeyManager,
    active_hotkey: Option<HotKey>,
    active_parsed: Option<ParsedShortcut>,
}

impl ShortcutController {
    pub fn new() -> Result<Self, String> {
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| format!("Failed to initialize global hotkey manager: {e}"))?;
        Ok(Self {
            manager,
            active_hotkey: None,
            active_parsed: None,
        })
    }

    pub fn active_id(&self) -> Option<u32> {
        self.active_hotkey.map(|hk| hk.id())
    }

    pub fn active_shortcut(&self) -> Option<ParsedShortcut> {
        self.active_parsed
    }

    /// Attempts to switch the global shortcut.
    /// If registering the new shortcut fails, the previous shortcut remains active.
    pub fn apply(&mut self, shortcut_str: Option<&str>) -> Result<(), String> {
        let Some(raw) = shortcut_str.filter(|s| !s.trim().is_empty()) else {
            self.clear();
            return Ok(());
        };

        let parsed = ParsedShortcut::parse(raw)
            .ok_or_else(|| "Shortcut must include at least one modifier (Ctrl, Option, Shift, or Cmd) and a key.".to_string())?;
        let new_hotkey = parsed.to_hotkey();

        // No-op if already registered to the exact same combo.
        if self.active_parsed == Some(parsed) {
            return Ok(());
        }

        // Unregister old hotkey first in case only flags or same key are overlapping,
        // and restore it if registering the new one fails.
        let prev_hotkey = self.active_hotkey.take();
        let prev_parsed = self.active_parsed.take();
        if let Some(old) = prev_hotkey {
            let _ = self.manager.unregister(old);
        }

        match self.manager.register(new_hotkey) {
            Ok(()) => {
                self.active_hotkey = Some(new_hotkey);
                self.active_parsed = Some(parsed);
                Ok(())
            }
            Err(err) => {
                // Roll back to previous working hotkey.
                if let Some(old) = prev_hotkey {
                    if self.manager.register(old).is_ok() {
                        self.active_hotkey = Some(old);
                        self.active_parsed = prev_parsed;
                    }
                }
                Err(format!(
                    "Could not register {} (it may already be used by macOS or another app): {err}",
                    parsed.display_string()
                ))
            }
        }
    }

    pub fn clear(&mut self) {
        if let Some(old) = self.active_hotkey.take() {
            let _ = self.manager.unregister(old);
        }
        self.active_parsed = None;
    }
}

/// Converts an `egui::Key` + `egui::Modifiers` press into a `ParsedShortcut`.
/// Returns `None` for bare keys (no modifier) or unsupported keys.
pub fn egui_event_to_shortcut(key: egui::Key, mods: egui::Modifiers) -> Option<ParsedShortcut> {
    let code = egui_key_to_code(key)?;
    let ctrl = mods.ctrl;
    let alt = mods.alt;
    let shift = mods.shift;
    let cmd = mods.mac_cmd || mods.command;

    // Require at least one modifier so normal typing is never hijacked globally.
    if !(ctrl || alt || shift || cmd) {
        return None;
    }

    Some(ParsedShortcut {
        ctrl,
        alt,
        shift,
        cmd,
        code,
    })
}

fn egui_key_to_code(key: egui::Key) -> Option<Code> {
    use egui::Key;
    match key {
        Key::A => Some(Code::KeyA),
        Key::B => Some(Code::KeyB),
        Key::C => Some(Code::KeyC),
        Key::D => Some(Code::KeyD),
        Key::E => Some(Code::KeyE),
        Key::F => Some(Code::KeyF),
        Key::G => Some(Code::KeyG),
        Key::H => Some(Code::KeyH),
        Key::I => Some(Code::KeyI),
        Key::J => Some(Code::KeyJ),
        Key::K => Some(Code::KeyK),
        Key::L => Some(Code::KeyL),
        Key::M => Some(Code::KeyM),
        Key::N => Some(Code::KeyN),
        Key::O => Some(Code::KeyO),
        Key::P => Some(Code::KeyP),
        Key::Q => Some(Code::KeyQ),
        Key::R => Some(Code::KeyR),
        Key::S => Some(Code::KeyS),
        Key::T => Some(Code::KeyT),
        Key::U => Some(Code::KeyU),
        Key::V => Some(Code::KeyV),
        Key::W => Some(Code::KeyW),
        Key::X => Some(Code::KeyX),
        Key::Y => Some(Code::KeyY),
        Key::Z => Some(Code::KeyZ),
        Key::Num0 => Some(Code::Digit0),
        Key::Num1 => Some(Code::Digit1),
        Key::Num2 => Some(Code::Digit2),
        Key::Num3 => Some(Code::Digit3),
        Key::Num4 => Some(Code::Digit4),
        Key::Num5 => Some(Code::Digit5),
        Key::Num6 => Some(Code::Digit6),
        Key::Num7 => Some(Code::Digit7),
        Key::Num8 => Some(Code::Digit8),
        Key::Num9 => Some(Code::Digit9),
        Key::Space => Some(Code::Space),
        Key::Enter => Some(Code::Enter),
        Key::Backtick => Some(Code::Backquote),
        Key::Minus => Some(Code::Minus),
        Key::Equals => Some(Code::Equal),
        Key::OpenBracket => Some(Code::BracketLeft),
        Key::CloseBracket => Some(Code::BracketRight),
        Key::Backslash => Some(Code::Backslash),
        Key::Semicolon => Some(Code::Semicolon),
        Key::Quote => Some(Code::Quote),
        Key::Comma => Some(Code::Comma),
        Key::Period => Some(Code::Period),
        Key::Slash => Some(Code::Slash),
        Key::F1 => Some(Code::F1),
        Key::F2 => Some(Code::F2),
        Key::F3 => Some(Code::F3),
        Key::F4 => Some(Code::F4),
        Key::F5 => Some(Code::F5),
        Key::F6 => Some(Code::F6),
        Key::F7 => Some(Code::F7),
        Key::F8 => Some(Code::F8),
        Key::F9 => Some(Code::F9),
        Key::F10 => Some(Code::F10),
        Key::F11 => Some(Code::F11),
        Key::F12 => Some(Code::F12),
        _ => None,
    }
}
