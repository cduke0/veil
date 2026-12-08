//! OCR layout: lines of words with rects, and mapping detections back to rects.
//!
//! Lines are joined with '\n' and words with ' ', so detectors see the text in
//! reading order and multi-line detectors (PEM keys, seed phrases, addresses)
//! work across lines. Each detection maps back to the words its byte range
//! touches: a partial-word match covers the whole word, and the result is one
//! padded rect per line, spanning the first to the last involved word.
//! Stacked lines of a key block or seed phrase merge into one rect, so a line
//! OCR missed in the middle is covered too; other multi-line detections get a
//! filler between stacked lines so no slit shows (see `stack_lines`).
//!
//! Form rows: OCR layouts split a row like "BSB ........ 062-000" into two
//! lines (a big gap means another column), which would separate a value from
//! its label. A short label-like line on the same visual row, to the left of
//! a line, is repeated in front of it as context ("BSB: 062-000"). Context
//! text maps to no words, so detections only ever cover the value.

use crate::category::Category;
use crate::geometry::Rect;

use super::{DetectorSet, TextContext};

#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    /// Desktop physical pixels.
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OcrLine {
    pub words: Vec<OcrWord>,
}

/// Recognized text for one area, in reading order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextLayout {
    pub lines: Vec<OcrLine>,
}

/// A detection mapped to screen space: one rect per line it touches, covering
/// exactly the words involved (padded slightly so glyph edges don't peek out).
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutDetection {
    pub category: Category,
    pub confidence: f32,
    pub detector: &'static str,
    pub rects: Vec<Rect>,
}

/// Padding around covered words: enough for anti-aliased glyph edges,
/// descenders and accents, scaled with the text height.
pub fn word_padding(line_height: i32) -> i32 {
    (line_height / 6).clamp(2, 16)
}

struct Span {
    line: usize,
    start: usize,
    end: usize,
    rect: Rect,
}

/// Usable words of a line (non-empty text and rect).
fn usable(line: &OcrLine) -> impl Iterator<Item = &OcrWord> {
    line.words
        .iter()
        .filter(|w| !w.text.trim().is_empty() && !w.rect.is_empty())
}

/// Bounding box of a line's words.
fn line_box(line: &OcrLine) -> Option<Rect> {
    usable(line).map(|w| w.rect).reduce(|a, b| a.union(&b))
}

/// Push a word's text, keeping the join unambiguous (OCR words never contain
/// line breaks, but be safe).
fn push_word(text: &mut String, w: &str) {
    for c in w.chars() {
        text.push(if c == '\n' || c == '\r' { ' ' } else { c });
    }
}

/// Most words, characters and digits a row label may have.
const LABEL_MAX_WORDS: usize = 4;
const LABEL_MAX_CHARS: usize = 32;
const LABEL_MAX_DIGITS: usize = 2;
/// Farthest a label may sit from its value, in line heights.
const LABEL_MAX_GAP_LINES: i32 = 50;

/// Short, label-shaped text: "BSB", "Card number", "CVV", "Expires:".
fn label_like(line: &OcrLine) -> bool {
    let words: Vec<&str> = usable(line).map(|w| w.text.trim()).collect();
    if words.is_empty() || words.len() > LABEL_MAX_WORDS {
        return false;
    }
    let chars: usize = words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len() - 1;
    let digits = words
        .iter()
        .flat_map(|w| w.chars())
        .filter(char::is_ascii_digit)
        .count();
    chars <= LABEL_MAX_CHARS
        && digits <= LABEL_MAX_DIGITS
        && words[0].chars().next().is_some_and(char::is_alphabetic)
}

/// For each line, the label line on its row, if any: the nearest line to its
/// left on the same visual row, when that one is label-like and of a similar
/// text size.
fn row_labels(layout: &TextLayout, boxes: &[Option<Rect>]) -> Vec<Option<usize>> {
    let mut labels = vec![None; layout.lines.len()];
    for (i, bi) in boxes.iter().enumerate() {
        let Some(bi) = bi else { continue };
        let mut nearest: Option<(usize, Rect)> = None;
        for (j, bj) in boxes.iter().enumerate() {
            let Some(bj) = bj else { continue };
            if j == i || bj.right() > bi.x {
                continue;
            }
            let overlap = bi.bottom().min(bj.bottom()) - bi.y.max(bj.y);
            if overlap * 2 < bi.h.min(bj.h) {
                continue;
            }
            if nearest.is_none_or(|(_, n)| bj.right() > n.right()) {
                nearest = Some((j, *bj));
            }
        }
        let Some((j, bj)) = nearest else { continue };
        let gap = bi.x - bj.right();
        let similar = bj.h * 2 >= bi.h && bj.h <= bi.h * 2;
        if similar && gap <= LABEL_MAX_GAP_LINES * bi.h.max(1) && label_like(&layout.lines[j]) {
            labels[i] = Some(j);
        }
    }
    labels
}

