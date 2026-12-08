//! Second look: re-reading the parts of an OCR region where the first pass
//! is likely wrong or blind, on tight crops at a higher scale.
//!
//! A whole region is read once at the scale its size and the time budget
//! allow (often 1x for big areas). That pass misses or mangles exactly the
//! text Veil cares most about: small monospaced tokens (keys read in pieces,
//! `N7` merged into `W`), lines Windows OCR drops entirely (see
//! `imageprep::erase_underscores`), and small labels. Refinement then:
//!
//! 1. finds text-like ink with no recognized words on it ([`ink_boxes`]:
//!    rows of strong contrast changes, polarity independent) - dropped lines;
//! 2. flags recognized lines that look damaged or matter: long key-like
//!    tokens, words split at odd places, junk characters, secret-ish labels,
//!    and small text read at 1x;
//! 3. plans tight crops (the line plus a margin) at a scale that brings the
//!    text to about 24 px, most valuable first, until the time budget runs out
//!    ([`plan`]); dropped ink is also read thresholded to black and white at
//!    a smaller scale, because the engine skips some low-contrast labels
//!    ("CVV" in muted grey at 125%) at one scale and reads them at another;
//! 4. puts the best read of each crop in place of the first-pass words inside
//!    it when it is at least about as good ([`merge`]).
//!
//! Everything here is pure geometry and text statistics, in whatever pixel
//! space the caller uses (image or desktop), so it is unit-tested without
//! an OCR engine. Never log the words.

use veil_core::Rect;
use veil_core::detect::OcrWord;

use crate::imageprep::GrayImage;
use crate::textlayout;

/// Recognized words and their rects, in the caller's pixel space.
pub type Words = Vec<(String, Rect)>;

/// Contrast step (gray levels) between neighbouring pixels that counts as a
/// glyph edge.
const EDGE: i32 = 48;
/// Edges closer than this (px) belong to the same run of text on a row.
const EDGE_JOIN: u32 = 8;
/// Text height (px) refined crops are scaled to.
const TARGET_TEXT_PX: f32 = 24.0;
/// Text this small (px) read at under 1.5x is worth a second look.
const SMALL_TEXT_PX: i32 = 16;
/// Ink boxes taller than this (px at 1x) are pictures, not lines of text.
const MAX_INK_BOX_H: i32 = 120;
/// Most crops planned for one region.
const MAX_CROPS: usize = 24;

