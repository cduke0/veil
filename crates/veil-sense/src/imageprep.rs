//! Preparing OCR input: cut a tile out of a captured BGRA frame, convert to
//! 8-bit gray, upscale (bilinear) and normalise polarity.
//!
//! Windows OCR reads dark text on a light background best; dark-mode UIs
//! (light text on dark) are inverted first. Tiles smaller than the engine's
//! comfortable minimum are padded with their background.
//!
//! Underscores: in fonts whose underscore sits right under the baseline and
//! touches the neighbouring letters (Cascadia Mono/Code, the Windows Terminal
//! default, at UI sizes), Windows OCR drops the *whole line* when it holds two
//! or more of them: `STRIPE_SECRET_KEY`, `sk_live_...`, `my_variable_name`
//! all vanish at every scale. [`erase_underscores`] paints such bars out
//! before recognition (the line then reads as `sk live ...`) and
//! [`restore_underscores`] puts them back into the recognized words by
//! position.

use veil_core::Rect;
use veil_core::frame::CpuImage;

use crate::tiling::TileWord;

/// Smallest side handed to the engine.
pub const MIN_SIDE: u32 = 48;
/// Mean luma under which a tile is treated as dark mode and inverted.
pub const DARK_MEAN: u32 = 110;

#[derive(Clone, PartialEq, Eq)]
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    /// Row-major, one byte per pixel, no padding.
    pub data: Vec<u8>,
}

impl std::fmt::Debug for GrayImage {
    // Never dump pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GrayImage({}x{})", self.width, self.height)
    }
}

#[inline]
fn luma(b: u8, g: u8, r: u8) -> u8 {
    // BT.601 weights, integer.
    ((r as u32 * 77 + g as u32 * 150 + b as u32 * 29) >> 8) as u8
}

/// Gray values of source row `y`, columns `x0..x0 + out.len()`.
#[inline]
fn gray_row(img: &CpuImage, y: usize, x0: usize, out: &mut [u8]) {
    let start = y * img.stride as usize + x0 * 4;
    let bytes = &img.data[start..start + out.len() * 4];
    for (o, p) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *o = luma(p[0], p[1], p[2]);
    }
}

