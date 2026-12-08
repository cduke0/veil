//! The secrets vault (`vault_secret`): exact values the user saved (their
//! real passwords, keys and tokens), found wherever they appear.
//!
//! The values come from the engine's vault (encrypted on disk with Windows
//! DPAPI, see `veil-engine/src/vault.rs`); this module only matches them. A
//! value is found:
//!
//! - **exactly**, as saved;
//! - **up to OCR noise**: case, look-alike characters (`0`/`O`, `1`/`l`/`I`/
//!   `|`/`!`, `5`/`S`/`$`, `8`/`B`, `2`/`Z`, `rn`/`m`, `vv`/`w`), spacing and
//!   punctuation (text recognition splits tokens at underscores, reads them
//!   as spaces or dashes, drops dots), and for values with 10 or more letters
//!   and digits one misread, extra or missing character;
//! - **in part**: a long value (16+ letters and digits) cut short by the app
//!   showing it ("sk_live_51Hx…", a narrow column, a scrolled field). A run
//!   of 12+ of its letters and digits counts when it stands alone in the
//!   text (nothing but a space, punctuation or an ellipsis on either side)
//!   and looks generated (letters and digits mixed). Passphrases made of
//!   words have to show whole.
//!
//! Values shorter than [`MIN_CHARS`] are refused; under [`WHOLE_WORD_BELOW`]
//! characters they only match where they stand alone ("summer1" is not
//! hidden inside "summer12"). A value with fewer than six letters and digits
//! (mostly symbols) is only matched exactly.
//!
//! Matching is one pass over the folded text: every 6-character gram of every
//! folded value sits in a sorted hash index behind a 64K-bit prefilter, and
//! each text position is looked up once (see `tests::matching_dozens_of_values_is_fast`).
//! No automaton is used on purpose: it would keep copies of the values that
//! can't be wiped. Every buffer here that holds a value or anything derived
//! from it is zeroized when the matcher is dropped, and `Debug` prints counts
//! only.

use std::ops::Range;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use zeroize::{Zeroize, Zeroizing};

use crate::category::Category;

use super::context::Scan;

/// Fewer characters than this (after trimming) can't be saved: they would
/// match all over the place, and a short password half-hidden isn't hidden.
pub const MIN_CHARS: usize = 6;
/// Values shorter than this only match as a whole word.
pub const WHOLE_WORD_BELOW: usize = 8;
/// Longest value, in characters (an RSA private key fits).
pub const MAX_CHARS: usize = 4096;
/// Most values in the vault.
pub const MAX_ENTRIES: usize = 64;
/// Longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 64;

/// Gram length of the index: also the fewest letters and digits a value
/// needs for OCR-tolerant matching.
const GRAM: usize = 6;
/// Values with at least this many letters and digits may have one misread,
/// extra or missing character.
const EDIT_MIN_KEY: usize = 10;
/// After a misread character, this much more has to match (unless the value
/// ends there).
const EDIT_TAIL: usize = 3;
/// Values with at least this many letters and digits are found in part.
const PARTIAL_MIN_KEY: usize = 16;
/// The shortest run of a value found in part.
const PARTIAL_MIN_RUN: usize = 12;
/// A part has to look generated: letters, cases and digits change this often.
const PARTIAL_MIN_MIX: f32 = 0.25;
/// ...and use this many different characters.
const PARTIAL_MIN_DISTINCT: usize = 5;

/// Exactly as saved.
pub const CONF_EXACT: f32 = 0.99;
/// Up to case, look-alikes, spacing and punctuation.
pub const CONF_TOLERANT: f32 = 0.92;
/// With one misread, extra or missing character.
pub const CONF_ONE_EDIT: f32 = 0.88;
/// A long enough part of a long value.
pub const CONF_PARTIAL: f32 = 0.88;

const PREFILTER_BITS: usize = 1 << 16;