/// Text-like ink in `img` (1x gray, any polarity): boxes of rows that have
/// runs of strong contrast changes, the way glyphs do. Horizontal rules,
/// flat areas and gradients give no boxes; pictures give tall ones, which are
/// dropped. Coordinates are `img` pixels offset by `origin`.
pub fn ink_boxes(img: &GrayImage, origin: (i32, i32)) -> Vec<Rect> {
    let (w, h) = (img.width as usize, img.height as usize);
    if w < 2 || h == 0 {
        return Vec::new();
    }
    // Open boxes: (x0, x1, y0, last row seen).
    let mut open: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut done: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut segs: Vec<(u32, u32)> = Vec::new();
    for y in 0..h {
        let row = &img.data[y * w..(y + 1) * w];
        segs.clear();
        let mut cur: Option<(u32, u32, u32)> = None; // start, end, edges
        for x in 0..w - 1 {
            if (row[x + 1] as i32 - row[x] as i32).abs() < EDGE {
                continue;
            }
            let x = x as u32;
            cur = match cur {
                Some((s, e, n)) if x - e <= EDGE_JOIN => Some((s, x + 1, n + 1)),
                Some((s, e, n)) => {
                    if n >= 3 {
                        segs.push((s, e));
                    }
                    Some((x, x + 1, 1))
                }
                None => Some((x, x + 1, 1)),
            };
        }
        if let Some((s, e, n)) = cur
            && n >= 3
        {
            segs.push((s, e));
        }
        let y = y as u32;
        // Close boxes that didn't continue on the last two rows (one empty
        // row inside a line is fine: dots over "i", thin strokes).
        let mut k = 0;
        while k < open.len() {
            if open[k].3 + 2 < y {
                done.push(open.swap_remove(k));
            } else {
                k += 1;
            }
        }
        for &(s, e) in &segs {
            let mut joined: Option<usize> = None;
            let mut k = 0;
            while k < open.len() {
                let b = open[k];
                let touches = s <= b.1 + EDGE_JOIN && b.0 <= e + EDGE_JOIN;
                if !touches {
                    k += 1;
                    continue;
                }
                match joined {
                    None => {
                        let b = &mut open[k];
                        b.0 = b.0.min(s);
                        b.1 = b.1.max(e);
                        b.3 = y;
                        joined = Some(k);
                        k += 1;
                    }
                    Some(j) => {
                        // The segment bridges two boxes: merge them. `j < k`,
                        // so the swap doesn't move `open[j]`.
                        let other = open.swap_remove(k);
                        let b = &mut open[j];
                        b.0 = b.0.min(other.0);
                        b.1 = b.1.max(other.1);
                        b.2 = b.2.min(other.2);
                        joined = Some(j);
                    }
                }
            }
            if joined.is_none() {
                open.push((s, e, y, y));
            }
        }
    }
    done.extend(open);
    done.into_iter()
        .map(|(x0, x1, y0, y1)| {
            Rect::from_ltrb(
                origin.0 + x0 as i32,
                origin.1 + y0 as i32,
                origin.0 + x1 as i32 + 1,
                origin.1 + y1 as i32 + 1,
            )
        })
        .filter(|r| r.h >= 5 && r.h <= MAX_INK_BOX_H && r.w >= 8)
        .collect()
}

/// Fixed engine cost per call (ms) until measured: Windows OCR spends a few
/// milliseconds on even a tiny image.
pub const DEFAULT_MS_PER_CALL: f32 = 8.0;
/// Wall-clock time refinement always gets, even when the first pass used up
/// the round (dropped secrets are worth a little lag).
pub const REFINE_MIN_MS: f32 = 60.0;
/// Most wall-clock time refinement takes per round.
pub const REFINE_MAX_MS: f32 = 150.0;

/// Engine time (summed over `workers` running in parallel) refinement may
/// spend after a first pass that took `first_pass_ms` of a `round_ms` round.
pub fn budget_ms(first_pass_ms: f32, round_ms: f32, workers: usize) -> f32 {
    (round_ms - first_pass_ms).clamp(REFINE_MIN_MS, REFINE_MAX_MS) * workers.max(1) as f32
}

/// What refinement may spend and how the first pass was read.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// Scale the first pass used.
    pub first_scale: f32,
    /// Engine cost, milliseconds per megapixel (measured).
    pub ms_per_mpx: f32,
    /// Fixed engine cost per call, milliseconds (measured).
    pub ms_per_call: f32,
    /// Time refinement may take, summed over all crops (they run in
    /// parallel on several workers, so this is budget x workers).
    pub budget_ms: f32,
    /// Engine's largest image side.
    pub max_dim: u32,
}

/// A part of the region to read again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    /// The area whose words the re-read replaces.
    pub core: Rect,
    /// What is read: the core plus a margin, clipped to the region.
    pub src: Rect,
    pub scale: f32,
    /// Higher is read first.
    pub priority: u32,
    /// Read thresholded to black and white (`imageprep::binarize`). Text
    /// the first pass dropped is read both ways; the better read wins.
    pub binary: bool,
}

impl Crop {
    /// Estimated engine time.
    pub fn cost_ms(&self, p: &Params) -> f32 {
        let px = self.src.w as f32 * self.scale * self.src.h as f32 * self.scale;
        p.ms_per_call + px / 1_000_000.0 * p.ms_per_mpx
    }
}