/// Read a tile of `src` (a rect in image pixels) scaled by `scale`.
/// `tile` is in scaled pixels relative to `src`'s top-left.
///
/// This runs over every pixel OCR is handed, so it is written to do the
/// colour conversion once per source pixel (a row at a time) and the
/// interpolation with per-column tables, not four conversions and a table
/// lookup's worth of arithmetic per output pixel.
pub fn extract_gray(img: &CpuImage, src: Rect, scale: f32, tile: Rect) -> GrayImage {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let (w, h) = (tile.w.max(0) as usize, tile.h.max(0) as usize);
    let mut data = vec![255u8; w * h];
    let done = |data: Vec<u8>| GrayImage {
        width: w as u32,
        height: h as u32,
        data,
    };
    if w == 0 || h == 0 || img.width == 0 || img.height == 0 {
        return done(data);
    }
    // Clamp sampling to the source rect inside the image.
    let src = src.intersect(&Rect::new(0, 0, img.width as i32, img.height as i32));
    if src.is_empty() {
        return done(data);
    }

    if (scale - 1.0).abs() < f32::EPSILON {
        // Output column i reads source column src.x + tile.x + i, clamped to
        // the source: a run at the left edge, a straight copy, a run at the
        // right edge.
        let first = src.x + tile.x;
        let i0 = (src.x - first).clamp(0, w as i32) as usize;
        let i1 = (src.right() - first).clamp(i0 as i32, w as i32) as usize;
        let mut edge = [0u8; 1];
        for (j, out) in data.chunks_exact_mut(w).enumerate() {
            let sy = (src.y + tile.y + j as i32).clamp(src.y, src.bottom() - 1) as usize;
            if i0 > 0 {
                gray_row(img, sy, src.x as usize, &mut edge);
                out[..i0].fill(edge[0]);
            }
            if i1 > i0 {
                gray_row(img, sy, (first + i0 as i32) as usize, &mut out[i0..i1]);
            }
            if i1 < w {
                gray_row(img, sy, (src.right() - 1) as usize, &mut edge);
                out[i1..].fill(edge[0]);
            }
        }
        return done(data);
    }

    // Bilinear. Per output column: the two source columns (as offsets into
    // the gray rows) and the weight of the right one.
    let (min_x, max_x) = (src.x as f32, (src.right() - 1) as f32);
    let (min_y, max_y) = (src.y as f32, (src.bottom() - 1) as f32);
    let fx_of = |i: usize| {
        (src.x as f32 + (tile.x as f32 + i as f32 + 0.5) / scale - 0.5).clamp(min_x, max_x)
    };
    let gx0 = fx_of(0).floor() as usize;
    let gx1 = ((fx_of(w - 1).floor() as usize) + 1).min(max_x as usize);
    let cols: Vec<(u32, u32, f32)> = (0..w)
        .map(|i| {
            let fx = fx_of(i);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(max_x as usize);
            ((x0 - gx0) as u32, (x1 - gx0) as u32, fx - x0 as f32)
        })
        .collect();
    // The two source rows being blended, as gray. Rows are reused from one
    // output row to the next (at 2x every source row serves four of them).
    let span = gx1 - gx0 + 1;
    let mut rows = [(usize::MAX, vec![0u8; span]), (usize::MAX, vec![0u8; span])];
    for (j, out) in data.chunks_exact_mut(w).enumerate() {
        let fy =
            (src.y as f32 + (tile.y as f32 + j as f32 + 0.5) / scale - 0.5).clamp(min_y, max_y);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(max_y as usize);
        let ty = fy - y0 as f32;
        if rows[0].0 != y0 {
            if rows[1].0 == y0 {
                rows.swap(0, 1);
            } else {
                gray_row(img, y0, gx0, &mut rows[0].1);
                rows[0].0 = y0;
            }
        }
        if y1 != y0 && rows[1].0 != y1 {
            gray_row(img, y1, gx0, &mut rows[1].1);
            rows[1].0 = y1;
        }
        let top = &rows[0].1;
        let bottom = if y1 == y0 { &rows[0].1 } else { &rows[1].1 };
        for (o, &(x0, x1, tx)) in out.iter_mut().zip(&cols) {
            let (x0, x1) = (x0 as usize, x1 as usize);
            let t = top[x0] as f32 * (1.0 - tx) + top[x1] as f32 * tx;
            let b = bottom[x0] as f32 * (1.0 - tx) + bottom[x1] as f32 * tx;
            // Round to nearest (the values are never negative).
            *o = (t * (1.0 - ty) + b * ty + 0.5) as u8;
        }
    }
    done(data)
}

/// Invert dark-mode tiles so text is dark on light. Returns whether it did.
pub fn normalize_polarity(img: &mut GrayImage) -> bool {
    if img.data.is_empty() {
        return false;
    }
    let sum: u64 = img.data.iter().map(|v| *v as u64).sum();
    let mean = (sum / img.data.len() as u64) as u32;
    if mean < DARK_MEAN {
        for v in &mut img.data {
            *v = 255 - *v;
        }
        true
    } else {
        false
    }
}

/// Pad to at least `MIN_SIDE` on each side with the most common border value
/// (the background). Word rects stay valid: padding goes right and bottom.
pub fn pad_to_min(img: GrayImage) -> GrayImage {
    if img.width >= MIN_SIDE && img.height >= MIN_SIDE {
        return img;
    }
    let bg = border_background(&img);
    let (w, h) = (img.width.max(MIN_SIDE), img.height.max(MIN_SIDE));
    let mut data = vec![bg; (w * h) as usize];
    for y in 0..img.height {
        let src = &img.data[(y * img.width) as usize..((y + 1) * img.width) as usize];
        let dst = (y * w) as usize;
        data[dst..dst + img.width as usize].copy_from_slice(src);
    }
    GrayImage {
        width: w,
        height: h,
        data,
    }
}

