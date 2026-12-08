//! BIP39 seed phrases (`bip39_phrase`).
//!
//! The text is split into alphanumeric tokens. A run of mostly-BIP39 words
//! (12+, or 8+ next to a "seed"/"recovery phrase" label) is a seed phrase.
//! Numbering ("1." "2)"), punctuation and line breaks between words are
//! ignored, so grids and wrapped lines work. Up to two tokens in a run may be
//! OCR misreads; they're resolved to the nearest word (4-letter prefix or one
//! edit away) so the BIP39 checksum can still confirm the phrase. Short
//! function words ("the", "to", "of") end a run: that's what keeps ordinary
//! prose, which is full of wordlist words, from looking like a seed.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use crate::category::Category;

use super::checksum::bip39_checksum;
use super::context::{Scan, find_label};

/// The canonical BIP39 English wordlist (2048 words, one per line).
const WORDLIST: &str = include_str!("bip39_english.txt");

/// Most non-wordlist tokens tolerated inside one run.
const MAX_OTHERS: usize = 2;
/// Gaps (bytes between tokens) longer than this end a run.
const MAX_GAP: usize = 24;

const SEED_LABELS: &[&str] = &[
    "seed",
    "recovery phrase",
    "recovery words",
    "recovery key",
    "mnemonic",
    "secret phrase",
    "secret recovery",
    "backup phrase",
    "wallet",
    "passphrase",
    "12 words",
    "24 words",
    "12-word",
    "24-word",
    "words in order",
];

/// Common English function words that are not in the wordlist. They never
/// appear inside a seed phrase, so they end a run instead of counting as a
/// possible misread.
const STOPWORDS: &[&str] = &[
    "a", "am", "an", "and", "are", "as", "at", "be", "been", "being", "both", "but", "by", "could",
    "did", "do", "does", "doing", "down", "each", "every", "for", "from", "get", "got", "had",
    "has", "he", "her", "here", "him", "his", "how", "i", "if", "in", "is", "it", "its", "let",
    "may", "me", "might", "most", "my", "no", "nor", "not", "of", "on", "or", "our", "ours",
    "shall", "she", "should", "so", "some", "than", "the", "their", "them", "these", "those",
    "through", "to", "us", "was", "we", "were", "which", "while", "who", "whom", "why", "with",
    "would", "yes", "yet", "your", "yours",
];

pub(crate) struct Bip39 {
    pub words: Vec<&'static str>,
    index: HashMap<&'static str, u16>,
    prefix4: HashMap<&'static str, u16>,
    deletes: HashMap<String, Vec<u16>>,
}

pub(crate) fn bip39() -> &'static Bip39 {
    static LIST: OnceLock<Bip39> = OnceLock::new();
    LIST.get_or_init(Bip39::build)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fuzzy {
    Resolved(u16),
    Ambiguous,
    NoMatch,
}

impl Bip39 {
    fn build() -> Self {
        let words: Vec<&'static str> = WORDLIST
            .lines()
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .collect();
        let mut index = HashMap::with_capacity(words.len());
        let mut prefix4 = HashMap::with_capacity(words.len());
        let mut deletes: HashMap<String, Vec<u16>> = HashMap::with_capacity(words.len() * 6);
        for (i, &w) in words.iter().enumerate() {
            let i = i as u16;
            index.insert(w, i);
            if w.len() >= 4 {
                prefix4.insert(&w[..4], i);
            }
            for k in 0..w.len() {
                let mut d = String::with_capacity(w.len() - 1);
                d.push_str(&w[..k]);
                d.push_str(&w[k + 1..]);
                deletes.entry(d).or_default().push(i);
            }
        }
        Self {
            words,
            index,
            prefix4,
            deletes,
        }
    }

    fn exact(&self, token: &str) -> Option<u16> {
        self.index.get(token).copied()
    }

