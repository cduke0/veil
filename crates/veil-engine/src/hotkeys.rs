//! Global hotkeys: parsing "Ctrl+Shift+F12"-style strings from the config,
//! and turning the config into a registration plan.
//!
//! Registration itself (`RegisterHotKey` on a message thread) lives in
//! [`crate::winmsg`]; it reports failures (another app owns the combination)
//! back as health checks. Two Veil actions bound to the same keys are a
//! conflict: the first keeps it, the second is reported.
//!
//! Syntax: modifiers `Ctrl`/`Control`, `Alt`, `Shift`, `Win`/`Super`/`Meta`
//! (any order, case-insensitive) joined with `+` to exactly one key: `F1`–`F24`,
//! `A`–`Z`, `0`–`9`, `Space`, `Enter`, `Tab`, `Esc`, `Backspace`, `Delete`,
//! `Insert`, `Home`, `End`, `PageUp`, `PageDown`, `Up`/`Down`/`Left`/`Right`,
//! `PrintScreen`, `Pause`, `ScrollLock`, `Numpad0`–`Numpad9`, `NumpadAdd`,
//! `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`, and
//! the punctuation keys `; = , - . / \` [ ] \ '` (also `Plus`, `Minus`, ...).
//! An empty string means "unbound". Keys that type text need Ctrl, Alt or Win.

use std::fmt;

use veil_core::config::Hotkeys;
use veil_protocol::{Check, HotkeyAction};

/// Modifier bits as RegisterHotKey wants them.
pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code.
    pub vk: u16,
}

impl Hotkey {
    pub fn modifiers(&self) -> u32 {
        let mut m = 0;
        if self.alt {
            m |= MOD_ALT;
        }
        if self.ctrl {
            m |= MOD_CONTROL;
        }
        if self.shift {
            m |= MOD_SHIFT;
        }
        if self.win {
            m |= MOD_WIN;
        }
        m
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.win {
            f.write_str("Win+")?;
        }
        match key_name(self.vk) {
            Some(n) => f.write_str(&n),
            None => write!(f, "VK{:02X}", self.vk),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyParseError {
    #[error("\"{0}\" isn't a key Veil knows")]
    UnknownKey(String),
    #[error("there's no key after the modifiers")]
    MissingKey,
    #[error("only one key can follow the modifiers")]
    TooManyKeys,
    #[error("this key types text, so it needs Ctrl, Alt or Win")]
    NeedsModifier,
}

enum Token {
    Ctrl,
    Alt,
    Shift,
    Win,
    Key(u16),
}

fn token(t: &str) -> Result<Token, HotkeyParseError> {
    let lower = t.to_ascii_lowercase();
    Ok(match lower.as_str() {
        "ctrl" | "control" | "ctl" => Token::Ctrl,
        "alt" | "option" => Token::Alt,
        "shift" => Token::Shift,
        "win" | "windows" | "super" | "meta" | "cmd" | "command" => Token::Win,
        _ => Token::Key(key_from_name(t).ok_or_else(|| HotkeyParseError::UnknownKey(t.into()))?),
    })
}

/// Parse a hotkey string. `Ok(None)` for an empty (unbound) string.
pub fn parse_hotkey(input: &str) -> Result<Option<Hotkey>, HotkeyParseError> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(None);
    }
    // "Ctrl++" means Ctrl and the "+"/"=" key.
    let (body, plus_key) = match s.strip_suffix("++") {
        Some(rest) => (rest, true),
        None if s == "+" => ("", true),
        None => (s, false),
    };
    let mut hk = Hotkey {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
        vk: 0,
    };
    let mut key: Option<u16> = plus_key.then_some(VK_OEM_PLUS);
    for part in body.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match token(part)? {
            Token::Ctrl => hk.ctrl = true,
            Token::Alt => hk.alt = true,
            Token::Shift => hk.shift = true,
            Token::Win => hk.win = true,
            Token::Key(vk) => {
                if key.replace(vk).is_some() {
                    return Err(HotkeyParseError::TooManyKeys);
                }
            }
        }
    }
    hk.vk = key.ok_or(HotkeyParseError::MissingKey)?;
    if types_text(hk.vk) && !(hk.ctrl || hk.alt || hk.win) {
        return Err(HotkeyParseError::NeedsModifier);
    }
    if !bare_ok(hk.vk) && hk.modifiers() == 0 {
        return Err(HotkeyParseError::NeedsModifier);
    }
    Ok(Some(hk))
}