/// Labels that make the text next to them worth reading carefully.
const KEY_WORDS: &[&str] = &[
    "key",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "pin",
    "api",
    "private",
    "begin",
    "ssh",
    "stripe",
    "github",
    "aws",
    "auth",
    "bearer",
    "seed",
    "phrase",
    "recovery",
    "mnemonic",
    "wallet",
    "iban",
    "bsb",
    "account",
    "routing",
    "sort",
    "card",
    "cvv",
    "cvc",
    "expiry",
    "expires",
    "code",
    "otp",
    "2fa",
    "verification",
    "address",
    "phone",
    "email",
];

/// Long tokens shaped like keys, ids and hashes (not words, emails, URLs or
/// version numbers). First-pass reads of these are often a character off.
fn keyish(t: &str) -> bool {
    let n = t.chars().count();
    if n < 10 || t.contains('@') || t.contains("://") || t.matches('.').count() > 1 {
        return false;
    }
    let letters = t.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let marks = t
        .chars()
        .any(|c| c.is_ascii_digit() || matches!(c, '_' | '+' | '/' | '='));
    let inner_caps = t.chars().skip(1).filter(char::is_ascii_uppercase).count();
    let all_caps = letters >= 12 && !t.chars().any(|c| c.is_ascii_lowercase());
    (marks && letters >= 4) || (n >= 12 && inner_caps >= 2) || (n >= 16 && all_caps)
}

/// Digits and the letters OCR reads them as.
fn numberish(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, 'O' | 'o' | 'l' | 'I' | '|' | 'S' | 'B' | 'Z')
}

/// How suspicious a recognized line looks, 0 = fine. Labels and small text
/// only add to a line that already looks damaged or key-like.
fn line_score(words: &[&OcrWord], first_scale: f32) -> u32 {
    let mut score = 0;
    let h = median_height(words);
    if words.iter().any(|w| keyish(&w.text)) {
        score += 3;
    }
    // Words split where there is no real space (a word space is about a
    // quarter of the text height or more): "g hp_Vei". And numbers split at
    // their dots with a letter read for a digit: "203 .O. 113.42".
    let fragmented = words.windows(2).any(|p| {
        let gap = p[1].rect.x - p[0].rect.right();
        let dotted = |t: &str| t.starts_with('.') || t.ends_with('.');
        let digits = |t: &str| {
            let alnum: Vec<char> = t.chars().filter(|c| c.is_alphanumeric()).collect();
            !alnum.is_empty() && alnum.iter().all(|&c| numberish(c))
        };
        let split_number = (dotted(&p[0].text) || dotted(&p[1].text))
            && digits(&p[0].text)
            && digits(&p[1].text)
            && gap * 2 < h;
        gap * 5 < h || split_number
    });
    if fragmented {
        score += 2;
    }
    // Junk inside tokens: OCR's stand-ins for what it couldn't read ("2€3",
    // "—-END"), and underscores (the lines Windows OCR damages most).
    let typographic = |c: char| matches!(c, '’' | '‘' | '“' | '”' | '•' | '·' | '…');
    let junk = words.iter().any(|w| {
        let alnum = w.text.chars().filter(|c| c.is_alphanumeric()).count();
        alnum > 0
            && w.text.chars().any(|c| {
                (!c.is_ascii() && !c.is_alphabetic() && !typographic(c)) || matches!(c, '_' | '|')
            })
    });
    if junk {
        score += 1;
    }
    let labelled = words.iter().any(|w| {
        let l = w
            .text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase();
        KEY_WORDS.contains(&l.as_str())
    });
    if score > 0 && labelled {
        score += 1;
    }
    if score > 0 && h < SMALL_TEXT_PX && first_scale < 1.5 {
        score += 1;
    }
    score
}

fn median_height(words: &[&OcrWord]) -> i32 {
    let mut hs: Vec<i32> = words.iter().map(|w| w.rect.h).collect();
    hs.sort_unstable();
    hs.get(hs.len() / 2).copied().unwrap_or(0)
}