pub(crate) fn scan_layout(
    set: &DetectorSet,
    layout: &TextLayout,
    ctx: &TextContext<'_>,
) -> Vec<LayoutDetection> {
    let boxes: Vec<Option<Rect>> = layout.lines.iter().map(line_box).collect();
    let labels = row_labels(layout, &boxes);
    let mut text = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut context: Vec<std::ops::Range<usize>> = Vec::new();
    for (li, line) in layout.lines.iter().enumerate() {
        if li > 0 {
            text.push('\n');
        }
        if let Some(lj) = labels[li] {
            // Context only: no spans, so nothing maps back to the label, and
            // detectors that read runs of words skip it.
            let start = text.len();
            let label: Vec<&str> = usable(&layout.lines[lj]).map(|w| w.text.trim()).collect();
            for (k, w) in label.iter().enumerate() {
                if k > 0 {
                    text.push(' ');
                }
                push_word(&mut text, w);
            }
            if !text.ends_with(':') {
                text.push(':');
            }
            text.push(' ');
            context.push(start..text.len());
        }
        let mut first = true;
        for word in usable(line) {
            if !first {
                text.push(' ');
            }
            first = false;
            let start = text.len();
            push_word(&mut text, word.text.trim());
            spans.push(Span {
                line: li,
                start,
                end: text.len(),
                rect: word.rect,
            });
        }
    }
    if spans.is_empty() {
        return Vec::new();
    }

    let detections = set.scan_with_context(&text, ctx, &context);
    let mut out = Vec::with_capacity(detections.len());
    for d in detections {
        // Spans are sorted by start; find the first word ending after the match start.
        let first = spans.partition_point(|s| s.end <= d.range.start);
        let mut rects: Vec<(usize, Rect)> = Vec::new();
        for s in spans[first..].iter().take_while(|s| s.start < d.range.end) {
            match rects.last_mut() {
                Some((line, r)) if *line == s.line => *r = r.union(&s.rect),
                _ => rects.push((s.line, s.rect)),
            }
        }
        if rects.is_empty() {
            continue;
        }
        let lines: Vec<Rect> = rects.into_iter().map(|(_, r)| r).collect();
        out.push(LayoutDetection {
            category: d.category,
            confidence: d.confidence,
            detector: d.detector,
            rects: stack_lines(d.category, &lines),
        });
    }
    out
}

/// Are two consecutive lines of a detection one stacked block: overlapping
/// horizontally and at most about one missing line apart? Word boxes of
/// capitals-only lines are tight (cap height), so a line pitch is up to about
/// two box heights.
fn stacked(a: &Rect, b: &Rect) -> bool {
    let line_h = a.h.max(b.h);
    let gap = b.y - a.bottom();
    a.x < b.right() && b.x < a.right() && gap >= -line_h && gap <= line_h * 4
}

/// Padded rects for a detection's lines (in reading order).
///
/// Key blocks, seed phrases and recovery code sheets are covered as one block per run of stacked
/// lines, so a line OCR dropped in the middle (or the stub of a wrapped word)
/// is covered too. Other multi-line detections keep one rect per line plus a
/// filler for the gap between stacked lines, so no slit shows between them.
fn stack_lines(category: Category, lines: &[Rect]) -> Vec<Rect> {
    let block = matches!(
        category,
        Category::PrivateKey | Category::SeedPhrase | Category::RecoveryCode
    );
    // (rect, tallest single line in it)
    let mut out: Vec<(Rect, i32)> = Vec::with_capacity(lines.len());
    let mut prev: Option<Rect> = None;
    for &r in lines {
        let joined = prev.is_some_and(|p| stacked(&p, &r));
        match (block, joined, out.last_mut(), prev) {
            (true, true, Some((m, h)), _) => {
                *m = m.union(&r);
                *h = (*h).max(r.h);
            }
            (false, true, _, Some(p)) => {
                // Empty (and skipped) when the lines touch or overlap.
                let filler =
                    Rect::from_ltrb(p.x.max(r.x), p.bottom(), p.right().min(r.right()), r.y);
                if !filler.is_empty() {
                    out.push((filler, p.h.max(r.h)));
                }
                out.push((r, r.h));
            }
            _ => out.push((r, r.h)),
        }
        prev = Some(r);
    }
    out.into_iter()
        .map(|(r, h)| r.inflate(word_padding(h)))
        .collect()
}