const VK_OEM_PLUS: u16 = 0xBB;

const NAMED: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("Enter", 0x0D),
    ("Return", 0x0D),
    ("Tab", 0x09),
    ("Esc", 0x1B),
    ("Escape", 0x1B),
    ("Backspace", 0x08),
    ("Delete", 0x2E),
    ("Del", 0x2E),
    ("Insert", 0x2D),
    ("Ins", 0x2D),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PgUp", 0x21),
    ("PageDown", 0x22),
    ("PgDn", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("ArrowLeft", 0x25),
    ("ArrowUp", 0x26),
    ("ArrowRight", 0x27),
    ("ArrowDown", 0x28),
    ("PrintScreen", 0x2C),
    ("PrtSc", 0x2C),
    ("PrtScn", 0x2C),
    ("Pause", 0x13),
    ("Break", 0x13),
    ("ScrollLock", 0x91),
    ("NumpadMultiply", 0x6A),
    ("NumpadAdd", 0x6B),
    ("NumpadSubtract", 0x6D),
    ("NumpadDecimal", 0x6E),
    ("NumpadDivide", 0x6F),
    (";", 0xBA),
    ("Semicolon", 0xBA),
    ("=", 0xBB),
    ("Plus", 0xBB),
    ("Equal", 0xBB),
    ("Equals", 0xBB),
    (",", 0xBC),
    ("Comma", 0xBC),
    ("-", 0xBD),
    ("Minus", 0xBD),
    (".", 0xBE),
    ("Period", 0xBE),
    ("/", 0xBF),
    ("Slash", 0xBF),
    ("`", 0xC0),
    ("Backquote", 0xC0),
    ("Grave", 0xC0),
    ("[", 0xDB),
    ("BracketLeft", 0xDB),
    ("\\", 0xDC),
    ("Backslash", 0xDC),
    ("]", 0xDD),
    ("BracketRight", 0xDD),
    ("'", 0xDE),
    ("Quote", 0xDE),
];

/// Virtual-key code for a key name (case-insensitive).
pub fn key_from_name(name: &str) -> Option<u16> {
    let n = name.trim();
    let upper = n.to_ascii_uppercase();
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(u16::from(c));
        }
    }
    if let Some(num) = upper.strip_prefix('F')
        && let Ok(k) = num.parse::<u16>()
        && (1..=24).contains(&k)
    {
        return Some(0x70 + k - 1);
    }
    for prefix in ["NUMPAD", "NUM"] {
        if let Some(d) = upper.strip_prefix(prefix)
            && d.len() == 1
            && let Some(d) = d.chars().next().and_then(|c| c.to_digit(10))
        {
            return Some(0x60 + d as u16);
        }
    }
    NAMED
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(n))
        .map(|(_, vk)| *vk)
}

/// Canonical name for a virtual-key code.
pub fn key_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(vk as u8).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        0x60..=0x69 => Some(format!("Numpad{}", vk - 0x60)),
        _ => NAMED
            .iter()
            .find(|(_, k)| *k == vk)
            .map(|(n, _)| (*n).to_string()),
    }
}

/// Keys that produce text (or edit it) when pressed with only Shift.
fn types_text(vk: u16) -> bool {
    matches!(vk,
        0x08 | 0x09 | 0x0D | 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xC0 | 0xDB..=0xDE)
}

/// Keys that may be bound without any modifier.
fn bare_ok(vk: u16) -> bool {
    matches!(vk, 0x70..=0x87 | 0x2C | 0x13 | 0x91)
}

