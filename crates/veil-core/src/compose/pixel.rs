//! Pixelate, built so the hidden text can't be read back.
//!
//! Plain pixelation (average each small square, show the averages) is a
//! weak redaction. Depixelation tools (Depix, Unredacter and the like) know
//! the font, the size and where the blocks sit, render candidate strings
//! the same way and keep the candidate whose block averages match. That
//! works because each block is a clean, exact average of a small piece of
//! a glyph: many blocks per character, each carrying several bits.
//!
//! Here every step takes information away instead:
//!
//! 1. **Blocks as tall as the text.** A cover shorter than two rows of
//!    `ROW_PX` (128 px at 1080p; sizes scale with the source height) is a
//!    single row: every block spans the whole height of the line, so no
//!    vertical shape of a glyph survives, only how much ink a stretch of
//!    the line holds. Detections are one line each (OCR matches, fields,
//!    DOM nodes), so this is the common case. Taller covers (whole windows,
//!    boxes, unchecked areas) get rows of at least `ROW_PX` (64 px at
//!    1080p): taller than any body text.
//! 2. **Blocks at least as wide as they are tall**, and never narrower than
//!    16–32 px by strength: a block holds two or more characters, so a
//!    block's ink is a sum over several characters, not one glyph's piece.
//!    Blocks split the cover evenly (sizes differ by a pixel at most), so
//!    there is no thin sliver along an edge with a cleaner average.
//! 3. **Mixed with the neighbours.** A [1 2 1] pass across neighbouring
//!    blocks: its response is zero at the block grid's highest frequency, so
//!    a block-to-block alternation is destroyed outright, not just damped,
//!    and the averages can't be solved for.
//! 4. **A dead zone.** What is left is compared with the cover's mean
//!    colour. A block within `DEAD_ZONE` (40 of 255 on every channel) of it
//!    *is* the mean. Text ink varies from block to block by far less than
//!    that once blocks span the line and two characters and are mixed (at
//!    most about 16 levels for black on white with the built-in bitmap
//!    font, 1–7 for real Segoe UI text on the GPU test page, less for lower
//!    contrast), so for a line of text every block becomes the mean: which
//!    characters are where doesn't reach the output at all. Big
//!    differences, like a dark sidebar beside a white page, are kept as
//!    they are, so a covered window still looks like a pixelated window.
//! 5. **Coarse levels with a secret dither.** Colours snap to 16 levels per
//!    channel after an offset drawn from a secret key (the same offset on
//!    every channel, so greys stay grey). Two different strings with nearly
//!    the same amount of ink give the same level, and without the key an
//!    attacker can't tell on which side of a level boundary a mean was. The
//!    offset is the same for every cover while the key lasts: a dither that
//!    changed with the cover (its size jitters from frame to frame) could
//!    be averaged over frames to read the mean far finer than 16 levels.
//! 6. **Texture.** Each block gets a keyed, content-free shade (±12 levels)
//!    so the cover still reads as pixels. It depends only on the key, the
//!    cover's size and the block's place in it, never on what is under it,
//!    and it stays put while the cover moves (no shimmer that averaging
//!    frames could cancel). Averaging frames only cancels the texture, which
//!    gives back the levels the cover shows anyway.
//!
//! The key is 64 random bits, new for every capture the GPU compositor
//! starts, and never leaves the process. Its two halves are independent:
//! one keys the texture, the other the dither. Searching the texture's half
//! (it is visible in the output) only gives back the texture, which carries
//! nothing about the content, and nothing about the dither.
//!
//! What can leak: the cover's mean colour to 16 levels (roughly how much
//! ink a line has), structure bigger than the dead zone (where a line of
//! text has a long gap, a heading much darker than its page), and a cover's
//! size, which the layout shows anyway. Within one capture the dither is
//! fixed, so a viewer who sees many covers over colours they already know
//! (an empty field, a plain page) can narrow it down; that leaves the mean
//! to 16 levels with known boundaries, nothing finer. Text taller than
//! 64 px (×scale) inside a tall multi-row cover spans two rows; the dead
//! zone, mixing and levels still apply to it.
//!
//! The GPU compositor (`veil-capture`, `ps_pix_*`) does exactly this, with
//! the same rounding: block averages and the mean are whole levels from
//! integer sums, rounded half up; the dither and texture use 16-bit noise,
//! so every sum after that is exact in `f32` too: the two give the same
//! pixels.

