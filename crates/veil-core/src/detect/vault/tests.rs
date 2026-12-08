//! Matcher tests. Every value here is made up, and the key-shaped ones carry
//! "fake" so nobody mistakes them for real secrets.

use std::sync::Arc;

use super::*;
use crate::config::Config;
use crate::detect::{
    DetectorSet, OcrLine, OcrWord, PasteGuard, TextContext, TextLayout, TextOrigin,
};
use crate::geometry::Rect;

const PASSWORD: &str = "Tr0ub4dor&3xFAKE";
/// A generated-looking key (assembled so it never sits in the source whole).
fn key() -> String {
    format!("vaultfake_{}", "9fQ2xLm7Rt4KpZ8wNc3VbY6hJd")
}

fn hits(m: &VaultMatcher, text: &str) -> Vec<(String, f32)> {
    let mut found: Vec<(String, f32)> = m
        .find(text)
        .into_iter()
        .map(|h| (text[h.range].to_string(), h.confidence))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn one(values: &[&str]) -> VaultMatcher {
    VaultMatcher::new(values.iter().copied())
}

#[test]
fn values_too_short_or_long_are_refused() {
    assert_eq!(check_value(""), Err(ValueProblem::Empty));
    assert_eq!(check_value("abc12"), Err(ValueProblem::TooShort));
    assert_eq!(
        check_value(&"x".repeat(MAX_CHARS + 1)),
        Err(ValueProblem::TooLong)
    );
    assert_eq!(check_value("fake42"), Ok(Matching::WholeWord));
    assert_eq!(check_value(PASSWORD), Ok(Matching::Full));
    // Mostly symbols: too few letters and digits for tolerant matching.
    assert_eq!(check_value("@#%^&*()"), Ok(Matching::ExactOnly));
    assert_eq!(check_value("a-b-c-d"), Ok(Matching::ExactOnly));
    assert_eq!(normalize_value("  fake-secret-1\r\n"), "fake-secret-1");
    assert_eq!(length_class("fake42"), LengthClass::Short);
    assert_eq!(length_class(PASSWORD), LengthClass::Medium);
    assert_eq!(length_class(&key()), LengthClass::Long);
    assert_eq!(normalize_label("  Bank\tlogin \u{7}"), "Banklogin");
    assert_eq!(
        normalize_label(&"L".repeat(200)).chars().count(),
        MAX_LABEL_CHARS
    );
    // The matcher skips what can't be saved, and duplicates.
    let m = one(&["abc", PASSWORD, PASSWORD, "  "]);
    assert_eq!(m.len(), 1);
}

#[test]
fn finds_a_value_exactly() {
    let m = one(&[PASSWORD]);
    let text = format!("login: jane / password {PASSWORD} ok");
    assert_eq!(hits(&m, &text), vec![(PASSWORD.to_string(), CONF_EXACT)]);
    // Inside a longer token too (it's still the secret on screen).
    let text = format!("x{PASSWORD}y");
    assert_eq!(hits(&m, &text), vec![(PASSWORD.to_string(), CONF_EXACT)]);
    assert!(hits(&m, "Tr0ub4dor and nothing else").is_empty());
}

#[test]
fn finds_a_value_up_to_ocr_noise() {
    let m = one(&[PASSWORD]);
    for shown in [
        "tr0ub4dor&3xfake",   // case
        "TROUB4DOR&3XFAKE",   // case and O for 0
        "Tr0ub4dor & 3xFAKE", // spacing
        "Tr0ub4dor 3xFAKE",   // & read as a space
        "Tr0ub4dor&3xFAK E",  // a space inside a word
        "Tr0ub4dor83xFAKE",   // & read as 8: one misread
    ] {
        let text = format!("pw {shown} end");
        let found = hits(&m, &text);
        assert_eq!(found.len(), 1, "{shown}: {found:?}");
        assert_eq!(found[0].0, shown.trim());
        assert!(found[0].1 >= CONF_ONE_EDIT, "{shown}");
    }
    // Look-alikes both ways: 1/l/I/|/!, 5/S/$, 8/B, 2/Z, rn/m, vv/w.
    let m = one(&["Imm0rtal-5wan-82FAKE"]);
    for shown in [
        "lrnrnortal-Svvan-BZFAKE",
        "|mmOrtal_$wan_8ZFAKE",
        "Imm0rtal 5wan 82FAKE",
        "imm0rtal5wan82fake",
    ] {
        let found = hits(&m, &format!("({shown})"));
        assert_eq!(found, vec![(shown.to_string(), CONF_TOLERANT)], "{shown}");
    }
    // Diacritics and full-width letters fold too.
    let m = one(&["Café-Señor-FAKE9"]);
    assert_eq!(hits(&m, "cafe senor fake9").len(), 1);
    assert_eq!(hits(&m, "ＣＡＦＥ-ＳＥÑＯＲ-ＦＡＫＥ９").len(), 1);
}

#[test]
fn one_misread_extra_or_missing_character() {
    let k = "q8Zr2LmX0vB7nK4tW9cD";
    let m = one(&[k]);
    for shown in [
        "q8Zr2LmX0vB7nK4tW9cO",  // last character misread
        "q8Zr2LmX0vX7nK4tW9cD",  // one in the middle
        "q8Zr2LmX0vB7nnK4tW9cD", // one extra
        "q8Zr2LmX0vB7K4tW9cD",   // one missing
        "x8Zr2LmX0vB7nK4tW9cD",  // the first misread
        "8Zr2LmX0vB7nK4tW9cD",   // the first missing
        "q8Zr2LmX0vB7nK4tW9c",   // the last missing
    ] {
        let found = hits(&m, &format!("key: {shown} ."));
        assert_eq!(found, vec![(shown.to_string(), CONF_ONE_EDIT)], "{shown}");
    }
    // Two misreads in a short value: not that value.
    assert!(
        hits(&m, "q8Zr2LmXXvB7nK4tWXcD")
            .iter()
            .all(|(_, c)| *c < CONF_ONE_EDIT)
    );
    // Short values get no misread allowance.
    let m = one(&["fake-pw-77"]);
    assert!(hits(&m, "fake-pw-78").is_empty());
}

#[test]
fn a_long_key_cut_short_is_found_in_part() {
    let k = key();
    let m = one(&[&k]);
    // The start, with an ellipsis.
    let shown = &k[..22];
    let text = format!("Secret key: {shown}… (click to reveal)");
    assert_eq!(hits(&m, &text), vec![(shown.to_string(), CONF_PARTIAL)]);
    // The middle of a scrolled field.
    let middle = &k[14..30];
    let text = format!("[ …{middle}… ]");
    assert_eq!(hits(&m, &text), vec![(middle.to_string(), CONF_PARTIAL)]);
    // The end, after "...".
    let end = &k[k.len() - 14..];
    let text = format!("token ...{end}");
    assert_eq!(hits(&m, &text), vec![(end.to_string(), CONF_PARTIAL)]);
}

#[test]
fn parts_need_to_stand_alone_look_generated_and_be_long_enough() {
    let k = key();
    let m = one(&[&k]);
    // Too short a run (11 of 36 characters).
    let text = format!("{}…", &k[..11]);
    assert!(hits(&m, &text).is_empty(), "{text}");
    // 12 letters and digits are enough.
    let text = format!("{}…", &k[..13]);
    assert_eq!(hits(&m, &text).len(), 1, "{text}");
    // Glued to other letters: a different token that shares a stretch.
    let text = format!("zz{}", &k[10..30]);
    assert!(hits(&m, &text).is_empty());
    let text = format!("{}zzzz", &k[..24]);
    assert!(hits(&m, &text).is_empty());
    // Passphrases made of words must show whole.
    let phrase = "correct horse battery staple fake";
    let m = one(&[phrase]);
    assert!(hits(&m, "a correct horse battery here").is_empty());
    assert_eq!(
        hits(&m, "Correct Horse Battery Staple Fake"),
        vec![(
            "Correct Horse Battery Staple Fake".to_string(),
            CONF_TOLERANT
        )]
    );
    // A link sharing its start with a saved link isn't a part of it.
    let m = one(&["https://example.com/reset?token=FAKE8f3k2Lq9"]);
    assert!(hits(&m, "see https://example.com/reset?help=1 for help").is_empty());
}

#[test]
fn short_values_only_match_as_a_whole_word() {
    let m = one(&["fake42"]);
    assert_eq!(
        hits(&m, "pin fake42"),
        vec![("fake42".to_string(), CONF_EXACT)]
    );
    assert_eq!(
        hits(&m, "pin: fake42!"),
        vec![("fake42".to_string(), CONF_EXACT)]
    );
    assert_eq!(
        hits(&m, "(FAKE42)"),
        vec![("FAKE42".to_string(), CONF_TOLERANT)]
    );
    assert!(hits(&m, "xfake42").is_empty());
    assert!(hits(&m, "fake421").is_empty());
    assert!(hits(&m, "fake42abc").is_empty());
}

#[test]
fn symbol_values_match_only_exactly() {
    let v = "@#%^&*()!";
    let m = one(&[v]);
    assert_eq!(
        hits(&m, &format!("pw: {v} ")),
        vec![(v.to_string(), CONF_EXACT)]
    );
    assert!(hits(&m, "pw: @# %^&*()!").is_empty());
    // Short symbol values stand alone too.
    let m = one(&["&*(^%$"]);
    assert!(hits(&m, "a&*(^%$b").is_empty());
    assert_eq!(hits(&m, "a &*(^%$ b").len(), 1);
}

#[test]
fn several_values_at_once() {
    let k = key();
    let m = one(&[PASSWORD, &k, "fake42", "q8Zr2LmX0vB7nK4tW9cD"]);
    let text =
        format!("user fake42 logged in with {PASSWORD}\nAPI_KEY={k}\nold: q8Zr2LmX0vB7nK4tW9cD\n");
    let found = hits(&m, &text);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(found.iter().all(|(_, c)| *c == CONF_EXACT));
}

#[test]
fn debug_never_prints_a_value() {
    let m = one(&[PASSWORD]);
    let dbg = format!("{m:?}");
    assert!(dbg.contains("entries: 1"));
    assert!(!dbg.contains("Tr0ub"));
    let hit = &m.find(PASSWORD)[0];
    assert!(!format!("{hit:?}").contains("Tr0ub"));
}

#[test]
fn never_panics_on_odd_text_or_values() {
    let odd = [
        "é́́ combining ̈marks",
        "\u{0}\u{1}\u{fffd}\r\n\t",
        "ｆｕｌｌ ｗｉｄｔｈ ９９９",
        "🔑🔑🔑 Tr0ub4dor&3xFAKE 🔑",
        "ﬁﬂ ligatures ǅ titlecase İstanbul",
        "",
        " ",
    ];
    let m = one(&[PASSWORD, "İstanbul-Fake-1", "🔑🔑🔑🔑🔑🔑", "ǅǅǅǅǅǅǅǅ"]);
    for text in odd {
        let _ = m.find(text);
    }
    // Deterministic pseudo-random text over a small alphabet that keeps
    // seeding grams.
    let alphabet: Vec<char> = "Tr0ub4dor&3xFAKE é…-_ ".chars().collect();
    let mut x = 0x2545_f491_u64;
    for _ in 0..200 {
        let len = (x % 120) as usize;
        let text: String = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                alphabet[(x % alphabet.len() as u64) as usize]
            })
            .collect();
        for h in m.find(&text) {
            assert!(text.get(h.range.clone()).is_some());
        }
    }
}