/// Every action in a fixed order (registration ids are index + 1; new
/// actions go at the end).
pub const ACTIONS: [HotkeyAction; 9] = [
    HotkeyAction::Panic,
    HotkeyAction::Pause,
    HotkeyAction::PickHide,
    HotkeyAction::HideFrontApp,
    HotkeyAction::Preview,
    HotkeyAction::Highlights,
    HotkeyAction::ProtectionOff,
    HotkeyAction::Spotlight,
    HotkeyAction::Reveal,
];

pub fn action_name(a: HotkeyAction) -> &'static str {
    match a {
        HotkeyAction::Panic => "panic",
        HotkeyAction::Pause => "pause",
        HotkeyAction::PickHide => "pick_hide",
        HotkeyAction::HideFrontApp => "hide_front_app",
        HotkeyAction::Preview => "preview",
        HotkeyAction::Highlights => "highlights",
        HotkeyAction::ProtectionOff => "protection_off",
        HotkeyAction::Spotlight => "spotlight",
        HotkeyAction::Reveal => "reveal",
    }
}

fn configured(h: &Hotkeys, a: HotkeyAction) -> &str {
    match a {
        HotkeyAction::Panic => &h.panic,
        HotkeyAction::Pause => &h.pause,
        HotkeyAction::PickHide => &h.pick_hide,
        HotkeyAction::HideFrontApp => &h.hide_front_app,
        HotkeyAction::Preview => &h.preview,
        HotkeyAction::Highlights => &h.highlights,
        HotkeyAction::ProtectionOff => &h.protection_off,
        HotkeyAction::Spotlight => &h.spotlight,
        HotkeyAction::Reveal => &h.reveal,
    }
}

pub fn check_id(a: HotkeyAction) -> String {
    format!("hotkey.{}", action_name(a))
}

fn problem(a: HotkeyAction, message: String) -> Check {
    Check {
        id: check_id(a),
        ok: false,
        critical: false,
        message,
    }
}

/// What to register, plus checks for strings that can't be registered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotkeyPlan {
    pub bindings: Vec<(HotkeyAction, Hotkey)>,
    pub problems: Vec<Check>,
}

pub fn plan(h: &Hotkeys) -> HotkeyPlan {
    let mut out = HotkeyPlan::default();
    for a in ACTIONS {
        match parse_hotkey(configured(h, a)) {
            Ok(None) => {}
            Ok(Some(k)) => match out.bindings.iter().find(|(_, other)| *other == k) {
                Some((owner, _)) => out.problems.push(problem(
                    a,
                    format!(
                        "{k} is already used by Veil's {} hotkey",
                        action_name(*owner)
                    ),
                )),
                None => out.bindings.push((a, k)),
            },
            Err(e) => out
                .problems
                .push(problem(a, format!("Hotkey not set: {e}"))),
        }
    }
    out
}

/// Something that can (re)register the global hotkeys.
pub trait HotkeyControl: Send + Sync {
    /// Replace every registration with `bindings`. Results are reported
    /// asynchronously through the engine's `on_hotkeys_registered`.
    fn apply(&self, bindings: Vec<(HotkeyAction, Hotkey)>);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hk(s: &str) -> Hotkey {
        parse_hotkey(s).unwrap().unwrap()
    }

