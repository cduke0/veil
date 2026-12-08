//! Password fields from UI Automation, including ones the user revealed.
//!
//! `IsPassword` goes false when "show password" turns a field into plain
//! text, so fields are remembered:
//! - by UIA RuntimeId (stable while the element lives) once seen as a
//!   password field;
//! - by position: an edit field appearing where a remembered password field
//!   just was, in the same window, takes over its identity (some toolkits
//!   recreate the element when the input type changes);
//! - by name / AutomationId heuristics in common languages, for fields that
//!   were never masked (e.g. opened already revealed).
//!
//! Names and ids are matched here and never stored or logged.

use std::collections::HashMap;

use veil_core::Rect;
use veil_core::scene::WindowId;

/// Seen with `IsPassword == true`.
pub const CONF_MASKED: f32 = 0.95;
/// Remembered password field, now plain text (revealed).
pub const CONF_REVEALED: f32 = 0.9;
/// Same place as a password field that just disappeared.
pub const CONF_POSITION: f32 = 0.85;
/// Edit field whose name or id says "password".
pub const CONF_NAMED: f32 = 0.8;

/// How long a remembered field survives without being seen.
pub const FORGET_AFTER_MS: u64 = 10 * 60 * 1000;
/// How recently a field must have been seen for the position match.
pub const POSITION_MATCH_MS: u64 = 15_000;

/// One UIA element as seen in a scan.
#[derive(Clone, Copy)]
pub struct FieldObservation<'a> {
    pub window: WindowId,
    pub runtime_id: &'a [i32],
    pub rect: Rect,
    pub is_password: bool,
    pub is_edit: bool,
    pub name: &'a str,
    pub automation_id: &'a str,
}

#[derive(Debug, Clone)]
struct Known {
    rect: Rect,
    last_seen_ms: u64,
}

#[derive(Debug, Default)]
pub struct PasswordMemory {
    known: HashMap<(WindowId, Vec<i32>), Known>,
}

impl PasswordMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Should this element be hidden as a password field? Returns the
    /// confidence, and remembers the field when it is one.
    pub fn observe(&mut self, obs: &FieldObservation<'_>, now_ms: u64) -> Option<f32> {
        let key = (obs.window, obs.runtime_id.to_vec());
        let remembered = !obs.runtime_id.is_empty() && self.known.contains_key(&key);

        let confidence = if obs.is_password {
            Some(CONF_MASKED)
        } else if remembered {
            Some(CONF_REVEALED)
        } else if !obs.is_edit {
            None
        } else if self.position_match(obs, now_ms) {
            Some(CONF_POSITION)
        } else if name_suggests_password(obs.name)
            || automation_id_suggests_password(obs.automation_id)
        {
            Some(CONF_NAMED)
        } else {
            None
        };

        if confidence.is_some() && !obs.runtime_id.is_empty() {
            self.known.insert(
                key,
                Known {
                    rect: obs.rect,
                    last_seen_ms: now_ms,
                },
            );
        }
        confidence
    }

    fn position_match(&self, obs: &FieldObservation<'_>, now_ms: u64) -> bool {
        self.known.iter().any(|((w, id), k)| {
            *w == obs.window
                && id.as_slice() != obs.runtime_id
                && now_ms.saturating_sub(k.last_seen_ms) <= POSITION_MATCH_MS
                && close(&k.rect, &obs.rect, 6)
        })
    }

    /// Forget everything about a window that closed.
    pub fn forget_window(&mut self, window: WindowId) {
        self.known.retain(|(w, _), _| *w != window);
    }

    /// Drop fields not seen for a long time.
    pub fn prune(&mut self, now_ms: u64) {
        self.known
            .retain(|_, k| now_ms.saturating_sub(k.last_seen_ms) <= FORGET_AFTER_MS);
    }

    pub fn clear(&mut self) {
        self.known.clear();
    }
}

fn close(a: &Rect, b: &Rect, tol: i32) -> bool {
    (a.x - b.x).abs() <= tol
        && (a.y - b.y).abs() <= tol
        && (a.w - b.w).abs() <= tol
        && (a.h - b.h).abs() <= tol
}

/// Words for "password" (and PIN / passphrase) in common languages. Matched
/// as substrings of the lowercased accessible name.
const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passwort",
    "passwd",
    "passphrase",
    "pass phrase",
    "passcode",
    "pincode",
    "pin code",
    "contraseña",
    "contrasena",
    "contrasinal",
    "mot de passe",
    "senha",
    "wachtwoord",
    "lösenord",
    "losenord",
    "adgangskode",
    "passord",
    "salasana",
    "hasło",
    "haslo",
    "heslo",
    "jelszó",
    "jelszo",
    "parolă",
    "şifre",
    "sifre",
    "lozinka",
    "geslo",
    "slaptažodis",
    "salasõna",
    "пароль",
    "парола",
    "лозинка",
    "κωδικός πρόσβασης",
    "συνθηματικό",
    "סיסמה",
    "סיסמא",
    "كلمة المرور",
    "كلمة السر",
    "رمز عبور",
    "पासवर्ड",
    "รหัสผ่าน",
    "mật khẩu",
    "kata sandi",
    "kata laluan",
    "パスワード",
    "暗証番号",
    "密码",
    "密碼",
    "口令",
    "비밀번호",
    "암호",
];