fn ctx(origin: TextOrigin) -> TextContext<'static> {
    TextContext {
        origin,
        ..TextContext::default()
    }
}

#[test]
fn detector_set_reports_vault_secret_and_never_hide_does_not_win() {
    let config = Config {
        never_hide: vec!["Tr0ub".into(), PASSWORD.into()],
        ..Config::default()
    };
    let vault = Arc::new(one(&[PASSWORD]));
    let set = DetectorSet::new(&config).with_vault(Some(vault.clone()));
    let text = format!("hello {PASSWORD} bye");
    let found = set.scan(&text, &ctx(TextOrigin::Uia));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].category, Category::VaultSecret);
    assert_eq!(found[0].detector, "vault_secret");
    assert_eq!(&text[found[0].range.clone()], PASSWORD);
    // Every strictness hides a vault match.
    for strictness in [
        crate::config::Strictness::Relaxed,
        crate::config::Strictness::Balanced,
        crate::config::Strictness::Paranoid,
    ] {
        let mut c = Config {
            strictness,
            ..Config::default()
        };
        // Even with the category switched "off" (it's always on).
        c.categories.insert(Category::VaultSecret, false);
        let set = DetectorSet::new(&c).with_vault(Some(vault.clone()));
        let found = set.scan("pw TROUB4DOR 3XFAKE", &ctx(TextOrigin::Ocr));
        assert_eq!(found.len(), 1, "{strictness:?}");
    }
    // Without a vault nothing changes.
    let set = DetectorSet::new(&Config::default());
    assert!(
        set.scan(&text, &ctx(TextOrigin::Uia))
            .iter()
            .all(|d| d.category != Category::VaultSecret)
    );
}