fn border_background(img: &GrayImage) -> u8 {
    if img.data.is_empty() {
        return 255;
    }
    let mut hist = [0u32; 256];
    let (w, h) = (img.width as usize, img.height as usize);
    for x in 0..w {
        hist[img.data[x] as usize] += 1;
        hist[img.data[(h - 1) * w + x] as usize] += 1;
    }
    for y in 0..h {
        hist[img.data[y * w] as usize] += 1;
        hist[img.data[y * w + w - 1] as usize] += 1;
    }
    hist.iter()
        .enumerate()
        .max_by_key(|(_, c)| **c)
        .map(|(v, _)| v as u8)
        .unwrap_or(255)
}

/// Most common value of the whole image (its background, for text).
fn background(img: &GrayImage) -> u8 {
    let mut hist = [0u32; 256];
    for v in &img.data {
        hist[*v as usize] += 1;
    }
    hist.iter()
        .enumerate()
        .max_by_key(|(_, c)| **c)
        .map(|(v, _)| v as u8)
        .unwrap_or(255)
}

/// Turn a polarity-normalised image into black text on white, thresholded
/// halfway between the background and the darkest ink. Windows OCR reads
/// some low-contrast or coloured UI text (muted grey labels at 125% scaling)
/// only this way.
pub fn binarize(img: &mut GrayImage) {
    if img.data.is_empty() {
        return;
    }
    let bg = background(img);
    let mut hist = [0u32; 256];
    for v in &img.data {
        hist[*v as usize] += 1;
    }
    // Darkest 1% of pixels, so a stray dark pixel doesn't set the level.
    let mut seen = 0usize;
    let floor = img.data.len() / 100;
    let dark = hist
        .iter()
        .position(|&c| {
            seen += c as usize;
            seen > floor
        })
        .unwrap_or(0) as u8;
    if bg <= dark.saturating_add(24) {
        return; // no ink to speak of
    }
    let threshold = (bg as u16 + dark as u16) / 2;
    for v in &mut img.data {
        *v = if (*v as u16) < threshold { 0 } else { 255 };
    }
}

/// How much darker than the background a pixel must be to count as ink.
const INK_DELTA: i32 = 60;
/// Thickest bar treated as an underscore, in pixels of the (scaled) image.
const MAX_BAR_THICKNESS: u32 = 8;

/// A horizontal bar painted out before recognition, in image pixels
/// (`x0..x1`, `y0..y1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

/// Horizontal ink runs of each row.
struct Runs {
    rows: Vec<Vec<(u32, u32)>>,
}

impl Runs {
    fn of(img: &GrayImage, bg: u8) -> Self {
        let w = img.width as usize;
        let ink = |v: u8| (v as i32) < bg as i32 - INK_DELTA;
        let rows = img
            .data
            .chunks_exact(w.max(1))
            .map(|row| {
                let mut out = Vec::new();
                let mut x = 0;
                while x < row.len() {
                    if ink(row[x]) {
                        let start = x;
                        while x < row.len() && ink(row[x]) {
                            x += 1;
                        }
                        out.push((start as u32, x as u32));
                    } else {
                        x += 1;
                    }
                }
                out
            })
            .collect();
        Self { rows }
    }

    /// Ink pixels of row `y` inside `x0..x1`.
    fn ink(&self, y: u32, x0: u32, x1: u32) -> u32 {
        self.rows.get(y as usize).map_or(0, |row| {
            row.iter()
                .map(|&(a, b)| b.min(x1).saturating_sub(a.max(x0)))
                .sum()
        })
    }
}

