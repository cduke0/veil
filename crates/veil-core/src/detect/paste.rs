//! The paste guard: does text the user is about to paste into a chat hold a
//! secret? The Discord mod asks (through the engine's `paste.check`) before a
//! password, a key or token, a private key, a seed phrase or a value saved in
//! the secrets vault goes into a message box.
//!
//! Two looks at the text:
//! - the regular detectors, reading it as typed text (`Clipboard` origin),
//!   keeping only the secret kinds, plus the secrets vault when the engine
//!   has one ([`PasteGuard::with_vault`]);
//! - one check that only makes sense for a paste: the whole paste is a single
//!   password-like or random-looking token, the way it is when it was copied
//!   from a password manager or a developer dashboard.
//!
//! Only categories come out: never the text, a range or a detector id.

use std::collections::BTreeMap;

use crate::category::Category;
use crate::config::{Config, Strictness};

use super::checksum::entropy;
use super::{DetectorSet, TextContext, TextOrigin};

/// What the paste guard asks about, in the order it reports them. New kinds
/// go at the end (the Discord mod mirrors this list).
pub const PASTE_CATEGORIES: &[Category] = &[
    Category::Password,
    Category::ApiKey,
    Category::PrivateKey,
    Category::SeedPhrase,
    Category::VaultSecret,
];

/// Longest paste looked at, in bytes. Anything after it is not checked.
pub const MAX_PASTE_BYTES: usize = 512 * 1024;

/// Shortest and longest paste that counts as one password-like token.
const TOKEN_MIN: usize = 8;
const TOKEN_MAX: usize = 128;

/// Detectors set up for pastes. Holds the user's never-hide list, so, like
/// [`DetectorSet`], it has no `Debug` impl.
pub struct PasteGuard {
    set: DetectorSet,
}

impl PasteGuard {
    /// Every secret kind is looked for whatever the category switches say:
    /// those decide what is hidden on stream, while the paste guard has a
    /// switch of its own. Every other kind is switched off, so it is dropped
    /// before overlapping finds are merged: a password that overlaps a more
    /// confident card number or IBAN is still a password here. Strictness is
    /// the user's, but never laxer than Balanced (a question in chat costs
    /// less than a cover on stream), and the never-hide list still applies.
    /// Personal words are left out: they aren't secrets.
    pub fn new(config: &Config) -> Self {
        let strictness = match config.strictness {
            Strictness::Paranoid => Strictness::Paranoid,
            Strictness::Balanced | Strictness::Relaxed => Strictness::Balanced,
        };
        let categories: BTreeMap<Category, bool> = Category::ALL
            .iter()
            .map(|&c| (c, PASTE_CATEGORIES.contains(&c)))
            .collect();
        let tuned = Config {
            strictness,
            categories,
            never_hide: config.never_hide.clone(),
            ..Config::default()
        };
        Self {
            set: DetectorSet::new(&tuned),
        }
    }

    /// Also report values saved in the secrets vault (`vault_secret`).
    pub fn with_vault(mut self, vault: Option<std::sync::Arc<super::VaultMatcher>>) -> Self {
        self.set = self.set.with_vault(vault);
        self
    }

    /// The secret kinds found in `text`, in [`PASTE_CATEGORIES`] order, each
    /// once. Empty when nothing was found. Only the first
    /// [`MAX_PASTE_BYTES`] are looked at.
    pub fn check(&self, text: &str) -> Vec<Category> {
        let text = &text[..floor_char_boundary(text, MAX_PASTE_BYTES)];
        if text.trim().is_empty() {
            return Vec::new();
        }
        let ctx = TextContext {
            origin: TextOrigin::Clipboard,
            ..TextContext::default()
        };
        let mut found: Vec<Category> = self
            .set
            .scan(text, &ctx)
            .into_iter()
            .map(|d| d.category)
            .filter(|c| PASTE_CATEGORIES.contains(c))
            .collect();
        let token = text.trim();
        if let Some(c) = lone_token(token)
            && !self.set.never_hides(token)
        {
            found.push(c);
        }
        PASTE_CATEGORIES
            .iter()
            .copied()
            .filter(|c| found.contains(c))
            .collect()
    }
}