    /// Resolve a token that isn't an exact word.
    fn fuzzy(&self, token: &str) -> Fuzzy {
        if !(2..=9).contains(&token.len()) || !token.is_ascii() {
            return Fuzzy::NoMatch;
        }
        if token.len() >= 4
            && let Some(&i) = self.prefix4.get(&token[..4])
        {
            let w = self.words[i as usize];
            // "abst" (the standard 4-letter abbreviation), a word cut short
            // ("accide" at the edge of a column) or a near miss.
            if w.starts_with(token) || within_one_edit(token, w) {
                return Fuzzy::Resolved(i);
            }
        }
        let mut found: Vec<u16> = Vec::new();
        let consider = |i: u16, found: &mut Vec<u16>| {
            if !found.contains(&i) && within_one_edit(token, self.words[i as usize]) {
                found.push(i);
            }
        };
        if let Some(list) = self.deletes.get(token) {
            for &i in list {
                consider(i, &mut found);
            }
        }
        for k in 0..token.len() {
            let mut d = String::with_capacity(token.len() - 1);
            d.push_str(&token[..k]);
            d.push_str(&token[k + 1..]);
            if let Some(&i) = self.index.get(d.as_str()) {
                consider(i, &mut found);
            }
            if let Some(list) = self.deletes.get(&d) {
                for &i in list {
                    consider(i, &mut found);
                }
            }
        }
        match found.len() {
            0 => Fuzzy::NoMatch,
            1 => Fuzzy::Resolved(found[0]),
            _ => Fuzzy::Ambiguous,
        }
    }
}

