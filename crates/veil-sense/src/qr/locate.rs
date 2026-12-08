//! From finder patterns to codes: three finders in an L, the grid of
//! modules they span, and that grid read off the pixels.
//!
//! Codes on a screen are drawn straight (no perspective), so the grid is an
//! affine one: the step along each side is measured between finder middles,
//! which spans nearly the whole code and keeps the error per module tiny.
//! The size (version) is estimated from that distance and confirmed by the
//! timing patterns (the dotted lines between the finders), which every QR
//! code has and almost nothing else does.

use super::decode::Grid;
use super::finder::{Cut, Finder, Picture};
use super::tables;

/// A code found in a picture, with its modules read.
pub(crate) struct Symbol {
    /// Modules per side.
    pub size: usize,
    /// Picture position (pixels) of the top-left finder's middle.
    pub origin: (f32, f32),
    /// One module along the code's rows and down its columns.
    pub ux: (f32, f32),
    pub uy: (f32, f32),
    /// Share of timing modules that alternate as they should.
    pub timing: f32,
    pub grid: Grid,
}

impl Symbol {
    /// Picture position of a point in module units (0,0 = top-left corner
    /// of the code, size = far edge).
    pub(crate) fn at(&self, mx: f32, my: f32) -> (f32, f32) {
        let (a, b) = (mx - 3.5, my - 3.5);
        (
            self.origin.0 + a * self.ux.0 + b * self.uy.0,
            self.origin.1 + a * self.ux.1 + b * self.uy.1,
        )
    }

