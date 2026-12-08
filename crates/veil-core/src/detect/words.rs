//! The user's personal word list (`personal_word`) and the never-hide list.
//!
//! Personal words: Aho-Corasick over fuzzy-folded text (case, diacritics, OCR
//! confusables, whitespace), whole-word only, multi-word entries allowed and
//! matched across line breaks.
//!
//! Neither type implements `Debug`: they hold the user's private lists.

use aho_corasick::{AhoCorasick, MatchKind};

use crate::category::Category;

use super::TextOrigin;
use super::context::Scan;
use super::fold::{FoldMode, fold, fold_str};

pub(crate) struct PersonalWords {
    ac: AhoCorasick,
    /// Plain-folded form of each pattern, to tell exact matches from
    /// confusable ones.
    plain: Vec<String>,
}

impl PersonalWords {
    pub fn new(list: &[String]) -> Option<Self> {
        let mut fuzzy: Vec<String> = Vec::new();
        let mut plain: Vec<String> = Vec::new();
        for entry in list {
            let f = fold_str(entry, FoldMode::Fuzzy);
            // One-character entries would match everywhere.
            if f.chars().filter(|c| c.is_alphanumeric()).count() < 2 || fuzzy.contains(&f) {
                continue;
            }
            fuzzy.push(f);
            plain.push(fold_str(entry, FoldMode::Plain));
        }
        if fuzzy.is_empty() {
            return None;
        }
        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(&fuzzy)
            .ok()?;
        Some(Self { ac, plain })
    }

    pub fn scan(&self, s: &mut Scan<'_>) {
        let folded = fold(s.text, FoldMode::Fuzzy);
        let ft = folded.text.as_str();
        let mut found = Vec::new();
        for m in self.ac.find_overlapping_iter(ft) {
            let (fs, fe) = (m.start(), m.end());
            let before_ok = ft[..fs]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            let after_ok = ft[fe..].chars().next().is_none_or(|c| !c.is_alphanumeric());
            if !before_ok || !after_ok {
                continue;
            }
            let Some(range) = folded.original(fs..fe) else {
                continue;
            };
            let original = &s.text[range.clone()];
            let pattern = &self.plain[m.pattern().as_usize()];
            let digits = |t: &str| t.bytes().filter(u8::is_ascii_digit).count();
            let mut conf = if fold_str(original, FoldMode::Plain) == *pattern {
                0.95
            } else if digits(original) > digits(pattern) {
                // A digit where the entry has a letter ("5am" for "Sam"):
                // plausible OCR noise, but also an ordinary time or number.
                0.62
            } else {
                0.8
            };
            // Typed text (clipboard, DOM, UIA) has no OCR noise: a confusable
            // spelling there is less likely to be the user's word.
            if conf < 0.95 && s.origin != TextOrigin::Ocr {
                conf -= 0.1;
            }
            found.push((range, conf));
        }
        for (r, conf) in found {
            s.push(r, Category::PersonalWord, conf, "personal_word");
        }
    }
}

/// Never-hide entries, case-folded. A detection whose text equals or contains
/// an entry is dropped.
pub(crate) struct NeverHide {
    ac: AhoCorasick,
}

impl NeverHide {
    pub fn new(list: &[String]) -> Option<Self> {
        let entries: Vec<String> = list
            .iter()
            .map(|e| fold_str(e, FoldMode::Case))
            .filter(|e| !e.is_empty())
            .collect();
        if entries.is_empty() {
            return None;
        }
        let ac = AhoCorasick::builder().build(&entries).ok()?;
        Some(Self { ac })
    }

    pub fn suppresses(&self, matched: &str) -> bool {
        self.ac.is_match(&fold_str(matched, FoldMode::Case))
    }
}
