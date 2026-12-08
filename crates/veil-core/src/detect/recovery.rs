//! Backup and recovery codes: `recovery_codes`, `bitlocker_key`,
//! `onepassword_secret_key`.
//!
//! Code sheets (GitHub, Discord, Google, Microsoft, Steam, ...) have no
//! checksum, so they need their label: "backup codes", "recovery codes",
//! "scratch codes" and similar. After the label, the first code-shaped token
//! within a short stretch of prose starts a run; the run takes every token
//! of a code's shape (numbering, bullets and "used" marks skipped) and ends
//! at prose. The whole run is one detection, covered as one block on screen.
//!
//! A code-shaped token is 6–40 letters and digits in groups of 3+ joined by
//! dashes ("a1b2c-3d4e5", "R12345", "ABCDE-12345-..."), with at least one
//! digit; letters-only tokens join a run when they have the same shape as a
//! code already in it. Two short groups split by one space ("1234 5678") are
//! one code. Dates are never codes.
//!
//! BitLocker recovery keys (eight groups of six digits, each a multiple of
//! 11) and 1Password Secret Keys ("A3-" + six groups) are matched anywhere.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use crate::category::Category;

use super::context::{Scan, find_label};
use super::personal::looks_like_date;

const LABELS: &[&str] = &[
    "backup code",
    "backup verification code",
    "recovery code",
    "recovery key",
    "emergency code",
    "emergency backup code",
    "scratch code",
    "rescue code",
    "restore code",
    "single-use code",
    "backup key",
    "recovery token",
    "2fa backup",
    "two-factor backup",
];

/// How far after the label the first code may start.
const LEAD_BYTES: usize = 400;
/// Tokens of prose allowed between the label and the first code.
const LEAD_TOKENS: usize = 45;
/// Most codes in one run.
const MAX_CODES: usize = 48;

struct Patterns {
    bitlocker: Regex,
    onepassword: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        bitlocker: re(r"[0-9]{6}(?:-[0-9]{6}){7}"),
        onepassword: re(r"A3-[A-Z0-9]{6}-[A-Z0-9]{6}(?:-[A-Z0-9]{5}){4}"),
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    if !s.has_digit {
        return;
    }
    let p = patterns();
    let mut found: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    if s.bytes.contains(&b'-') {
        for m in p.bitlocker.find_iter(s.text) {
            let r = m.range();
            if s.before(r.start)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
                || s.at(r.end)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                continue;
            }
            let valid = m.as_str().split('-').all(|g| {
                g.parse::<u32>()
                    .is_ok_and(|n| n % 11 == 0 && n / 11 <= 0xffff)
            });
            if valid {
                found.push((r, 0.97, "bitlocker_key"));
            }
        }
        for m in p.onepassword.find_iter(s.text) {
            let r = m.range();
            if !s.before(r.start).is_some_and(|b| b.is_ascii_alphanumeric())
                && !s
                    .at(r.end)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                found.push((r, 0.95, "onepassword_secret_key"));
            }
        }
    }
    if find_label(&s.lower, LABELS) {
        code_sheets(s, &mut found);
    }
    for (r, conf, id) in found {
        s.push(r, Category::RecoveryCode, conf, id);
    }
}

/// Whitespace-separated tokens with their byte ranges.
fn tokens(text: &str, from: usize, to: usize) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = from;
    while i < to {
        while i < to && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < to && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > start {
            out.push(start..i);
        }
    }
    out
}

/// The shape of a code: group lengths ("abcde-12345" -> [5, 5]).
type Shape = Vec<usize>;

/// Trim punctuation around a token; returns the inner range.
fn trim(text: &str, r: &Range<usize>) -> Range<usize> {
    let b = text.as_bytes();
    let (mut a, mut z) = (r.start, r.end);
    while a < z && matches!(b[a], b'(' | b'[' | b'"' | b'\'' | b'`') {
        a += 1;
    }
    while z > a
        && matches!(
            b[z - 1],
            b',' | b';' | b')' | b']' | b'"' | b'\'' | b'`' | b'.'
        )
    {
        z -= 1;
    }
    a..z
}

/// Shape of a code-like token, and whether it has a digit.
fn code_shape(t: &str) -> Option<(Shape, bool)> {
    let groups: Vec<&str> = t.split('-').collect();
    if groups
        .iter()
        .any(|g| g.len() < 3 || !g.bytes().all(|c| c.is_ascii_alphanumeric()))
    {
        return None;
    }
    let alnum: usize = groups.iter().map(|g| g.len()).sum();
    if !(6..=40).contains(&alnum) || (groups.len() == 1 && alnum > 24) || looks_like_date(t) {
        return None;
    }
    let digit = t.bytes().any(|c| c.is_ascii_digit());
    // Letters-only codes are one case ("abcdefgh"); "Download" is a word.
    if !digit
        && t.bytes().any(|c| c.is_ascii_uppercase())
        && t.bytes().any(|c| c.is_ascii_lowercase())
    {
        return None;
    }
    Some((groups.iter().map(|g| g.len()).collect(), digit))
}