/// How a saved value is matched (shown in the app next to each entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Matching {
    /// Exactly, up to OCR noise, and in part when it's long.
    Full,
    /// Short (under [`WHOLE_WORD_BELOW`] characters): only where it stands
    /// alone, never inside a longer word.
    WholeWord,
    /// Mostly symbols (fewer than six letters and digits): only exactly as
    /// saved, and only where it stands alone when it's short.
    ExactOnly,
}

/// A value's length, coarsely (never more precise than this crosses the pipe).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LengthClass {
    /// 6–11 characters: a password or PIN.
    Short,
    /// 12–31 characters: a long password or a short key.
    Medium,
    /// 32 characters or more: a key, token or passphrase.
    Long,
}

/// Why a value can't be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ValueProblem {
    #[error("there's nothing to save")]
    Empty,
    #[error("it's too short: Veil needs at least {MIN_CHARS} characters to hide it safely")]
    TooShort,
    #[error("it's too long ({MAX_CHARS} characters at most)")]
    TooLong,
}

/// The value as it will be saved: surrounding whitespace (a pasted line
/// break) removed.
pub fn normalize_value(raw: &str) -> &str {
    raw.trim()
}

/// Can `value` (already normalized) be saved, and how will it be matched?
pub fn check_value(value: &str) -> Result<Matching, ValueProblem> {
    let chars = value.chars().count();
    if chars == 0 {
        return Err(ValueProblem::Empty);
    }
    if chars < MIN_CHARS {
        return Err(ValueProblem::TooShort);
    }
    if chars > MAX_CHARS {
        return Err(ValueProblem::TooLong);
    }
    Ok(matching_of(value))
}

fn matching_of(value: &str) -> Matching {
    let mut key_len = 0usize;
    for c in value.chars() {
        fold_char(c, |_| key_len += 1);
    }
    if key_len < GRAM {
        Matching::ExactOnly
    } else if value.chars().count() < WHOLE_WORD_BELOW {
        Matching::WholeWord
    } else {
        Matching::Full
    }
}

/// The value's length class.
pub fn length_class(value: &str) -> LengthClass {
    match value.chars().count() {
        0..=11 => LengthClass::Short,
        12..=31 => LengthClass::Medium,
        _ => LengthClass::Long,
    }
}