/// Find underscores (bars right under a line of text, alone in their
/// character cell) and paint them with the background. The image must be
/// polarity-normalised (dark text on a light background); anything else is
/// left alone. Returns the bars erased.
///
/// A bar counts when it is: a horizontal ink run at least 4 px long and a
/// few px thick; directly under text (neighbouring ink in the rows above, no
/// gap); with the rows above its middle empty (an underscore has its own
/// cell, unlike the bowl of a "g" or an underline under a word); and with the
/// neighbouring letters ending above it (unlike a hyphen or "=", which sit
/// inside the letters' height).
pub fn erase_underscores(img: &mut GrayImage) -> Vec<Bar> {
    let (w, h) = (img.width, img.height);
    if w < 8 || h < 8 {
        return Vec::new();
    }
    let bg = background(img);
    if bg < 128 {
        return Vec::new();
    }
    let runs = Runs::of(img, bg);
    let mut bars: Vec<Bar> = Vec::new();
    for y in 1..h {
        for &(x0, x1) in &runs.rows[y as usize] {
            if let Some(bar) = underscore_at(&runs, w, h, y, x0, x1)
                && !bars
                    .iter()
                    .any(|b| b.x0 < bar.x1 && bar.x0 < b.x1 && b.y0 < bar.y1 && bar.y0 < b.y1)
            {
                bars.push(bar);
            }
        }
    }
    for bar in &bars {
        erase_bar(img, bg, bar);
    }
    bars
}

fn underscore_at(runs: &Runs, w: u32, h: u32, y: u32, x0: u32, x1: u32) -> Option<Bar> {
    let len = x1 - x0;
    if len < 4 {
        return None;
    }
    let covered = |row: u32| runs.ink(row, x0, x1) * 10 >= len * 6;
    // Only from the bar's top row.
    if covered(y - 1) {
        return None;
    }
    let mut th = 1;
    while y + th < h && covered(y + th) {
        th += 1;
        if th > MAX_BAR_THICKNESS {
            return None;
        }
    }
    // Upscaled and anti-aliased, a 7 px underscore can be 15 x 4.
    if th * 5 > len * 2 {
        return None;
    }
    // Text right above: walk up through rows with ink near the bar.
    let pad = (len * 3).min(64);
    let (wx0, wx1) = (x0.saturating_sub(pad), (x1 + pad).min(w));
    let mut body = 0;
    let mut above = 0;
    while body < y && body < 96 {
        let ink = runs.ink(y - 1 - body, wx0, wx1);
        if ink == 0 {
            break;
        }
        above += ink;
        body += 1;
    }
    if body < 5.max(2 * th) || len * 100 < body * 35 || above < body * 2 {
        return None;
    }
    // Its own cell: nothing above the middle of the bar.
    let (cx0, cx1) = (x0 + len / 5, x1 - len / 5);
    let middle: u32 = (y - body..y).map(|r| runs.ink(r, cx0, cx1)).sum();
    if middle * 100 > (cx1 - cx0) * body * 8 {
        return None;
    }
    // Under the letters, not between them: little neighbouring ink at the
    // bar's height and just below (descenders only).
    let below_rows = th.max(body / 2);
    let below: u32 = (y..(y + below_rows).min(h))
        .map(|r| {
            let all = runs.ink(r, wx0, wx1);
            let own = if r < y + th { runs.ink(r, x0, x1) } else { 0 };
            all - own.min(all)
        })
        .sum();
    if below * 100 > above * 15 {
        return None;
    }
    Some(Bar {
        x0,
        x1,
        y0: y,
        y1: y + th,
    })
}

/// Paint a bar with the background, with its anti-aliased fringe (the faint
/// rows right above and below it).
fn erase_bar(img: &mut GrayImage, bg: u8, bar: &Bar) {
    let w = img.width as usize;
    let faint = |v: u8| (v as i32) >= bg as i32 - INK_DELTA;
    for y in bar.y0..bar.y1 {
        let row = &mut img.data[y as usize * w..(y as usize + 1) * w];
        row[bar.x0 as usize..bar.x1 as usize].fill(bg);
    }
    for y in [bar.y0.checked_sub(1), Some(bar.y1)].into_iter().flatten() {
        if y >= img.height {
            continue;
        }
        let row = &mut img.data[y as usize * w..(y as usize + 1) * w];
        for v in &mut row[bar.x0 as usize..bar.x1 as usize] {
            if faint(*v) {
                *v = bg;
            }
        }
    }
}