fn word(text: &str, x: i32, y: i32) -> OcrWord {
    OcrWord {
        text: text.into(),
        rect: Rect::new(x, y, 12 * text.chars().count() as i32, 20),
    }
}

#[test]
fn ocr_layout_covers_a_value_split_over_words() {
    let vault = Arc::new(one(&[PASSWORD]));
    let set = DetectorSet::new(&Config::default()).with_vault(Some(vault));
    // OCR split the value at the ampersand.
    let layout = TextLayout {
        lines: vec![OcrLine {
            words: vec![
                word("password:", 0, 0),
                word("Tr0ub4dor", 130, 0),
                word("&3xFAKE", 250, 0),
                word("(shown)", 350, 0),
            ],
        }],
    };
    let found = set.scan_layout(&layout, &ctx(TextOrigin::Ocr));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].category, Category::VaultSecret);
    let r = found[0].rects[0];
    assert!(r.x <= 130 && r.right() >= 250 + 12 * 7, "{r:?}");
    assert!(r.right() < 350 + 5, "the next word stays visible: {r:?}");
}

#[test]
fn paste_guard_reports_a_vault_secret() {
    let vault = Arc::new(one(&["plain words fake value"]));
    let guard = PasteGuard::new(&Config::default()).with_vault(Some(vault));
    assert_eq!(
        guard.check("meeting notes: plain words fake value, see you"),
        vec![Category::VaultSecret]
    );
    assert!(guard.check("nothing secret in here at all").is_empty());
    let guard = PasteGuard::new(&Config::default()).with_vault(Some(Arc::new(one(&[PASSWORD]))));
    // A lone password is a password and a vault secret.
    assert_eq!(
        guard.check(PASSWORD),
        vec![Category::Password, Category::VaultSecret]
    );
}

