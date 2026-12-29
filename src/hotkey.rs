//! Hotkey strings ("Ctrl+Alt+R", "Ctrl+Num1", "Mouse4", "F13") ⇄ key codes.
//!
//! Pure parsing, no Windows calls, so it is unit-tested on its own.

use std::fmt;

pub const MOD_CTRL: u8 = 1;
pub const MOD_ALT: u8 = 2;
pub const MOD_SHIFT: u8 = 4;
pub const MOD_WIN: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// Windows virtual-key code.
    Key(u16),
    /// Mouse button: 1 = left, 2 = right, 3 = middle, 4 = back (XButton1), 5 = forward (XButton2).
    Mouse(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub mods: u8,
    pub trigger: Trigger,
}

// A few Windows virtual-key codes (WinUser.h).
const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_PAUSE: u16 = 0x13;
const VK_CAPITAL: u16 = 0x14;
const VK_ESCAPE: u16 = 0x1B;
const VK_SPACE: u16 = 0x20;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_SNAPSHOT: u16 = 0x2C;
const VK_INSERT: u16 = 0x2D;
const VK_DELETE: u16 = 0x2E;
const VK_NUMPAD0: u16 = 0x60;
const VK_MULTIPLY: u16 = 0x6A;
const VK_ADD: u16 = 0x6B;
const VK_SUBTRACT: u16 = 0x6D;
const VK_DECIMAL: u16 = 0x6E;
const VK_DIVIDE: u16 = 0x6F;
const VK_F1: u16 = 0x70;
const VK_NUMLOCK: u16 = 0x90;
const VK_SCROLL: u16 = 0x91;
const VK_MEDIA_NEXT: u16 = 0xB0;
const VK_MEDIA_PREV: u16 = 0xB1;
const VK_MEDIA_STOP: u16 = 0xB2;
const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;

/// Virtual keys of the modifier keys themselves (generic, left and right).
pub fn modifier_of_vk(vk: u16) -> u8 {
    match vk {
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT,
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,
        0x12 | 0xA4 | 0xA5 => MOD_ALT,
        0x5B | 0x5C => MOD_WIN,
        _ => 0,
    }
}

const NAMED: &[(&str, u16)] = &[
    ("Backspace", VK_BACK),
    ("Tab", VK_TAB),
    ("Enter", VK_RETURN),
    ("Pause", VK_PAUSE),
    ("CapsLock", VK_CAPITAL),
    ("Esc", VK_ESCAPE),
    ("Space", VK_SPACE),
    ("PageUp", VK_PRIOR),
    ("PageDown", VK_NEXT),
    ("End", VK_END),
    ("Home", VK_HOME),
    ("Left", VK_LEFT),
    ("Up", VK_UP),
    ("Right", VK_RIGHT),
    ("Down", VK_DOWN),
    ("PrintScreen", VK_SNAPSHOT),
    ("Insert", VK_INSERT),
    ("Delete", VK_DELETE),
    ("NumMul", VK_MULTIPLY),
    ("NumAdd", VK_ADD),
    ("NumSub", VK_SUBTRACT),
    ("NumDot", VK_DECIMAL),
    ("NumDiv", VK_DIVIDE),
    ("NumLock", VK_NUMLOCK),
    ("ScrollLock", VK_SCROLL),
    ("MediaNext", VK_MEDIA_NEXT),
    ("MediaPrev", VK_MEDIA_PREV),
    ("MediaStop", VK_MEDIA_STOP),
    ("MediaPlayPause", VK_MEDIA_PLAY_PAUSE),
];

const ALIASES: &[(&str, &str)] = &[
    ("escape", "Esc"),
    ("return", "Enter"),
    ("del", "Delete"),
    ("ins", "Insert"),
    ("pgup", "PageUp"),
    ("pgdn", "PageDown"),
    ("prtsc", "PrintScreen"),
    ("break", "Pause"),
    ("numpad*", "NumMul"),
    ("numpad+", "NumAdd"),
    ("numpad-", "NumSub"),
    ("numpad.", "NumDot"),
    ("numpad/", "NumDiv"),
];

fn key_from_name(name: &str) -> Option<u16> {
    let lower = name.to_ascii_lowercase();
    let canon = ALIASES.iter().find(|(a, _)| *a == lower).map(|(_, c)| c.to_ascii_lowercase()).unwrap_or(lower);
    if let Some(&(_, vk)) = NAMED.iter().find(|(n, _)| n.to_ascii_lowercase() == canon) {
        return Some(vk);
    }
    let b = canon.as_bytes();
    // Single letter or digit.
    if b.len() == 1 && (b[0].is_ascii_alphabetic() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u16);
    }
    // F1..F24
    if let Some(n) = canon.strip_prefix('f').and_then(|r| r.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(VK_F1 + n - 1);
        }
    }
    // Num0..Num9 / Numpad0..Numpad9
    let num = canon.strip_prefix("numpad").or_else(|| canon.strip_prefix("num"));
    if let Some(n) = num.and_then(|r| r.parse::<u16>().ok()) {
        if n <= 9 {
            return Some(VK_NUMPAD0 + n);
        }
    }
    None
}