fn floor_char_boundary(s: &str, max: usize) -> usize {
    if s.len() <= max {
        return s.len();
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Lower,
    Upper,
    Digit,
    /// `_`, `-` and `.`: they join words in names, so they don't make a
    /// token look like a password by themselves.
    Joiner,
    Symbol,
}

fn class(b: u8) -> Class {
    match b {
        b'a'..=b'z' => Class::Lower,
        b'A'..=b'Z' => Class::Upper,
        b'0'..=b'9' => Class::Digit,
        b'_' | b'-' | b'.' => Class::Joiner,
        _ => Class::Symbol,
    }
}

/// The whole paste is one token that looks like a password (letters, digits
/// and symbols mixed up) or a random key with no known prefix. `token` is
/// already trimmed.
fn lone_token(token: &str) -> Option<Category> {
    let b = token.as_bytes();
    if !(TOKEN_MIN..=TOKEN_MAX).contains(&b.len())
        || !token.is_ascii()
        || b.iter()
            .any(|c| c.is_ascii_whitespace() || c.is_ascii_control())
        || structured(token)
    {
        return None;
    }
    let has = |k: Class| b.iter().any(|&c| class(c) == k);
    let (lower, upper, digit, symbol) = (
        has(Class::Lower),
        has(Class::Upper),
        has(Class::Digit),
        has(Class::Symbol),
    );
    // How often the kind of character changes from one to the next: words
    // and names change rarely ("CoolGuy99"), generated secrets all the time.
    let switches = b.windows(2).filter(|w| class(w[0]) != class(w[1])).count();
    let mix = switches as f32 / (b.len() - 1) as f32;
    let h = entropy(b);
    let letters = b.iter().filter(|c| c.is_ascii_alphabetic()).count();
    let digits = b.iter().filter(|c| c.is_ascii_digit()).count();

    // Every kind of character: a typical generated or typed password.
    if lower && upper && digit && symbol && mix >= 0.25 && h >= 2.5 {
        return Some(Category::Password);
    }
    // Letters, digits and symbols in one case ("p@ssw0rd123").
    if (lower || upper)
        && digit
        && symbol
        && b.len() >= 10
        && letters >= 2
        && digits >= 2
        && mix >= 0.4
        && h >= 2.8
    {
        return Some(Category::Password);
    }
    // A long random mix of upper case, lower case and digits.
    if lower && upper && digit && b.len() >= 16 && mix >= 0.45 && h >= 3.5 {
        return Some(if b.len() >= 24 {
            Category::ApiKey
        } else {
            Category::Password
        });
    }
    None
}

/// Shapes a single pasted token often has that aren't secrets: links,
/// addresses, paths, file names, versions, mentions, Discord markup and
/// code.
fn structured(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    if l.contains("://") || l.starts_with("www.") || l.starts_with("mailto:") {
        return true;
    }
    let first = t.as_bytes()[0];
    // Mentions, hashtags, colours and channel names (#general, @someone).
    if matches!(first, b'@' | b'#')
        && t[1..]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
    {
        return true;
    }
    // Discord markup: <@id>, <#id>, <:emoji:id>, <t:time:R>, :emoji:, ||spoiler||.
    if (t.starts_with('<') && t.ends_with('>'))
        || (t.starts_with(':') && t.ends_with(':'))
        || (t.starts_with("||") && t.ends_with("||"))
    {
        return true;
    }
    // Paths.
    if t.starts_with('/')
        || t.starts_with("~/")
        || t.starts_with("./")
        || t.starts_with("..")
        || t.starts_with("\\\\")
        || (t.len() > 2 && t.as_bytes()[1] == b':' && matches!(t.as_bytes()[2], b'\\' | b'/'))
    {
        return true;
    }
    // An email address.
    if let Some((user, domain)) = t.split_once('@')
        && !user.is_empty()
        && domain.contains('.')
        && !domain.contains('@')
        && domain
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    {
        return true;
    }
    // A file name: "Report_Final(2).PDF".
    if let Some((_, ext)) = t.rsplit_once('.')
        && (2..=5).contains(&ext.len())
        && ext.as_bytes()[0].is_ascii_alphabetic()
        && ext.bytes().all(|c| c.is_ascii_alphanumeric())
    {
        return true;
    }
    // A version: 1.2.3, v2.0.1-beta.
    let v = l.strip_prefix('v').unwrap_or(&l);
    let core = v.split(['-', '+']).next().unwrap_or("");
    if core.contains('.')
        && core
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    // Code: a call or index on a name, or operators.
    const OPERATORS: &[&str] = &["=>", "::", "->", "==", "!=", "&&", "||", ";"];
    if OPERATORS.iter().any(|o| t.contains(o)) {
        return true;
    }
    let name_end = t
        .bytes()
        .position(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'.')))
        .unwrap_or(t.len());
    if name_end > 0
        && first.is_ascii_alphabetic()
        && matches!(t.as_bytes().get(name_end), Some(b'(' | b'['))
        && matches!(t.as_bytes().last(), Some(b')' | b']'))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic fixtures, assembled at runtime so source scanners don't
    // mistake them for real credentials.

    fn guard() -> PasteGuard {
        PasteGuard::new(&Config::default())
    }

    fn check(text: &str) -> Vec<Category> {
        guard().check(text)
    }

    #[test]
    fn a_secret_overlapping_a_more_confident_find_is_still_asked_about() {
        // Each value is also a better-scoring card number or IBAN (standard
        // test values): merged first, the password would be dropped.
        for value in ["4111 1111 1111 1111", "GB82WEST12345698765432"] {
            let text = format!("password: {value}");
            assert_eq!(check(&text), [Category::Password], "{text}");
        }
        // A card number on its own isn't a paste the guard asks about.
        assert!(check("4111 1111 1111 1111").is_empty());
    }

    #[test]
    fn keys_and_tokens() {
        let gh = format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
        assert_eq!(check(&gh), [Category::ApiKey]);
        assert_eq!(
            check(&format!("here you go: {gh} thanks")),
            [Category::ApiKey]
        );
        let env = format!("API_KEY={}\nDEBUG=true", "q8Zr2LmX0vB7nK4tFAKEfake");
        assert_eq!(check(&env), [Category::ApiKey]);
    }

    #[test]
    fn private_keys_and_seed_phrases() {
        let pem = format!(
            "-----BEGIN {k}-----\nMIIEowIBAAKCAQEAFAKEFAKEFAKEFAKE\nFAKEFAKEFAKEFAKEFAKEFAKEFAKE0000\n-----END {k}-----",
            k = "RSA PRIVATE KEY"
        );
        assert_eq!(check(&pem), [Category::PrivateKey]);
        let seed = "legal winner thank year wave sausage worth useful legal winner thank yellow";
        assert_eq!(check(seed), [Category::SeedPhrase]);
    }

    #[test]
    fn passwords_typed_out_or_alone() {
        assert_eq!(check("password: Tr0ub4dor&3x"), [Category::Password]);
        for pw in [
            "Tr0ub4dor&3x",
            "P@ssw0rd!",
            "x9#Lm2$Qa",
            "p@ssw0rd123",
            "  Kx7!qP2zR  ",
        ] {
            assert_eq!(check(pw), [Category::Password], "{pw}");
        }
        // A random mix of letters and digits: short is a password, long a key.
        assert_eq!(check("q8Zr2LmX0vB7nK4t"), [Category::Password]);
        assert_eq!(check("q8Zr2LmX0vB7nK4tW1cY6hJ3"), [Category::ApiKey]);
    }

    #[test]
    fn several_kinds_come_in_a_fixed_order_once() {
        let gh = format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
        let text = format!(
            "{}\npassword=Tr0ub4dor&3x\ntoken={gh}\nghp2={gh}",
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        );
        assert_eq!(
            check(&text),
            [Category::Password, Category::ApiKey, Category::SeedPhrase]
        );
    }

    #[test]
    fn everyday_pastes_pass() {
        for text in [
            "",
            "   ",
            "lol",
            "hello there, how are you?",
            "https://example.com/some/Path?q=Ab1!x",
            "www.example.com/Ab1!",
            "someone@example.com",
            "@User123",
            "#general",
            "#FF00AA",
            "<:Pog:100000000000000001>",
            "<t:1700000000:R>",
            ":thumbsup:",
            "||Spoiler1!||",
            "Report_Final(2).PDF",
            "C:\\Users\\Example\\Documents",
            "/usr/local/bin",
            "v1.2.3-beta",
            "10.0.0.1",
            "2024-01-05T10:00",
            "CoolGuy99GamingChannel",
            "cool_guy_99",
            "hello_world2",
            "user.name99",
            "iPhone15Pro",
            "COVID19Vaccine",
            "getUser(id)",
            "items[0].Name",
            "a==b",
            "x => x + 1",
            "123456789",
            "abcdefghijklmnop",
            "3f786850e387550fdab836ed7e6dc881de23001b",
            "日本語のテキスト",
            "Привет, мир! 2024",
        ] {
            assert!(check(text).is_empty(), "{text:?} -> {:?}", check(text));
        }
    }

    #[test]
    fn category_switches_dont_turn_it_off_but_never_hide_does() {
        let mut c = Config::default();
        for cat in PASTE_CATEGORIES {
            c.categories.insert(*cat, false);
        }
        c.strictness = Strictness::Relaxed;
        let g = PasteGuard::new(&c);
        let gh = format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
        assert_eq!(g.check(&gh), [Category::ApiKey]);
        assert_eq!(g.check("Tr0ub4dor&3x"), [Category::Password]);

        c.never_hide = vec!["Tr0ub4dor&3x".into()];
        let g = PasteGuard::new(&c);
        assert!(g.check("Tr0ub4dor&3x").is_empty());
    }

    #[test]
    fn long_pastes_are_cut_on_a_char_boundary() {
        let gh = format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
        let mut text = "é".repeat(MAX_PASTE_BYTES); // two bytes each
        text.push_str(&gh);
        assert!(check(&text).is_empty(), "only the first part is looked at");
        let text = format!("{gh} {}", "a".repeat(MAX_PASTE_BYTES * 2));
        assert_eq!(check(&text), [Category::ApiKey]);
    }
}
