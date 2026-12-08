//! Who you are: `date_of_birth` and `user_path`.
//!
//! - Dates of birth: only a date right after a birth label ("DOB", "Date of
//!   birth", "Born", "Birthday", a few other languages), never every date.
//!   The label may be followed by separators, a format hint ("(DD/MM/YYYY)")
//!   and "on"/"is"; anything else between them breaks the link.
//! - Usernames in paths: the name part of `C:\Users\<name>`, `\\?\C:\Users`,
//!   `\\host\C$\Users`, `/c/Users`, `/mnt/c/Users`, macOS `/Users/<name>` and
//!   `/home/<name>`. Generic profile folders (Public, Default...) and
//!   placeholders (`%USERNAME%`, `<user>`) are left alone.

use std::ops::Range;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex::Regex;

use crate::category::Category;

use super::context::Scan;

struct Patterns {
    labels: AhoCorasick,
    numeric: Regex,
    day_month: Regex,
    month_day: Regex,
    year: Regex,
    users: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

const MONTHS: &str = concat!(
    "january|february|march|april|may|june|july|august|september|october|november|december|",
    "jan|feb|mar|apr|jun|jul|aug|sept|sep|oct|nov|dec|",
    // A few other languages' full names.
    "januar|februar|märz|maerz|mai|juni|juli|oktober|dezember|",
    "enero|febrero|marzo|abril|mayo|junio|julio|agosto|septiembre|octubre|noviembre|diciembre|",
    "janvier|février|fevrier|mars|avril|juin|juillet|août|aout|septembre|octobre|novembre|décembre"
);

/// Birth labels. `true`: a year alone after it is still a birth date
/// ("DOB: 1990"); "born in 1990" is weaker.
const DOB_LABELS: &[(&str, bool)] = &[
    ("date of birth", true),
    ("birth date", true),
    ("birthdate", true),
    ("date-of-birth", true),
    ("birth_date", true),
    ("year of birth", true),
    ("birth year", true),
    ("dob", true),
    ("d.o.b", true),
    ("birthday", false),
    ("born", false),
    ("geburtsdatum", true),
    ("geboren", false),
    ("fecha de nacimiento", true),
    ("date de naissance", true),
    ("né le", false),
    ("née le", false),
    ("data de nascimento", true),
    ("data di nascita", true),
    ("geboortedatum", true),
    ("födelsedatum", true),
];

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        labels: AhoCorasick::builder()
            .ascii_case_insensitive(true)
            .build(DOB_LABELS.iter().map(|(l, _)| *l))
            .expect("built-in label list"),
        numeric: re(r"^[0-9]{1,4}[./\-][0-9]{1,2}(?:[./\-][0-9]{2,4})?"),
        day_month: re(&format!(
            r"^(?i:([0-9]{{1,2}})(?:st|nd|rd|th)?(?:[ ]+of)?[ ]*[ .\-/][ ]*(?:{MONTHS})\.?(?:,?[ .\-/]*([0-9]{{4}}))?)(?-u:\b)"
        )),
        month_day: re(&format!(
            r"^(?i:(?:{MONTHS})\.?[ ]+([0-9]{{1,2}})(?:st|nd|rd|th)?(?:,?[ ]+([0-9]{{4}}))?)(?-u:\b)"
        )),
        year: re(r"^[0-9]{4}(?-u:\b)"),
        // Windows profiles (any case, any slash), or exactly "/Users/" and
        // "/home/" (macOS and Linux homes, forward slashes only).
        users: re(concat!(
            r"(?i:(?:[a-z]:|[a-z]\$|/(?:mnt/|cygdrive/)?[a-z]|%systemdrive%)(?:\\\\|\\|/)users(?:\\\\|\\|/))",
            r"|/Users/|/home/",
        )),
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    scan_dates(s);
    user_paths(s);
}

/// Dates of birth only (also run on OCR text with look-alike letters read
/// as digits: "DOB: 0l/O2/199O").
pub(crate) fn scan_dates(s: &mut Scan<'_>) {
    if s.has_digit {
        dates(s);
    }
}

