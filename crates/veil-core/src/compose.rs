//! CPU reference compositor: applies hide styles to a `CpuImage`.
//!
//! The live path runs on the GPU in veil-capture. This module is the readable
//! reference both must match (tests compare against it), and the fallback for
//! practice-mode screenshots and machines where the GPU path fails.
//!
//! Hard rule: hidden content must be unrecoverable. Blur always downsamples
//! heavily first (a plain Gaussian blur of text can be reversed): each cell of
//! roughly 12–24 px (by `blur_strength` and rect size) is averaged, the tiny
//! grid is blurred, a little deterministic noise is added, and the result is
//! upsampled smoothly. Pixelate: see [`pixel`] for why it can't be read back.
//! Layout stays put: exactly the rect is covered, clipped to the image.
//!
//! Each type can have its own style (`style.by_type`), and labels and solid
//! blocks can follow a light or dark theme (`style.match_theme`, resolved by
//! the engine into [`Context::scheme`]).
//!
//! Where covers of different styles overlap, the strongest wins: covers are
//! drawn in [`DRAW_ORDER`] (blur, pixelate, solid) and every cover samples
//! the frame as captured, never another cover's output, exactly like the GPU
//! compositor. Labels go on top of all covers.

mod font;
pub mod pixel;

use std::sync::OnceLock;

use crate::category::Category;
use crate::config::{ColorScheme, HideStyle, StyleConfig};
use crate::frame::CpuImage;
use crate::geometry::Rect;
use pixel::hash32;

/// One area to cover, in image-local pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverOp {
    pub rect: Rect,
    pub category: Category,
}

/// What covering needs beyond the config.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Context {
    /// The theme labels and solid blocks follow when `style.match_theme` is
    /// on (the engine resolves it: Discord's during a protected Go Live,
    /// else the app's or Windows').
    pub scheme: ColorScheme,
    /// The secret for pixelate's dither and texture ([`run_key`] by
    /// default).
    pub key: u64,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            scheme: ColorScheme::Dark,
            key: run_key(),
        }
    }
}

// The key is a secret: never in logs or Debug output.
impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("scheme", &self.scheme)
            .finish_non_exhaustive()
    }
}

/// This process's key: a [`new_key`] made once, so covering the same thing
/// twice gives the same pixels (a key per call would let frames be averaged).
pub fn run_key() -> u64 {
    static KEY: OnceLock<u64> = OnceLock::new();
    *KEY.get_or_init(new_key)
}

/// A new random 64-bit key, never shown or stored anywhere. The GPU
/// compositor takes a new one for every capture it starts. Pixelate keys its
/// dither with one half and its texture with the other (see [`pixel`]).
pub fn new_key() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    // `RandomState` holds 128 secret bits from the OS's random source (one
    // of them different for every `RandomState`); SipHash under that secret
    // gives 64 unpredictable bits.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(0x5645_494C);
    h.finish()
}

/// The order covers are drawn in, weakest first: where covers of different
/// styles overlap, the strongest is drawn last and wins. Within a style,
/// covers keep their order.
pub const DRAW_ORDER: [HideStyle; 3] = [HideStyle::Blur, HideStyle::Pixelate, HideStyle::Solid];

/// Colours of labels and solid blocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Solid blocks, BGRA.
    pub block: [u8; 4],
    /// Label pill (BGR) and its opacity.
    pub pill: [u8; 3],
    pub pill_alpha: f32,
    /// Label text (BGR) and its opacity.
    pub ink: [u8; 3],
    pub ink_alpha: f32,
}

/// The classic look: dark pill, light text. Solid blocks use `style.color`.
pub const DARK: Palette = Palette {
    block: [0x22, 0x1F, 0x1E, 0xFF],
    pill: [22, 19, 18],
    pill_alpha: 0.82,
    ink: [0xFF, 0xFF, 0xFF],
    ink_alpha: 0.94,
};

/// Light theme: light grey blocks (Discord light's "#e3e5e8"), a white pill,
/// Discord light's text colour.
pub const LIGHT: Palette = Palette {
    block: [0xE8, 0xE5, 0xE3, 0xFF],
    pill: [0xFF, 0xFF, 0xFF],
    pill_alpha: 0.9,
    ink: [0x38, 0x33, 0x31],
    ink_alpha: 0.94,
};