/// A label as it will be saved: trimmed, control characters removed, at most
/// [`MAX_LABEL_CHARS`] characters.
pub fn normalize_label(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

// ---------------------------------------------------------------------------
// Folding

/// Fold one character for matching: case, diacritics and OCR look-alikes
/// removed, `m`/`w` spelled `rn`/`vv`, whitespace and punctuation dropped.
/// A pure per-character map, so the fold of any substring of a text is the
/// matching substring of the text's fold.
fn fold_char(c: char, mut emit: impl FnMut(char)) {
    if c.is_ascii() {
        fold_ascii(c, &mut emit);
        return;
    }
    for d in std::iter::once(c).nfkd() {
        if is_combining_mark(d) {
            continue;
        }
        for l in d.to_lowercase() {
            if l.is_ascii() {
                fold_ascii(l, &mut emit);
            } else if l.is_alphanumeric() {
                emit(l);
            }
        }
    }
}

fn fold_ascii(c: char, emit: &mut impl FnMut(char)) {
    match c.to_ascii_lowercase() {
        '0' => emit('o'),
        '1' | 'i' | '|' | '!' => emit('l'),
        '5' | '$' => emit('s'),
        '8' => emit('b'),
        '2' => emit('z'),
        'm' => {
            emit('r');
            emit('n');
        }
        'w' => {
            emit('v');
            emit('v');
        }
        l @ ('a'..='z' | '3' | '4' | '6' | '7' | '9') => emit(l),
        _ => {}
    }
}

/// Folded screen text and, for each folded character, the byte range of
/// the original character it came from.
struct FoldedText {
    chars: Vec<char>,
    spans: Vec<(usize, usize)>,
}

fn fold_text(text: &str) -> FoldedText {
    let mut out = FoldedText {
        chars: Vec::with_capacity(text.len()),
        spans: Vec::with_capacity(text.len()),
    };
    for (start, c) in text.char_indices() {
        let end = start + c.len_utf8();
        fold_char(c, |f| {
            out.chars.push(f);
            out.spans.push((start, end));
        });
    }
    out
}

fn fold_key(value: &str) -> Zeroizing<Vec<char>> {
    let mut key = Zeroizing::new(Vec::with_capacity(value.len()));
    for c in value.chars() {
        fold_char(c, |f| key.push(f));
    }
    key
}

// ---------------------------------------------------------------------------
// Hashing

const HASH_BASE: u64 = 0x100_0000_01b3;

/// `HASH_BASE^(GRAM - 1)`, for rolling the oldest character out.
const fn top_power() -> u64 {
    let mut p = 1u64;
    let mut i = 1;
    while i < GRAM {
        p = p.wrapping_mul(HASH_BASE);
        i += 1;
    }
    p
}
const TOP_POWER: u64 = top_power();

fn gram_hash(chars: &[char]) -> u64 {
    chars.iter().fold(0u64, |h, &c| {
        h.wrapping_mul(HASH_BASE).wrapping_add(u64::from(c))
    })
}

fn roll(h: u64, out: char, inp: char) -> u64 {
    h.wrapping_sub(u64::from(out).wrapping_mul(TOP_POWER))
        .wrapping_mul(HASH_BASE)
        .wrapping_add(u64::from(inp))
}

fn prefilter_bit(h: u64) -> usize {
    ((h ^ (h >> 29) ^ (h >> 47)) as usize) & (PREFILTER_BITS - 1)
}

// ---------------------------------------------------------------------------
// The matcher

struct Entry {
    raw: Zeroizing<String>,
    /// Folded letters and digits.
    key: Zeroizing<Vec<char>>,
    whole_word: bool,
    exact_only: bool,
}

/// Every saved value, ready to match. Built once per vault change and shared
/// (`Arc`) with every detector set. Holds the values: no `Debug` beyond a
/// count, and wiped when dropped.
pub struct VaultMatcher {
    entries: Vec<Entry>,
    /// Sorted gram hashes and, at the same index, `entry << 32 | position`.
    grams: Zeroizing<Vec<u64>>,
    refs: Zeroizing<Vec<u64>>,
    prefilter: Zeroizing<Vec<u64>>,
}

impl std::fmt::Debug for VaultMatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultMatcher")
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// One place a value was found: a byte range of the scanned text.
#[derive(Clone, PartialEq)]
pub struct VaultHit {
    pub range: Range<usize>,
    pub confidence: f32,
}

impl std::fmt::Debug for VaultHit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultHit")
            .field("range", &self.range)
            .field("confidence", &self.confidence)
            .finish()
    }
}

