//! Keyboard shortcuts and remapped keys, as `[keys]` and `[remap]` hold them.
//! `Super+Shift+T = "spawn:kitty"`, `key58 = "key1"` (Caps Lock is Escape).
//! The window "Shortcuts and keys" shows them; the shell runs the shortcuts,
//! the compositor turns the keys.

/// Keys pressed together. `key`: a name of [`key_name`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chord {
    pub sup: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl Chord {
    pub fn parse(text: &str) -> Option<Chord> {
        let mut c = Chord::default();
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = parts.pop().filter(|k| !k.is_empty())?;
        for m in parts {
            match m.to_ascii_lowercase().as_str() {
                "super" | "mod4" | "logo" | "meta" | "win" => c.sup = true,
                "ctrl" | "control" => c.ctrl = true,
                "alt" | "mod1" => c.alt = true,
                "shift" => c.shift = true,
                _ => return None,
            }
        }
        c.key = match key.to_ascii_lowercase().as_str() {
            "enter" => "Return".into(),
            "esc" => "Escape".into(),
            "del" => "Delete".into(),
            _ if key.len() == 1 => key.to_ascii_uppercase(),
            _ => key.into(),
        };
        Some(c)
    }

    /// The same keys; `1..9` is any digit.
    pub fn is(&self, held: &Chord) -> bool {
        let digit = self.key == "1..9" && held.key.len() == 1 && held.key.as_bytes()[0].is_ascii_digit() && held.key != "0";
        (self.sup, self.ctrl, self.alt, self.shift) == (held.sup, held.ctrl, held.alt, held.shift) && (digit || self.key.eq_ignore_ascii_case(&held.key))
    }

    /// Its caps, left to right, as written on a keyboard.
    pub fn caps(&self) -> Vec<String> {
        let mods = [(self.sup, "Super"), (self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")];
        let key = match self.key.as_str() {
            "" => None,
            "Return" => Some("Enter"),
            "Escape" => Some("Esc"),
            "BackSpace" => Some("Backspace"),
            "Left" => Some("←"),
            "Right" => Some("→"),
            "Up" => Some("↑"),
            "Down" => Some("↓"),
            "1..9" => Some("1–9"),
            "Space" => Some("Space bar"),
            k => SIGNS.iter().find(|s| s.1 == k).map(|s| s.2).or(Some(k)),
        };
        mods.iter().filter(|m| m.0).map(|m| m.1).chain(key).map(str::to_string).collect()
    }

    /// Alone it would take a letter away from typing.
    pub fn fits(&self) -> bool {
        let types = self.key.len() == 1 || matches!(self.key.as_str(), "Space" | "Return" | "Tab" | "BackSpace" | "Delete" | "Escape" | "Left" | "Right" | "Up" | "Down" | "Home" | "End" | "PageUp" | "PageDown") || SIGNS.iter().any(|s| s.1 == self.key);
        !self.key.is_empty() && (self.sup || self.ctrl || self.alt || !types)
    }
}

impl std::fmt::Display for Chord {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        for (on, name) in [(self.sup, "Super+"), (self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// Signs that a config line cannot hold as they are: keysym, name, cap.
const SIGNS: [(u32, &str, &str); 11] = [
    (0x2d, "minus", "-"),
    (0x3d, "equal", "="),
    (0x2c, "comma", ","),
    (0x2e, "period", "."),
    (0x2f, "slash", "/"),
    (0x5c, "backslash", "\\"),
    (0x3b, "semicolon", ";"),
    (0x27, "apostrophe", "'"),
    (0x60, "grave", "`"),
    (0x5b, "bracketleft", "["),
    (0x5d, "bracketright", "]"),
];

/// Name of a key as `[keys]` writes it, from its keysym without Shift.
/// Keys without a name of their own are their number.
pub fn key_name(sym: u32) -> Option<String> {
    Some(match sym {
        0x61..=0x7a => ((sym - 0x20) as u8 as char).to_string(),
        0x41..=0x5a | 0x30..=0x39 => (sym as u8 as char).to_string(),
        0xffb0..=0xffb9 => ((sym - 0xffb0 + 0x30) as u8 as char).to_string(),
        0x20 => "Space".into(),
        0xff0d | 0xff8d => "Return".into(),
        0xff09 | 0xfe20 => "Tab".into(),
        0xff1b => "Escape".into(),
        0xff08 => "BackSpace".into(),
        0xffff => "Delete".into(),
        0xff63 => "Insert".into(),
        0xff50 => "Home".into(),
        0xff57 => "End".into(),
        0xff55 => "PageUp".into(),
        0xff56 => "PageDown".into(),
        0xff61 => "Print".into(),
        0xff13 => "Pause".into(),
        0xff67 => "Menu".into(),
        0xff51 => "Left".into(),
        0xff52 => "Up".into(),
        0xff53 => "Right".into(),
        0xff54 => "Down".into(),
        0xffbe..=0xffd5 => format!("F{}", sym - 0xffbe + 1),
        // Modifiers and locks are never the key of a chord.
        0 | 0xff7f | 0xff14 | 0xffe1..=0xffee | 0xfe01..=0xfe13 => return None,
        _ => match SIGNS.iter().find(|s| s.0 == sym) {
            Some(s) => s.1.into(),
            None => format!("{sym:#x}"),
        },
    })
}

/// Every key a chord can end with, to be chosen without pressing it: as
/// `[keys]` writes it, and as it is written on the keyboard.
pub fn key_list() -> Vec<(String, String)> {
    let letters = (0x61..=0x7a).chain(0x31..=0x39).chain([0x30]).chain(0xffbe..=0xffd5);
    let others = [0x20, 0xff0d, 0xff09, 0xff1b, 0xff08, 0xffff, 0xff63, 0xff50, 0xff57, 0xff55, 0xff56, 0xff51, 0xff52, 0xff53, 0xff54, 0xff61, 0xff13, 0xff67];
    let names = letters.chain(others).chain(SIGNS.iter().map(|s| s.0)).filter_map(key_name);
    names.map(|n| (n.clone(), Chord { key: n, ..Chord::default() }.caps().pop().unwrap_or_default())).collect()
}

/// Every key and mouse button that has a name, the most wanted first.
pub fn code_list() -> Vec<Code> {
    let mut keys: Vec<Code> = (1..0x100).map(Code::Key).filter(|c| !c.label().starts_with('#')).collect();
    keys.sort_by_key(|c| {
        let l = c.label();
        let one = l.chars().count() == 1 && l.is_ascii();
        let group = if one && l.as_bytes()[0].is_ascii_alphabetic() { 1 } else if one && l.as_bytes()[0].is_ascii_digit() { 2 } else if one { 4 } else if l.starts_with('F') && l[1..].parse::<u8>().is_ok() { 3 } else { 0 };
        (group, if group == 1 || group == 2 { l.as_bytes()[0] as u32 } else { 0 })
    });
    keys.into_iter().chain((LEFT_BUTTON..LEFT_BUTTON + 5).map(Code::Button)).collect()
}

/// What LeafyUI itself can do for a shortcut, besides the steps of
/// `automation::DO` (written `do:STEP`).
pub const ACTIONS: &[(&str, &str)] = &[
    ("launcher", "Start"),
    ("search", "Search"),
    ("spawn:terminal", "Terminal"),
    ("files", "Files"),
    ("settings", "Settings"),
    ("cc", "Control Center"),
    ("clips", "Clipboard"),
    ("emoji", "Emoji"),
    ("area", "Screenshot of an area"),
    ("desktop", "Show the desktop"),
    ("close", "Close the window"),
    ("maximize", "Maximize the window"),
    ("minimize", "Minimize the window"),
    ("focus:left", "Window on the left"),
    ("focus:right", "Window on the right"),
    ("focus:up", "Window above"),
    ("focus:down", "Window below"),
    ("focus:first", "First column"),
    ("focus:last", "Last column"),
    ("move:left", "Move the window left"),
    ("move:right", "Move the window right"),
    ("move:up", "Move the window up"),
    ("move:down", "Move the window down"),
    ("resize:left", "Window edge to the left"),
    ("resize:right", "Window edge to the right"),
    ("resize:up", "Window edge up"),
    ("resize:down", "Window edge down"),
    ("float", "Let the window float"),
    ("fullscreen", "Full screen"),
    ("split", "Turn the split"),
    ("width", "Next window width"),
    ("center", "Center the column"),
    ("stack:left", "Join the column on the left"),
    ("stack:right", "Join the column on the right"),
    ("layout", "Next window layout"),
    ("workspace", "Workspace with this number"),
    ("send", "Send to the workspace with this number"),
    ("workspace:next", "Next workspace"),
    ("workspace:prev", "Previous workspace"),
    ("console", "Console screen"),
    ("monitor", "Task manager"),
    ("power", "Power"),
];

/// Shortcuts that work without a line in `[keys]`; taken off, they need one
/// that says `none`.
pub const BUILT_IN: &[(&str, &str)] = &[
    ("Super+Return", "spawn:terminal"),
    ("Super+D", "launcher"),
    ("Super+Space", "search"),
    ("Super+Q", "close"),
    ("Super+V", "clips"),
    ("Super+period", "emoji"),
    ("Super+G", "console"),
    ("Super+Left", "focus:left"),
    ("Super+Right", "focus:right"),
    ("Super+Up", "focus:up"),
    ("Super+Down", "focus:down"),
    ("Super+Home", "focus:first"),
    ("Super+End", "focus:last"),
    ("Super+Shift+Left", "move:left"),
    ("Super+Shift+Right", "move:right"),
    ("Super+Shift+Up", "move:up"),
    ("Super+Shift+Down", "move:down"),
    ("Super+Ctrl+Left", "resize:left"),
    ("Super+Ctrl+Right", "resize:right"),
    ("Super+Ctrl+Up", "resize:up"),
    ("Super+Ctrl+Down", "resize:down"),
    ("Super+minus", "resize:left"),
    ("Super+equal", "resize:right"),
    ("Super+bracketleft", "stack:left"),
    ("Super+bracketright", "stack:right"),
    ("Super+F", "maximize"),
    ("Super+Shift+F", "fullscreen"),
    ("Super+Shift+Space", "float"),
    ("Super+J", "split"),
    ("Super+R", "width"),
    ("Super+C", "center"),
    ("Super+PageDown", "workspace:next"),
    ("Super+PageUp", "workspace:prev"),
    ("Super+1..9", "workspace"),
    ("Super+Shift+1..9", "send"),
    ("Super+Shift+S", "area"),
    ("Print", "do:shot"),
    ("Ctrl+Escape", "monitor"),
];

/// A key or a mouse button by its evdev number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Key(u32),
    Button(u32),
}

pub const LEFT_BUTTON: u32 = 0x110;

impl Code {
    pub fn parse(s: &str) -> Option<Code> {
        let s = s.trim();
        match (s.strip_prefix("key"), s.strip_prefix("btn")) {
            (Some(n), _) => n.parse().ok().filter(|n| (1..0x300).contains(n)).map(Code::Key),
            (_, Some(n)) => n.parse().ok().filter(|n| (0x110..0x120).contains(n)).map(Code::Button),
            _ => None,
        }
    }

    /// What is written on it (US keyboard); a sentence word is in English.
    pub fn label(self) -> String {
        const ROWS: [(u32, &str); 4] = [(2, "1234567890-="), (16, "QWERTYUIOP[]"), (30, "ASDFGHJKL;'`"), (44, "ZXCVBNM,./")];
        const NAMED: [(u32, &str); 42] = [
            (1, "Esc"), (14, "Backspace"), (15, "Tab"), (28, "Enter"), (29, "Ctrl"), (42, "Shift"), (43, "\\"), (54, "Right Shift"), (55, "Num *"),
            (56, "Alt"), (57, "Space bar"), (58, "Caps Lock"), (69, "Num Lock"), (70, "Scroll Lock"), (87, "F11"), (88, "F12"), (96, "Num Enter"),
            (97, "Right Ctrl"), (99, "Print"), (100, "Right Alt"), (102, "Home"), (103, "↑"), (104, "PageUp"), (105, "←"), (106, "→"),
            (107, "End"), (108, "↓"), (109, "PageDown"), (110, "Insert"), (111, "Delete"), (113, "Mute"), (114, "Volume −"), (115, "Volume +"),
            (119, "Pause"), (125, "Super"), (126, "Right Super"), (127, "Menu"), (163, "Next song"), (164, "Play"), (165, "Previous song"),
            (224, "Brightness −"), (225, "Brightness +"),
        ];
        match self {
            Code::Button(0x111) => "Right button".into(),
            Code::Button(0x112) => "Middle button".into(),
            Code::Button(0x113) => "Back button".into(),
            Code::Button(0x114) => "Forward button".into(),
            Code::Button(LEFT_BUTTON) => "Left button".into(),
            Code::Button(n) => format!("Mouse {}", n - 0x10f),
            Code::Key(n @ 59..=68) => format!("F{}", n - 58),
            Code::Key(n @ 183..=194) => format!("F{}", n - 170),
            Code::Key(n) => ROWS
                .iter()
                .find_map(|(first, row)| row.chars().nth(n.checked_sub(*first)? as usize).map(String::from))
                .or_else(|| NAMED.iter().find(|x| x.0 == n).map(|x| x.1.to_string()))
                .unwrap_or_else(|| format!("#{n}")),
        }
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Code::Key(n) => write!(f, "key{n}"),
            Code::Button(n) => write!(f, "btn{n}"),
        }
    }
}

/// One key turned into others, pressed together; none: it does nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Remap {
    pub from: Code,
    pub to: Vec<Code>,
}

impl Remap {
    pub fn parse(from: &str, to: &str) -> Option<Remap> {
        // Without the left button there would be no way back.
        let from = Code::parse(from).filter(|c| *c != Code::Button(LEFT_BUTTON))?;
        let to = if to.trim() == "none" { Vec::new() } else { to.split('+').map(Code::parse).collect::<Option<Vec<_>>>()? };
        Some(Remap { from, to })
    }

    pub fn target(&self) -> String {
        if self.to.is_empty() { "none".into() } else { self.to.iter().map(Code::to_string).collect::<Vec<_>>().join("+") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_survive_being_written_and_match_only_themselves() {
        for t in ["Super+Return", "Super+Ctrl+Alt+Shift+T", "F5", "Ctrl+minus", "Super+1..9", "Super+0x1008ff41"] {
            assert_eq!(Chord::parse(t).unwrap().to_string(), t);
        }
        let c = |t: &str| Chord::parse(t).unwrap();
        assert!(c("logo + q").is(&c("Super+Q")) && c("win+enter").is(&c("Super+Return")));
        assert!(!c("Super+Q").is(&c("Super+Shift+Q")) && !c("Super+Q").is(&c("Q")));
        assert!(c("Super+1..9").is(&c("Super+3")) && !c("Super+1..9").is(&c("Super+0")));
        assert!(Chord::parse("Hyper+Q").is_none() && Chord::parse("Super+").is_none());
        assert!(!c("A").fits() && !c("Shift+A").fits() && c("Ctrl+A").fits() && c("F5").fits());
        assert_eq!(key_name(0x71).as_deref(), Some("Q"));
        assert_eq!(key_name(0xffc2).as_deref(), Some("F5"));
        assert!(key_name(0xffe1).is_none(), "Shift alone is no shortcut");
        assert!(BUILT_IN.iter().all(|b| Chord::parse(b.0).is_some_and(|c| c.fits())));
    }

    #[test]
    fn keys_can_be_chosen_from_a_list() {
        let (keys, codes) = (key_list(), code_list());
        assert!(keys.iter().any(|k| k.0 == "PageUp") && keys.iter().any(|k| k == &("Left".into(), "←".into())) && keys.iter().any(|k| k.0 == "F24"));
        let all: std::collections::HashSet<_> = keys.iter().map(|k| &k.0).collect();
        assert_eq!(all.len(), keys.len());
        assert!(keys.iter().all(|k| Chord::parse(&format!("Super+{}", k.0)).is_some_and(|c| c.fits() && c.key == k.0)));
        assert!([58, 30, 183, 111].iter().all(|n| codes.contains(&Code::Key(*n))) && codes.contains(&Code::Button(0x114)));
    }

    #[test]
    fn remaps_survive_being_written() {
        for (a, b) in [("key58", "key1"), ("btn276", "key29+key46"), ("key70", "none")] {
            let r = Remap::parse(a, b).unwrap();
            assert_eq!((r.from.to_string().as_str(), r.target().as_str()), (a, b));
        }
        assert!(Remap::parse("btn272", "none").is_none(), "the left button stays");
        assert!(Remap::parse("key58", "volume").is_none());
        let names: Vec<String> = [16, 30, 50, 58, 62, 103].iter().map(|n| Code::Key(*n).label()).collect();
        assert_eq!(names, ["Q", "A", "M", "Caps Lock", "F4", "↑"]);
        assert_eq!(Code::Button(0x114).label(), "Forward button");
    }
}