/// Put erased underscores back into the words the engine read: a bar
/// between two words on its line joins them ("sk" + "live" -> "sk_live"),
/// a bar right after or before a word extends it ("live_"). Bars with no
/// word next to them (form blanks) are dropped. Coordinates are the same
/// image pixels the bars were found in.
pub fn restore_underscores(mut words: Vec<TileWord>, bars: &[Bar]) -> Vec<TileWord> {
    let mut bars: Vec<&Bar> = bars.iter().collect();
    bars.sort_by_key(|b| (b.y0, b.x0));
    for bar in bars {
        let (bx0, bx1, by) = (bar.x0 as f32, bar.x1 as f32, bar.y0 as f32);
        let bw = bx1 - bx0;
        // Words on the bar's line: the bar sits around their bottom edge.
        let on_line = |w: &TileWord| by >= w.y + w.h * 0.5 && by <= w.y + w.h * 1.5;
        let tol = |w: &TileWord| (w.h * 0.6).max(2.0);
        let left = words
            .iter()
            .enumerate()
            .filter(|(_, w)| on_line(w))
            .filter(|(_, w)| {
                let r = w.x + w.w;
                r >= bx0 - tol(w) && r <= bx0 + bw * 0.5
            })
            .min_by(|a, b| {
                (bx0 - (a.1.x + a.1.w))
                    .abs()
                    .total_cmp(&(bx0 - (b.1.x + b.1.w)).abs())
            })
            .map(|(i, _)| i);
        let right = words
            .iter()
            .enumerate()
            .filter(|(_, w)| on_line(w))
            .filter(|(_, w)| w.x <= bx1 + tol(w) && w.x >= bx1 - bw * 0.5)
            .min_by(|a, b| (a.1.x - bx1).abs().total_cmp(&(b.1.x - bx1).abs()))
            .map(|(i, _)| i);
        let char_w = |w: &TileWord| {
            let n = w.text.chars().count().max(1) as f32;
            w.w / n
        };
        let count = |cw: f32| {
            if cw > 0.5 {
                ((bw / cw).round() as usize).clamp(1, 32)
            } else {
                1
            }
        };
        match (left, right) {
            (Some(l), Some(r)) if l != r => {
                let n = count(char_w(&words[l]).max(char_w(&words[r])));
                let (lw, rw) = (words[l].clone(), words[r].clone());
                let joined = TileWord {
                    text: format!("{}{}{}", lw.text, "_".repeat(n), rw.text),
                    x: lw.x.min(rw.x),
                    y: lw.y.min(rw.y),
                    w: (rw.x + rw.w).max(lw.x + lw.w) - lw.x.min(rw.x),
                    h: (lw.y + lw.h).max(rw.y + rw.h) - lw.y.min(rw.y),
                };
                let (keep, drop) = (l.min(r), l.max(r));
                words[keep] = joined;
                words.remove(drop);
            }
            // One word on both sides: the bar is inside it; leave it.
            (Some(_), Some(_)) => {}
            (Some(l), None) => {
                let n = count(char_w(&words[l]));
                let w = &mut words[l];
                w.text.push_str(&"_".repeat(n));
                w.w = w.w.max(bx1 - w.x);
            }
            (None, Some(r)) => {
                let n = count(char_w(&words[r]));
                let w = &mut words[r];
                w.text.insert_str(0, &"_".repeat(n));
                let right = w.x + w.w;
                w.x = w.x.min(bx0);
                w.w = right - w.x;
            }
            (None, None) => {}
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checker(w: u32, h: u32) -> CpuImage {
        let mut img = CpuImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        img
    }

    #[test]
    fn luma_weights() {
        assert_eq!(luma(255, 255, 255), 255);
        assert_eq!(luma(0, 0, 0), 0);
        // Green contributes most.
        assert!(luma(0, 255, 0) > luma(0, 0, 255));
        assert!(luma(0, 0, 255) > luma(255, 0, 0));
    }

    #[test]
    fn unscaled_copy_matches_source() {
        let img = checker(10, 10);
        let g = extract_gray(&img, Rect::new(2, 3, 6, 5), 1.0, Rect::new(1, 1, 4, 3));
        assert_eq!((g.width, g.height), (4, 3));
        for j in 0..3u32 {
            for i in 0..4u32 {
                let (sx, sy) = (2 + 1 + i, 3 + 1 + j);
                let expect = if (sx + sy) % 2 == 0 { 255 } else { 0 };
                assert_eq!(g.data[(j * 4 + i) as usize], expect);
            }
        }
    }

    #[test]
    fn upscale_doubles_size_and_keeps_flat_colour() {
        let img = CpuImage::filled(8, 8, [40, 40, 40, 255]);
        let g = extract_gray(&img, Rect::new(0, 0, 8, 8), 2.0, Rect::new(0, 0, 16, 16));
        assert_eq!(g.data.len(), 256);
        assert!(g.data.iter().all(|v| *v == 40));
    }

    #[test]
    fn upscale_edges_interpolate() {
        // Left half black, right half white.
        let mut img = CpuImage::filled(4, 1, [255, 255, 255, 255]);
        img.set_pixel(0, 0, [0, 0, 0, 255]);
        img.set_pixel(1, 0, [0, 0, 0, 255]);
        let g = extract_gray(&img, Rect::new(0, 0, 4, 1), 2.0, Rect::new(0, 0, 8, 1));
        assert_eq!(g.data[0], 0);
        assert_eq!(g.data[7], 255);
        // Monotonic ramp across the edge.
        assert!(g.data.windows(2).all(|p| p[0] <= p[1]));
    }

    /// The plain per-pixel version `extract_gray` must agree with.
    fn reference(img: &CpuImage, src: Rect, scale: f32, tile: Rect) -> Vec<u8> {
        let src = src.intersect(&Rect::new(0, 0, img.width as i32, img.height as i32));
        let px = |x: usize, y: usize| {
            let p = img.pixel(x as u32, y as u32);
            luma(p[0], p[1], p[2]) as f32
        };
        let (min_x, max_x) = (src.x as f32, (src.right() - 1) as f32);
        let (min_y, max_y) = (src.y as f32, (src.bottom() - 1) as f32);
        let mut out = Vec::new();
        for j in 0..tile.h {
            let fy =
                (src.y as f32 + (tile.y as f32 + j as f32 + 0.5) / scale - 0.5).clamp(min_y, max_y);
            let (y0, ty) = (fy.floor() as usize, fy - fy.floor());
            let y1 = (y0 + 1).min(max_y as usize);
            for i in 0..tile.w {
                let fx = (src.x as f32 + (tile.x as f32 + i as f32 + 0.5) / scale - 0.5)
                    .clamp(min_x, max_x);
                let (x0, tx) = (fx.floor() as usize, fx - fx.floor());
                let x1 = (x0 + 1).min(max_x as usize);
                let top = px(x0, y0) * (1.0 - tx) + px(x1, y0) * tx;
                let bottom = px(x0, y1) * (1.0 - tx) + px(x1, y1) * tx;
                out.push((top * (1.0 - ty) + bottom * ty).round() as u8);
            }
        }
        out
    }

    fn noise(w: u32, h: u32) -> CpuImage {
        let mut img = CpuImage::new(w, h);
        let mut s = 0x1234_5678u32;
        for y in 0..h {
            for x in 0..w {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                img.set_pixel(
                    x,
                    y,
                    [(s >> 8) as u8, (s >> 16) as u8, (s >> 24) as u8, 255],
                );
            }
        }
        img
    }

    #[test]
    fn matches_the_per_pixel_reference_at_every_scale() {
        let img = noise(61, 47);
        let cases = [
            // (src, scale, tile)
            (Rect::new(0, 0, 61, 47), 1.0, Rect::new(0, 0, 61, 47)),
            (Rect::new(5, 7, 40, 30), 1.0, Rect::new(3, 2, 30, 20)),
            // Tile hangs over the source on every side.
            (Rect::new(5, 7, 40, 30), 1.0, Rect::new(-4, -3, 50, 40)),
            (Rect::new(0, 0, 61, 47), 2.0, Rect::new(0, 0, 122, 94)),
            (Rect::new(5, 7, 40, 30), 2.0, Rect::new(10, 6, 50, 40)),
            (Rect::new(5, 7, 40, 30), 1.5, Rect::new(0, 0, 60, 45)),
            (Rect::new(9, 3, 33, 41), 3.0, Rect::new(20, 30, 70, 80)),
            (Rect::new(50, 40, 30, 30), 2.0, Rect::new(0, 0, 30, 20)),
            (Rect::new(12, 12, 1, 1), 2.0, Rect::new(0, 0, 2, 2)),
        ];
        for (src, scale, tile) in cases {
            let got = extract_gray(&img, src, scale, tile);
            let want = reference(&img, src, scale, tile);
            assert_eq!(got.data.len(), want.len(), "{src:?} {scale} {tile:?}");
            let worst = got
                .data
                .iter()
                .zip(&want)
                .map(|(a, b)| (*a as i32 - *b as i32).abs())
                .max()
                .unwrap_or(0);
            // Rounding a tie either way is fine; anything more is a bug.
            assert!(worst <= 1, "{src:?} {scale} {tile:?}: off by {worst}");
            let same = got.data.iter().zip(&want).filter(|(a, b)| a == b).count();
            assert!(same * 100 >= want.len() * 99, "{src:?} {scale} {tile:?}");
        }
    }

    #[test]
    fn sampling_never_reads_outside_source() {
        // Source rect at the image edge, tile larger than the source.
        let img = CpuImage::filled(5, 5, [200, 200, 200, 255]);
        let g = extract_gray(&img, Rect::new(3, 3, 10, 10), 1.5, Rect::new(0, 0, 12, 12));
        assert_eq!(g.data.len(), 144);
        assert!(g.data.iter().all(|v| *v == 200));
    }

    #[test]
    fn dark_mode_is_inverted() {
        let mut dark = GrayImage {
            width: 4,
            height: 1,
            data: vec![20, 20, 20, 230],
        };
        assert!(normalize_polarity(&mut dark));
        assert_eq!(dark.data, vec![235, 235, 235, 25]);
        let mut light = GrayImage {
            width: 2,
            height: 1,
            data: vec![250, 10],
        };
        assert!(!normalize_polarity(&mut light));
    }

    /// A line of blocky "letters" in 8 px cells: baseline at row 24, x-height
    /// rows 14..24. Cell contents are drawn by `cell`.
    fn text_line(cells: &[char]) -> GrayImage {
        let (w, h) = (8 * cells.len() as u32 + 16, 40u32);
        let mut img = GrayImage {
            width: w,
            height: h,
            data: vec![250; (w * h) as usize],
        };
        let mut ink = |x: u32, y: u32| img.data[(y * w + x) as usize] = 20;
        for (k, c) in cells.iter().enumerate() {
            let x = 8 + 8 * k as u32;
            let letter = |ink: &mut dyn FnMut(u32, u32)| {
                for y in 14..25 {
                    for dx in [1, 2, 5, 6] {
                        ink(x + dx, y);
                    }
                }
                for dx in 1..7 {
                    ink(x + dx, 14);
                }
            };
            match c {
                'n' => letter(&mut ink),
                // Underscore: its own cell, right under the baseline,
                // touching the neighbours' corners.
                '_' => (x..x + 8).for_each(|x| ink(x, 25)),
                // Hyphen: mid-height.
                '-' => (x + 1..x + 7).for_each(|x| ink(x, 19)),
                // "g": a letter with a descender and a bowl at the bottom.
                'g' => {
                    letter(&mut ink);
                    for y in 25..29 {
                        ink(x + 5, y);
                        ink(x + 6, y);
                    }
                    (x + 1..x + 7).for_each(|x| ink(x, 28));
                }
                _ => {}
            }
        }
        img
    }

    #[test]
    fn underscores_are_found_and_erased() {
        let mut img = text_line(&['n', 'n', '_', 'n', 'n', '_', 'n']);
        let bars = erase_underscores(&mut img);
        assert_eq!(
            bars,
            vec![
                Bar {
                    x0: 24,
                    x1: 32,
                    y0: 25,
                    y1: 26
                },
                Bar {
                    x0: 48,
                    x1: 56,
                    y0: 25,
                    y1: 26
                },
            ]
        );
        // Painted with the background; the letters are untouched.
        assert!((24..32).all(|x| img.data[(25 * img.width + x) as usize] == 250));
        assert_eq!(img.data[(20 * img.width + 9) as usize], 20);
    }

    #[test]
    fn hyphens_descenders_and_rules_are_not_underscores() {
        // Hyphen between letters, a "g" with its bowl under the baseline.
        let mut img = text_line(&['n', 'n', '-', 'n', 'g', 'n']);
        let before = img.clone();
        assert!(erase_underscores(&mut img).is_empty());
        assert_eq!(img, before);
        // An underline under a whole word: the letters are above its middle.
        let mut img = text_line(&['n', 'n', 'n']);
        let w = img.width;
        for x in 8..32 {
            img.data[(25 * w + x) as usize] = 20;
        }
        assert!(erase_underscores(&mut img).is_empty());
        // A rule with no text right above it.
        let mut img = text_line(&['n', 'n']);
        for x in 0..w.min(img.width) {
            img.data[(34 * img.width + x) as usize] = 20;
        }
        assert!(erase_underscores(&mut img).is_empty());
        // Dark (not normalised) images are left alone.
        let mut dark = GrayImage {
            width: 40,
            height: 40,
            data: vec![10; 1600],
        };
        assert!(erase_underscores(&mut dark).is_empty());
    }

    fn tw(text: &str, x: f32, w: f32) -> TileWord {
        TileWord {
            text: text.into(),
            x,
            y: 14.0,
            w,
            h: 11.0,
        }
    }

    #[test]
    fn underscores_go_back_into_the_words() {
        let bar = |x0, x1| Bar {
            x0,
            x1,
            y0: 25,
            y1: 26,
        };
        // "sk live VEIL" read after erasing "sk_live_VEIL".
        let words = vec![
            tw("sk", 8.0, 15.0),
            tw("live", 32.0, 31.0),
            tw("VEIL", 72.0, 31.0),
        ];
        let out = restore_underscores(words, &[bar(24, 32), bar(64, 72)]);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].text, "sk_live_VEIL");
        assert_eq!((out[0].x, out[0].x + out[0].w), (8.0, 103.0));
        // Trailing and leading underscores, two cells wide.
        let out = restore_underscores(vec![tw("KEY", 8.0, 23.0)], &[bar(32, 48)]);
        assert_eq!(out[0].text, "KEY__");
        let out = restore_underscores(vec![tw("private", 24.0, 55.0)], &[bar(16, 24)]);
        assert_eq!(out[0].text, "_private");
        // A blank with nothing next to it, or a bar on another line.
        let words = vec![tw("Name", 8.0, 31.0)];
        let out = restore_underscores(words.clone(), &[bar(100, 180)]);
        assert_eq!(out, words);
        let far = Bar {
            x0: 40,
            x1: 48,
            y0: 60,
            y1: 61,
        };
        assert_eq!(restore_underscores(words.clone(), &[far]), words);
    }

    #[test]
    fn padding_uses_background() {
        let img = GrayImage {
            width: 3,
            height: 2,
            data: vec![240, 240, 240, 240, 0, 240],
        };
        let p = pad_to_min(img);
        assert_eq!((p.width, p.height), (MIN_SIDE, MIN_SIDE));
        assert_eq!(p.data[(MIN_SIDE + 1) as usize], 0); // original pixel kept in place
        assert_eq!(p.data[4], 240);
        assert_eq!(p.data[(MIN_SIDE * MIN_SIDE - 1) as usize], 240);
    }
}