/// Fraction of `b`'s area covered by word rects.
fn coverage(b: &Rect, words: &[(String, Rect)]) -> f32 {
    let covered: i64 = words.iter().map(|(_, r)| r.intersect(b).area()).sum();
    covered as f32 / b.area().max(1) as f32
}

/// Scale for a crop with text `text_h` px tall.
fn crop_scale(text_h: i32) -> f32 {
    let s = (TARGET_TEXT_PX / text_h.max(1) as f32).clamp(1.5, 2.5);
    // Quarter steps keep the bilinear resampling regular.
    (s * 4.0).round() / 4.0
}

/// Extra context (px) each side of a piece when a wide line is read in
/// pieces, so tokens across a cut are whole in one of them.
const PIECE_OVERLAP: i32 = 128;

/// Crops for one core: one, or several side by side when the line is too
/// wide for the engine at this scale.
fn crops_for(core: Rect, h: i32, priority: u32, bounds: Rect, max_dim: u32) -> Vec<Crop> {
    let margin = h.clamp(8, 24);
    let scale = crop_scale(h);
    let fit_w = (max_dim as f32 / scale) as i32;
    if (core.h + 2 * margin) as f32 * scale > max_dim as f32 {
        return Vec::new();
    }
    let crop = |core: Rect, side: i32| Crop {
        core,
        src: Rect::from_ltrb(
            core.x - side,
            core.y - margin,
            core.right() + side,
            core.bottom() + margin,
        )
        .intersect(&bounds),
        scale,
        priority,
        binary: false,
    };
    if core.w + 2 * margin <= fit_w {
        return vec![crop(core, margin)];
    }
    let side = margin + PIECE_OVERLAP;
    let piece_w = fit_w - 2 * side;
    if piece_w < 64 {
        return Vec::new();
    }
    let n = (core.w + piece_w - 1) / piece_w;
    let step = core.w / n + 1;
    (0..n)
        .map(|i| {
            let x0 = core.x + i * step;
            let x1 = (x0 + step).min(core.right());
            crop(Rect::from_ltrb(x0, core.y, x1, core.bottom()), side)
        })
        .filter(|c| !c.core.is_empty())
        .collect()
}

/// Plan the crops to re-read. `words` are the first pass's words, `ink` the
/// region's [`ink_boxes`], `bounds` the region (crops never leave it); all
/// in the same pixel space. Most valuable first, within `p.budget_ms`.
pub fn plan(words: &[(String, Rect)], ink: &[Rect], bounds: Rect, p: &Params) -> Vec<Crop> {
    plan_all(words, ink, bounds, p).0
}