fn key_name(vk: u16) -> String {
    if let Some((n, _)) = NAMED.iter().find(|(_, v)| *v == vk) {
        return n.to_string();
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        v if (VK_F1..VK_F1 + 24).contains(&v) => format!("F{}", v - VK_F1 + 1),
        v if (VK_NUMPAD0..=VK_NUMPAD0 + 9).contains(&v) => format!("Num{}", v - VK_NUMPAD0),
        v => format!("VK{v:#04X}"),
    }
}

impl Hotkey {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.is_empty() {
            return Err("empty hotkey".into());
        }
        let mut mods = 0u8;
        let mut trigger = None;
        for part in s.split('+').map(str::trim) {
            if part.is_empty() {
                return Err(format!("\"{s}\": empty key name (use NumAdd for the + key)"));
            }
            let m = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => MOD_CTRL,
                "alt" => MOD_ALT,
                "shift" => MOD_SHIFT,
                "win" | "super" | "meta" => MOD_WIN,
                _ => 0,
            };
            if m != 0 {
                mods |= m;
                continue;
            }
            if trigger.is_some() {
                return Err(format!("\"{s}\": only one key besides Ctrl/Alt/Shift/Win is allowed"));
            }
            let lower = part.to_ascii_lowercase();
            let mouse = match lower.as_str() {
                "mouse1" | "lmb" => Some(1),
                "mouse2" | "rmb" => Some(2),
                "mouse3" | "mmb" => Some(3),
                "mouse4" | "xbutton1" => Some(4),
                "mouse5" | "xbutton2" => Some(5),
                _ => None,
            };
            trigger = Some(match mouse {
                Some(b) => Trigger::Mouse(b),
                None => Trigger::Key(key_from_name(part).ok_or_else(|| format!("\"{s}\": unknown key \"{part}\""))?),
            });
        }
        let trigger = trigger.ok_or_else(|| format!("\"{s}\": needs a key, not only modifiers"))?;
        Ok(Self { mods, trigger })
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, name) in [(MOD_CTRL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
            if self.mods & bit != 0 {
                write!(f, "{name}+")?;
            }
        }
        match self.trigger {
            Trigger::Key(vk) => write!(f, "{}", key_name(vk)),
            Trigger::Mouse(b) => write!(f, "Mouse{b}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Hotkey {
        Hotkey::parse(s).unwrap()
    }

    #[test]
    fn parses_spec_examples() {
        assert_eq!(p("Ctrl+Alt+R"), Hotkey { mods: MOD_CTRL | MOD_ALT, trigger: Trigger::Key(b'R' as u16) });
        assert_eq!(p("Ctrl+Num1"), Hotkey { mods: MOD_CTRL, trigger: Trigger::Key(VK_NUMPAD0 + 1) });
        assert_eq!(p("Mouse4"), Hotkey { mods: 0, trigger: Trigger::Mouse(4) });
        assert_eq!(p("Ctrl+1").trigger, Trigger::Key(b'1' as u16));
    }

    #[test]
    fn is_case_and_space_insensitive_and_round_trips() {
        assert_eq!(p(" ctrl + shift + f13 "), p("Ctrl+Shift+F13"));
        for s in ["Ctrl+Alt+R", "Ctrl+Num1", "Mouse5", "Shift+F24", "Alt+PageDown", "Win+Space", "NumAdd"] {
            assert_eq!(p(s).to_string(), s);
            assert_eq!(p(&p(s).to_string()), p(s));
        }
        assert_eq!(p("Escape"), p("Esc"));
        assert_eq!(p("Numpad7"), p("Num7"));
    }

    #[test]
    fn rejects_bad_input() {
        for s in ["", "Ctrl", "Ctrl+Alt", "A+B", "Ctrl+Banana", "Ctrl++", "F25"] {
            assert!(Hotkey::parse(s).is_err(), "{s} should fail");
        }
        assert!(Hotkey::parse("Ctrl+Mouse1").is_ok());
        assert!(Hotkey::parse("Mouse1").is_ok()); // allowed for the wheel key; the hook protects our own windows
    }

    #[test]
    fn modifier_vks() {
        assert_eq!(modifier_of_vk(0xA2), MOD_CTRL);
        assert_eq!(modifier_of_vk(0xA5), MOD_ALT);
        assert_eq!(modifier_of_vk(0x41), 0);
    }
}