    /// Bounding box of the code (pixels): (x0, y0, x1, y1), with `pad`
    /// modules around it.
    pub(crate) fn bounds(&self, pad: f32) -> (f32, f32, f32, f32) {
        let n = self.size as f32;
        let corners = [
            self.at(-pad, -pad),
            self.at(n + pad, -pad),
            self.at(-pad, n + pad),
            self.at(n + pad, n + pad),
        ];
        corners.iter().fold(
            (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
            |(x0, y0, x1, y1), &(x, y)| (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        )
    }
}

/// Most finders looked at for groups (the groups to try grow with the
/// cube). A picture with more is not a page with a few codes on it: the
/// busiest are tried, and the rest are handed back as they are
/// ([`Located::dropped`]), never ignored.
const MAX_FINDERS: usize = 40;
/// Least share of timing modules that must alternate.
const MIN_TIMING: f32 = 0.75;
/// Least difference between the code's dark and light (luma).
const MIN_CONTRAST: f32 = 30.0;

/// What [`locate`] made of a picture's finders.
#[derive(Default)]
pub(crate) struct Located {
    pub symbols: Vec<Symbol>,
    /// Finders in no code that are square (see [`square`]), and finders cut
    /// by the picture's edge that are square on their whole side: a code
    /// whose other finders lie outside the picture shows only one or two.
    pub loose: Vec<Finder>,
    /// Finders past [`MAX_FINDERS`], not tried in any group.
    pub dropped: Vec<Finder>,
}

/// Codes made by groups of three finders, and what's left over.
pub(crate) fn locate(p: &Picture, finders: &[Finder], cuts: &[Cut]) -> Located {
    let mut fs: Vec<Finder> = finders.to_vec();
    let mut dropped = Vec::new();
    if fs.len() > MAX_FINDERS {
        fs.sort_by_key(|f| std::cmp::Reverse(f.hits));
        dropped = fs.split_off(MAX_FINDERS);
    }
    for f in fs.iter_mut() {
        *f = refine(p, f);
    }
    let mut options: Vec<([usize; 3], Symbol)> = Vec::new();
    for i in 0..fs.len() {
        for j in i + 1..fs.len() {
            for k in j + 1..fs.len() {
                if let Some(s) = group(p, [&fs[i], &fs[j], &fs[k]]) {
                    options.push(([i, j, k], s));
                }
            }
        }
    }
    // Best first; a finder belongs to one code.
    options.sort_by(|a, b| b.1.timing.total_cmp(&a.1.timing));
    let mut used = vec![false; fs.len()];
    let mut out = Vec::new();
    for (ids, s) in options {
        if ids.iter().any(|&i| used[i]) {
            continue;
        }
        ids.iter().for_each(|&i| used[i] = true);
        out.push(s);
    }
    let loose = fs
        .iter()
        .zip(used)
        .filter(|(f, used)| !used && square(p, f))
        .map(|(f, _)| *f)
        .chain(cuts.iter().filter(|k| square_on(p, k)).map(|k| k.finder))
        .collect();
    Located {
        symbols: out,
        loose,
        dropped,
    }
}

/// [`square`] for a finder cut by the picture's edge: only the part of it
/// inside the picture is looked at, its colours taken on a middle row that
/// was seen.
pub(crate) fn square_on(p: &Picture, k: &Cut) -> bool {
    fits(p, &k.finder, k.row, 14)
}

/// Does the picture around `f` look like a finder pattern module by module:
/// its 3x3 middle and its outer ring of one colour, its inner ring and the
/// separator around it (one module, part of every code) of the other? Each
/// module is looked at in its middle, those inside the picture only; at
/// least `min_seen` of the pattern's own must be, and one may be off. The
/// separator is only held to most of it being right (a code may have
/// almost no quiet zone, the page beyond being anything). The colours are
/// taken on the row `row` through the middle.
fn fits(p: &Picture, f: &Finder, row: f32, min_seen: usize) -> bool {
    let m = f.module;
    let (Some(mid), Some(ring)) = (bilinear(p, f.x, row), bilinear(p, f.x + 2.0 * m, row)) else {
        return false;
    };
    if (mid - ring).abs() < MIN_CONTRAST {
        return false;
    }
    let thr = (mid + ring) / 2.0;
    let like_mid = |v: f32| (v < thr) == (mid < thr);
    let (mut seen, mut off, mut around, mut around_off) = (0usize, 0usize, 0usize, 0usize);
    for j in -4i32..=4 {
        for i in -4i32..=4 {
            let (x, y) = (f.x + i as f32 * m, f.y + j as f32 * m);
            if x < 0.0 || y < 0.0 || x > p.w as f32 || y > p.h as f32 {
                continue;
            }
            let Some(v) = bilinear(p, x, y) else {
                continue;
            };
            // Rings out from the middle: 0-1 middle, 2 inner ring, 3 outer
            // ring, 4 separator.
            let ring = i.abs().max(j.abs());
            let wrong = like_mid(v) != (ring != 2 && ring != 4);
            if ring == 4 {
                around += 1;
                around_off += usize::from(wrong);
            } else {
                seen += 1;
                off += usize::from(wrong);
            }
        }
    }
    seen >= min_seen && off <= 1 && around_off * 2 <= around
}

/// Is this finder a square, as a QR code's are? See [`fits`]. A selected
/// radio button, a round target icon or a few letters can pass the run
/// check across and down, but not this.
pub(crate) fn square(p: &Picture, f: &Finder) -> bool {
    fits(p, f, f.y, 40)
}

/// Three finders as one code, if they make an L of the right shape.
fn group(p: &Picture, f: [&Finder; 3]) -> Option<Symbol> {
    if f[0].dark != f[1].dark || f[0].dark != f[2].dark {
        return None;
    }
    let (lo, hi) = f.iter().fold((f32::MAX, 0f32), |(lo, hi), x| {
        (lo.min(x.module), hi.max(x.module))
    });
    if hi / lo > 1.5 {
        return None;
    }
    let module = (f[0].module + f[1].module + f[2].module) / 3.0;
    // Which one is the corner: the right angle with equal arms.
    for corner in 0..3 {
        let a = f[corner];
        let (b, c) = (f[(corner + 1) % 3], f[(corner + 2) % 3]);
        let ab = (b.x - a.x, b.y - a.y);
        let ac = (c.x - a.x, c.y - a.y);
        let (lab, lac) = (ab.0.hypot(ab.1), ac.0.hypot(ac.1));
        if lab < module * 12.0 || lac < module * 12.0 {
            continue;
        }
        let ratio = lab / lac;
        if !(0.85..=1.18).contains(&ratio) {
            continue;
        }
        let cos = (ab.0 * ac.0 + ab.1 * ac.1) / (lab * lac);
        if cos.abs() > 0.12 {
            continue;
        }
        // Rows run from the corner to the finder on its right-hand side
        // (seen with y pointing down).
        let cross = ab.0 * ac.1 - ab.1 * ac.0;
        let (right, down) = if cross > 0.0 { (b, c) } else { (c, b) };
        let span = (lab + lac) / 2.0 / module;
        let estimate = ((span + 7.0 - 17.0) / 4.0).round() as isize;
        let mut best: Option<Symbol> = None;
        for v in estimate - 1..=estimate + 1 {
            if !(1..=40).contains(&v) {
                continue;
            }
            if let Some(s) = sample(p, a, right, down, tables::size(v as usize))
                && best.as_ref().is_none_or(|b| s.timing > b.timing)
            {
                best = Some(s);
            }
        }
        return best.filter(|s| s.timing >= MIN_TIMING);
    }
    None
}

/// Luma at a point between pixel centres (pixel i covers [i, i+1)).
fn bilinear(p: &Picture, x: f32, y: f32) -> Option<f32> {
    if x < 0.0 || y < 0.0 || x > p.w as f32 || y > p.h as f32 {
        return None;
    }
    let (u, v) = (x - 0.5, y - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (fx, fy) = (u - x0, v - y0);
    let clamp = |i: f32, n: usize| (i.max(0.0) as usize).min(n - 1);
    let (xa, xb) = (clamp(x0, p.w), clamp(x0 + 1.0, p.w));
    let (ya, yb) = (clamp(y0, p.h), clamp(y0 + 1.0, p.h));
    let l = |x, y| p.luma_at(x, y) as f32;
    let top = l(xa, ya) * (1.0 - fx) + l(xb, ya) * fx;
    let bottom = l(xa, yb) * (1.0 - fx) + l(xb, yb) * fx;
    Some(top * (1.0 - fy) + bottom * fy)
}

/// Where the luma along a line crosses `thr` nearest `expect` (within
/// about a module), to a fraction of a pixel. `at(i)` is the luma of pixel
/// `i` along the line.
fn crossing(at: impl Fn(isize) -> Option<f32>, expect: f32, module: f32, thr: f32) -> Option<f32> {
    let reach = module * 0.75 + 1.0;
    let lo = (expect - reach - 0.5).floor() as isize;
    let hi = (expect + reach - 0.5).ceil() as isize;
    let mut best: Option<f32> = None;
    for i in lo..hi {
        let (Some(a), Some(b)) = (at(i), at(i + 1)) else {
            continue;
        };
        if (a < thr) == (b < thr) || a == b {
            continue;
        }
        let pos = i as f32 + 0.5 + (thr - a) / (b - a);
        if best.is_none_or(|c| (pos - expect).abs() < (c - expect).abs()) {
            best = Some(pos);
        }
    }
    best
}

/// A finder's middle and module size to a fraction of a pixel, from where
/// its ring edges cross halfway between its dark and light. Codes drawn at
/// fractional scales have soft edges that the black-and-white runs only
/// place to a pixel; over a whole code that is enough to misread modules.
fn refine(p: &Picture, f: &Finder) -> Finder {
    let m = f.module;
    let Some(mid) = bilinear(p, f.x, f.y) else {
        return *f;
    };
    let ring: Vec<f32> = [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0)]
        .iter()
        .filter_map(|(dx, dy)| bilinear(p, f.x + dx * m, f.y + dy * m))
        .collect();
    if ring.len() < 4 {
        return *f;
    }
    let light = ring.iter().sum::<f32>() / 4.0;
    if (light - mid).abs() < MIN_CONTRAST {
        return *f;
    }
    let thr = (light + mid) / 2.0;
    // Along a row through the middle, then down a column through it.
    let axis = |centre: f32, along: &dyn Fn(isize) -> Option<f32>| -> Option<(f32, f32)> {
        let mut mids = Vec::new();
        let mut outer = None;
        for k in [1.5f32, 2.5, 3.5] {
            let a = crossing(along, centre - k * m, m, thr);
            let b = crossing(along, centre + k * m, m, thr);
            if let (Some(a), Some(b)) = (a, b) {
                mids.push((a + b) / 2.0);
                if k == 3.5 {
                    outer = Some((b - a) / 7.0);
                }
            }
        }
        if mids.is_empty() {
            return None;
        }
        Some((
            mids.iter().sum::<f32>() / mids.len() as f32,
            outer.unwrap_or(m),
        ))
    };
    let row = (f.y.floor() as isize).clamp(0, p.h as isize - 1) as usize;
    let along_row =
        |i: isize| (i >= 0 && (i as usize) < p.w).then(|| p.luma_at(i as usize, row) as f32);
    let Some((x, mh)) = axis(f.x, &along_row) else {
        return *f;
    };
    let col = (x.floor() as isize).clamp(0, p.w as isize - 1) as usize;
    let along_col =
        |i: isize| (i >= 0 && (i as usize) < p.h).then(|| p.luma_at(col, i as usize) as f32);
    let Some((y, mv)) = axis(f.y, &along_col) else {
        return *f;
    };
    // Trust the refinement only if it agrees with the rough finder.
    if (x - f.x).abs() > m || (y - f.y).abs() > m || !(0.7..=1.4).contains(&((mh + mv) / 2.0 / m)) {
        return *f;
    }
    Finder {
        x,
        y,
        module: (mh + mv) / 2.0,
        ..*f
    }
}

/// Read a grid of `size` modules spanned by the three finders.
fn sample(p: &Picture, tl: &Finder, tr: &Finder, bl: &Finder, size: usize) -> Option<Symbol> {
    let steps = (size - 7) as f32;
    let ux = ((tr.x - tl.x) / steps, (tr.y - tl.y) / steps);
    let uy = ((bl.x - tl.x) / steps, (bl.y - tl.y) / steps);
    sample_grid(p, (tl.x, tl.y), ux, uy, size)
}

/// The same code read again with its grid shifted by a fraction of a
/// module, for when the first reading didn't decode.
pub(crate) fn resample(p: &Picture, s: &Symbol, dx: f32, dy: f32) -> Option<Symbol> {
    let origin = (
        s.origin.0 + dx * s.ux.0 + dy * s.uy.0,
        s.origin.1 + dx * s.ux.1 + dy * s.uy.1,
    );
    sample_grid(p, origin, s.ux, s.uy, s.size)
}

/// Read a grid of `size` modules. `None` when part of it lies outside the
/// picture or it has no contrast.
fn sample_grid(
    p: &Picture,
    origin: (f32, f32),
    ux: (f32, f32),
    uy: (f32, f32),
    size: usize,
) -> Option<Symbol> {
    let mut s = Symbol {
        size,
        origin,
        ux,
        uy,
        timing: 0.0,
        grid: Grid {
            size,
            bits: Vec::new(),
        },
    };
    let (x0, y0, x1, y1) = s.bounds(0.0);
    if x0 < 0.0 || y0 < 0.0 || x1 > p.w as f32 || y1 > p.h as f32 {
        return None;
    }
    let luma = |mx: f32, my: f32| -> Option<f32> {
        let (x, y) = s.at(mx, my);
        bilinear(p, x, y)
    };
    // The code's own dark and light: finder middles, and their inner ring.
    let n = size as f32;
    let middles = [(3.5, 3.5), (n - 3.5, 3.5), (3.5, n - 3.5)];
    let mut dark = 0.0;
    let mut light = 0.0;
    for (cx, cy) in middles {
        dark += luma(cx, cy)?;
        for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0)] {
            light += luma(cx + dx, cy + dy)? / 4.0;
        }
    }
    dark /= 3.0;
    light /= 3.0;
    if (light - dark).abs() < MIN_CONTRAST {
        return None;
    }
    let threshold = (dark + light) / 2.0;
    let normal = dark < light;
    let mut bits = vec![false; size * size];
    for my in 0..size {
        for mx in 0..size {
            let v = luma(mx as f32 + 0.5, my as f32 + 0.5)?;
            bits[my * size + mx] = if normal { v < threshold } else { v > threshold };
        }
    }
    // Timing patterns: row 6 and column 6 alternate between the finders,
    // dark on even modules.
    let mut good = 0;
    let mut total = 0;
    for i in 8..size - 8 {
        let want = i % 2 == 0;
        good += usize::from(bits[6 * size + i] == want) + usize::from(bits[i * size + 6] == want);
        total += 2;
    }
    s.timing = if total == 0 {
        0.0
    } else {
        good as f32 / total as f32
    };
    s.grid.bits = bits;
    Some(s)
}
