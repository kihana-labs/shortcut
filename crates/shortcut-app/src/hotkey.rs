use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};

pub const NO_HOTKEY_ID: u64 = u64::MAX;

/// Parsed global hotkey along with a compact visual badge (e.g. `"⇧⌘K"`).
#[derive(Debug, Clone)]
pub struct ParsedHotKey {
    pub spec: String,
    pub hotkey: HotKey,
    pub display: String,
}

/// Manages live registration and rebinding of the global launcher toggle shortcut.
pub struct HotkeyController {
    manager: Option<GlobalHotKeyManager>,
    current: Option<ParsedHotKey>,
    active_id: Arc<AtomicU64>,
    last_error: Option<String>,
}

impl gpui::Global for HotkeyController {}

impl HotkeyController {
    pub fn new(initial_spec: &str) -> (Self, Arc<AtomicU64>) {
        let active_id = Arc::new(AtomicU64::new(NO_HOTKEY_ID));
        let (manager, init_err) = match GlobalHotKeyManager::new() {
            Ok(mgr) => (Some(mgr), None),
            Err(err) => (
                None,
                Some(format!("failed to initialize hotkey manager: {err}")),
            ),
        };

        let mut controller = Self {
            manager,
            current: None,
            active_id: active_id.clone(),
            last_error: init_err,
        };

        if controller.manager.is_some() {
            let _ = controller.rebind(initial_spec);
        }

        (controller, active_id)
    }