/// Damerau-Levenshtein distance <= 1 (one insert, delete, substitute or
/// adjacent swap).
fn within_one_edit(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a == b {
        return true;
    }
    match a.len().abs_diff(b.len()) {
        0 => {
            let diffs: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
            match diffs.as_slice() {
                [_] => true,
                [i, j] => *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i],
                _ => false,
            }
        }
        1 => {
            let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
            let skip = (0..short.len())
                .find(|&i| long[i] != short[i])
                .unwrap_or(short.len());
            long[skip + 1..] == short[skip..]
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A wordlist word.
    Exact(u16),
    /// Not a wordlist word, but could be a misread one.
    Other,
    /// Numbering ("1.", "12)"): skipped.
    Number,
    /// A one- or two-letter piece at the edge of a line (what's left of a
    /// word broken by wrapping): skipped, neither a word nor a break.
    Skip,
    /// Ends a run: a long gap, a function word or a short non-word.
    Break,
}

struct Tok {
    range: Range<usize>,
    kind: Kind,
    numbered: bool,
    capitalized: bool,
}

/// Lowercase a token, turning digit confusables back into letters
/// ("s0ldier" -> "soldier"). `None` if it still isn't letters only.
fn normalize_token(t: &[u8]) -> Option<String> {
    let mut out = String::with_capacity(t.len());
    for &b in t {
        let c = match b {
            b'a'..=b'z' => b as char,
            b'A'..=b'Z' => b.to_ascii_lowercase() as char,
            b'0' => 'o',
            b'1' => 'l',
            b'5' => 's',
            _ => return None,
        };
        out.push(c);
    }
    Some(out)
}

fn classify(t: &[u8], list: &Bip39) -> Kind {
    if t.iter().all(u8::is_ascii_digit) {
        return if t.len() <= 2 {
            Kind::Number
        } else {
            Kind::Other
        };
    }
    let Some(w) = normalize_token(t) else {
        // Non-ASCII words and letter/digit mixes: long ones may be OCR noise.
        return if t.len() >= 4 && t.is_ascii() {
            Kind::Other
        } else {
            Kind::Break
        };
    };
    if let Some(i) = list.exact(&w) {
        return Kind::Exact(i);
    }
    if STOPWORDS.contains(&w.as_str()) {
        return Kind::Break;
    }
    if w.len() <= 3 && list.fuzzy(&w) == Fuzzy::NoMatch {
        return Kind::Break;
    }
    Kind::Other
}

/// Is the gap `b[from..to]` a single line break (with optional spaces)?
fn line_break_between(b: &[u8], from: usize, to: usize) -> bool {
    let gap = &b[from..to];
    gap.iter().filter(|&&c| c == b'\n').count() == 1
        && gap
            .iter()
            .all(|&c| matches!(c, b'\n' | b'\r' | b' ' | b'\t'))
}

/// Does a line break sit right before or after `r` (only spaces between)?
fn at_line_edge(b: &[u8], r: &Range<usize>) -> bool {
    let before = b[..r.start]
        .iter()
        .rev()
        .find(|&&c| !matches!(c, b' ' | b'\t' | b'\r'));
    let after = b[r.end..]
        .iter()
        .find(|&&c| !matches!(c, b' ' | b'\t' | b'\r'));
    before == Some(&b'\n') || after == Some(&b'\n')
}

/// A word that line wrapping split in two ("accide" / "nt", "a" / "bsorb"):
/// the two pieces joined, when that's a wordlist word and they aren't both
/// words on their own.
fn wrapped_word(
    b: &[u8],
    first: &Range<usize>,
    second: &Range<usize>,
    list: &Bip39,
) -> Option<u16> {
    if !line_break_between(b, first.end, second.start) {
        return None;
    }
    let x = normalize_token(&b[first.clone()])?;
    let y = normalize_token(&b[second.clone()])?;
    if list.exact(&x).is_some() && list.exact(&y).is_some() {
        return None;
    }
    list.exact(&format!("{x}{y}"))
}

fn tokenize(s: &Scan<'_>, list: &Bip39) -> Vec<Tok> {
    let b = s.bytes;
    let is_tok = |c: u8| c.is_ascii_alphanumeric() || c >= 0x80;
    let mut raw: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !is_tok(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_tok(b[i]) {
            i += 1;
        }
        // A form row's label repeated as context isn't part of any phrase.
        if !s.in_context(start) {
            raw.push(start..i);
        }
    }

    let mut toks: Vec<Tok> = Vec::new();
    let mut last_end: Option<usize> = None;
    let mut numbered = false;
    let mut k = 0;
    while k < raw.len() {
        let mut range = raw[k].clone();
        let mut kind = None;
        if let Some(next) = raw.get(k + 1)
            && let Some(word) = wrapped_word(b, &range, next, list)
        {
            range = range.start..next.end;
            kind = Some(Kind::Exact(word));
            k += 1;
        }
        k += 1;
        let start = range.start;
        if let Some(end) = last_end
            && start - end > MAX_GAP
        {
            toks.push(Tok {
                range: end..start,
                kind: Kind::Break,
                numbered: false,
                capitalized: false,
            });
            numbered = false;
        }
        last_end = Some(range.end);
        let t = &b[range.clone()];
        let mut kind = kind.unwrap_or_else(|| classify(t, list));
        // What's left of a word broken by wrapping, when it can't be joined
        // back (the other half misread or missing), is just noise.
        if kind == Kind::Break
            && t.len() <= 2
            && t.iter().all(u8::is_ascii_alphabetic)
            && at_line_edge(b, &range)
        {
            kind = Kind::Skip;
        }
        match kind {
            Kind::Number => {
                numbered = true;
                continue;
            }
            Kind::Skip => continue,
            _ => {}
        }
        let capitalized =
            t.len() > 1 && t[0].is_ascii_uppercase() && t[1..].iter().all(u8::is_ascii_lowercase);
        toks.push(Tok {
            range,
            kind,
            numbered,
            capitalized,
        });
        numbered = false;
    }
    toks
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let list = bip39();
    let toks = tokenize(s, list);
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for segment in toks.split(|t| t.kind == Kind::Break) {
        find_runs(s, list, segment, &mut found);
    }
    for (range, conf) in found {
        s.push(range, Category::SeedPhrase, conf, "bip39_phrase");
    }
}

fn find_runs(s: &Scan<'_>, list: &Bip39, seg: &[Tok], found: &mut Vec<(Range<usize>, f32)>) {
    let exact = |t: &Tok| matches!(t.kind, Kind::Exact(_));
    let mut i = 0;
    while i < seg.len() {
        if !exact(&seg[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut last_exact = i;
        let mut others = 0;
        while j + 1 < seg.len() {
            if exact(&seg[j + 1]) {
                last_exact = j + 1;
            } else if others == MAX_OTHERS {
                break;
            } else {
                others += 1;
            }
            j += 1;
        }
        // A last word cut short or misread ("accide" at a column edge) still
        // belongs to the run when it resolves to one wordlist word.
        let mut last = last_exact;
        if let Some(t) = seg.get(last_exact + 1)
            && t.kind == Kind::Other
            && seg[i..=last_exact].iter().filter(|t| !exact(t)).count() < MAX_OTHERS
            && normalize_token(&s.bytes[t.range.clone()])
                .is_some_and(|w| matches!(list.fuzzy(&w), Fuzzy::Resolved(_)))
        {
            last = last_exact + 1;
        }
        // Lines in capitals at either edge ("RECOVERY PHRASE" above the
        // words, "SIGN-IN CODE" in the next column, "PRIVATE KEY" of a key
        // block's footer) are headings, not part of a lowercase phrase, even
        // when they're wordlist words.
        let (first, last) = trim_capital_lines(s, seg, i, last);
        let window = &seg[first..=last];
        let n = window.len();
        let n_other = window.iter().filter(|t| !exact(t)).count();
        let start = window[0].range.start;
        let allowed = if n >= 12 { MAX_OTHERS } else { 1 };
        // The label lookup is the costly part: only do it for long enough runs.
        let plausible = n >= 8 && n_other <= allowed;
        let labeled = plausible && {
            let lo = start.saturating_sub(160);
            let hi = (start + 24).min(s.lower.len());
            find_label(&s.lower[lo..hi], SEED_LABELS)
        };
        let min_words = if labeled { 8 } else { 12 };
        if plausible && n >= min_words {
            let (conf, sub) = evaluate(s, list, window, labeled);
            let (a, b) = sub.unwrap_or((0, n));
            found.push((window[a].range.start..window[b - 1].range.end, conf));
            i = last + 1;
        } else {
            i += 1;
        }
    }
}

/// Drop whole lines of capitals from both ends of the run `seg[first..=last]`
/// when the run itself is mostly lowercase.
fn trim_capital_lines(
    s: &Scan<'_>,
    seg: &[Tok],
    mut first: usize,
    mut last: usize,
) -> (usize, usize) {
    let caps = |t: &Tok| {
        let b = &s.bytes[t.range.clone()];
        b.iter().any(u8::is_ascii_uppercase) && !b.iter().any(u8::is_ascii_lowercase)
    };
    let lowercase = seg[first..=last]
        .iter()
        .filter(|t| s.bytes[t.range.start].is_ascii_lowercase())
        .count()
        * 2
        >= last + 1 - first;
    if !lowercase {
        return (first, last);
    }
    let broken = |a: &Tok, b: &Tok| s.bytes[a.range.end..b.range.start].contains(&b'\n');
    // Head: the tokens before the first line break, if all in capitals.
    while let Some(k) = (first..last).find(|&k| broken(&seg[k], &seg[k + 1])) {
        if !seg[first..=k].iter().all(caps) {
            break;
        }
        first = k + 1;
    }
    // Tail: the tokens after the last line break, if all in capitals.
    while let Some(k) = (first + 1..=last)
        .rev()
        .find(|&k| broken(&seg[k - 1], &seg[k]))
    {
        if !seg[k..=last].iter().all(caps) {
            break;
        }
        last = k - 1;
    }
    (first, last)
}

/// Confidence for a run, and the checksum-valid sub-run to cover instead when
/// the run only has a few extra words at its edges (a "phrase" heading).
fn evaluate(
    s: &Scan<'_>,
    list: &Bip39,
    window: &[Tok],
    labeled: bool,
) -> (f32, Option<(usize, usize)>) {
    let n = window.len();
    let mut indices: Vec<u16> = Vec::with_capacity(n);
    let mut fuzzy = 0;
    let mut unresolved = 0;
    for t in window {
        match t.kind {
            Kind::Exact(i) => indices.push(i),
            _ => {
                let resolved = normalize_token(&s.bytes[t.range.clone()])
                    .map_or(Fuzzy::NoMatch, |w| list.fuzzy(&w));
                match resolved {
                    Fuzzy::Resolved(i) => {
                        fuzzy += 1;
                        indices.push(i);
                    }
                    Fuzzy::Ambiguous | Fuzzy::NoMatch => unresolved += 1,
                }
            }
        }
    }
    let valid = if unresolved == 0 && n <= 48 {
        checksum_window(&indices)
    } else {
        None
    };
    let numbered = window.iter().filter(|t| t.numbered).count() * 2 >= n;
    let capitalized = window.iter().filter(|t| t.capitalized).count() * 2 > n;

    let mut conf: f32 = if n >= 12 { 0.72 } else { 0.6 };
    if labeled {
        conf += 0.15;
    }
    if numbered {
        conf += 0.08;
    }
    if valid.is_some() {
        conf += 0.22;
    } else {
        conf -= 0.04 * fuzzy as f32;
    }
    conf -= 0.07 * unresolved as f32;
    if capitalized && !labeled && valid.is_none() {
        // Title-case word lists (menus, tags) rarely are seed phrases.
        conf -= 0.15;
    }
    let most_repeated = indices
        .iter()
        .map(|i| indices.iter().filter(|j| *j == i).count())
        .max()
        .unwrap_or(0);
    if valid.is_none() && most_repeated >= 4 {
        // One word over and over (a table column of statuses): a random
        // phrase practically never has a word four times.
        conf -= 0.2;
    }
    let sub = valid.filter(|(a, b)| n - (b - a) <= 3);
    (conf.min(0.99), sub)
}

/// The longest 24/21/18/15/12-word sub-run passing the BIP39 checksum.
fn checksum_window(indices: &[u16]) -> Option<(usize, usize)> {
    [24usize, 21, 18, 15, 12].iter().find_map(|&len| {
        if len > indices.len() {
            return None;
        }
        (0..=indices.len() - len)
            .find(|&o| bip39_checksum(&indices[o..o + len]))
            .map(|o| (o, o + len))
    })
}

#[cfg(test)]
mod tests {
    use super::super::checksum::sha256;
    use super::*;

    #[test]
    fn wordlist_is_canonical() {
        let list = bip39();
        assert_eq!(list.words.len(), 2048);
        assert!(
            list.words.windows(2).all(|w| w[0] < w[1]),
            "sorted and unique"
        );
        let mut prefixes = std::collections::HashSet::new();
        for w in &list.words {
            assert!((3..=8).contains(&w.len()));
            assert!(w.bytes().all(|b| b.is_ascii_lowercase()));
            let p = &w[..w.len().min(4)];
            assert!(prefixes.insert(p), "first four letters must be unique: {w}");
        }
        // Same bytes as the reference file (LF line endings, trailing newline).
        let normalized: String = WORDLIST.lines().map(|l| format!("{l}\n")).collect();
        let hash: String = sha256(normalized.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hash,
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
    }

    #[test]
    fn stopwords_are_not_in_the_wordlist() {
        let list = bip39();
        for w in STOPWORDS {
            assert!(list.exact(w).is_none(), "{w} is a wordlist word");
        }
    }

    #[test]
    fn edit_distance() {
        assert!(within_one_edit("abandon", "abandon"));
        assert!(within_one_edit("abandom", "abandon"));
        assert!(within_one_edit("abadon", "abandon"));
        assert!(within_one_edit("abanndon", "abandon"));
        assert!(within_one_edit("abnadon", "abandon"));
        assert!(!within_one_edit("abnadom", "abandon"));
        assert!(!within_one_edit("ab", "abandon"));
    }

    #[test]
    fn fuzzy_resolution() {
        let list = bip39();
        let idx = |w: &str| list.exact(w).unwrap();
        assert_eq!(list.fuzzy("abst"), Fuzzy::Resolved(idx("abstract")));
        assert_eq!(list.fuzzy("zebru"), Fuzzy::Resolved(idx("zebra")));
        assert_eq!(list.fuzzy("lahel"), Fuzzy::Resolved(idx("label")));
        assert_eq!(list.fuzzy("qqqqqq"), Fuzzy::NoMatch);
    }

    #[test]
    fn checksums() {
        let list = bip39();
        let ids = |p: &str| -> Vec<u16> { p.split(' ').map(|w| list.exact(w).unwrap()).collect() };
        assert!(bip39_checksum(&ids(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        )));
        assert!(bip39_checksum(&ids(
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        )));
        assert!(bip39_checksum(&ids(
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong"
        )));
        let mut v = ids(&["abandon"; 23].join(" "));
        v.push(list.exact("art").unwrap());
        assert!(bip39_checksum(&v));
        assert!(!bip39_checksum(&ids(&["abandon"; 12].join(" "))));
        let mut padded = ids("phrase");
        padded.extend(ids(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        ));
        assert_eq!(checksum_window(&padded), Some((1, 13)));
    }
}