impl VaultMatcher {
    /// Build from the saved values. Values that couldn't be saved
    /// ([`check_value`] fails on their normalized form) and duplicates are
    /// skipped; at most [`MAX_ENTRIES`] are used.
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut entries: Vec<Entry> = Vec::new();
        for raw in values {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let value = normalize_value(raw);
            let Ok(matching) = check_value(value) else {
                continue;
            };
            if entries.iter().any(|e| e.raw.as_str() == value) {
                continue;
            }
            entries.push(Entry {
                raw: Zeroizing::new(value.to_string()),
                key: fold_key(value),
                whole_word: value.chars().count() < WHOLE_WORD_BELOW,
                exact_only: matching == Matching::ExactOnly,
            });
        }
        let mut index: Zeroizing<Vec<(u64, u64)>> = Zeroizing::new(Vec::new());
        for (e, entry) in entries.iter().enumerate() {
            if entry.exact_only {
                continue;
            }
            for (p, gram) in entry.key.windows(GRAM).enumerate() {
                index.push((gram_hash(gram), ((e as u64) << 32) | p as u64));
            }
        }
        index.sort_unstable();
        let mut grams = Zeroizing::new(Vec::with_capacity(index.len()));
        let mut refs = Zeroizing::new(Vec::with_capacity(index.len()));
        let mut prefilter = Zeroizing::new(vec![0u64; PREFILTER_BITS / 64]);
        for &(h, r) in index.iter() {
            grams.push(h);
            refs.push(r);
            let bit = prefilter_bit(h);
            prefilter[bit / 64] |= 1 << (bit % 64);
        }
        Self {
            entries,
            grams,
            refs,
            prefilter,
        }
    }

    /// Number of values matched.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every place a saved value shows in `text`, unsorted, possibly
    /// overlapping. Never fails and never panics on any input.
    pub fn find(&self, text: &str) -> Vec<VaultHit> {
        let mut out = Vec::new();
        if self.entries.is_empty() || text.is_empty() {
            return out;
        }
        for e in self.entries.iter().filter(|e| e.exact_only) {
            for (at, m) in text.match_indices(e.raw.as_str()) {
                let range = at..at + m.len();
                if !e.whole_word || stands_alone(text, &range) {
                    out.push(VaultHit {
                        range,
                        confidence: CONF_EXACT,
                    });
                }
            }
        }
        if self.grams.is_empty() {
            return out;
        }
        let folded = fold_text(text);
        let t = &folded.chars;
        if t.len() < GRAM {
            return out;
        }
        let mut h = gram_hash(&t[..GRAM]);
        for i in 0..=t.len() - GRAM {
            if i > 0 {
                h = roll(h, t[i - 1], t[i + GRAM - 1]);
            }
            let bit = prefilter_bit(h);
            if self.prefilter[bit / 64] & (1 << (bit % 64)) == 0 {
                continue;
            }
            let lo = self.grams.partition_point(|&g| g < h);
            let hi = lo + self.grams[lo..].partition_point(|&g| g == h);
            for &r in &self.refs[lo..hi] {
                let (e, p) = ((r >> 32) as usize, (r & 0xffff_ffff) as usize);
                let Some(entry) = self.entries.get(e) else {
                    continue;
                };
                let key = &entry.key[..];
                if key.get(p..p + GRAM) != Some(&t[i..i + GRAM]) {
                    continue;
                }
                // Only from the start of a run: the same run is reached from
                // every gram inside it.
                if p > 0 && i > 0 && t[i - 1] == key[p - 1] {
                    continue;
                }
                if let Some(hit) = match_at(text, &folded, entry, i, p) {
                    out.push(hit);
                }
            }
        }
        out
    }

    /// Push every match as a `vault_secret` detection.
    pub(crate) fn scan(&self, s: &mut Scan<'_>) {
        for hit in self.find(s.text) {
            s.push(
                hit.range,
                Category::VaultSecret,
                hit.confidence,
                "vault_secret",
            );
        }
    }
}

/// How far `t[i..]` and `key[p..]` agree.
fn common_run(t: &[char], i: usize, key: &[char], p: usize) -> usize {
    match (t.get(i..), key.get(p..)) {
        (Some(a), Some(b)) => a.iter().zip(b).take_while(|(x, y)| x == y).count(),
        _ => 0,
    }
}