use crate::frame::CpuImage;
use crate::geometry::Rect;

/// Quantisation step of the colours (levels of 255): 16 levels a channel.
pub const STEP: f32 = 16.0;
/// A block whose mixed average is within this many levels of the cover's
/// mean on every channel shows the mean.
pub const DEAD_ZONE: f32 = 40.0;
/// Each block's texture shade spans ±this many levels.
pub const TEXTURE: f32 = 12.0;
/// Row height for covers of two rows or more, px at 1080p. Shorter covers
/// are one row.
pub const ROW_PX: i32 = 64;
/// Grid size caps (blocks only get bigger beyond them).
pub const MAX_COLS: i32 = 256;
pub const MAX_ROWS: i32 = 128;

/// How a cover is split into blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub cols: i32,
    pub rows: i32,
}

/// Sizes scale with the source: 1 up to 1080 px tall, 2 at 2160.
pub fn scale(source_h: u32) -> f32 {
    (source_h as f32 / 1080.0).max(1.0)
}

/// Narrowest block for a strength (1–5), px at 1080p.
pub fn min_block(strength: u8) -> i32 {
    12 + 4 * i32::from(strength.clamp(1, 5))
}

/// The block grid of a `w`×`h` cover on a source `source_h` px tall.
pub fn grid(w: i32, h: i32, strength: u8, source_h: u32) -> Grid {
    let (w, h) = (w.max(1), h.max(1));
    let s = scale(source_h);
    let row = ((ROW_PX as f32) * s).round() as i32;
    let rows = if h < 2 * row {
        1
    } else {
        (h / row).min(MAX_ROWS)
    };
    let row_h = (h + rows - 1) / rows;
    let min_w = ((min_block(strength) as f32) * s).round() as i32;
    let target = min_w.max(row_h).max(1);
    let cols = (w / target).clamp(1, MAX_COLS);
    Grid { cols, rows }
}

/// Start and end (exclusive) of block `i` of `n` along `len` pixels.
pub fn span(i: i32, n: i32, len: i32) -> (i32, i32) {
    let at = |k: i32| (i64::from(k) * i64::from(len) / i64::from(n.max(1))) as i32;
    (at(i), at(i + 1))
}

/// The block (of `n` along `len`) holding pixel `x` (0-based).
pub fn block_of(x: i32, n: i32, len: i32) -> i32 {
    let v = ((i64::from(x) + 1) * i64::from(n) - 1) / i64::from(len.max(1));
    (v as i32).clamp(0, n - 1)
}

pub(crate) fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// The texture seed of a `w`×`h` cover, from the key's low half. Its place
/// isn't part of it, so the texture moves with a cover.
pub fn seed(key: u64, w: i32, h: i32) -> u32 {
    hash32(
        key as u32
            ^ hash32((w as u32).wrapping_mul(0x9E37_79B1) ^ (h as u32).wrapping_mul(0x85EB_CA77)),
    )
}

/// The dither of every cover under `key`, in levels of 255 ([-8, 8)), from
/// the key's high half.
pub fn dither(key: u64) -> f32 {
    noise(hash32((key >> 32) as u32), 0) * STEP
}

/// Keyed noise in [-0.5, 0.5), 16 bits.
pub fn noise(seed: u32, n: u32) -> f32 {
    let h = hash32(seed ^ n.wrapping_mul(0x27D4_EB2F));
    (h >> 16) as f32 / 65536.0 - 0.5
}

/// The salt of block `index`'s texture.
pub fn texture_salt(index: u32) -> u32 {
    1 + index
}

/// One block's output colour (B, G, R, levels of 255) from its mixed
/// average, the cover's mean (8-bit), the dither and its texture.
/// The dither and the texture are the same on every channel, so greys stay
/// grey.
pub fn shade(mixed: [f32; 3], mean: [f32; 3], dither: f32, texture: f32) -> [u8; 3] {
    let n = (0..3).fold(0f32, |m, c| m.max((mixed[c] - mean[c]).abs()));
    let base = if n > DEAD_ZONE { mixed } else { mean };
    std::array::from_fn(|c| {
        let level = STEP * ((base[c] + dither) / STEP + 0.5).floor();
        (level + texture + 0.5).floor().clamp(0.0, 255.0) as u8
    })
}