/// [`plan`], also saying whether everything worth re-reading fitted: false
/// when candidates were left out for lack of time or room.
pub fn plan_all(
    words: &[(String, Rect)],
    ink: &[Rect],
    bounds: Rect,
    p: &Params,
) -> (Vec<Crop>, bool) {
    struct Cand {
        core: Rect,
        /// Text height.
        h: i32,
        priority: u32,
        /// Holds ink the first pass didn't read at all.
        dropped: bool,
    }
    let mut cand: Vec<Cand> = Vec::new();

    let ocr_words: Vec<OcrWord> = words
        .iter()
        .map(|(text, rect)| OcrWord {
            text: text.clone(),
            rect: *rect,
        })
        .collect();
    let layout = textlayout::build_layout(ocr_words);
    let lines: Vec<(Rect, Vec<&OcrWord>)> = layout
        .lines
        .iter()
        .filter_map(|l| {
            let b = l.words.iter().map(|w| w.rect).reduce(|a, b| a.union(&b))?;
            Some((b, l.words.iter().collect()))
        })
        .collect();

    // 1. Ink nobody read: dropped lines. A box only partly explained by
    //    words (a token missing at the end of a row) counts too.
    let dropped: Vec<Rect> = ink
        .iter()
        .copied()
        .filter(|b| coverage(b, words) < 0.5)
        .collect();
    for b in &dropped {
        // One or two glyphs on their own: mostly list numbers, icons and
        // bullets, sometimes the stub of a word wrapped at a column edge
        // ("accide" / "nt"). Read once, after everything else.
        if b.w < 2 * b.h {
            cand.push(Cand {
                core: *b,
                h: b.h,
                priority: 1,
                dropped: false,
            });
            continue;
        }
        // A label on the same row makes it a form value: likely private.
        let row_label = lines.iter().any(|(lb, _)| {
            let overlap = lb.bottom().min(b.bottom()) - lb.y.max(b.y);
            overlap * 2 >= lb.h.min(b.h) && lb.right() <= b.x
        });
        cand.push(Cand {
            core: *b,
            h: b.h,
            priority: if row_label { 5 } else { 4 },
            dropped: true,
        });
    }

    // 2. Recognized lines that look damaged or matter.
    for (lb, lw) in &lines {
        let score = line_score(lw, p.first_scale);
        if score == 0 {
            continue;
        }
        // Take unread ink on the same row next to the line along (the rest
        // of a token the first pass cut short).
        let h = median_height(lw).max(1);
        let mut core = *lb;
        for b in &dropped {
            let overlap = core.bottom().min(b.bottom()) - core.y.max(b.y);
            let near = (b.x - core.right()).max(core.x - b.right()) <= 3 * h;
            if overlap * 2 >= core.h.min(b.h) && near {
                core = core.union(b);
            }
        }
        let dropped_here = core != *lb;
        cand.push(Cand {
            core,
            h,
            priority: score,
            dropped: dropped_here,
        });
    }

    // Overlapping candidates become one crop (highest priority wins).
    cand.sort_by_key(|c| std::cmp::Reverse(c.priority));
    let mut merged: Vec<Cand> = Vec::new();
    for c in cand {
        if let Some(m) = merged.iter_mut().find(|m| {
            let a = m.core.inflate(2);
            a.intersects(&c.core) && a.union(&c.core).h <= 6 * m.h.max(c.h)
        }) {
            m.core = m.core.union(&c.core);
            m.h = m.h.min(c.h);
            m.priority = m.priority.max(c.priority);
            m.dropped |= c.dropped;
        } else {
            merged.push(c);
        }
    }

    let mut out = Vec::new();
    let mut spent = 0.0;
    let mut all = true;
    for c in merged {
        let core = c.core.intersect(&bounds);
        if core.is_empty() {
            continue;
        }
        let mut pieces = crops_for(core, c.h, c.priority, bounds, p.max_dim);
        if c.dropped {
            // Text the engine wouldn't read at all: also try it in black
            // and white (low-contrast and coloured text), at a smaller
            // scale. Short muted labels ("CVV" at 125%) come out of the
            // engine at some scales and not others; nearer 1x is likelier.
            let twins: Vec<Crop> = pieces
                .iter()
                .map(|c| Crop {
                    binary: true,
                    scale: (c.scale - 0.75).max(1.0),
                    ..*c
                })
                .collect();
            pieces.extend(twins);
        }
        let cost: f32 = pieces.iter().map(|c| c.cost_ms(p)).sum();
        if pieces.is_empty() {
            continue;
        }
        if spent + cost > p.budget_ms || out.len() + pieces.len() > MAX_CROPS {
            all = false;
            continue;
        }
        spent += cost;
        out.extend(pieces);
    }
    (out, all)
}

/// How much readable text a set of words holds: alphanumeric characters,
/// minus a penalty for OCR's junk characters.
fn quality(words: &[&(String, Rect)]) -> i32 {
    words
        .iter()
        .flat_map(|(t, _)| t.chars())
        .map(|c| {
            if c.is_alphanumeric() && c.is_ascii() {
                1
            } else if c.is_ascii_punctuation() {
                0
            } else {
                -2
            }
        })
        .sum()
}

fn center_in(r: &Rect, area: &Rect) -> bool {
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    area.contains_point(cx, cy)
}