/// Filler allowed between a birth label and its date.
fn skip_gap(text: &str, mut pos: usize) -> usize {
    let b = text.as_bytes();
    let limit = (pos + 40).min(b.len());
    while pos < limit {
        let rest = &text[pos..];
        let c = b[pos];
        if matches!(
            c,
            b' ' | b'\t' | b'\n' | b'\r' | b':' | b'=' | b'-' | b'|' | b',' | b'.' | b'*' | b'#'
        ) {
            pos += 1;
            continue;
        }
        if rest.starts_with('：') || rest.starts_with('–') || rest.starts_with('—') {
            pos += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        // A format hint: "(DD/MM/YYYY)", "(mm-dd-yy)".
        if c == b'(' {
            let Some(close) = rest.find(')') else { break };
            let inner = &rest[1..close];
            if !inner.is_empty()
                && inner.len() <= 12
                && inner.bytes().all(|x| {
                    matches!(
                        x.to_ascii_lowercase(),
                        b'd' | b'm' | b'y' | b'/' | b'-' | b'.' | b' '
                    )
                })
            {
                pos += close + 1;
                continue;
            }
            break;
        }
        // "born on", "birthday is".
        let word = rest.get(..3).map(str::to_ascii_lowercase);
        if !matches!(word.as_deref(), Some("on " | "is " | "in ")) {
            break;
        }
        pos += 3;
    }
    pos
}

fn valid_dmy(d: u32, m: u32) -> bool {
    (1..=31).contains(&d) && (1..=12).contains(&m)
}

fn valid_year(y: u32, digits: usize) -> bool {
    digits == 2 || (digits == 4 && (1900..=2100).contains(&y))
}

/// A numeric date: d/m/y, m/d/y, y/m/d, or (birthdays) d/m without a year.
fn numeric_date_ok(t: &str) -> Option<bool> {
    let parts: Vec<&str> = t.split(['/', '.', '-']).collect();
    let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
    match parts.as_slice() {
        [a, _, c] => {
            let ok = (a.len() == 4 && valid_year(n[0], 4) && valid_dmy(n[2], n[1]))
                || (a.len() <= 2 && valid_dmy(n[0], n[1]) && valid_year(n[2], c.len()))
                || (a.len() <= 2 && valid_dmy(n[1], n[0]) && valid_year(n[2], c.len()));
            ok.then_some(true)
        }
        [a, b] if a.len() <= 2 && b.len() <= 2 => {
            (valid_dmy(n[0], n[1]) || valid_dmy(n[1], n[0])).then_some(false)
        }
        _ => None,
    }
}

fn dates(s: &mut Scan<'_>) {
    let p = patterns();
    let text = s.text;
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for m in p.labels.find_iter(s.lower.as_slice()) {
        let (start, end) = (m.start(), m.end());
        let (label, year_alone) = DOB_LABELS[m.pattern().as_usize()];
        // Whole words only: "dob" isn't "adobe", "born" isn't "stubborn".
        if s.before(start).is_some_and(|b| b.is_ascii_alphanumeric())
            || s.at(end).is_some_and(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        let from = skip_gap(text, end);
        if from >= text.len() || !text.is_char_boundary(from) {
            continue;
        }
        let rest = &text[from..];
        let after_ok = |len: usize| {
            text.as_bytes()
                .get(from + len)
                .is_none_or(|b| !b.is_ascii_alphanumeric())
        };
        if let Some(d) = p.numeric.find(rest)
            && after_ok(d.end())
            && let Some(with_year) = numeric_date_ok(d.as_str())
        {
            let conf = if with_year { 0.9 } else { 0.8 };
            found.push((from..from + d.end(), conf));
            continue;
        }
        // Both textual patterns capture the day as group 1, the year as 2.
        let textual = p
            .day_month
            .captures(rest)
            .or_else(|| p.month_day.captures(rest));
        if let Some(c) = textual
            && let (Some(all), Some(day)) = (c.get(0), c.get(1))
            && day
                .as_str()
                .parse::<u32>()
                .is_ok_and(|d| (1..=31).contains(&d))
        {
            let year_ok = c
                .get(2)
                .is_none_or(|y| y.as_str().parse().is_ok_and(|y| valid_year(y, 4)));
            if year_ok {
                let conf = if c.get(2).is_some() { 0.9 } else { 0.8 };
                found.push((from..from + all.end(), conf));
                continue;
            }
        }
        if let Some(y) = p.year.find(rest)
            && y.as_str().parse().is_ok_and(|y| valid_year(y, 4))
        {
            let conf = if year_alone {
                0.75
            } else if label == "born" || label == "geboren" {
                0.55
            } else {
                continue;
            };
            found.push((from..from + y.end(), conf));
        }
    }
    for (r, conf) in found {
        s.push(r, Category::DateOfBirth, conf, "date_of_birth");
    }
}

/// Profile folders that aren't anyone's name, and the usual stand-ins.
const GENERIC_USERS: &[&str] = &[
    "public",
    "default",
    "default user",
    "defaultuser0",
    "defaultapppool",
    "all users",
    "administrator",
    "admin",
    "guest",
    "desktop.ini",
    "wdagutilityaccount",
    "user",
    "users",
    "username",
    "user name",
    "yourname",
    "your name",
    "yourusername",
    "your_username",
    "your-username",
    "name",
    "me",
    "you",
    "someone",
    "somebody",
    "example",
    "runner",
    "runneradmin",
    "ubuntu",
    "ec2-user",
    "vscode",
    "codespace",
    "node",
    "pi",
    "debian",
    "vagrant",
    "docker",
    "app",
    "git",
    "jenkins",
    "builder",
    "linuxbrew",
    "shared",
    "localservice",
    "networkservice",
    "systemprofile",
];

/// Bytes that end the name part of a path.
fn ends_name(b: u8) -> bool {
    matches!(
        b,
        b'\\'
            | b'/'
            | b'>'
            | b'"'
            | b'\''
            | b'`'
            | b':'
            | b'*'
            | b'?'
            | b'|'
            | b'<'
            | b','
            | b';'
            | b')'
            | b']'
            | b'}'
            | b'\n'
            | b'\r'
            | b'\t'
            | b' '
    )
}

fn user_paths(s: &mut Scan<'_>) {
    let lower = &s.lower;
    if !(lower.windows(5).any(|w| w == b"users") || lower.windows(5).any(|w| w == b"/home")) {
        return;
    }
    let p = patterns();
    let text = s.text;
    let b = s.bytes;
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for m in p.users.find_iter(text) {
        let prefix = m.as_str();
        // The path must start here: "C:\", "/Users" at a word start, not
        // "example.com/home/...".
        if s.before(m.start()).is_some_and(|c| {
            c.is_ascii_alphanumeric()
                || (prefix.starts_with('/') && matches!(c, b'.' | b'-' | b'_'))
        }) {
            continue;
        }
        let mac_or_home = prefix == "/Users/" || prefix == "/home/";
        // URL paths ("site.com/users/1"): only exact "/Users" (macOS) and
        // "/home" count without a drive, and not inside a longer URL path.
        if mac_or_home && s.before(m.start()) == Some(b'/') {
            let token_start = text[..m.start()]
                .rfind(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map_or(0, |i| i + 1);
            let token = &text[token_start..m.start()];
            if !(token.starts_with("file:") || token.trim_start_matches('/').is_empty()) {
                continue;
            }
        }
        let start = m.end();
        let mut end = start;
        while end < b.len() && end - start < 64 && !ends_name(b[end]) {
            end += 1;
        }
        // "John Smith": a profile folder with spaces, only when the words are
        // capitalised and a path separator or prompt follows straight after.
        if b.get(end) == Some(&b' ') {
            let mut probe = end;
            for _ in 0..2 {
                let word_start = probe + 1;
                let mut word_end = word_start;
                while word_end < b.len() && word_end - word_start < 24 && !ends_name(b[word_end]) {
                    word_end += 1;
                }
                let capital = b.get(word_start).is_some_and(u8::is_ascii_uppercase);
                if word_end == word_start || !capital {
                    break;
                }
                if matches!(b.get(word_end), Some(b'\\' | b'/' | b'>')) {
                    end = word_end;
                    break;
                }
                if b.get(word_end) != Some(&b' ') {
                    break;
                }
                probe = word_end;
            }
        }
        // A sentence's full stop isn't part of the name.
        while end > start && matches!(b[end - 1], b'.' | b'!') {
            end -= 1;
        }
        if end == start || !text.is_char_boundary(end) {
            continue;
        }
        let name = &text[start..end];
        let l = name.to_ascii_lowercase();
        if GENERIC_USERS.contains(&l.as_str())
            || l.starts_with(['%', '$', '<', '{', '[', '*', '.', '~', '('])
            || l.contains("...")
            || l.contains('…')
            || l.starts_with("xxx")
        {
            continue;
        }
        let conf = if mac_or_home { 0.85 } else { 0.9 };
        found.push((start..end, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::WindowsUsername, conf, "user_path");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let _ = patterns();
    }

    #[test]
    fn numeric_dates() {
        assert_eq!(numeric_date_ok("14/03/1990"), Some(true));
        assert_eq!(numeric_date_ok("1990-03-14"), Some(true));
        assert_eq!(numeric_date_ok("03/14/90"), Some(true));
        assert_eq!(numeric_date_ok("14/03"), Some(false));
        assert_eq!(numeric_date_ok("32/13/1990"), None);
        assert_eq!(numeric_date_ok("1990-14-03"), None);
    }
}
