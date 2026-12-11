//! The user's keybinds: one shortcut per app action, defaults changed in
//! `$XDG_CONFIG_HOME/notefy/keybinds` (`name = Ctrl+Shift+S` lines). No UI.

use crate::config::{config_file, write_config};
use eframe::egui::{Event, InputState, Key, KeyboardShortcut, Modifiers};

const CTRL: Modifiers = Modifiers::COMMAND;
const ALT: Modifiers = Modifiers::ALT;
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

/// Actions that can be rebound: (name in the file, what it does, default modifiers and key).
/// `Notefy::shortcuts` destructures `Keybinds::pressed` in this order. From `IN_NOTE` on they
/// work only while typing in a note (elsewhere Ctrl+K and Ctrl+M keep their text box meaning).
pub(crate) const ACTIONS: &[(&str, &str, Modifiers, Key)] = &[
    ("save", "Save", CTRL, Key::S),
    ("new_note", "New note", CTRL, Key::N),
    ("search", "Search all notes", CTRL, Key::Space),
    ("new_tab", "New tab", CTRL, Key::T),
    ("close_tab", "Close tab", CTRL, Key::W),
    ("back", "Back", ALT, Key::ArrowLeft),
    ("forward", "Forward", ALT, Key::ArrowRight),
    ("prev_tab", "Previous tab", CTRL_SHIFT, Key::Tab),
    ("next_tab", "Next tab", CTRL, Key::Tab),
    ("sidebar", "Show / hide the sidebar", CTRL, Key::Backslash),
    ("reading", "Reading mode on / off", CTRL, Key::E),
    ("find", "Find in this note", CTRL, Key::F),
    (
        "find_alt",
        "Find in this note (second key)",
        ALT,
        Key::Space,
    ),
    ("open_folder", "Open another folder", CTRL, Key::O),
    ("pdfs", "Show / hide the PDFs and websites", CTRL, Key::P),
    ("web_link", "Add a web link (in a note)", CTRL, Key::K),
    ("math", "Insert a math expression (in a note)", CTRL, Key::M),
];

/// The first action that works only in a note.
const IN_NOTE: usize = 15;

/// Number of rebindable actions.
pub(crate) const N: usize = ACTIONS.len();

pub(crate) struct Keybinds {
    /// The shortcut of each action, in `ACTIONS` order.
    pub(crate) keys: [KeyboardShortcut; N],
    /// The action waiting for its new keys (Help's shortcuts page).
    pub(crate) recording: Option<usize>,
    /// Its config file's name (another one in tests).
    file: &'static str,
}

fn default_key(a: usize) -> KeyboardShortcut {
    let (_, _, m, k) = ACTIONS[a];
    KeyboardShortcut::new(m, k)
}

/// `Ctrl+Shift+Tab`; `parse` reads it back.
pub(crate) fn format(s: KeyboardShortcut) -> String {
    let m = s.modifiers;
    let mut out = String::new();
    for (on, name) in [
        (m.command || m.ctrl, "Ctrl+"),
        (m.shift, "Shift+"),
        (m.alt, "Alt+"),
    ] {
        if on {
            out.push_str(name);
        }
    }
    out + s.logical_key.name()
}