/// Dozens of values over 20k characters: one folded pass and a lookup per
/// position, so this stays a small part of a scan.
#[test]
fn matching_dozens_of_values_is_fast() {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let alnum: Vec<char> = "abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"
        .chars()
        .collect();
    let values: Vec<String> = (0..MAX_ENTRIES)
        .map(|i| {
            let len = 8 + (i * 7) % 56;
            let body: String = (0..len)
                .map(|_| alnum[(next() % alnum.len() as u64) as usize])
                .collect();
            format!("fk{body}")
        })
        .collect();
    let m = VaultMatcher::new(values.iter().map(String::as_str));
    assert_eq!(m.len(), MAX_ENTRIES);
    let block = "Order #100234 shipped to 42 Wallaby Way on Tuesday. export API_KEY=q8Zr2LmX0vB7nK4tW9cD\n\
                 The quick brown fox jumps over the lazy dog while the team reviews the plan.\n\
                 Version 1.2.3.4 released; see https://example.com/docs?page=2&sort=desc\n";
    let mut text = String::new();
    let mut planted = 0;
    while text.len() < 20_000 {
        text.push_str(block);
        if planted < 5 {
            text.push_str(&values[planted * 9]);
            text.push('\n');
            planted += 1;
        }
    }
    assert_eq!(m.find(&text).len(), 5);
    let best = (0..7)
        .map(|_| {
            let start = std::time::Instant::now();
            std::hint::black_box(m.find(std::hint::black_box(&text)));
            start.elapsed()
        })
        .min()
        .unwrap_or_default();
    eprintln!(
        "vault: {} values over {} bytes: {best:?}",
        m.len(),
        text.len()
    );
    let limit = if cfg!(debug_assertions) {
        std::time::Duration::from_millis(500)
    } else {
        std::time::Duration::from_millis(3)
    };
    assert!(best < limit, "vault matching took {best:?}");
}