/// Pixelate `r` (inside the image) in place. `key`: the secret.
pub fn pixelate(img: &mut CpuImage, r: Rect, strength: u8, key: u64) {
    let (g, colors) = blocks(img, r, strength, key);
    paint(img, r, g, &colors);
}

/// Pixelate `r` of `src` into the same place in `dst` (an image of the same
/// size).
pub fn pixelate_from(src: &CpuImage, dst: &mut CpuImage, r: Rect, strength: u8, key: u64) {
    let (g, colors) = blocks(src, r, strength, key);
    paint(dst, r, g, &colors);
}

/// The grid of `r` and each block's colour (BGRA, row by row).
fn blocks(img: &CpuImage, r: Rect, strength: u8, key: u64) -> (Grid, Vec<[u8; 4]>) {
    let g = grid(r.w, r.h, strength, img.height);
    let (cols, rows) = (g.cols as usize, g.rows as usize);
    let stride = img.stride as usize;
    // Block averages, whole levels rounded half up (the GPU's grid texture
    // holds 8 bits; integer sums make both exact).
    let mut avg = vec![[0f32; 3]; cols * rows];
    for j in 0..rows {
        let (y0, y1) = span(j as i32, g.rows, r.h);
        for i in 0..cols {
            let (x0, x1) = span(i as i32, g.cols, r.w);
            let mut sum = [0u64; 3];
            for y in r.y + y0..r.y + y1 {
                let row = y as usize * stride;
                for x in r.x + x0..r.x + x1 {
                    let p = row + x as usize * 4;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += u64::from(img.data[p + c]);
                    }
                }
            }
            let n = (i64::from(x1 - x0) * i64::from(y1 - y0)).max(1) as u64;
            avg[j * cols + i] = sum.map(|s| ((2 * s + n) / (2 * n)) as f32);
        }
    }
    // The cover's mean: the plain mean of the block averages (blocks differ
    // in size by a pixel at most), rounded half up.
    let count = avg.len() as u64;
    let mean: [f32; 3] = std::array::from_fn(|c| {
        let s: u64 = avg.iter().map(|a| a[c] as u64).sum();
        ((2 * s + count) / (2 * count)) as f32
    });
    let seed = seed(key, r.w, r.h);
    let dither = dither(key);
    let at = |i: usize, j: usize| avg[j * cols + i];
    let across = |i: usize, j: usize| -> [f32; 3] {
        let (l, c, rt) = (
            at(i.saturating_sub(1), j),
            at(i, j),
            at((i + 1).min(cols - 1), j),
        );
        std::array::from_fn(|k| (l[k] + 2.0 * c[k] + rt[k]) / 4.0)
    };
    let mut colors = Vec::with_capacity(cols * rows);
    for j in 0..rows {
        for i in 0..cols {
            let (u, c, d) = (
                across(i, j.saturating_sub(1)),
                across(i, j),
                across(i, (j + 1).min(rows - 1)),
            );
            let mixed: [f32; 3] = std::array::from_fn(|k| (u[k] + 2.0 * c[k] + d[k]) / 4.0);
            let b = (j * cols + i) as u32;
            let texture = noise(seed, texture_salt(b)) * 2.0 * TEXTURE;
            let [b0, g0, r0] = shade(mixed, mean, dither, texture);
            colors.push([b0, g0, r0, 0xFF]);
        }
    }
    (g, colors)
}

/// Fill each block of `r`'s grid `g` with its colour.
fn paint(img: &mut CpuImage, r: Rect, g: Grid, colors: &[[u8; 4]]) {
    let stride = img.stride as usize;
    for j in 0..g.rows {
        let (y0, y1) = span(j, g.rows, r.h);
        for i in 0..g.cols {
            let (x0, x1) = span(i, g.cols, r.w);
            let px = colors[(j * g.cols + i) as usize];
            for y in r.y + y0..r.y + y1 {
                let row = y as usize * stride;
                let start = row + (r.x + x0) as usize * 4;
                let end = row + (r.x + x1) as usize * 4;
                img.data[start..end].as_chunks_mut::<4>().0.fill(px);
            }
        }
    }
}
