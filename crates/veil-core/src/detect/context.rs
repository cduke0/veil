//! Shared state for one scan: the text, an ASCII-lowercased copy with the same
//! byte offsets (for label lookups), the app context and the raw detections.

use std::ops::Range;

use crate::apps::AppClass;
use crate::category::Category;

use super::{Detection, TextOrigin};

pub(crate) struct Scan<'t> {
    pub text: &'t str,
    pub bytes: &'t [u8],
    /// `text` with ASCII letters lowercased. Same length and offsets.
    pub lower: Vec<u8>,
    pub origin: TextOrigin,
    pub app: AppClass,
    /// The window belongs to Steam (Steam Guard codes are only looked for there
    /// or when the text mentions Steam).
    pub steam_app: bool,
    /// Terminal or code editor: printed secrets are more likely.
    pub code_like: bool,
    pub has_digit: bool,
    /// Byte ranges that are context only (a form row's label repeated in
    /// front of its value, see `layout`): good for label lookups, but not
    /// text in their own right (no word runs through them).
    pub context: &'t [Range<usize>],
    pub out: Vec<Detection>,
}

impl<'t> Scan<'t> {
    pub fn new(
        text: &'t str,
        origin: TextOrigin,
        app: AppClass,
        steam_app: bool,
        code_like: bool,
    ) -> Self {
        let bytes = text.as_bytes();
        Self {
            text,
            bytes,
            lower: bytes.to_ascii_lowercase(),
            origin,
            app,
            steam_app,
            code_like,
            has_digit: bytes.iter().any(u8::is_ascii_digit),
            context: &[],
            out: Vec::new(),
        }
    }

    /// Is `pos` inside a context-only range?
    pub fn in_context(&self, pos: usize) -> bool {
        self.context.iter().any(|r| r.contains(&pos))
    }

    pub fn push(
        &mut self,
        range: Range<usize>,
        category: Category,
        confidence: f32,
        detector: &'static str,
    ) {
        debug_assert!(
            super::DETECTORS
                .iter()
                .any(|d| d.id == detector && d.category == category),
            "detector {detector} must be listed in DETECTORS with its category"
        );
        if range.is_empty()
            || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return;
        }
        self.out.push(Detection {
            range,
            category,
            confidence: confidence.clamp(0.0, 1.0),
            detector,
        });
    }

    /// Byte before `pos`, if any.
    pub fn before(&self, pos: usize) -> Option<u8> {
        pos.checked_sub(1).and_then(|i| self.bytes.get(i).copied())
    }

    /// Byte at `pos`, if any.
    pub fn at(&self, pos: usize) -> Option<u8> {
        self.bytes.get(pos).copied()
    }

    /// Is one of `labels` (lowercase ASCII) within `window` bytes before `pos`?
    pub fn label_before(&self, pos: usize, window: usize, labels: &[&str]) -> bool {
        let pos = pos.min(self.lower.len());
        find_label(&self.lower[pos.saturating_sub(window)..pos], labels)
    }

    /// Is one of `labels` within `window` bytes after `pos`?
    pub fn label_after(&self, pos: usize, window: usize, labels: &[&str]) -> bool {
        let pos = pos.min(self.lower.len());
        let end = (pos + window).min(self.lower.len());
        find_label(&self.lower[pos..end], labels)
    }

    /// Does the whole text mention one of `labels`?
    pub fn mentions(&self, labels: &[&str]) -> bool {
        find_label(&self.lower, labels)
    }
}

/// Find any label as a word start in `hay` (lowercase). A label matches when
/// it isn't preceded by a letter or digit and isn't followed by another letter
/// (a plural "s" is allowed): "code" matches "Code:" and "codes", not "barcode"
/// or "coder".
pub(crate) fn find_label(hay: &[u8], labels: &[&str]) -> bool {
    labels.iter().any(|label| {
        let needle = label.as_bytes();
        if needle.is_empty() || needle.len() > hay.len() {
            return false;
        }
        (0..=hay.len() - needle.len()).any(|i| {
            if &hay[i..i + needle.len()] != needle {
                return false;
            }
            if i > 0 && hay[i - 1].is_ascii_alphanumeric() && needle[0].is_ascii_alphanumeric() {
                return false;
            }
            let j = i + needle.len();
            let last_alpha = needle[needle.len() - 1].is_ascii_alphabetic();
            match hay.get(j) {
                None => true,
                Some(&b) if !last_alpha || !b.is_ascii_alphabetic() => true,
                Some(&b's') => !hay.get(j + 1).is_some_and(|b| b.is_ascii_alphabetic()),
                Some(_) => false,
            }
        })
    })
}

/// Byte ranges of maximal ASCII digit runs.
pub(crate) fn digit_runs(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            runs.push(start..i);
        } else {
            i += 1;
        }
    }
    runs
}

/// Digit values (0..=9) of all ASCII digits in `s`.
pub(crate) fn digits_of(s: &[u8]) -> Vec<u8> {
    s.iter()
        .filter(|b| b.is_ascii_digit())
        .map(|b| b - b'0')
        .collect()
}

/// Labels that make a number look like an identifier rather than personal data.
pub(crate) const ID_LABELS: &[&str] = &[
    "order",
    "invoice",
    "inv",
    "tracking",
    "ref",
    "reference",
    "transaction",
    "txn",
    "receipt",
    "ticket",
    "case",
    "serial",
    "imei",
    "isbn",
    "issn",
    "upc",
    "ean",
    "sku",
    "barcode",
    "build",
    "version",
    "id",
    "abn",
    "acn",
    "pid",
    "port",
    "commit",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_match_word_starts() {
        assert!(find_label(b"verification code: ", &["code"]));
        assert!(find_label(b"codes", &["code"]));
        assert!(!find_label(b"barcode", &["code"]));
        assert!(!find_label(b"coder", &["code"]));
        assert!(find_label(b"cvv2", &["cvv"]));
        assert!(find_label(b"#", &["#"]));
        assert!(!find_label(b"", &["code"]));
    }

    #[test]
    fn digit_runs_and_values() {
        assert_eq!(digit_runs(b"a12 b3"), vec![1..3, 5..6]);
        assert_eq!(digits_of(b"1 2-3"), vec![1, 2, 3]);
    }
}