/// The colours for `style` under `scheme`.
pub fn palette(style: &StyleConfig, scheme: ColorScheme) -> Palette {
    if style.match_theme {
        return match scheme {
            ColorScheme::Dark => DARK,
            ColorScheme::Light => LIGHT,
        };
    }
    Palette {
        block: parse_color(&style.color).unwrap_or(DEFAULT_COLOR),
        ..DARK
    }
}

/// Fallback solid colour ("#1e1f22") when the configured one doesn't parse.
const DEFAULT_COLOR: [u8; 4] = [0x22, 0x1F, 0x1E, 0xFF];

/// Cover `ops` in `image` in place using `style`, with the classic (dark)
/// colours and this process's key. See [`apply_with`].
pub fn apply(image: &mut CpuImage, ops: &[CoverOp], style: &StyleConfig) {
    apply_with(image, ops, style, &Context::default());
}

/// Cover `ops` in `image` in place: each with its type's style
/// (`style.kind_for`), in [`DRAW_ORDER`] so the strongest style wins where
/// covers overlap, then a label on each when `style.label` is set and the
/// rect is large enough to hold it.
pub fn apply_with(image: &mut CpuImage, ops: &[CoverOp], style: &StyleConfig, ctx: &Context) {
    let Some(bounds) = usable_bounds(image) else {
        return;
    };
    let strength = style.blur_strength.clamp(1, 5);
    let colors = palette(style, ctx.scheme);
    let visible = |op: &CoverOp| Some(op.rect.intersect(&bounds)).filter(|r| !r.is_empty());
    // Every cover samples the frame as captured, like the GPU compositor.
    let original = image.clone();
    for kind in DRAW_ORDER {
        for op in ops.iter().filter(|op| style.kind_for(op.category) == kind) {
            let Some(r) = visible(op) else {
                continue;
            };
            match kind {
                HideStyle::Blur => blur(&original, image, r, strength),
                HideStyle::Solid => fill(image, r, colors.block),
                HideStyle::Pixelate => pixel::pixelate_from(&original, image, r, strength, ctx.key),
            }
        }
    }
    if style.label {
        for op in ops {
            if let Some(r) = visible(op) {
                draw_label(
                    image,
                    r,
                    &label_text(op.category, style.label_shows_type),
                    &colors,
                );
            }
        }
    }
}

/// The full label text for a category, e.g. "Hidden by Veil · Email".
pub fn label_text(category: Category, shows_type: bool) -> String {
    if shows_type && category != Category::Manual {
        format!("Hidden by Veil · {}", category.label())
    } else {
        "Hidden by Veil".to_string()
    }
}

/// Downsampling factor for blur: each `factor`×`factor` cell becomes one
/// sample. Always between 12 and 24.
pub fn blur_factor(strength: u8, rect: Rect) -> i32 {
    const BASE: [i32; 5] = [12, 14, 16, 19, 22];
    let base = BASE[usize::from(strength.clamp(1, 5) - 1)];
    let min_dim = rect.w.min(rect.h);
    let bonus = if min_dim >= 400 {
        2
    } else if min_dim >= 150 {
        1
    } else {
        0
    };
    (base + bonus).min(24)
}

/// "#rrggbb" -> BGRA.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([
        (v & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        ((v >> 16) & 0xFF) as u8,
        0xFF,
    ])
}

/// The part of the image that really has pixel data (guards against a
/// stride or buffer that doesn't match the declared size).
fn usable_bounds(img: &CpuImage) -> Option<Rect> {
    let stride = img.stride as usize;
    if stride < 4 {
        return None;
    }
    let w = (img.width as usize).min(stride / 4);
    let h = (img.height as usize).min(img.data.len() / stride);
    (w > 0 && h > 0).then(|| Rect::new(0, 0, w as i32, h as i32))
}

#[inline]
fn index(img: &CpuImage, x: i32, y: i32) -> usize {
    y as usize * img.stride as usize + x as usize * 4
}