/// Short group of a code split by a space ("1234 5678").
fn short_group(t: &str) -> bool {
    (3..=5).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// Numbering, bullets and marks between codes in a list.
fn is_filler(t: &str) -> bool {
    let b = t.as_bytes();
    let numbered = !b.is_empty()
        && b.len() <= 4
        && b[..b.len() - 1].iter().all(u8::is_ascii_digit)
        && matches!(b[b.len() - 1], b'.' | b')' | b':');
    numbered
        || matches!(
            t,
            "-" | "*"
                | "•"
                | "·"
                | "○"
                | "●"
                | "◦"
                | "✓"
                | "✔"
                | "☐"
                | "☑"
                | "|"
                | ":"
                | "—"
                | "–"
        )
        || matches!(t.to_ascii_lowercase().as_str(), "used" | "(used)" | "✓used")
}

fn code_sheets(s: &Scan<'_>, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    let mut i = 0;
    let lower = &s.lower;
    let mut covered_until = 0;
    while i < lower.len() {
        // Next label occurrence at or after `i`.
        let Some(end) = next_label(lower, i) else {
            break;
        };
        i = end;
        if end < covered_until {
            continue;
        }
        let mut window_end = (end + LEAD_BYTES + 2400).min(text.len());
        while !text.is_char_boundary(window_end) {
            window_end -= 1;
        }
        let toks = tokens(text, end, window_end);
        let mut run: Vec<Range<usize>> = Vec::new();
        let mut shapes: Vec<Shape> = Vec::new();
        let mut lead = 0;
        let mut noise = 0;
        let mut k = 0;
        while k < toks.len() && run.len() < MAX_CODES {
            let r = trim(text, &toks[k]);
            let t = &text[r.clone()];
            if t.is_empty() || is_filler(t) {
                k += 1;
                continue;
            }
            // "1234 5678": two short groups split by one space.
            let pair = toks.get(k + 1).and_then(|next| {
                let n = trim(text, next);
                let nt = &text[n.clone()];
                let single_space = n.start == r.end + 1 && text.as_bytes()[r.end] == b' ';
                (single_space
                    && short_group(t)
                    && short_group(nt)
                    && t.len() == nt.len()
                    && (t.bytes().chain(nt.bytes())).any(|c| c.is_ascii_digit()))
                .then_some(n)
            });
            let (range, shape, digit, used) = if let Some(n) = pair {
                (r.start..n.end, vec![t.len(), t.len()], true, 2)
            } else if let Some((shape, digit)) = code_shape(t) {
                (r.clone(), shape, digit, 1)
            } else {
                (r.clone(), Vec::new(), false, 1)
            };
            let fits = !shape.is_empty() && (digit || shapes.contains(&shape));
            if fits {
                run.push(range);
                if digit && !shapes.contains(&shape) {
                    shapes.push(shape);
                }
                noise = 0;
            } else if run.is_empty() {
                lead += 1;
                if lead > LEAD_TOKENS || r.start > end + LEAD_BYTES {
                    break;
                }
            } else {
                noise += 1;
                if noise > 1 {
                    break;
                }
            }
            k += used;
        }
        let (Some(first), Some(last)) = (run.first(), run.last()) else {
            continue;
        };
        let conf = if run.len() >= 2 {
            0.92
        } else if first.start - end <= 24 {
            0.85
        } else {
            0.75
        };
        covered_until = last.end;
        found.push((first.start..last.end, conf, "recovery_codes"));
    }
}

/// The end of the next recovery label (a whole word, plural allowed) at or
/// after `from`.
fn next_label(lower: &[u8], from: usize) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for label in LABELS {
        let needle = label.as_bytes();
        let mut at = from;
        while let Some(off) = find(&lower[at..], needle) {
            let st = at + off;
            let mut en = st + needle.len();
            let before_ok = st == 0 || !lower[st - 1].is_ascii_alphanumeric();
            if lower.get(en) == Some(&b's') {
                en += 1;
            }
            let after_ok = lower.get(en).is_none_or(|b| !b.is_ascii_alphabetic());
            if before_ok && after_ok {
                if best.is_none_or(|(b, _)| st < b) {
                    best = Some((st, en));
                }
                break;
            }
            at = st + 1;
        }
    }
    best.map(|(_, end)| end)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let _ = patterns();
    }

    #[test]
    fn shapes() {
        assert_eq!(code_shape("a1b2c-3d4e5"), Some((vec![5, 5], true)));
        assert_eq!(code_shape("abcdefgh"), Some((vec![8], false)));
        assert_eq!(code_shape("R12345"), Some((vec![6], true)));
        assert!(code_shape("2024-05-01").is_none());
        assert!(code_shape("ab-cd").is_none());
        assert!(code_shape("hello").is_none());
        assert!(is_filler("1."));
        assert!(is_filler("12)"));
        assert!(!is_filler("123456"));
    }
}
