//! The key bindings file (`ui.keybindings`): `keybindings.json` in the Manthan home gives
//! actions more keys, and can take default keys away.
//!
//! ```json
//! {
//!   "bindings": { "interrupt": "ctrl+g", "toggle_details": ["ctrl+y", "f2"] },
//!   "unbind": ["ctrl+o"]
//! }
//! ```
//!
//! A bound key does what the action's default key does, everywhere (menus, prompts and the
//! input alike); an unbound key does nothing. Unknown actions and keys are reported and
//! skipped; the rest of the file still applies.

use std::collections::HashMap;
use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

/// The actions and their default keys.
pub const ACTIONS: &[(&str, &str, &str)] = &[
    (
        "submit",
        "enter",
        "send the message, pick the highlighted entry",
    ),
    ("newline", "ctrl+j", "a new line in the input"),
    (
        "interrupt",
        "esc",
        "stop the agent, close a menu, clear the input",
    ),
    ("quit", "ctrl+d", "leave (on an empty input)"),
    (
        "toggle_details",
        "ctrl+o",
        "show or hide thinking and tool output",
    ),
    ("toggle_todos", "ctrl+t", "show or hide the plan panel"),
    ("history_search", "ctrl+r", "search the input history"),
    ("history_previous", "up", "the previous input"),
    ("history_next", "down", "the next input"),
    ("cycle_mode", "shift+tab", "the next permission mode"),
    ("clear_input", "ctrl+u", "clear the input"),
    ("paste_image", "ctrl+v", "paste an image from the clipboard"),
    ("line_start", "ctrl+a", "cursor to the start of the line"),
    ("line_end", "ctrl+e", "cursor to the end of the line"),
    ("scroll_up", "pageup", "scroll the conversation up"),
    ("scroll_down", "pagedown", "scroll the conversation down"),
];

/// The file's name in the Manthan home.
pub const FILE: &str = "keybindings.json";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    bindings: HashMap<String, Keys>,
    #[serde(default)]
    unbind: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Keys {
    One(String),
    Many(Vec<String>),
}

/// The bindings in effect: extra keys that stand for a default key, and keys taken away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyBindings {
    /// A key and the default key it stands for.
    aliases: HashMap<(KeyCode, KeyModifiers), (KeyCode, KeyModifiers)>,
    /// Keys that do nothing.
    unbound: Vec<(KeyCode, KeyModifiers)>,
}

impl KeyBindings {
    /// Reads `path`; a missing file is no bindings. The warnings name what was skipped.
    pub fn load(path: &Path) -> (Self, Vec<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text, &path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Self::default(), Vec::new()),
            Err(e) => (Self::default(), vec![format!("{}: {e}", path.display())]),
        }
    }

    /// Parses the file's text; `origin` names it in warnings.
    pub fn parse(text: &str, origin: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let file: File = match serde_json::from_str(text) {
            Ok(f) => f,
            Err(e) => {
                return (
                    Self::default(),
                    vec![format!("{origin}: {e}; key bindings not loaded")],
                );
            }
        };
        let mut out = Self::default();
        let mut names: Vec<&String> = file.bindings.keys().collect();
        names.sort();
        for action in names {
            let Some((_, default, _)) = ACTIONS.iter().find(|(a, _, _)| a == action) else {
                warnings.push(format!("{origin}: unknown action {action:?}"));
                continue;
            };
            let Some(target) = parse_key(default) else {
                continue;
            };
            let keys = match &file.bindings[action] {
                Keys::One(k) => vec![k.clone()],
                Keys::Many(ks) => ks.clone(),
            };
            for k in keys {
                match parse_key(&k) {
                    Some(key) if key == target => {}
                    Some(key) => {
                        if let Some(previous) = out.aliases.insert(key, target)
                            && previous != target
                        {
                            warnings.push(format!("{origin}: {k} is bound twice; the last wins"));
                        }
                    }
                    None => warnings.push(format!("{origin}: {action}: unknown key {k:?}")),
                }
            }
        }
        for k in &file.unbind {
            match parse_key(k) {
                Some(key) => out.unbound.push(key),
                None => warnings.push(format!("{origin}: unbind: unknown key {k:?}")),
            }
        }
        (out, warnings)
    }

    /// Whether no binding changes anything.
    pub fn is_empty(&self) -> bool {
        self.aliases.is_empty() && self.unbound.is_empty()
    }

    /// The key as the interface takes it: a bound key becomes the default key of its action,
    /// an unbound key `None`.
    pub fn translate(&self, key: KeyEvent) -> Option<KeyEvent> {
        let mut mods = key.modifiers;
        // A shifted letter arrives as the upper-case letter; Shift itself is not part of it.
        if matches!(key.code, KeyCode::Char(_)) {
            mods.remove(KeyModifiers::SHIFT);
        }
        let k = (normalize(key.code), mods);
        if let Some((code, modifiers)) = self.aliases.get(&k) {
            return Some(KeyEvent {
                code: *code,
                modifiers: *modifiers,
                ..key
            });
        }
        if self.unbound.contains(&k) {
            return None;
        }
        Some(key)
    }
}

fn normalize(code: KeyCode) -> KeyCode {
    match code {
        KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
        other => other,
    }
}