/// Does an accessible name look like a password / PIN field label?
pub fn name_suggests_password(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_lowercase();
    if PASSWORD_WORDS.iter().any(|w| lower.contains(w)) {
        return true;
    }
    // "PIN" as a whole word ("Enter PIN", "PIN:").
    lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| tok == "pin")
}

/// Does an AutomationId (often the DOM id) look like a password field?
pub fn automation_id_suggests_password(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let lower = id.to_ascii_lowercase();
    if [
        "password",
        "passwd",
        "passwort",
        "pwd",
        "passphrase",
        "passcode",
        "pincode",
    ]
    .iter()
    .any(|w| lower.contains(w))
    {
        return true;
    }
    // Split camelCase and separators: "loginPass", "user-pin", "txt_pass".
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in id.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
        .iter()
        .any(|t| t == "pass" || t == "pin" || t == "pw")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs<'a>(
        id: &'a [i32],
        is_password: bool,
        name: &'a str,
        aid: &'a str,
    ) -> FieldObservation<'a> {
        FieldObservation {
            window: 100,
            runtime_id: id,
            rect: Rect::new(10, 10, 200, 30),
            is_password,
            is_edit: true,
            name,
            automation_id: aid,
        }
    }

    #[test]
    fn masked_field_is_hidden_and_remembered() {
        let mut m = PasswordMemory::new();
        let id = [42, 1, 7];
        assert_eq!(m.observe(&obs(&id, true, "", ""), 0), Some(CONF_MASKED));
        // "Show password": same element, now plain text.
        assert_eq!(
            m.observe(&obs(&id, false, "", ""), 1000),
            Some(CONF_REVEALED)
        );
    }

    #[test]
    fn unrelated_edit_is_not_hidden() {
        let mut m = PasswordMemory::new();
        let mut o = obs(&[1, 2], false, "Search", "q");
        o.rect = Rect::new(500, 500, 200, 30);
        assert_eq!(m.observe(&o, 0), None);
        assert!(m.known.is_empty());
    }

    #[test]
    fn recreated_element_matched_by_position() {
        let mut m = PasswordMemory::new();
        assert!(m.observe(&obs(&[1, 1], true, "", ""), 0).is_some());
        // New RuntimeId at the same place shortly after.
        let mut o = obs(&[1, 2], false, "", "");
        o.rect = Rect::new(12, 11, 198, 30);
        assert_eq!(m.observe(&o, 2000), Some(CONF_POSITION));
        // Too late: no position match.
        let mut m = PasswordMemory::new();
        m.observe(&obs(&[1, 1], true, "", ""), 0);
        assert_eq!(
            m.observe(&obs(&[1, 3], false, "", ""), POSITION_MATCH_MS + 1),
            None
        );
    }

    #[test]
    fn position_match_is_per_window() {
        let mut m = PasswordMemory::new();
        m.observe(&obs(&[1, 1], true, "", ""), 0);
        let mut o = obs(&[9, 9], false, "", "");
        o.window = 200;
        assert_eq!(m.observe(&o, 10), None);
    }

    #[test]
    fn names_in_many_languages() {
        for name in [
            "Password",
            "Confirm password",
            "Passwort eingeben",
            "Mot de passe",
            "Contraseña",
            "Senha",
            "Wachtwoord",
            "Hasło",
            "Пароль",
            "パスワード",
            "密码",
            "비밀번호",
            "Enter PIN",
            "PIN:",
        ] {
            assert!(name_suggests_password(name), "{name}");
        }
        for name in [
            "Search",
            "Email",
            "Username",
            "Pinned items",
            "Spinner",
            "Passport number",
        ] {
            assert!(!name_suggests_password(name), "{name}");
        }
    }

    #[test]
    fn automation_ids() {
        for id in [
            "password",
            "login_password",
            "pwd",
            "txtPass",
            "user-pin",
            "current-password",
            "pw",
        ] {
            assert!(automation_id_suggests_password(id), "{id}");
        }
        for id in ["", "email", "passport", "bypassCache", "spinner", "q"] {
            assert!(!automation_id_suggests_password(id), "{id}");
        }
    }

    #[test]
    fn named_field_hidden_without_ispassword() {
        let mut m = PasswordMemory::new();
        assert_eq!(
            m.observe(&obs(&[5], false, "Password", ""), 0),
            Some(CONF_NAMED)
        );
        // And it's remembered by id after a rename.
        assert_eq!(
            m.observe(&obs(&[5], false, "", ""), 10),
            Some(CONF_REVEALED)
        );
    }

    #[test]
    fn non_edit_needs_ispassword() {
        let mut m = PasswordMemory::new();
        let mut o = obs(&[3], false, "Forgot password?", "");
        o.is_edit = false;
        assert_eq!(m.observe(&o, 0), None);
    }

    #[test]
    fn forget_and_prune() {
        let mut m = PasswordMemory::new();
        m.observe(&obs(&[1], true, "", ""), 0);
        let mut other = obs(&[2], true, "", "");
        other.window = 7;
        m.observe(&other, FORGET_AFTER_MS);
        m.forget_window(7);
        assert_eq!(m.known.len(), 1);
        m.prune(FORGET_AFTER_MS + 1);
        assert!(m.known.is_empty());
    }
}