fn rect_seed(r: Rect) -> u32 {
    hash32(
        (r.x as u32).wrapping_mul(73_856_093)
            ^ (r.y as u32).wrapping_mul(19_349_663)
            ^ (r.w as u32).wrapping_mul(83_492_791)
            ^ (r.h as u32),
    )
}

/// Deterministic noise in [-1, 1].
fn noise(seed: u32, i: usize, channel: usize) -> f32 {
    let h = hash32(seed ^ ((i as u32).wrapping_mul(4) + channel as u32).wrapping_mul(0x9E37_79B9));
    h as f32 / u32::MAX as f32 * 2.0 - 1.0
}

fn fill(img: &mut CpuImage, r: Rect, bgra: [u8; 4]) {
    for y in r.y..r.bottom() {
        let start = index(img, r.x, y);
        let end = index(img, r.right(), y);
        img.data[start..end].as_chunks_mut::<4>().0.fill(bgra);
    }
}

/// Box-average every `f`×`f` cell of `r` into a grid.
fn downsample(img: &CpuImage, r: Rect, f: i32) -> (Vec<[f32; 4]>, usize, usize) {
    let gw = ((r.w + f - 1) / f).max(1) as usize;
    let gh = ((r.h + f - 1) / f).max(1) as usize;
    let mut grid = vec![[0f32; 4]; gw * gh];
    for (gy, row) in grid.chunks_exact_mut(gw).enumerate() {
        for (gx, cell_out) in row.iter_mut().enumerate() {
            let cell = Rect::new(r.x + gx as i32 * f, r.y + gy as i32 * f, f, f).intersect(&r);
            let mut acc = [0f32; 4];
            for y in cell.y..cell.bottom() {
                let start = index(img, cell.x, y);
                let end = index(img, cell.right(), y);
                for px in img.data[start..end].as_chunks::<4>().0 {
                    for (a, &v) in acc.iter_mut().zip(px) {
                        *a += f32::from(v);
                    }
                }
            }
            let n = cell.area().max(1) as f32;
            *cell_out = acc.map(|v| v / n);
        }
    }
    (grid, gw, gh)
}

/// One separable [1 2 1] / 4 pass over the grid, edges clamped.
fn blur_grid(grid: &[[f32; 4]], gw: usize, gh: usize) -> Vec<[f32; 4]> {
    let at = |g: &[[f32; 4]], x: usize, y: usize| g[y * gw + x];
    let mut tmp = vec![[0f32; 4]; grid.len()];
    for y in 0..gh {
        for x in 0..gw {
            let (l, c, r) = (
                at(grid, x.saturating_sub(1), y),
                at(grid, x, y),
                at(grid, (x + 1).min(gw - 1), y),
            );
            tmp[y * gw + x] = std::array::from_fn(|k| (l[k] + 2.0 * c[k] + r[k]) / 4.0);
        }
    }
    let mut out = vec![[0f32; 4]; grid.len()];
    for y in 0..gh {
        for x in 0..gw {
            let (u, c, d) = (
                at(&tmp, x, y.saturating_sub(1)),
                at(&tmp, x, y),
                at(&tmp, x, (y + 1).min(gh - 1)),
            );
            out[y * gw + x] = std::array::from_fn(|k| (u[k] + 2.0 * c[k] + d[k]) / 4.0);
        }
    }
    out
}

