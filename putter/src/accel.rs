//! Key combinations: the GTK notation that the settings store
//! (`<Control><Shift>t`), matched against GPUI key presses.
use std::cell::RefCell;

use gpui_kit::{Keystroke, Modifiers};
use rustconn_core::config::KeybindingSettings;
use rustconn_core::config::keybindings::default_keybindings;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accel {
    pub mods: Modifiers,
    /// GPUI's name of the key.
    pub key: String,
}

const NAMES: &[(&str, &str)] = &[
    ("Return", "enter"),
    ("KP_Enter", "enter"),
    ("Escape", "escape"),
    ("Tab", "tab"),
    ("ISO_Left_Tab", "tab"),
    ("BackSpace", "backspace"),
    ("Delete", "delete"),
    ("Insert", "insert"),
    ("Home", "home"),
    ("End", "end"),
    ("Page_Up", "pageup"),
    ("Page_Down", "pagedown"),
    ("Prior", "pageup"),
    ("Next", "pagedown"),
    ("Up", "up"),
    ("Down", "down"),
    ("Left", "left"),
    ("Right", "right"),
    ("space", "space"),
    ("Menu", "menu"),
    ("comma", ","),
    ("period", "."),
    ("slash", "/"),
    ("question", "?"),
    ("backslash", "\\"),
    ("bar", "|"),
    ("plus", "+"),
    ("equal", "="),
    ("minus", "-"),
    ("underscore", "_"),
    ("grave", "`"),
    ("asciitilde", "~"),
    ("exclam", "!"),
    ("at", "@"),
    ("numbersign", "#"),
    ("dollar", "$"),
    ("percent", "%"),
    ("asciicircum", "^"),
    ("ampersand", "&"),
    ("asterisk", "*"),
    ("parenleft", "("),
    ("parenright", ")"),
    ("semicolon", ";"),
    ("colon", ":"),
    ("apostrophe", "'"),
    ("quotedbl", "\""),
    ("bracketleft", "["),
    ("bracketright", "]"),
    ("braceleft", "{"),
    ("braceright", "}"),
    ("less", "<"),
    ("greater", ">"),
];

/// Reads one combination. `None` when it names no known key.
pub fn parse(accel: &str) -> Option<Accel> {
    let mut mods = Modifiers::default();
    let mut rest = accel.trim();
    while let Some(r) = rest.strip_prefix('<') {
        let (name, after) = r.split_once('>')?;
        match name.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "ctl" | "primary" => mods.control = true,
            "shift" | "shft" => mods.shift = true,
            "alt" | "mod1" => mods.alt = true,
            "super" | "meta" | "mod4" => mods.platform = true,
            _ => return None,
        }
        rest = after;
    }
    let key = if let Some((_, k)) = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(rest)) {
        (*k).to_string()
    } else if rest.chars().count() == 1 {
        rest.to_lowercase()
    } else if rest.len() <= 3
        && rest.starts_with(['F', 'f'])
        && rest[1..].parse::<u8>().is_ok_and(|n| (1..=35).contains(&n))
    {
        rest.to_lowercase()
    } else {
        return None;
    };
    Some(Accel { mods, key })
}

/// The GTK notation for a key press, as the shortcut recorder stores it.
/// `None` for a press of a modifier alone.
pub fn from_keystroke(k: &Keystroke) -> Option<String> {
    let key = k.key.as_str();
    if key.is_empty() || matches!(key, "shift" | "control" | "alt" | "platform" | "function") {
        return None;
    }
    let name = NAMES
        .iter()
        .find(|(_, g)| *g == key)
        .map(|(n, _)| (*n).to_string())
        .unwrap_or_else(|| {
            if key.len() > 1 && key.starts_with('f') { key.to_uppercase() } else { key.to_string() }
        });
    let m = &k.modifiers;
    let mut out = String::new();
    for (on, n) in [(m.control, "<Control>"), (m.shift, "<Shift>"), (m.alt, "<Alt>"), (m.platform, "<Super>")] {
        if on {
            out.push_str(n);
        }
    }
    Some(out + &name)
}

impl Accel {
    pub fn matches(&self, k: &Keystroke) -> bool {
        let m = &k.modifiers;
        // The symbol already tells whether Shift was down, and layouts differ in
        // which symbols need it.
        let symbol = self.key.chars().count() == 1
            && !self.key.chars().all(|c| c.is_alphanumeric());
        self.key == k.key.to_lowercase()
            && self.mods.control == m.control
            && self.mods.alt == m.alt
            && self.mods.platform == m.platform
            && (symbol || self.mods.shift == m.shift)
    }
    /// The combination as people read it, such as `Shift+Ctrl+T`.
    pub fn label(&self) -> String {
        let m = &self.mods;
        let mut out = String::new();
        for (on, n) in [(m.shift, "Shift+"), (m.control, "Ctrl+"), (m.alt, "Alt+"), (m.platform, "Super+")] {
            if on {
                out.push_str(n);
            }
        }
        let key = match self.key.as_str() {
            "pageup" => "Page Up".to_string(),
            "pagedown" => "Page Down".to_string(),
            "backspace" => "Backspace".to_string(),
            k if k.chars().count() == 1 => k.to_uppercase(),
            k => k[..1].to_uppercase() + &k[1..],
        };
        out + &key
    }
}

thread_local! {
    static BOUND: RefCell<Vec<(String, Accel)>> = const { RefCell::new(Vec::new()) };
}

/// Reads the bindings again, after a start or a change in Settings.
pub fn install(settings: &KeybindingSettings) {
    let all = default_keybindings();
    let bound = all
        .iter()
        .flat_map(|def| {
            settings
                .registered_accels(def)
                .into_iter()
                .filter_map(|a| Some((def.action.clone(), parse(a)?)))
                .collect::<Vec<_>>()
        })
        .collect();
    BOUND.with(|b| *b.borrow_mut() = bound);
}

/// The action bound to a key press.
pub fn action_for(k: &Keystroke) -> Option<String> {
    BOUND.with(|b| b.borrow().iter().find(|(_, a)| a.matches(k)).map(|(n, _)| n.clone()))
}

/// The first combination of an action, for menus and tooltips.
pub fn label_for(action: &str) -> Option<String> {
    let plain = |n: &str| n.split_once('.').map_or(n, |x| x.1).to_string();
    let want = plain(action);
    BOUND.with(|b| b.borrow().iter().find(|(n, _)| plain(n) == want).map(|(_, a)| a.label()))
}

/// The label of stored combinations (`a|b`).
pub fn labels(stored: &str) -> String {
    stored
        .split('|')
        .filter_map(parse)
        .map(|a| a.label())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_names_a_known_key() {
        for def in default_keybindings() {
            for a in def.default_accel_list() {
                assert!(parse(a).is_some(), "{} {a}", def.action);
            }
        }
    }

    #[test]
    fn a_recorded_press_reads_back() {
        let k = Keystroke {
            modifiers: Modifiers { control: true, shift: true, ..Default::default() },
            key: "pageup".into(),
            key_char: None,
        };
        let text = from_keystroke(&k).unwrap();
        assert_eq!(text, "<Control><Shift>Page_Up");
        assert!(parse(&text).unwrap().matches(&k));
        assert_eq!(parse(&text).unwrap().label(), "Shift+Ctrl+Page Up");
    }

    #[test]
    fn unknown_keys_are_refused() {
        assert!(parse("<Control>nosuchkey").is_none());
        assert!(parse("<Hyper>a").is_none());
    }
}