/// Parses `ctrl+x`, `alt+enter`, `shift+tab`, `f2`, `esc`, `pageup`, a single character, ...
pub fn parse_key(text: &str) -> Option<(KeyCode, KeyModifiers)> {
    let text = text.trim().to_ascii_lowercase();
    let mut parts: Vec<&str> = text.split('+').collect();
    // `ctrl++` ends in an empty part for the `+` key.
    let last = if text.ends_with("++") {
        parts.truncate(parts.len().saturating_sub(2));
        "+"
    } else {
        parts.pop()?
    };
    let mut mods = KeyModifiers::NONE;
    for m in parts {
        mods |= match m {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" | "option" | "meta" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => return None,
        };
    }
    let code = match last {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        // Shift+Tab arrives as BackTab with the Shift flag.
        "tab" if mods.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
        "tab" => KeyCode::Tab,
        "backtab" => {
            mods |= KeyModifiers::SHIFT;
            KeyCode::BackTab
        }
        "space" => KeyCode::Char(' '),
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        f if f.len() >= 2 && f.starts_with('f') => {
            KeyCode::F(f[1..].parse().ok().filter(|n| (1..=12).contains(n))?)
        }
        c if c.chars().count() == 1 => {
            if mods.contains(KeyModifiers::SHIFT) {
                // `shift+a` arrives as `A` without the Shift flag.
                mods.remove(KeyModifiers::SHIFT);
            }
            KeyCode::Char(c.chars().next()?)
        }
        _ => return None,
    };
    Some((code, mods))
}

/// The `/help` lines about the bindings file.
pub fn help_lines(path: &Path) -> Vec<String> {
    let mut lines = vec![format!("Key bindings file: {}", path.display())];
    lines.extend(
        ACTIONS
            .iter()
            .map(|(a, k, about)| format!("  {a:<18} {k:<11} {about}")),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn keys_parse() {
        assert_eq!(
            parse_key("ctrl+g"),
            Some((KeyCode::Char('g'), KeyModifiers::CONTROL))
        );
        assert_eq!(
            parse_key(" Alt+Enter "),
            Some((KeyCode::Enter, KeyModifiers::ALT))
        );
        assert_eq!(
            parse_key("shift+tab"),
            Some((KeyCode::BackTab, KeyModifiers::SHIFT))
        );
        assert_eq!(parse_key("f2"), Some((KeyCode::F(2), KeyModifiers::NONE)));
        assert_eq!(
            parse_key("ctrl++"),
            Some((KeyCode::Char('+'), KeyModifiers::CONTROL))
        );
        assert_eq!(
            parse_key("shift+a"),
            Some((KeyCode::Char('a'), KeyModifiers::NONE))
        );
        for bad in ["", "hyper+x", "f13", "ctrl+banana", "ctrl+"] {
            assert_eq!(parse_key(bad), None, "{bad}");
        }
        // Every default key parses.
        for (_, k, _) in ACTIONS {
            assert!(parse_key(k).is_some(), "{k}");
        }
    }

    #[test]
    fn bound_keys_stand_for_the_default_and_unbound_ones_do_nothing() {
        let (b, warnings) = KeyBindings::parse(
            r#"{"bindings": {"interrupt": "ctrl+g", "toggle_details": ["ctrl+y", "F2"], "fly": "x"},
                "unbind": ["ctrl+o", "ctrl+zz"]}"#,
            "kb.json",
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("unknown action \"fly\""));
        assert!(warnings[1].contains("unknown key \"ctrl+zz\""));
        let esc = b
            .translate(key(KeyCode::Char('g'), KeyModifiers::CONTROL))
            .unwrap();
        assert_eq!(
            (esc.code, esc.modifiers),
            (KeyCode::Esc, KeyModifiers::NONE)
        );
        let o = b.translate(key(KeyCode::F(2), KeyModifiers::NONE)).unwrap();
        assert_eq!(
            (o.code, o.modifiers),
            (KeyCode::Char('o'), KeyModifiers::CONTROL)
        );
        // Ctrl+O itself is unbound now.
        assert_eq!(
            b.translate(key(KeyCode::Char('o'), KeyModifiers::CONTROL)),
            None
        );
        // Other keys pass through, upper-case letters too.
        let a = key(KeyCode::Char('A'), KeyModifiers::SHIFT);
        assert_eq!(b.translate(a), Some(a));
        assert!(!b.is_empty());
    }

    #[test]
    fn broken_files_are_reported() {
        let (b, w) = KeyBindings::parse("{not json", "kb.json");
        assert!(b.is_empty());
        assert!(w[0].contains("key bindings not loaded"));
        let (b, w) = KeyBindings::parse(r#"{"keys": {}}"#, "kb.json");
        assert!(b.is_empty() && w.len() == 1);
        let (_, w) = KeyBindings::parse(
            r#"{"bindings": {"quit": "ctrl+q", "interrupt": "ctrl+q"}}"#,
            "kb.json",
        );
        assert!(w[0].contains("bound twice"), "{w:?}");
        let missing = std::env::temp_dir().join("manthan-no-such-keybindings.json");
        assert_eq!(
            KeyBindings::load(&missing),
            (KeyBindings::default(), Vec::new())
        );
        assert!(help_lines(&missing).len() > ACTIONS.len());
    }
}