    pub fn display(&self) -> String {
        self.current
            .as_ref()
            .map(|h| h.display.clone())
            .unwrap_or_else(|| default_hotkey().display)
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn is_registered(&self) -> bool {
        self.active_id.load(Ordering::Relaxed) != NO_HOTKEY_ID
    }

    /// Live-rebinds the global hotkey without restarting the app.
    /// If registering the new shortcut fails, restores the previous shortcut cleanly.
    pub fn rebind(&mut self, spec: &str) -> Result<ParsedHotKey, String> {
        let parsed =
            parse_hotkey(spec).ok_or_else(|| format!("Invalid shortcut `{spec}`"))?;

        let Some(mgr) = self.manager.as_ref() else {
            let err = self
                .last_error
                .clone()
                .unwrap_or_else(|| "Global hotkey manager unavailable".to_string());
            return Err(err);
        };

        let previous = self.current.take();
        if let Some(prev) = &previous {
            let _ = mgr.unregister(prev.hotkey);
            self.active_id.store(NO_HOTKEY_ID, Ordering::Relaxed);
        }

        match mgr.register(parsed.hotkey) {
            Ok(()) => {
                self.active_id
                    .store(u64::from(parsed.hotkey.id()), Ordering::Relaxed);
                self.current = Some(parsed.clone());
                self.last_error = None;
                Ok(parsed)
            }
            Err(_err) => {
                // Roll back to previous binding if one was active.
                if let Some(prev) = previous
                    && mgr.register(prev.hotkey).is_ok()
                {
                    self.active_id
                        .store(u64::from(prev.hotkey.id()), Ordering::Relaxed);
                    self.current = Some(prev);
                }
                let msg = format!("{} is already in use by another app", parsed.display);
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }
}

/// Converts a live GPUI `Keystroke` pressed in the hotkey recorder into a canonical spec
/// string (e.g. `"Cmd+Shift+K"`, `"Option+Space"`). Requires at least one modifier key.
pub fn spec_from_gpui_keystroke(keystroke: &gpui::Keystroke) -> Option<String> {
    let mods = &keystroke.modifiers;
    if !mods.platform && !mods.control && !mods.alt && !mods.shift {
        return None;
    }

    let key = normalize_gpui_key(&keystroke.key)?;
    // Require Cmd, Ctrl, or Option so plain Shift+letter cannot hijack normal typing.
    if !mods.platform && !mods.control && !mods.alt {
        return None;
    }

    let mut parts = Vec::new();
    if mods.control {
        parts.push("Ctrl");
    }
    if mods.alt {
        #[cfg(target_os = "macos")]
        parts.push("Option");
        #[cfg(not(target_os = "macos"))]
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.platform {
        parts.push("Cmd");
    }
    parts.push(key);

    let spec = parts.join("+");
    parse_hotkey(&spec)?;
    Some(spec)
}

fn normalize_gpui_key(key: &str) -> Option<&'static str> {
    match key.to_ascii_lowercase().as_str() {
        "a" => Some("A"),
        "b" => Some("B"),
        "c" => Some("C"),
        "d" => Some("D"),
        "e" => Some("E"),
        "f" => Some("F"),
        "g" => Some("G"),
        "h" => Some("H"),
        "i" => Some("I"),
        "j" => Some("J"),
        "k" => Some("K"),
        "l" => Some("L"),
        "m" => Some("M"),
        "n" => Some("N"),
        "o" => Some("O"),
        "p" => Some("P"),
        "q" => Some("Q"),
        "r" => Some("R"),
        "s" => Some("S"),
        "t" => Some("T"),
        "u" => Some("U"),
        "v" => Some("V"),
        "w" => Some("W"),
        "x" => Some("X"),
        "y" => Some("Y"),
        "z" => Some("Z"),
        "0" => Some("0"),
        "1" => Some("1"),
        "2" => Some("2"),
        "3" => Some("3"),
        "4" => Some("4"),
        "5" => Some("5"),
        "6" => Some("6"),
        "7" => Some("7"),
        "8" => Some("8"),
        "9" => Some("9"),
        "space" | " " => Some("Space"),
        "/" | "slash" => Some("/"),
        ";" | "semicolon" => Some(";"),
        "." | "period" => Some("."),
        "," | "comma" => Some(","),
        _ => None,
    }
}

/// Parses a human-readable hotkey string such as `"Cmd+Shift+K"`, `"Option+Space"`,
/// or `"Ctrl+Shift+Space"` into a `global_hotkey::HotKey`.
pub fn parse_hotkey(spec: &str) -> Option<ParsedHotKey> {
    let mut modifiers = Modifiers::empty();
    let mut key_token: Option<&str> = None;

    for raw in spec.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => modifiers |= Modifiers::META,
            "ctrl" | "control" => modifiers |= Modifiers::CONTROL,
            "alt" | "opt" | "option" => modifiers |= Modifiers::ALT,
            "shift" => modifiers |= Modifiers::SHIFT,
            _ => key_token = Some(token),
        }
    }

    let key = key_token?;
    let (code, key_label) = parse_key_code(key)?;
    let mods = (!modifiers.is_empty()).then_some(modifiers);
    let hotkey = HotKey::new(mods, code);

    let mut display = String::new();
    if modifiers.contains(Modifiers::CONTROL) {
        display.push('⌃');
    }
    if modifiers.contains(Modifiers::ALT) {
        display.push('⌥');
    }
    if modifiers.contains(Modifiers::SHIFT) {
        display.push('⇧');
    }
    if modifiers.contains(Modifiers::META) {
        display.push('⌘');
    }
    display.push_str(key_label);

    Some(ParsedHotKey {
        spec: spec.trim().to_string(),
        hotkey,
        display,
    })
}

pub fn default_hotkey() -> ParsedHotKey {
    #[cfg(target_os = "macos")]
    let spec = "Cmd+Shift+K";
    #[cfg(not(target_os = "macos"))]
    let spec = "Ctrl+Shift+K";

    parse_hotkey(spec).expect("default hotkey must parse")
}

fn parse_key_code(token: &str) -> Option<(Code, &'static str)> {
    match token.to_ascii_lowercase().as_str() {
        "a" => Some((Code::KeyA, "A")),
        "b" => Some((Code::KeyB, "B")),
        "c" => Some((Code::KeyC, "C")),
        "d" => Some((Code::KeyD, "D")),
        "e" => Some((Code::KeyE, "E")),
        "f" => Some((Code::KeyF, "F")),
        "g" => Some((Code::KeyG, "G")),
        "h" => Some((Code::KeyH, "H")),
        "i" => Some((Code::KeyI, "I")),
        "j" => Some((Code::KeyJ, "J")),
        "k" => Some((Code::KeyK, "K")),
        "l" => Some((Code::KeyL, "L")),
        "m" => Some((Code::KeyM, "M")),
        "n" => Some((Code::KeyN, "N")),
        "o" => Some((Code::KeyO, "O")),
        "p" => Some((Code::KeyP, "P")),
        "q" => Some((Code::KeyQ, "Q")),
        "r" => Some((Code::KeyR, "R")),
        "s" => Some((Code::KeyS, "S")),
        "t" => Some((Code::KeyT, "T")),
        "u" => Some((Code::KeyU, "U")),
        "v" => Some((Code::KeyV, "V")),
        "w" => Some((Code::KeyW, "W")),
        "x" => Some((Code::KeyX, "X")),
        "y" => Some((Code::KeyY, "Y")),
        "z" => Some((Code::KeyZ, "Z")),
        "0" => Some((Code::Digit0, "0")),
        "1" => Some((Code::Digit1, "1")),
        "2" => Some((Code::Digit2, "2")),
        "3" => Some((Code::Digit3, "3")),
        "4" => Some((Code::Digit4, "4")),
        "5" => Some((Code::Digit5, "5")),
        "6" => Some((Code::Digit6, "6")),
        "7" => Some((Code::Digit7, "7")),
        "8" => Some((Code::Digit8, "8")),
        "9" => Some((Code::Digit9, "9")),
        "space" => Some((Code::Space, "Space")),
        "slash" | "/" => Some((Code::Slash, "/")),
        "semicolon" | ";" => Some((Code::Semicolon, ";")),
        "period" | "." => Some((Code::Period, ".")),
        "comma" | "," => Some((Code::Comma, ",")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_hotkeys() {
        let parsed = parse_hotkey("Cmd+Shift+K").unwrap();
        assert_eq!(parsed.display, "⇧⌘K");

        let alt_space = parse_hotkey("Option+Space").unwrap();
        assert_eq!(alt_space.display, "⌥Space");
    }

    #[test]
    fn rejects_invalid_hotkey() {
        assert!(parse_hotkey("Cmd+UnknownKey").is_none());
    }

    #[test]
    fn records_gpui_keystroke_with_modifiers_only() {
        let ks = gpui::Keystroke {
            modifiers: gpui::Modifiers {
                alt: true,
                ..Default::default()
            },
            key: "space".into(),
            key_char: Some(" ".into()),
        };
        assert_eq!(
            spec_from_gpui_keystroke(&ks),
            Some("Option+Space".to_string())
        );

        let bare = gpui::Keystroke {
            modifiers: gpui::Modifiers::default(),
            key: "k".into(),
            key_char: Some("k".into()),
        };
        assert!(spec_from_gpui_keystroke(&bare).is_none());
    }
}