/// A seed of `entry`'s key at position `p` matched the text at folded
/// position `i`: the whole value, a part of it, or nothing.
fn match_at(
    text: &str,
    folded: &FoldedText,
    entry: &Entry,
    i: usize,
    p: usize,
) -> Option<VaultHit> {
    let t = &folded.chars;
    let key = &entry.key[..];
    let len = key.len();
    let exact_run = common_run(t, i, key, p);
    let (mut text_end, mut key_end, mut edits) = (i + exact_run, p + exact_run, 0usize);
    if key_end < len && len >= EDIT_MIN_KEY {
        let mut best: Option<(usize, usize)> = None;
        // A misread, an extra and a missing character.
        for (dt, dk) in [(1, 1), (1, 0), (0, 1)] {
            let (a, b) = (text_end + dt, key_end + dk);
            if a > t.len() || b > len {
                continue;
            }
            let run = common_run(t, a, key, b);
            if (b + run == len || run >= EDIT_TAIL) && best.is_none_or(|(_, k)| b + run > k) {
                best = Some((a + run, b + run));
            }
        }
        if let Some((a, b)) = best {
            (text_end, key_end, edits) = (a, b, 1);
        }
    }

    // The whole value.
    if key_end == len {
        let start = if p == 0 {
            Some(i)
        } else if p == 1 && edits == 0 && len >= EDIT_MIN_KEY {
            // Its first character misread (right before) or missing.
            edits = 1;
            let touching = i > 0 && folded.spans[i - 1].1 >= folded.spans[i].0;
            Some(if touching { i - 1 } else { i })
        } else {
            None
        };
        if let Some(start) = start {
            let range = original(folded, start, text_end)?;
            if entry.whole_word && !stands_alone(text, &range) {
                return None;
            }
            let confidence = if edits > 0 {
                CONF_ONE_EDIT
            } else if text.get(range.clone()) == Some(core_of(&entry.raw)) {
                CONF_EXACT
            } else {
                CONF_TOLERANT
            };
            return Some(VaultHit { range, confidence });
        }
    }

    // A part of a long value.
    if len < PARTIAL_MIN_KEY {
        return None;
    }
    let (end, covered) = if edits > 0 {
        (text_end, (key_end - p).saturating_sub(1))
    } else {
        (i + exact_run, exact_run)
    };
    if covered < PARTIAL_MIN_RUN {
        return None;
    }
    let range = original(folded, i, end)?;
    if !stands_alone(text, &range) || !looks_generated(text, &range, &t[i..end]) {
        return None;
    }
    Some(VaultHit {
        range,
        confidence: CONF_PARTIAL,
    })
}

/// Original byte range of folded characters `from..to`.
fn original(folded: &FoldedText, from: usize, to: usize) -> Option<Range<usize>> {
    if from >= to {
        return None;
    }
    let start = folded.spans.get(from)?.0;
    let end = folded.spans.get(to - 1)?.1;
    (start < end).then_some(start..end)
}

/// The value without leading and trailing characters folding drops, which a
/// match's range never includes.
fn core_of(raw: &str) -> &str {
    let drops = |c: char| {
        let mut n = 0;
        fold_char(c, |_| n += 1);
        n == 0
    };
    raw.trim_matches(drops)
}

/// Nothing but a space, punctuation or the text's edge on either side of
/// `range` (no letter or digit runs into it).
fn stands_alone(text: &str, range: &Range<usize>) -> bool {
    let before = text.get(..range.start).and_then(|s| s.chars().next_back());
    let after = text.get(range.end..).and_then(|s| s.chars().next());
    before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
}

/// Does the shown part look like a generated key (not words or a link)?
/// Letters and digits change kind (lower, upper, digit) at least every
/// fourth character, and enough different ones are used.
fn looks_generated(text: &str, range: &Range<usize>, folded: &[char]) -> bool {
    let Some(shown) = text.get(range.clone()) else {
        return false;
    };
    #[derive(PartialEq, Clone, Copy)]
    enum Kind {
        Lower,
        Upper,
        Digit,
        Other,
    }
    let kinds: Vec<Kind> = shown
        .chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| {
            if c.is_ascii_digit() {
                Kind::Digit
            } else if c.is_uppercase() {
                Kind::Upper
            } else if c.is_lowercase() {
                Kind::Lower
            } else {
                Kind::Other
            }
        })
        .collect();
    if kinds.len() < 2 {
        return false;
    }
    let switches = kinds.windows(2).filter(|w| w[0] != w[1]).count();
    let mix = switches as f32 / (kinds.len() - 1) as f32;
    let mut distinct: Vec<char> = folded.to_vec();
    distinct.sort_unstable();
    distinct.dedup();
    let enough = distinct.len() >= PARTIAL_MIN_DISTINCT;
    distinct.zeroize();
    mix >= PARTIAL_MIN_MIX && enough
}

#[cfg(test)]
mod tests;