/// Replace first-pass words with re-read ones, crop by crop. `results[i]` is
/// the words read for `crops[i]` (`None`: the crop failed; keep the first
/// pass). Reads of the same core (plain and black-and-white) compete first;
/// the best one replaces the words centred in its core when it found at
/// least about as much text. Words read in a crop's margin are dropped (the
/// first pass or another crop owns them).
pub fn merge(first: Words, crops: &[Crop], results: Vec<Option<Words>>) -> Words {
    let mut words = first;
    // Best read per core, in crop order.
    let mut best: Vec<(Rect, i32, Words)> = Vec::new();
    for (crop, result) in crops.iter().zip(results) {
        let Some(found) = result else { continue };
        let core = crop.core.inflate(2);
        let new: Words = found
            .into_iter()
            .filter(|(t, r)| !t.trim().is_empty() && center_in(r, &core))
            .collect();
        if new.is_empty() {
            continue;
        }
        let q = quality(&new.iter().collect::<Vec<_>>());
        match best.iter_mut().find(|(c, _, _)| *c == core) {
            Some(b) if q > b.1 => *b = (core, q, new),
            Some(_) => {}
            None => best.push((core, q, new)),
        }
    }
    for (core, q, new) in best {
        let old: Vec<&(String, Rect)> = words.iter().filter(|(_, r)| center_in(r, &core)).collect();
        if q * 4 < quality(&old) * 3 {
            continue;
        }
        words.retain(|(_, r)| !center_in(r, &core));
        words.extend(new);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> Params {
        Params {
            first_scale: 1.0,
            ms_per_mpx: 80.0,
            ms_per_call: 6.0,
            budget_ms: 500.0,
            max_dim: 2600,
        }
    }

    fn word(t: &str, x: i32, y: i32, w: i32) -> (String, Rect) {
        (t.to_string(), Rect::new(x, y, w, 12))
    }

    /// A light image with dark "text" blocks: glyph-like stripes.
    fn image_with_text(w: u32, h: u32, lines: &[(u32, u32, u32)]) -> GrayImage {
        let mut data = vec![245u8; (w * h) as usize];
        for &(x0, y0, len) in lines {
            for y in y0..y0 + 11 {
                for x in x0..x0 + len {
                    // 2 px strokes every 4 px, like letters.
                    if (x - x0) % 4 < 2 {
                        data[(y * w + x) as usize] = 30;
                    }
                }
            }
        }
        GrayImage {
            width: w,
            height: h,
            data,
        }
    }

    #[test]
    fn ink_boxes_find_text_lines_not_rules_or_flat_areas() {
        let mut img = image_with_text(400, 120, &[(20, 10, 100), (200, 10, 60), (20, 40, 300)]);
        // A horizontal rule and a solid block: no glyph edges inside.
        for x in 10..390 {
            img.data[(70 * 400 + x) as usize] = 0;
        }
        for y in 80..110 {
            for x in 100..300 {
                img.data[(y * 400 + x) as usize] = 90;
            }
        }
        let boxes = ink_boxes(&img, (1000, 2000));
        assert_eq!(boxes.len(), 3, "{boxes:?}");
        // Within a pixel of the strokes (edges sit between pixels).
        let near = |b: &Rect, x: i32, y: i32, w: i32| {
            (b.x - x).abs() <= 1 && b.y == y && (b.w - w).abs() <= 2 && b.h == 11
        };
        assert!(boxes.iter().any(|b| near(b, 1020, 2010, 98)), "{boxes:?}");
        assert!(boxes.iter().any(|b| near(b, 1200, 2010, 58)), "{boxes:?}");
        assert!(boxes.iter().any(|b| near(b, 1020, 2040, 298)), "{boxes:?}");
        // Dark mode reads the same.
        let mut dark = image_with_text(400, 60, &[(20, 10, 100)]);
        for v in &mut dark.data {
            *v = 255 - *v;
        }
        assert_eq!(ink_boxes(&dark, (0, 0)).len(), 1);
    }

    #[test]
    fn dropped_lines_and_damaged_tokens_are_planned() {
        let bounds = Rect::new(0, 0, 1000, 400);
        let words = vec![
            word("Stripe", 20, 100, 50),
            word("GitHub", 20, 140, 50),
            word("g", 600, 140, 8),
            word("hp_Vei", 609, 140, 50),
            word("Contact", 20, 20, 60),
            word("Hello", 20, 300, 40),
            word("world", 64, 300, 40),
        ];
        // Ink on the Stripe row that no word explains, and the text that is
        // explained.
        let ink = vec![
            Rect::new(600, 100, 240, 12),
            Rect::new(20, 300, 84, 12),
            Rect::new(20, 20, 60, 12),
        ];
        let crops = plan(&words, &ink, bounds, &params());
        assert_eq!(crops.len(), 3, "{crops:?}");
        // The dropped value on a labelled row first, read plain and in
        // black and white.
        assert_eq!(crops[0].core, Rect::new(600, 100, 240, 12));
        assert_eq!(
            crops[1],
            Crop {
                binary: true,
                scale: crops[0].scale - 0.75,
                ..crops[0]
            }
        );
        assert!(!crops[0].binary);
        assert!(crops[0].src.contains(&crops[0].core));
        assert!(crops[0].scale >= 1.5);
        // The fragmented token line next, read once.
        assert!(crops[2].core.contains(&Rect::new(600, 140, 59, 12)));
        assert!(!crops[2].binary);
        // Plain prose isn't re-read.
        assert!(!crops.iter().any(|c| c.core.y == 300));
    }

    #[test]
    fn lone_glyphs_are_read_last_and_once() {
        let bounds = Rect::new(0, 0, 1000, 400);
        let words = vec![word("abandon", 40, 100, 52), word("CVV", 20, 200, 30)];
        // A list number OCR skipped, an icon, and a dropped three-digit value.
        let glyphs = [Rect::new(20, 100, 17, 10), Rect::new(600, 20, 14, 14)];
        let value = Rect::new(300, 200, 24, 12);
        let ink = vec![glyphs[0], glyphs[1], value];
        let crops = plan(&words, &ink, bounds, &params());
        let cores: Vec<Rect> = crops.iter().map(|c| c.core).collect();
        // The value plain and in black and white, then each glyph once.
        assert_eq!(cores, vec![value, value, glyphs[0], glyphs[1]], "{crops:?}");
        assert!(crops[2..].iter().all(|c| c.priority == 1 && !c.binary));
        // With only enough budget for the value, the glyphs are what's left.
        let value_cost: f32 = crops[..2].iter().map(|c| c.cost_ms(&params())).sum();
        let tight = plan(
            &words,
            &ink,
            bounds,
            &Params {
                budget_ms: value_cost + 1.0,
                ..params()
            },
        );
        assert_eq!(tight.len(), 2);
        assert!(tight.iter().all(|c| c.core == value));
    }

    #[test]
    fn plan_respects_budget_bounds_and_engine_size() {
        let bounds = Rect::new(0, 0, 3000, 200);
        let ink = vec![Rect::new(10, 10, 2900, 14), Rect::new(10, 60, 100, 14)];
        let crops = plan(&[], &ink, bounds, &params());
        // The wide line is read in pieces that fit the engine.
        assert!(crops.len() >= 3, "{crops:?}");
        for c in &crops {
            assert!(bounds.contains(&c.src));
            assert!(c.src.contains(&c.core));
            assert!((c.src.w as f32 * c.scale) as u32 <= 2600, "{c:?}");
        }
        // Each piece is read plain and, as dropped ink, in black and white.
        let wide: Vec<&Crop> = crops.iter().filter(|c| c.core.y == 10).collect();
        let plain: i32 = wide.iter().filter(|c| !c.binary).map(|c| c.core.w).sum();
        let binary: i32 = wide.iter().filter(|c| c.binary).map(|c| c.core.w).sum();
        assert_eq!(plain, 2900);
        assert_eq!(binary, 2900);
        let none = plan(
            &[],
            &ink,
            bounds,
            &Params {
                budget_ms: 1.0,
                ..params()
            },
        );
        assert!(none.is_empty());
    }

    #[test]
    fn merge_replaces_only_when_the_reread_is_as_good() {
        let first = vec![
            word("g", 600, 140, 8),
            word("hp_Vei", 609, 140, 50),
            word("GitHub", 20, 140, 50),
        ];
        let crop = Crop {
            core: Rect::new(590, 138, 300, 16),
            src: Rect::new(570, 120, 340, 50),
            scale: 2.0,
            priority: 3,
            binary: false,
        };
        let better = vec![
            word("ghp_VeilPracticeNotARealToken", 600, 140, 280),
            // Read in the margin: dropped.
            word("noise", 575, 122, 10),
        ];
        let out = merge(first.clone(), &[crop], vec![Some(better)]);
        let texts: Vec<&str> = out.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(texts, vec!["GitHub", "ghp_VeilPracticeNotARealToken"]);
        // A worse re-read, an empty one or a failed one keeps the first pass.
        let worse = vec![word("g", 600, 140, 8)];
        assert_eq!(merge(first.clone(), &[crop], vec![Some(worse)]), first);
        assert_eq!(merge(first.clone(), &[crop], vec![Some(vec![])]), first);
        assert_eq!(merge(first.clone(), &[crop], vec![None]), first);
        // Text where the first pass had none is added.
        let dropped = Crop {
            core: Rect::new(600, 100, 240, 12),
            ..crop
        };
        let out = merge(
            first.clone(),
            &[dropped],
            vec![Some(vec![word("sk_live_x", 600, 100, 200)])],
        );
        assert_eq!(out.len(), 4);
        // Plain and black-and-white reads of one core: the better one wins,
        // whichever comes first.
        let twin = Crop {
            binary: true,
            ..dropped
        };
        let short = vec![word("cw", 600, 100, 20)];
        let long = vec![word("CVV", 600, 100, 30), word("code", 640, 100, 40)];
        for (a, b) in [(short.clone(), long.clone()), (long.clone(), short.clone())] {
            let out = merge(vec![], &[dropped, twin], vec![Some(a), Some(b)]);
            let texts: Vec<&str> = out.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(texts, vec!["CVV", "code"]);
        }
    }

    #[test]
    fn budget_follows_the_round() {
        assert_eq!(budget_ms(100.0, 250.0, 1), 150.0);
        assert_eq!(budget_ms(240.0, 250.0, 1), REFINE_MIN_MS);
        assert_eq!(budget_ms(0.0, 250.0, 1), REFINE_MAX_MS);
        assert_eq!(budget_ms(200.0, 250.0, 3), 3.0 * REFINE_MIN_MS);
    }

    #[test]
    fn suspicious_lines_score() {
        let w = |t: &str, x: i32, wd: i32| OcrWord {
            text: t.into(),
            rect: Rect::new(x, 0, wd, 12),
        };
        let score = |ws: &[OcrWord]| line_score(&ws.iter().collect::<Vec<_>>(), 1.0);
        assert_eq!(score(&[w("Hello", 0, 40), w("world", 46, 40)]), 0);
        assert!(score(&[w("AKIAIOSFODNWEXAMPLE", 0, 150)]) >= 3);
        assert!(score(&[w("g", 0, 8), w("hp_Vei", 9, 50)]) >= 2);
        assert!(score(&[w("Server.", 0, 40), w("2€3.0.113.42", 46, 90)]) >= 1);
        // A number split at its dots, a letter read for a digit.
        assert!(score(&[w("203", 0, 22), w(".O.", 25, 12), w("113.42", 40, 40)]) >= 2);
        // Sentences that end and start with numbers keep a real space.
        assert_eq!(score(&[w("in 2024.", 0, 50), w("30", 56, 14)]), 0);
    }
}
