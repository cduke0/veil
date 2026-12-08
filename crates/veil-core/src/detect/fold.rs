//! Text folding for tolerant matching, with a byte map back to the original.
//!
//! - `Case`: lowercase and whitespace runs collapsed to one space. Used for
//!   the never-hide list, so suppression never gets broader than asked for.
//! - `Plain`: `Case` plus diacritics removed and common ligatures expanded.
//! - `Fuzzy`: `Plain` plus OCR confusables unified (`0`→`o`, `1`/`i`/`|`→`l`,
//!   `5`→`s`, `rn`→`m`, `vv`→`w`). Used for personal words: the user's
//!   entries and the scanned text are folded the same way, so a match on
//!   folded text is a match "up to OCR noise".

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoldMode {
    Case,
    Plain,
    Fuzzy,
}

/// Folded text. `spans[i]` is the original byte range that produced folded
/// byte `i`.
pub(crate) struct Folded {
    pub text: String,
    pub spans: Vec<(u32, u32)>,
}

impl Folded {
    fn push(&mut self, c: char, start: usize, end: usize) {
        self.text.push(c);
        for _ in 0..c.len_utf8() {
            self.spans.push((start as u32, end as u32));
        }
    }

    /// Replace the last pushed (ASCII) char with `c`, extending its span to `end`.
    fn merge_last(&mut self, c: char, end: usize) {
        if let Some(span) = self.spans.last_mut() {
            span.1 = end as u32;
            self.text.pop();
            self.text.push(c);
        }
    }

    /// Original byte range for a non-empty folded byte range.
    pub fn original(&self, range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
        if range.is_empty() || range.end > self.spans.len() {
            return None;
        }
        let start = self.spans[range.start].0 as usize;
        let end = self.spans[range.end - 1].1 as usize;
        (start < end).then_some(start..end)
    }
}

/// Characters NFKD leaves alone but people treat as plain letters.
fn special(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' | 'Æ' => "ae",
        'œ' | 'Œ' => "oe",
        'ø' | 'Ø' => "o",
        'ł' | 'Ł' => "l",
        'đ' | 'Đ' | 'ð' | 'Ð' => "d",
        'þ' | 'Þ' => "th",
        'ı' => "i",
        '‘' | '’' | 'ʼ' | '´' => "'",
        '“' | '”' => "\"",
        '‐' | '‑' | '‒' | '–' | '—' => "-",
        _ => return None,
    })
}

pub(crate) fn fold(input: &str, mode: FoldMode) -> Folded {
    let mut out = Folded {
        text: String::with_capacity(input.len()),
        spans: Vec::with_capacity(input.len()),
    };
    let mut after_space = true;
    let mut prev_end = 0usize;
    for (start, c) in input.char_indices() {
        let end = start + c.len_utf8();
        if c.is_whitespace() {
            if !after_space {
                out.push(' ', start, end);
                after_space = true;
            }
            prev_end = end;
            continue;
        }
        after_space = false;
        let adjacent = prev_end == start;
        prev_end = end;
        if mode == FoldMode::Case {
            for l in c.to_lowercase() {
                out.push(l, start, end);
            }
            continue;
        }
        if c.is_ascii() {
            push_folded(&mut out, c.to_ascii_lowercase(), start, end, adjacent, mode);
        } else if let Some(s) = special(c) {
            for d in s.chars() {
                push_folded(&mut out, d, start, end, adjacent, mode);
            }
        } else {
            for d in std::iter::once(c).nfkd() {
                if is_combining_mark(d) {
                    continue;
                }
                for l in d.to_lowercase() {
                    match special(l) {
                        Some(s) => {
                            for x in s.chars() {
                                push_folded(&mut out, x, start, end, adjacent, mode);
                            }
                        }
                        None => push_folded(&mut out, l, start, end, adjacent, mode),
                    }
                }
            }
        }
    }
    if out.text.ends_with(' ') {
        out.text.pop();
        out.spans.pop();
    }
    out
}

fn push_folded(
    out: &mut Folded,
    c: char,
    start: usize,
    end: usize,
    adjacent: bool,
    mode: FoldMode,
) {
    if mode != FoldMode::Fuzzy {
        out.push(c, start, end);
        return;
    }
    let c = match c {
        '0' => 'o',
        '1' | 'i' | '|' => 'l',
        '5' => 's',
        other => other,
    };
    // Two-letter confusables inside a word: "rn" reads as "m", "vv" as "w".
    if adjacent {
        match (out.text.chars().next_back(), c) {
            (Some('r'), 'n') => return out.merge_last('m', end),
            (Some('v'), 'v') => return out.merge_last('w', end),
            _ => {}
        }
    }
    out.push(c, start, end);
}