/// Blur `r` of `src` into the same place in `img` (an image of the same
/// size).
fn blur(src: &CpuImage, img: &mut CpuImage, r: Rect, strength: u8) {
    let f = blur_factor(strength, r);
    let (mut grid, gw, gh) = downsample(src, r, f);
    for _ in 0..1 + strength / 2 {
        grid = blur_grid(&grid, gw, gh);
    }
    let seed = rect_seed(r);
    let amp = 2.0 + f32::from(strength);
    for (i, cell) in grid.iter_mut().enumerate() {
        for (c, v) in cell.iter_mut().take(3).enumerate() {
            *v += noise(seed, i, c) * amp;
        }
    }
    // Bilinear upsample back over exactly the rect.
    let ff = f as f32;
    for y in r.y..r.bottom() {
        let fy = ((y - r.y) as f32 + 0.5) / ff - 0.5;
        let y0 = (fy.floor().max(0.0) as usize).min(gh - 1);
        let y1 = (y0 + 1).min(gh - 1);
        let ty = (fy - y0 as f32).clamp(0.0, 1.0);
        for x in r.x..r.right() {
            let fx = ((x - r.x) as f32 + 0.5) / ff - 0.5;
            let x0 = (fx.floor().max(0.0) as usize).min(gw - 1);
            let x1 = (x0 + 1).min(gw - 1);
            let tx = (fx - x0 as f32).clamp(0.0, 1.0);
            let (a, b, c, d) = (
                grid[y0 * gw + x0],
                grid[y0 * gw + x1],
                grid[y1 * gw + x0],
                grid[y1 * gw + x1],
            );
            let i = index(img, x, y);
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * tx;
                let bottom = c[k] + (d[k] - c[k]) * tx;
                img.data[i + k] = (top + (bottom - top) * ty).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Blend `color` over the pixel at (x, y) with opacity `alpha`.
fn blend(img: &mut CpuImage, x: i32, y: i32, color: [u8; 3], alpha: f32) {
    let i = index(img, x, y);
    for (k, &c) in color.iter().enumerate() {
        let dst = f32::from(img.data[i + k]);
        img.data[i + k] = (dst + (f32::from(c) - dst) * alpha)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
}

/// Draw the label centred in `r`, at the largest scale (1–3) that fits with a
/// margin. Falls back to the short "Hidden by Veil"; draws nothing if even
/// that doesn't fit.
fn draw_label(img: &mut CpuImage, r: Rect, text: &str, colors: &Palette) {
    const SHORT: &str = "Hidden by Veil";
    for candidate in [text, SHORT] {
        for scale in (1..=3).rev() {
            if let Some(pill) = label_layout(r, candidate, scale) {
                draw_pill(img, pill, candidate, scale, colors);
                return;
            }
        }
    }
}

/// Where the label pill goes in `r` at `scale`, if it fits.
pub fn label_layout(r: Rect, text: &str, scale: i32) -> Option<Rect> {
    const MARGIN: i32 = 4;
    let pad_x = 6 * scale;
    let pad_y = 3 * scale;
    let w = font::text_width(text) * scale + 2 * pad_x;
    let h = font::HEIGHT * scale + 2 * pad_y;
    // Big labels only on big areas: keep the pill under ~half the rect height.
    if w + 2 * MARGIN > r.w || h + 2 * MARGIN > r.h || (scale > 1 && h * 2 > r.h) {
        return None;
    }
    Some(Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h))
}

fn draw_pill(img: &mut CpuImage, pill: Rect, text: &str, scale: i32, colors: &Palette) {
    // Rounded rectangle with radius h/2, anti-aliased by coverage.
    let radius = pill.h as f32 / 2.0;
    let cx = pill.x as f32 + pill.w as f32 / 2.0;
    let cy = pill.y as f32 + pill.h as f32 / 2.0;
    let half_w = pill.w as f32 / 2.0 - radius;
    for y in pill.y..pill.bottom() {
        for x in pill.x..pill.right() {
            let dx = ((x as f32 + 0.5 - cx).abs() - half_w).max(0.0);
            let dy = (y as f32 + 0.5 - cy).abs();
            let dist = (dx * dx + dy * dy).sqrt() - radius;
            let coverage = (0.5 - dist).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend(img, x, y, colors.pill, colors.pill_alpha * coverage);
            }
        }
    }
    let mut pen_x = pill.x + 6 * scale;
    let top = pill.y + 3 * scale;
    for c in text.chars() {
        let cols = font::glyph(c).or_else(|| font::glyph('?'));
        if let Some(cols) = cols {
            for (gx, &bits) in cols.iter().enumerate() {
                for gy in 0..font::HEIGHT {
                    if bits & (1 << gy) == 0 {
                        continue;
                    }
                    let px = pen_x + gx as i32 * scale;
                    let py = top + gy * scale;
                    for y in py..py + scale {
                        for x in px..px + scale {
                            blend(img, x, y, colors.ink, colors.ink_alpha);
                        }
                    }
                }
            }
        }
        pen_x += font::ADVANCE * scale;
    }
}

#[cfg(test)]
mod tests;