fn parse(s: &str) -> Option<KeyboardShortcut> {
    let mut rest = s.trim();
    let mut m = Modifiers::NONE;
    // prefixes, not split('+'): the key may be "+" itself
    loop {
        if let Some(r) = rest.strip_prefix("Ctrl+") {
            m.command = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Shift+") {
            m.shift = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("Alt+") {
            m.alt = true;
            rest = r;
        } else {
            break;
        }
    }
    let s = KeyboardShortcut::new(m, Key::from_name(rest)?);
    usable(s).then_some(s)
}

/// Needs Ctrl or Alt (or an F key), else it would eat typed text.
pub(crate) fn usable(s: KeyboardShortcut) -> bool {
    let m = s.modifiers;
    m.command
        || m.ctrl
        || m.alt
        || s.logical_key.name().len() > 1 && s.logical_key.name().starts_with('F')
}

/// The pressed keys as a shortcut (Ctrl and Cmd both become `command`).
pub(crate) fn pressed_shortcut(key: Key, m: Modifiers) -> KeyboardShortcut {
    KeyboardShortcut::new(
        Modifiers {
            alt: m.alt,
            shift: m.shift,
            command: m.command || m.ctrl,
            ..Modifiers::NONE
        },
        key,
    )
}

/// Consumes presses of exactly `s` (extra Shift or Alt don't match, unlike egui's
/// `consume_shortcut`, so no order between actions is needed).
pub(crate) fn consume(i: &mut InputState, s: KeyboardShortcut) -> bool {
    let n = i.events.len();
    i.events.retain(|e| {
        !matches!(e, Event::Key { key, pressed: true, modifiers, .. }
            if *key == s.logical_key && modifiers.matches_exact(s.modifiers))
    });
    i.events.len() != n
}

impl Keybinds {
    pub(crate) fn load() -> Self {
        Self::load_from("keybinds")
    }

    fn load_from(file: &'static str) -> Self {
        let mut keys = std::array::from_fn(default_key);
        let text = std::fs::read_to_string(config_file(file)).unwrap_or_default();
        for line in text.lines() {
            let Some((name, key)) = line.split_once('=') else {
                continue;
            };
            if let (Some(a), Some(s)) =
                (ACTIONS.iter().position(|a| a.0 == name.trim()), parse(key))
            {
                keys[a] = s;
            }
        }
        Self {
            keys,
            recording: None,
            file,
        }
    }

    /// Saves the actions whose keys aren't the default.
    fn save(&self) {
        let lines: Vec<String> = (0..N)
            .filter(|&a| self.keys[a] != default_key(a))
            .map(|a| format!("{} = {}", ACTIONS[a].0, format(self.keys[a])))
            .collect();
        write_config(config_file(self.file), &lines.join("\n"));
    }

    /// Gives action `a` the keys `s`; an action that had them gets `a`'s old keys.
    pub(crate) fn set(&mut self, a: usize, s: KeyboardShortcut) {
        if let Some(b) = self.keys.iter().position(|k| *k == s) {
            self.keys[b] = self.keys[a];
        }
        self.keys[a] = s;
        self.save();
    }

    pub(crate) fn is_default(&self, a: usize) -> bool {
        self.keys[a] == default_key(a)
    }

    pub(crate) fn reset(&mut self, a: usize) {
        self.set(a, default_key(a));
    }

    /// Which actions were pressed this frame (consumed), in `ACTIONS` order.
    pub(crate) fn pressed(&self, i: &mut InputState, in_note: bool) -> [bool; N] {
        std::array::from_fn(|a| (in_note || a < IN_NOTE) && consume(i, self.keys[a]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_parse_round_trip() {
        for a in 0..N {
            let s = default_key(a);
            assert_eq!(parse(&format(s)), Some(s), "{}", ACTIONS[a].0);
        }
        let plus = KeyboardShortcut::new(CTRL, Key::Plus);
        assert_eq!(parse(&format(plus)), Some(plus));
        assert_eq!(parse("Ctrl+Shift+Tab"), Some(default_key(7)));
        assert_eq!(parse("S"), None, "would eat typed text");
        assert_eq!(parse("Ctrl+Nope"), None);
        assert!(parse("F5").is_some());
    }

    #[test]
    fn set_swaps_and_saves() {
        // not "keybinds": UI tests running meanwhile load that one
        let mut k = Keybinds::load_from("keybinds-test");
        let save = k.keys[0];
        let new_note = k.keys[1];
        k.set(1, save);
        assert_eq!((k.keys[0], k.keys[1]), (new_note, save));
        assert_eq!(
            Keybinds::load_from("keybinds-test").keys,
            k.keys,
            "kept in the file"
        );
        k.reset(1);
        assert!((0..N).all(|a| k.is_default(a)));
        assert_eq!(Keybinds::load_from("keybinds-test").keys, k.keys);
    }

    #[test]
    fn consume_is_exact() {
        let mut i = InputState::default();
        let key = |m| Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: m,
        };
        i.events = vec![key(CTRL_SHIFT)];
        assert!(
            !consume(&mut i, default_key(8)),
            "Ctrl+Tab ≠ Ctrl+Shift+Tab"
        );
        assert!(consume(&mut i, default_key(7)));
        assert!(i.events.is_empty());
    }
}