/// Folded text without the map.
pub(crate) fn fold_str(input: &str, mode: FoldMode) -> String {
    fold(input, mode).text
}

/// The digit an OCR engine may have read as this letter.
fn digit_for(b: u8) -> Option<u8> {
    Some(match b {
        b'O' | b'o' | b'Q' | b'D' => b'0',
        b'I' | b'l' | b'|' => b'1',
        b'Z' | b'z' => b'2',
        b'S' | b's' => b'5',
        b'G' | b'b' => b'6',
        b'B' => b'8',
        b'g' | b'q' => b'9',
        _ => return None,
    })
}

/// OCR text with letters turned back into digits inside tokens that are
/// mostly digits already ("4o12 8888 l881 1881" → "4012 8888 1881 1881").
/// A token is a run of ASCII letters, digits and `|`; it is folded only if
/// every letter in it is a digit look-alike and digits are at least half of
/// it, so ordinary words are never touched. Byte-for-byte (ASCII to ASCII),
/// so ranges found in the result are valid ranges in `input`. `None` when
/// nothing changed.
pub(crate) fn fold_digit_confusables(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    while i < bytes.len() {
        let is_tok = |b: u8| b.is_ascii_alphanumeric() || b == b'|';
        if !is_tok(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_tok(bytes[i]) {
            i += 1;
        }
        let tok = &bytes[start..i];
        let digits = tok.iter().filter(|b| b.is_ascii_digit()).count();
        let lookalikes = tok.iter().filter(|&&b| digit_for(b).is_some()).count();
        if digits == 0 || lookalikes == 0 || digits + lookalikes != tok.len() || digits < lookalikes
        {
            continue;
        }
        let buf = out.get_or_insert_with(|| bytes.to_vec());
        for (k, &b) in tok.iter().enumerate() {
            if let Some(d) = digit_for(b) {
                buf[start + k] = d;
            }
        }
    }
    // Only ASCII bytes were replaced with ASCII bytes: still valid UTF-8.
    out.map(|v| String::from_utf8(v).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_diacritics_and_space() {
        assert_eq!(
            fold_str("  José\n\tÅström  ", FoldMode::Case),
            "josé åström"
        );
        assert_eq!(fold_str("José  Åström", FoldMode::Plain), "jose astrom");
        assert_eq!(fold_str("Straße Ørsted", FoldMode::Plain), "strasse orsted");
        assert_eq!(fold_str("O’Brien", FoldMode::Plain), "o'brien");
        assert_eq!(fold_str("O’Brien", FoldMode::Fuzzy), "o'brlen");
    }

    #[test]
    fn folds_ocr_confusables() {
        let f = |s| fold_str(s, FoldMode::Fuzzy);
        let a = f("Jane Citizen");
        assert_eq!(f("Jane Cltizen"), a);
        assert_eq!(f("Jane C1tizen"), a);
        assert_eq!(f("JANE CITIZEN"), a);
        assert_eq!(f("Sam"), f("5am"));
        assert_eq!(f("Mark"), f("rnark"));
        assert_eq!(f("Wallaby"), f("VVallaby"));
        assert_eq!(f("B0b"), f("Bob"));
        // "r n" across a space is not "m".
        assert_eq!(f("r n"), "r n");
    }

    #[test]
    fn folds_letters_back_to_digits_only_in_digit_tokens() {
        let f = fold_digit_confusables;
        assert_eq!(
            f("Card 4o12 8888 l881 1881").as_deref(),
            Some("Card 4012 8888 1881 1881")
        );
        assert_eq!(f("code 1234S6").as_deref(), Some("code 123456"));
        // Words, mostly-letter tokens and tokens with other letters stay.
        assert_eq!(f("Hello world"), None);
        assert_eq!(f("lo1"), None);
        assert_eq!(f("v1.2.3 and A12"), None);
        assert_eq!(f("no digits OOO"), None);
        // Same length, so byte offsets still line up.
        let s = "x 4o12 é 99l9";
        assert_eq!(f(s).unwrap().len(), s.len());
    }

    #[test]
    fn maps_back_to_original_bytes() {
        let text = "Hi  Jösé\nrnark!";
        let f = fold(text, FoldMode::Fuzzy);
        let at = f.text.find("jose").unwrap();
        assert_eq!(&text[f.original(at..at + 4).unwrap()], "Jösé");
        let at = f.text.find("mark").unwrap();
        assert_eq!(&text[f.original(at..at + 4).unwrap()], "rnark");
        assert!(f.original(3..3).is_none());
    }
}