    #[test]
    fn parses_defaults_and_round_trips() {
        let k = hk("Ctrl+Shift+F12");
        assert!(k.ctrl && k.shift && !k.alt && !k.win);
        assert_eq!(k.vk, 0x7B);
        assert_eq!(k.modifiers(), MOD_CONTROL | MOD_SHIFT);
        assert_eq!(k.to_string(), "Ctrl+Shift+F12");
        let d = Hotkeys::default();
        // Panic, pause and pick-to-hide are on by default; the rest start unset.
        let set: Vec<&String> = [
            &d.panic,
            &d.pause,
            &d.pick_hide,
            &d.hide_front_app,
            &d.preview,
            &d.highlights,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
        assert_eq!(set.len(), 3);
        for s in set {
            assert_eq!(hk(s).to_string(), *s);
        }
    }

    #[test]
    fn modifiers_any_order_and_case() {
        assert_eq!(hk("shift + CONTROL + f1"), hk("Ctrl+Shift+F1"));
        assert_eq!(hk("Win+Alt+K").to_string(), "Alt+Win+K");
        assert_eq!(hk("super+meta+x"), hk("Win+X"));
    }

    #[test]
    fn key_coverage() {
        assert_eq!(hk("F24").vk, 0x87);
        assert_eq!(hk("Ctrl+A").vk, 0x41);
        assert_eq!(hk("Ctrl+7").vk, 0x37);
        assert_eq!(hk("Ctrl+Alt+Numpad5").vk, 0x65);
        assert_eq!(hk("Ctrl+Num0").vk, 0x60);
        assert_eq!(hk("Ctrl+PageDown").vk, 0x22);
        assert_eq!(hk("Ctrl+Esc").vk, 0x1B);
        assert_eq!(hk("Ctrl+Space").vk, 0x20);
        assert_eq!(hk("Ctrl+/").vk, 0xBF);
        assert_eq!(hk("Ctrl+Minus").vk, 0xBD);
        assert_eq!(hk("Ctrl++").vk, 0xBB);
        assert_eq!(hk("Ctrl+Plus").to_string(), "Ctrl+=");
        assert_eq!(hk("PrintScreen").vk, 0x2C);
        assert_eq!(hk("Shift+Pause").vk, 0x13);
        assert_eq!(hk("Alt+Numpad9").to_string(), "Alt+Numpad9");
    }

    #[test]
    fn rejects_bad_strings() {
        assert_eq!(parse_hotkey("").unwrap(), None);
        assert_eq!(parse_hotkey("   ").unwrap(), None);
        assert_eq!(
            parse_hotkey("Ctrl+Shift"),
            Err(HotkeyParseError::MissingKey)
        );
        assert_eq!(parse_hotkey("Ctrl+A+B"), Err(HotkeyParseError::TooManyKeys));
        assert!(matches!(
            parse_hotkey("Ctrl+Banana"),
            Err(HotkeyParseError::UnknownKey(_))
        ));
        assert!(matches!(
            parse_hotkey("Ctrl+F25"),
            Err(HotkeyParseError::UnknownKey(_))
        ));
        assert_eq!(parse_hotkey("A"), Err(HotkeyParseError::NeedsModifier));
        assert_eq!(
            parse_hotkey("Shift+A"),
            Err(HotkeyParseError::NeedsModifier)
        );
        assert_eq!(parse_hotkey("Home"), Err(HotkeyParseError::NeedsModifier));
        assert!(parse_hotkey("Shift+Home").unwrap().is_some());
    }

    #[test]
    fn names_round_trip_for_every_known_key() {
        for vk in (0x08u16..=0xDE).filter(|v| key_name(*v).is_some()) {
            let name = key_name(vk).unwrap();
            assert_eq!(key_from_name(&name), Some(vk), "{name}");
        }
    }

    #[test]
    fn plan_reports_conflicts_and_errors() {
        let mut h = Hotkeys::default();
        let p = plan(&h);
        // Panic, pause and pick-to-hide.
        assert_eq!(p.bindings.len(), 3);
        assert!(p.problems.is_empty());

        h.hide_front_app = "Ctrl+Shift+F9".into();
        h.pause = "ctrl+shift+f12".into(); // same as panic
        h.preview = "Ctrl+Nope".into();
        h.highlights = String::new(); // unbound
        let p = plan(&h);
        // Panic, pick-to-hide and hide the front app.
        assert_eq!(p.bindings.len(), 3);
        assert_eq!(p.problems.len(), 2);
        assert_eq!(p.problems[0].id, "hotkey.pause");
        assert!(p.problems[0].message.contains("panic"));
        assert_eq!(p.problems[1].id, "hotkey.preview");
        assert!(p.problems.iter().all(|c| !c.ok && !c.critical));
    }
}
