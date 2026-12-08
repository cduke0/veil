//! Rigid motion (scrolling) between two consecutive frames, and moving covers
//! with it. Pure logic; the GPU only provides the signatures.
//!
//! **Signatures.** Next to the tile diff, the GPU hashes every 64-pixel row
//! segment of every tile (a *row signature*: one per tile column and pixel
//! row) and every 64-pixel column segment (a *column signature*: one per
//! tile row and pixel column). Bit 0 of a signature says the segment is one
//! flat colour ("uniform"). [`Sigs::from_image`] is the CPU reference of the
//! shader's hash.
//!
//! **Estimation.** Vertical scrolling moves every row segment of a tile
//! column by the same amount, so row signatures of the new frame reappear in
//! the old frame shifted by `dy` (column signatures and `dx` for horizontal
//! scrolling). A few hundred samples from the changed tiles vote for a shift
//! (only signatures that are unique nearby in the old frame vote). The winner
//! is then checked position by position. A position counts as moved when its
//! signature equals the old one shifted by the estimate and it isn't simply
//! static (same signature at the same place, unless it's a flat colour).
//! Matched positions form segments, split at gaps of flat rows (the space
//! between lines of text); a segment is accepted only if it is all flat or
//! contains a signature that is unique nearby in the old frame, so repeated
//! content (identical lines, a periodic table) can never be "moved" to the
//! wrong copy. Accepted segments are the moved area: the content at
//! `rect` in the new frame is exactly the old frame's content at
//! `rect - (dx, dy)`. A tile fully inside it is an exact copy.
//!
//! **What stayed.** A move also records, position by position, what did
//! not move: the pixels that are what they were in the previous frame at
//! the same place, and which of them aren't one flat colour ([`Kept`]).
//! Such pixels show what they showed whatever the move says, so a cover
//! never leaves the ones with content, and flat ones hold nothing to cover.
//!
//! **Fail closed.** Nothing about an area is assumed unless its own pixels
//! prove it. Covers move by what the moved area says, stay on what stayed,
//! and are only let go where the pixels are flat colour or provably other,
//! moved content (see [`track_cover`]); what changed in place stays covered
//! until it is read.

use std::collections::VecDeque;
use std::sync::Arc;

use veil_core::Rect;
use veil_core::frame::CpuImage;
use veil_core::scene::FrameId;

use crate::tiles::{RowBits, TileGrid, TileSet, merge_tiles};

/// Bit 0 of a signature: every pixel of the segment has the same colour.
pub const SIG_UNIFORM: u32 = 1;
/// Largest shift (pixels per frame) looked for.
pub const MAX_SHIFT: i32 = 512;
/// Samples taken from changed tiles for the vote.
const MAX_SAMPLES: usize = 384;
/// Votes the winning shift needs.
const MIN_VOTES: usize = 6;
/// Length of the position sequences that must be unique to prove a shift.
const GRAM: usize = 6;
/// Matched non-flat positions a move needs overall.
const MIN_SUPPORT: usize = 24;
/// Pieces one tracked cover may split into before it's replaced by their
/// bounding box (over-covering).
pub const MAX_PIECES: usize = 24;

pub const K_ROW: u32 = 0x9E37_79B9;
pub const K_COL: u32 = 0x7F4A_7C15;
pub const K_FINAL: u32 = 0x632B_E5AB;

/// The shader's mixer (murmur3 finalizer).
#[inline]
pub fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h
}

#[inline]
fn finish(sum: u32, uniform: bool) -> u32 {
    (mix(sum.wrapping_add(K_FINAL)) & !SIG_UNIFORM) | if uniform { SIG_UNIFORM } else { 0 }
}

#[inline]
fn is_uniform(sig: u32) -> bool {
    sig & SIG_UNIFORM != 0
}

/// Row and column signatures of one frame.
///
/// `rows[c * rows_len + y]`: tile column `c`, pixel row `y`
/// (`rows_len = grid.rows * tile`); `cols[r * cols_len + x]`: tile row `r`,
/// pixel column `x` (`cols_len = grid.cols * tile`). Positions past the
/// frame's edge hold a constant and are never used.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sigs {
    pub rows: Vec<u32>,
    pub cols: Vec<u32>,
}

impl Sigs {
    /// Elements in each of the two buffers.
    pub fn buffer_len(grid: &TileGrid) -> usize {
        grid.len() * grid.tile as usize
    }

    pub fn fits(&self, grid: &TileGrid) -> bool {
        let n = Self::buffer_len(grid);
        self.rows.len() == n && self.cols.len() == n
    }

    /// CPU reference of the GPU signatures (BGRA image).
    pub fn from_image(img: &CpuImage, grid: &TileGrid) -> Self {
        let t = grid.tile as usize;
        let (w, h) = (img.width as usize, img.height as usize);
        let rows_len = grid.rows as usize * t;
        let cols_len = grid.cols as usize * t;
        let mut rows = vec![finish(0, true); Self::buffer_len(grid)];
        let mut cols = vec![finish(0, true); Self::buffer_len(grid)];
        let px = |x: usize, y: usize| {
            let p = img.pixel(x as u32, y as u32);
            p[2] as u32 | (p[1] as u32) << 8 | (p[0] as u32) << 16
        };
        for c in 0..grid.cols as usize {
            for y in 0..h.min(rows_len) {
                let x0 = c * t;
                let first = px(x0, y);
                let (mut sum, mut flat) = (0u32, true);
                for lx in 0..t {
                    let x = x0 + lx;
                    if x >= w {
                        break;
                    }
                    let v = px(x, y);
                    flat &= v == first;
                    sum = sum.wrapping_add(mix(v ^ (lx as u32 + 1).wrapping_mul(K_ROW)));
                }
                rows[c * rows_len + y] = finish(sum, flat);
            }
        }
        for r in 0..grid.rows as usize {
            for x in 0..w.min(cols_len) {
                let y0 = r * t;
                let first = px(x, y0);
                let (mut sum, mut flat) = (0u32, true);
                for ly in 0..t {
                    let y = y0 + ly;
                    if y >= h {
                        break;
                    }
                    let v = px(x, y);
                    flat &= v == first;
                    sum = sum.wrapping_add(mix(v ^ (ly as u32 + 1).wrapping_mul(K_COL)));
                }
                cols[r * cols_len + x] = finish(sum, flat);
            }
        }
        Self { rows, cols }
    }
}

/// One rigid move between a frame and the previous kept frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Move {
    pub dx: i32,
    pub dy: i32,
    /// Where moved content is now: the content at `r` equals the previous
    /// frame's content at `r - (dx, dy)`. Disjoint rects.
    pub dst: Vec<Rect>,
    /// Changed tiles (indices) that are exact copies: fully inside `dst`.
    pub exact: Vec<usize>,
    /// Tiles (indices) in which `dst` bridges rows or columns the mouse
    /// pointer hid: nothing inside them counts as proven.
    pub bridged: Vec<usize>,
    /// Vertical moves only (empty otherwise): the pixel rows, per tile
    /// column, that are what they were in the previous frame at the same
    /// place. In text a few rows of every line are (stems repeat a few
    /// pixels further down), and `dst` leaves them out.
    pub same: RowBits,
    /// Content that is still where it was (see [`Kept`]).
    pub kept: Kept,
    /// Tiles that changed in this frame, merged into rects.
    pub changed: Vec<Rect>,
}

/// What a step left in place. Along the move's axis (per tile column for a
/// vertical move, per tile row for a horizontal one): the positions whose
/// segment is the previous frame's at the same place, and which of them
/// aren't one flat colour. Whatever a move says, such pixels show what they
/// showed, so a cover never leaves the ones with content, and nothing can
/// have appeared in any of them (see [`track_cover`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Kept {
    horizontal: bool,
    tile: i32,
    /// The frame's top left corner, in the space rects are given in.
    origin: (i32, i32),
    /// Unchanged positions that aren't one flat colour.
    bits: Option<Arc<RowBits>>,
    /// Every unchanged position, flat or not (`None`: not known).
    still: Option<Arc<RowBits>>,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.bits.is_none()
    }

    /// The same content, for rects given `(x, y)` further right and down.
    pub fn placed(&self, x: i32, y: i32) -> Self {
        Self {
            origin: (self.origin.0 + x, self.origin.1 + y),
            ..self.clone()
        }
    }

    /// The parts of `r` that are still what they were (and aren't one flat
    /// colour).
    pub fn pieces(&self, r: &Rect) -> Vec<Rect> {
        match self.bits.as_deref() {
            Some(bits) => self.parts(bits, r, true),
            None => Vec::new(),
        }
    }

    /// The parts of `r` that aren't known to be what they were: all of it
    /// when nothing is known.
    pub fn changed_parts(&self, r: &Rect) -> Vec<Rect> {
        match self.still.as_deref() {
            Some(still) => self.parts(still, r, false),
            None if r.is_empty() => Vec::new(),
            None => vec![*r],
        }
    }

    /// Is all of `r` one flat colour per segment that didn't change? Such
    /// pixels hold no content. `false` when that isn't known.
    pub fn blank(&self, r: &Rect) -> bool {
        match self.still.as_deref() {
            Some(still) => {
                !r.is_empty() && self.parts(still, r, false).is_empty() && self.pieces(r).is_empty()
            }
            None => false,
        }
    }

    /// Is it known that nothing `r` showed is still where it was: every
    /// position of it changed, or is one flat colour? Then whatever a cover
    /// on `r` was for has left or was replaced. `false` when that isn't
    /// known.
    pub fn emptied(&self, r: &Rect) -> bool {
        self.still.is_some() && !r.is_empty() && self.pieces(r).is_empty()
    }

    /// The parts of `r` whose positions are set in `bits` (`set`) or aren't.
    fn parts(&self, bits: &RowBits, r: &Rect, set: bool) -> Vec<Rect> {
        let t = self.tile.max(1);
        let (ox, oy) = self.origin;
        let local = r.offset(-ox, -oy);
        if local.is_empty() {
            return Vec::new();
        }
        // Across the axis: lines. Along it: positions.
        let (l0, l1, a, b) = if self.horizontal {
            (local.y, local.bottom(), local.x, local.right())
        } else {
            (local.x, local.right(), local.y, local.bottom())
        };
        let mut out = Vec::new();
        for l in l0.max(0) / t..=(l1 - 1).max(0) / t {
            let mut push = |p0: i32, p1: i32| {
                let line = if self.horizontal {
                    Rect::new(p0, l * t, p1 - p0, t)
                } else {
                    Rect::new(l * t, p0, t, p1 - p0)
                };
                let piece = line.intersect(&local);
                if !piece.is_empty() {
                    out.push(piece.offset(ox, oy));
                }
            };
            let runs = bits.runs(l as usize, a, b);
            if set {
                runs.into_iter().for_each(|(p0, p1)| push(p0, p1));
                continue;
            }
            let mut at = a;
            for (p0, p1) in runs {
                if p0 > at {
                    push(at, p0);
                }
                at = at.max(p1);
            }
            if at < b {
                push(at, b);
            }
        }
        out
    }
}

impl Move {
    /// The moved content's place in the previous frame.
    pub fn src(&self) -> impl Iterator<Item = Rect> + '_ {
        self.dst.iter().map(|r| r.offset(-self.dx, -self.dy))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

/// Signatures along one axis: "lines" are tile columns (vertical motion,
/// positions are pixel rows) or tile rows (horizontal, pixel columns).
#[derive(Clone, Copy)]
struct View<'a> {
    grid: &'a TileGrid,
    axis: Axis,
}

impl<'a> View<'a> {
    fn lines(&self) -> usize {
        match self.axis {
            Axis::Vertical => self.grid.cols as usize,
            Axis::Horizontal => self.grid.rows as usize,
        }
    }

    /// Valid positions per line.
    fn len(&self) -> usize {
        match self.axis {
            Axis::Vertical => self.grid.height as usize,
            Axis::Horizontal => self.grid.width as usize,
        }
    }

    fn line<'s>(&self, s: &'s Sigs, l: usize) -> &'s [u32] {
        let t = self.grid.tile as usize;
        match self.axis {
            Axis::Vertical => {
                let stride = self.grid.rows as usize * t;
                &s.rows[l * stride..l * stride + self.len()]
            }
            Axis::Horizontal => {
                let stride = self.grid.cols as usize * t;
                &s.cols[l * stride..l * stride + self.len()]
            }
        }
    }

    fn tile(&self, l: usize, pos: usize) -> usize {
        let t = self.grid.tile as usize;
        match self.axis {
            Axis::Vertical => self.grid.index(l as u32, (pos / t) as u32),
            Axis::Horizontal => self.grid.index((pos / t) as u32, l as u32),
        }
    }

    /// Tiles along line `l`: (tile index, first position, end position).
    fn tiles_of(&self, l: usize) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        let t = self.grid.tile as usize;
        let len = self.len();
        (0..len.div_ceil(t)).map(move |k| (self.tile(l, k * t), k * t, ((k + 1) * t).min(len)))
    }

    fn rect(&self, l: usize, p0: usize, p1: usize) -> Rect {
        let t = self.grid.tile as i32;
        let line = match self.axis {
            Axis::Vertical => Rect::new(l as i32 * t, p0 as i32, t, (p1 - p0) as i32),
            Axis::Horizontal => Rect::new(p0 as i32, l as i32 * t, (p1 - p0) as i32, t),
        };
        line.intersect(&self.grid.bounds())
    }
}

fn window(len: usize, center: usize) -> (usize, usize) {
    let r = MAX_SHIFT as usize;
    (center.saturating_sub(r), (center + r + 1).min(len))
}

/// Is `gram` found exactly once in `line` at a start inside `lo..hi`? Returns
/// that start.
fn unique_in(line: &[u32], gram: &[u32], lo: usize, hi: usize) -> Option<usize> {
    let last = (line.len() + 1).saturating_sub(gram.len()).min(hi);
    let mut found = None;
    for q in lo..last {
        if line[q] == gram[0] && line[q..q + gram.len()] == *gram {
            if found.is_some() {
                return None;
            }
            found = Some(q);
        }
    }
    found
}

struct AxisEstimate {
    d: i32,
    support: usize,
    /// Accepted (line, first, end) runs.
    segments: Vec<(usize, usize, usize)>,
    /// Tiles with positions bridged under the cursor (never exact).
    bridged_tiles: Vec<usize>,
}

fn vote(view: View, prev: &Sigs, cur: &Sigs, changed: &TileSet) -> Option<i32> {
    let lines = view.lines();
    let len = view.len();
    let total: usize = (0..lines)
        .flat_map(|l| view.tiles_of(l).collect::<Vec<_>>())
        .filter(|(i, _, _)| changed.contains(*i))
        .map(|(_, a, b)| b - a)
        .sum();
    if total == 0 {
        return None;
    }
    let step = total.div_ceil(MAX_SAMPLES).max(1);
    let mut votes: Vec<(i32, usize)> = Vec::new();
    let mut n = 0usize;
    for l in 0..lines {
        let (p, c) = (view.line(prev, l), view.line(cur, l));
        for (tile, a, b) in view.tiles_of(l) {
            if !changed.contains(tile) {
                continue;
            }
            for pos in a..b {
                n += 1;
                if !n.is_multiple_of(step) {
                    continue;
                }
                let gram = &c[pos..(pos + GRAM).min(len)];
                if gram.iter().all(|&v| is_uniform(v)) || *gram == p[pos..pos + gram.len()] {
                    continue;
                }
                let (lo, hi) = window(len, pos);
                let Some(q) = unique_in(p, gram, lo, hi) else {
                    continue;
                };
                let d = pos as i32 - q as i32;
                match votes.iter_mut().find(|(v, _)| *v == d) {
                    Some((_, k)) => *k += 1,
                    None => votes.push((d, 1)),
                }
            }
        }
    }
    votes.sort_by_key(|&(d, k)| (std::cmp::Reverse(k), d.abs()));
    let (best, k) = *votes.first()?;
    let second = votes.get(1).map_or(0, |v| v.1);
    (k >= MIN_VOTES && k >= second * 2 && best != 0).then_some(best)
}

/// Where the mouse cursor was drawn into each frame (local pixels). Capture
/// includes the cursor, which sits still while content scrolls under it, so
/// its rows never match; they are bridged inside a run of matched rows
/// (the content under it moved with the rest), but never prove anything and
/// never make a tile an exact copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursors {
    pub prev: Option<Rect>,
    pub cur: Option<Rect>,
}

fn verify(
    view: View,
    prev: &Sigs,
    cur: &Sigs,
    changed: &TileSet,
    d: i32,
    cursors: Cursors,
) -> AxisEstimate {
    let len = view.len();
    let mut segments = Vec::new();
    let mut bridged_tiles = Vec::new();
    let mut support = 0;
    // Positions along line `l` covered by a cursor rect (shifted along the
    // axis by `shift`).
    let span = |l: usize, r: Option<Rect>, shift: i32| -> Option<(usize, usize)> {
        let r = match view.axis {
            Axis::Vertical => r?.offset(0, shift),
            Axis::Horizontal => r?.offset(shift, 0),
        };
        let hit = r.intersect(&view.rect(l, 0, len));
        if hit.is_empty() {
            return None;
        }
        Some(match view.axis {
            Axis::Vertical => (hit.y as usize, hit.bottom() as usize),
            Axis::Horizontal => (hit.x as usize, hit.right() as usize),
        })
    };
    for l in 0..view.lines() {
        if !view.tiles_of(l).any(|(i, _, _)| changed.contains(i)) {
            continue;
        }
        let (p, c) = (view.line(prev, l), view.line(cur, l));
        // Hidden by the cursor now, or taken from where it was before.
        let spans = [span(l, cursors.cur, 0), span(l, cursors.prev, d)];
        let bridged = |pos: usize| spans.iter().flatten().any(|&(a, b)| pos >= a && pos < b);
        // The position holds what the old frame held `d` before it.
        let fits = |pos: usize| -> bool {
            let q = pos as i64 - d as i64;
            q >= 0 && q < len as i64 && c[pos] == p[q as usize]
        };
        // ...and that says something: a position that also holds what it
        // held itself (a letter's stem, repeating a few rows further down)
        // fits whether its content moved or stayed.
        let matched =
            |pos: usize| -> bool { fits(pos) && (is_uniform(c[pos]) || c[pos] != p[pos]) };
        // Runs of matched positions. Positions that only fit and positions
        // under the cursor are taken along inside a run, never at its ends,
        // and never count as proof.
        let mut pos = 0;
        while pos < len {
            if !matched(pos) {
                pos += 1;
                continue;
            }
            let start = pos;
            let mut end = pos;
            while pos < len && (fits(pos) || bridged(pos)) {
                if matched(pos) {
                    end = pos + 1;
                }
                pos += 1;
            }
            pos = end;
            // Every position of the run holds what the old frame held `d`
            // before it, so the run is moved content whatever else is true.
            // It only counts as proof of the move itself when it is
            // anchored (see below).
            let proven = |k: usize| matched(k) && !bridged(k);
            segments.push((l, start, end));
            if anchored(c, p, d, start, end, len, &proven) {
                support += (start..end)
                    .filter(|&k| proven(k) && !is_uniform(c[k]))
                    .count();
            }
            for k in (start..end).filter(|&k| bridged(k)) {
                let t = view.tile(l, k);
                if bridged_tiles.last() != Some(&t) {
                    bridged_tiles.push(t);
                }
            }
        }
    }
    AxisEstimate {
        d,
        support,
        segments,
        bridged_tiles,
    }
}

/// A run proves a move by `d` only if some short sequence of its proven
/// positions (with content) occurs exactly once near its source in the old
/// frame: repeated content (identical lines, a periodic table) matches many
/// shifts and proves nothing. Rows inside one line of text often repeat
/// (stems), so sequences rather than single rows; the ones crossing a line's
/// top or bottom edge are the distinctive ones, so those are tried first.
fn anchored(
    c: &[u32],
    p: &[u32],
    d: i32,
    a: usize,
    b: usize,
    len: usize,
    proven: &impl Fn(usize) -> bool,
) -> bool {
    let try_at = |k: usize| -> bool {
        let e = (k + GRAM).min(b);
        if e <= k || !(k..e).all(proven) || (k..e).all(|i| is_uniform(c[i])) {
            return false;
        }
        let q = k as i64 - d as i64;
        if q < 0 {
            return false;
        }
        let (lo, hi) = window(len, q as usize);
        unique_in(p, &c[k..e], lo, hi) == Some(q as usize)
    };
    let edges = (a..b)
        .filter(|&k| {
            let flat = is_uniform(c[k]);
            let prev_flat = k == a || is_uniform(c[k - 1]);
            flat != prev_flat
        })
        .map(|k| k.saturating_sub(GRAM / 2).max(a));
    let spread = (0..8).map(|i| a + (b - a) * i / 8);
    edges.take(16).chain(spread).any(try_at)
}

fn estimate_axis(
    view: View,
    prev: &Sigs,
    cur: &Sigs,
    changed: &TileSet,
    cursors: Cursors,
) -> Option<AxisEstimate> {
    let d = vote(view, prev, cur, changed)?;
    let est = verify(view, prev, cur, changed, d, cursors);
    (est.support >= MIN_SUPPORT).then_some(est)
}

/// Estimate the move from `prev` to `cur` (signatures of two consecutive
/// kept frames of the same size). `None` when nothing moved rigidly or the
/// evidence is weak.
pub fn estimate(
    grid: &TileGrid,
    prev: &Sigs,
    cur: &Sigs,
    changed: &TileSet,
    cursors: Cursors,
) -> Option<Move> {
    if changed.is_empty() || grid.is_empty() || !prev.fits(grid) || !cur.fits(grid) {
        return None;
    }
    let v = View {
        grid,
        axis: Axis::Vertical,
    };
    let h = View {
        grid,
        axis: Axis::Horizontal,
    };
    let ev = estimate_axis(v, prev, cur, changed, cursors);
    let eh = estimate_axis(h, prev, cur, changed, cursors);
    let (view, est) = match (ev, eh) {
        (Some(a), Some(b)) if b.support > a.support => (h, b),
        (Some(a), _) => (v, a),
        (None, Some(b)) => (h, b),
        (None, None) => return None,
    };
    // Matched positions per tile, to find exact copies.
    let t = grid.tile as usize;
    let mut accepted = vec![0usize; grid.len()];
    let mut rects = Vec::with_capacity(est.segments.len());
    for &(l, a, b) in &est.segments {
        rects.push(view.rect(l, a, b));
        let mut pos = a;
        while pos < b {
            let end = ((pos / t + 1) * t).min(b);
            accepted[view.tile(l, pos)] += end - pos;
            pos = end;
        }
    }
    let exact = changed
        .iter()
        .filter(|&i| {
            let r = grid.tile_rect(i);
            let need = match view.axis {
                Axis::Vertical => r.h,
                Axis::Horizontal => r.w,
            } as usize;
            accepted[i] == need && !est.bridged_tiles.contains(&i)
        })
        .collect();
    let (dx, dy) = match view.axis {
        Axis::Vertical => (0, est.d),
        Axis::Horizontal => (est.d, 0),
    };
    let (still, kept) = unchanged(view, prev, cur);
    // For the checks carried along a vertical move: only the lines with a
    // changed tile (tiles that didn't change keep their own).
    let mut same = still.clone();
    for l in 0..view.lines() {
        if !view.tiles_of(l).any(|(i, _, _)| changed.contains(i)) {
            same.fill(l, 0, view.len() as i32, false);
        }
    }
    let still = Arc::new(still);
    Some(Move {
        dx,
        dy,
        dst: merge_spans(rects),
        exact,
        bridged: est.bridged_tiles,
        same: match view.axis {
            Axis::Vertical => same,
            Axis::Horizontal => RowBits::default(),
        },
        kept: Kept {
            horizontal: view.axis == Axis::Horizontal,
            tile: grid.tile as i32,
            origin: (0, 0),
            bits: kept.any().then(|| Arc::new(kept)),
            still: Some(still),
        },
        changed: merge_tiles(grid, changed),
    })
}

/// Along every line of `view`: the positions whose signature is the
/// previous frame's at the same place (`.0`), and those of them that aren't
/// one flat colour (`.1`).
fn unchanged(view: View, prev: &Sigs, cur: &Sigs) -> (RowBits, RowBits) {
    let len = view.len();
    let mut same = RowBits::sized(view.lines(), len);
    let mut kept = same.clone();
    for l in 0..view.lines() {
        let (p, c) = (view.line(prev, l), view.line(cur, l));
        let mut pos = 0;
        while pos < len {
            if p[pos] != c[pos] {
                pos += 1;
                continue;
            }
            // A run of unchanged positions, all flat or all not.
            let (start, flat) = (pos, is_uniform(c[pos]));
            while pos < len && p[pos] == c[pos] && is_uniform(c[pos]) == flat {
                pos += 1;
            }
            same.fill(l, start as i32, pos as i32, true);
            if !flat {
                kept.fill(l, start as i32, pos as i32, true);
            }
        }
    }
    (same, kept)
}

/// Merge rects of equal span on neighbouring lines (rects come per line).
fn merge_spans(mut rects: Vec<Rect>) -> Vec<Rect> {
    rects.retain(|r| !r.is_empty());
    let mut changed = true;
    while changed {
        changed = false;
        'outer: for i in 0..rects.len() {
            for j in 0..rects.len() {
                if i == j {
                    continue;
                }
                let (a, b) = (rects[i], rects[j]);
                let joined = if a.y == b.y && a.h == b.h && a.right() == b.x {
                    Some(Rect::new(a.x, a.y, a.w + b.w, a.h))
                } else if a.x == b.x && a.w == b.w && a.bottom() == b.y {
                    Some(Rect::new(a.x, a.y, a.w, a.h + b.h))
                } else {
                    None
                };
                if let Some(u) = joined {
                    rects[i] = u;
                    rects.swap_remove(j);
                    changed = true;
                    break 'outer;
                }
            }
        }
    }
    rects
}

/// `a` minus `b`, as up to four rects.
pub fn subtract(a: &Rect, b: &Rect) -> Vec<Rect> {
    let cut = a.intersect(b);
    if cut.is_empty() {
        return vec![*a];
    }
    let mut out = Vec::with_capacity(4);
    if cut.y > a.y {
        out.push(Rect::from_ltrb(a.x, a.y, a.right(), cut.y));
    }
    if cut.bottom() < a.bottom() {
        out.push(Rect::from_ltrb(a.x, cut.bottom(), a.right(), a.bottom()));
    }
    if cut.x > a.x {
        out.push(Rect::from_ltrb(a.x, cut.y, cut.x, cut.bottom()));
    }
    if cut.right() < a.right() {
        out.push(Rect::from_ltrb(cut.right(), cut.y, a.right(), cut.bottom()));
    }
    out
}

fn subtract_all(pieces: Vec<Rect>, cut: &Rect) -> Vec<Rect> {
    pieces.iter().flat_map(|p| subtract(p, cut)).collect()
}

/// Which way a step is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// From the step's previous frame to its frame.
    Forward,
    /// From the step's frame back to its previous frame.
    Backward,
}

/// What a step says about where things go, in one coordinate space.
pub trait StepGeometry {
    fn shift(&self) -> (i32, i32);
    /// Moved content's place in the step's frame.
    fn dst(&self) -> &[Rect];
    /// Areas that changed in the step's frame.
    fn changed(&self) -> &[Rect];
    /// The captured area (pieces are clipped to it).
    fn bounds(&self) -> Rect;
    /// The parts of `r` whose content is where it was (see [`Kept`]).
    fn kept(&self, r: &Rect) -> Vec<Rect>;
    /// The parts of `r` that aren't known to show what they showed before
    /// the step (see [`Kept::changed_parts`]). All of it by default.
    fn changed_parts(&self, r: &Rect) -> Vec<Rect> {
        vec![*r]
    }
    /// Is `r` flat colour that didn't change (see [`Kept::blank`])?
    fn blank(&self, _r: &Rect) -> bool {
        false
    }
    /// Is nothing `r` showed still where it was (see [`Kept::emptied`])?
    fn emptied(&self, _r: &Rect) -> bool {
        false
    }
}

impl StepGeometry for (Move, Rect) {
    fn shift(&self) -> (i32, i32) {
        (self.0.dx, self.0.dy)
    }
    fn dst(&self) -> &[Rect] {
        &self.0.dst
    }
    fn changed(&self) -> &[Rect] {
        &self.0.changed
    }
    fn bounds(&self) -> Rect {
        self.1
    }
    fn kept(&self, r: &Rect) -> Vec<Rect> {
        self.0.kept.pieces(r)
    }
    fn changed_parts(&self, r: &Rect) -> Vec<Rect> {
        self.0.kept.changed_parts(r)
    }
    fn blank(&self, r: &Rect) -> bool {
        self.0.kept.blank(r)
    }
    fn emptied(&self, r: &Rect) -> bool {
        self.0.kept.emptied(r)
    }
}

/// The moved area on both sides of a step, oriented for `dir`: `(from, to,
/// shift)` where content in `from` (the frame a rect is in) is found at
/// `to` after the shift.
fn sides(step: &impl StepGeometry, dir: Dir) -> (Vec<Rect>, Vec<Rect>, (i32, i32)) {
    let (sx, sy) = step.shift();
    let dst = step.dst().to_vec();
    let src: Vec<Rect> = dst.iter().map(|d| d.offset(-sx, -sy)).collect();
    match dir {
        Dir::Forward => (src, dst, (sx, sy)),
        Dir::Backward => (dst, src, (-sx, -sy)),
    }
}

/// Where a cover's content is after one step (over-covering wherever it's
/// unsure):
/// - the parts of `r` inside the moved area move with it (and so stay
///   inside it). Flat colour that didn't change fits any move and holds no
///   content, so such parts only go where the rest of the cover goes: with
///   the parts that have content if any moved, and nowhere otherwise (text
///   that stays put next to scrolling content keeps one whole cover, and
///   sheds none);
/// - the rest stays where it was, unless that place provably shows other,
///   moved content after the step (then the cover's content isn't there);
/// - when nothing `r` showed is where it was (it all changed, left with
///   the move or is flat colour: see [`Kept::emptied`]), there is no cover
///   to keep whole. Then only the pixels that changed in place and aren't
///   moved content stay covered (whatever is there now is new and gets
///   read), and the flat parts are let go: something that disappears from
///   over a scrolling page leaves no cover behind on the blank page;
/// - where the rest's tiles changed, its content may have gone somewhere
///   unproven (under the mouse cursor, a column that couldn't be matched):
///   it is also covered where the move would have put it, as far as the
///   pixels there changed (nothing can appear in pixels that are what they
///   were);
/// - and whatever the move says, the cover stays on every part of `r` whose
///   pixels are what they were: a line that appears again one line further
///   down is a copy, and the line it was copied from is still there.
pub fn track_cover(r: &Rect, step: &impl StepGeometry, dir: Dir) -> Vec<Rect> {
    if r.is_empty() {
        return Vec::new();
    }
    let (from, to, (dx, dy)) = sides(step, dir);
    if !from.iter().chain(&to).any(|f| f.intersects(r)) {
        return vec![*r];
    }
    let (empty, full): (Vec<Rect>, Vec<Rect>) = from
        .iter()
        .map(|f| r.intersect(f))
        .filter(|p| !p.is_empty())
        .partition(|p| step.blank(p));
    let gone = step.emptied(r);
    let mut out: Vec<Rect> = full.iter().map(|p| p.offset(dx, dy)).collect();
    if !full.is_empty() {
        out.extend(empty.iter().map(|p| p.offset(dx, dy)));
    } else if !gone {
        out.extend(&empty);
    }
    let mut rest = vec![*r];
    for f in &from {
        rest = subtract_all(rest, f);
    }
    let bounds = step.bounds();
    for p in rest {
        if gone {
            let mut stay = step.changed_parts(&p);
            for t in &to {
                stay = subtract_all(stay, t);
            }
            out.extend(stay);
        } else if !crate::tiles::covered_by(&p, &to) {
            out.push(p);
        }
        // Changed tiles of the step's frame, in the frame `r` is in (for
        // the remainder) and the one it goes to (for the guess). Unchanged
        // areas are the same in both.
        if step.blank(&p) || !step.changed().iter().any(|c| c.intersects(&p)) {
            continue;
        }
        let guess = p.offset(dx, dy).intersect(&bounds);
        for g in step.changed_parts(&guess) {
            out.extend(
                step.changed()
                    .iter()
                    .map(|c| g.intersect(c))
                    .filter(|g| !g.is_empty()),
            );
        }
    }
    // Only where the cover would leave: usually a strip as tall as the move
    // on the side the content left.
    let mut left = vec![*r];
    for o in &out {
        left = subtract_all(left, o);
    }
    let stay: Vec<Rect> = left.iter().flat_map(|p| step.kept(p)).collect();
    if stay.len() > MAX_PIECES {
        out.extend(left);
    } else {
        out.extend(stay);
    }
    merge_pieces(out)
}

/// Where content that was checked (OCR'd) is after one step, never more:
/// the parts inside the moved area move; parts that changed otherwise are no
/// longer that content and are dropped; static parts stay.
pub fn track_area(rects: &[Rect], step: &impl StepGeometry, dir: Dir) -> Vec<Rect> {
    let (from, _, (dx, dy)) = sides(step, dir);
    let mut out = Vec::new();
    for r in rects.iter().filter(|r| !r.is_empty()) {
        out.extend(
            from.iter()
                .map(|f| r.intersect(f))
                .filter(|p| !p.is_empty())
                .map(|p| p.offset(dx, dy)),
        );
        let mut rest = vec![*r];
        for f in &from {
            rest = subtract_all(rest, f);
        }
        for c in step.changed() {
            rest = subtract_all(rest, c);
        }
        out.extend(rest);
    }
    out
}

/// Tidy tracked pieces: drop empties and duplicates, join pieces that share
/// a whole edge, and fall back to their bounding box if there are too many.
pub fn merge_pieces(mut pieces: Vec<Rect>) -> Vec<Rect> {
    pieces.retain(|p| !p.is_empty());
    pieces.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
    pieces.dedup();
    let all = pieces.clone();
    pieces.retain(|p| !all.iter().any(|o| o != p && o.contains(p)));
    let mut merged = merge_spans(pieces);
    if merged.len() > MAX_PIECES {
        let bbox = merged.iter().skip(1).fold(merged[0], |acc, r| acc.union(r));
        merged = vec![bbox];
    }
    merged
}

/// One recorded move in desktop pixels, for the engine (see
/// [`MotionLog`]). Same meaning as [`Move`]: content in `dst` at `frame` is
/// the previous frame's content at `dst - (dx, dy)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotionStep {
    pub frame: FrameId,
    pub dx: i32,
    pub dy: i32,
    pub dst: Vec<Rect>,
    pub changed: Vec<Rect>,
    /// The captured area.
    pub bounds: Rect,
    /// Content that is still where it was.
    pub kept: Kept,
}

impl MotionStep {
    /// `mv` (local pixels) of a source captured at `bounds` (desktop).
    pub fn from_move(frame: FrameId, mv: &Move, bounds: Rect) -> Self {
        let place = |r: &Rect| r.offset(bounds.x, bounds.y);
        Self {
            frame,
            dx: mv.dx,
            dy: mv.dy,
            dst: mv.dst.iter().map(place).collect(),
            changed: mv.changed.iter().map(place).collect(),
            bounds,
            kept: mv.kept.placed(bounds.x, bounds.y),
        }
    }
}

impl StepGeometry for MotionStep {
    fn shift(&self) -> (i32, i32) {
        (self.dx, self.dy)
    }
    fn dst(&self) -> &[Rect] {
        &self.dst
    }
    fn changed(&self) -> &[Rect] {
        &self.changed
    }
    fn bounds(&self) -> Rect {
        self.bounds
    }
    fn kept(&self, r: &Rect) -> Vec<Rect> {
        self.kept.pieces(r)
    }
    fn changed_parts(&self, r: &Rect) -> Vec<Rect> {
        self.kept.changed_parts(r)
    }
    fn blank(&self, r: &Rect) -> bool {
        self.kept.blank(r)
    }
    fn emptied(&self, r: &Rect) -> bool {
        self.kept.emptied(r)
    }
}

/// Recorded moves in a range of frames.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MotionSpan {
    /// Every frame in `known_from + 1 ..= known_to` was examined (frames
    /// without a step didn't move rigidly). Outside it nothing is known.
    pub known_from: FrameId,
    pub known_to: FrameId,
    /// Ascending by frame.
    pub steps: Vec<MotionStep>,
}

impl MotionSpan {
    /// Is everything between `from` and `to` known?
    pub fn complete(&self, from: FrameId, to: FrameId) -> bool {
        from <= to && from >= self.known_from && to <= self.known_to
    }

    /// The steps after `from` up to and including `to`, ascending; `None`
    /// unless [`Self::complete`].
    pub fn between(&self, from: FrameId, to: FrameId) -> Option<Vec<&MotionStep>> {
        self.complete(from, to).then(|| {
            self.steps
                .iter()
                .filter(|s| s.frame > from && s.frame <= to)
                .collect()
        })
    }
}

/// Carry `r` forward through `steps` (see [`track_cover`]).
pub fn follow_steps<S: StepGeometry>(r: Rect, steps: &[&S]) -> Vec<Rect> {
    follow_pieces(vec![r], steps)
}

/// Carry the pieces of one cover forward through `steps` together, so they
/// are tidied as one (see [`merge_pieces`]) however often this is called.
pub fn follow_pieces<S: StepGeometry>(mut pieces: Vec<Rect>, steps: &[&S]) -> Vec<Rect> {
    for s in steps {
        pieces = merge_pieces(
            pieces
                .iter()
                .flat_map(|p| track_cover(p, *s, Dir::Forward))
                .collect(),
        );
    }
    pieces
}

/// Steps kept for the engine: about 17 seconds of continuous scrolling at
/// 60 frames a second (a step can hold a few kilobytes of [`Kept`] rows).
pub const MAX_LOG_STEPS: usize = 1024;

/// Recent motion of the captured source, in desktop pixels, so the engine can
/// keep what it read from older frames on the content.
#[derive(Debug, Clone, Default)]
pub struct MotionLog {
    steps: VecDeque<MotionStep>,
    /// Every frame in `from + 1 ..= to` was examined.
    from: FrameId,
    to: FrameId,
}

impl MotionLog {
    /// Start over at `frame` (new source or size).
    pub fn reset(&mut self, frame: FrameId) {
        self.steps.clear();
        self.from = frame;
        self.to = frame;
    }

    /// `frame` (compared with `prev`) was examined; `step` is what moved.
    pub fn record(&mut self, frame: FrameId, prev: FrameId, step: Option<MotionStep>) {
        if prev != self.to || frame <= prev {
            self.reset(frame);
        }
        self.to = frame;
        if let Some(s) = step {
            self.steps.push_back(s);
        }
        while self.steps.len() > MAX_LOG_STEPS {
            if let Some(old) = self.steps.pop_front() {
                self.from = old.frame;
            }
        }
    }

    /// Newest examined frame.
    pub fn latest(&self) -> FrameId {
        self.to
    }

    /// What is known after `from` up to and including `to`.
    pub fn span(&self, from: FrameId, to: FrameId) -> MotionSpan {
        let (lo, hi) = (from.max(self.from), to.min(self.to));
        MotionSpan {
            known_from: self.from,
            known_to: self.to,
            steps: self
                .steps
                .iter()
                .filter(|s| s.frame > lo && s.frame <= hi)
                .cloned()
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of fake "text": rows of varied dark marks on white, with
    /// blank gaps between lines, unique per line.
    fn page(w: u32, h: u32, scroll: i32, seed: u32) -> CpuImage {
        let mut img = CpuImage::filled(w, h, [255, 255, 255, 255]);
        for y in 0..h as i32 {
            let cy = y + scroll; // content row
            let line = cy.div_euclid(20);
            let in_line = cy.rem_euclid(20);
            if !(4..16).contains(&in_line) {
                continue;
            }
            for x in 0..w as i32 {
                let v = mix(mix(line as u32 ^ seed.wrapping_mul(K_ROW)) ^ (x as u32 / 3));
                if v.is_multiple_of(3) && !(in_line as u32 + v).is_multiple_of(4) {
                    img.set_pixel(x as u32, y as u32, [40, 40, 40, 255]);
                }
            }
        }
        img
    }

    fn changed_between(grid: &TileGrid, a: &CpuImage, b: &CpuImage) -> TileSet {
        let mut set = TileSet::new(grid.len());
        for i in 0..grid.len() {
            let r = grid.tile_rect(i);
            'tile: for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    if a.pixel(x as u32, y as u32) != b.pixel(x as u32, y as u32) {
                        set.insert(i);
                        break 'tile;
                    }
                }
            }
        }
        set
    }

    /// Paste `src` rows [y0, y1) of a page scrolled by `scroll` into `img`.
    fn paste(img: &mut CpuImage, src: &CpuImage, region: Rect) {
        for y in region.y..region.bottom() {
            for x in region.x..region.right() {
                img.set_pixel(x as u32, y as u32, src.pixel(x as u32, y as u32));
            }
        }
    }

    fn est(a: &CpuImage, b: &CpuImage) -> (TileGrid, Option<Move>) {
        let g = TileGrid::new(a.width, a.height, 64);
        let (pa, pb) = (Sigs::from_image(a, &g), Sigs::from_image(b, &g));
        let changed = changed_between(&g, a, b);
        (g, estimate(&g, &pa, &pb, &changed, Cursors::default()))
    }

    /// Every pixel of `dst` must really be the old content shifted.
    fn assert_moved_area_is_true(a: &CpuImage, b: &CpuImage, m: &Move) {
        for r in &m.dst {
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    let (sx, sy) = (x - m.dx, y - m.dy);
                    assert_eq!(
                        b.pixel(x as u32, y as u32),
                        a.pixel(sx as u32, sy as u32),
                        "({x},{y}) in {r:?} is not moved content"
                    );
                }
            }
        }
    }

    #[test]
    fn signature_layout_and_flat_flag() {
        let img = CpuImage::filled(100, 70, [1, 2, 3, 255]);
        let g = TileGrid::new(100, 70, 64);
        let s = Sigs::from_image(&img, &g);
        assert!(s.fits(&g));
        assert!(s.rows.iter().all(|v| is_uniform(*v)));
        let mut img2 = img.clone();
        img2.set_pixel(70, 5, [9, 9, 9, 255]);
        let s2 = Sigs::from_image(&img2, &g);
        // Tile column 1, row 5 changed; column 0 didn't.
        let rows_len = g.rows as usize * 64;
        assert_ne!(s.rows[rows_len + 5], s2.rows[rows_len + 5]);
        assert!(!is_uniform(s2.rows[rows_len + 5]));
        assert_eq!(s.rows[5], s2.rows[5]);
        // Column 70 of tile row 0.
        assert!(!is_uniform(s2.cols[70]));
        // Position matters: the same pixels in another order hash differently.
        let mut img3 = img.clone();
        img3.set_pixel(71, 5, [9, 9, 9, 255]);
        assert_ne!(
            Sigs::from_image(&img3, &g).rows[rows_len + 5],
            s2.rows[rows_len + 5]
        );
    }

    #[test]
    fn vertical_scroll_is_found_and_proven_pixel_by_pixel() {
        for dy in [-37, -6, -1, 3, 64, 150] {
            let a = page(512, 448, 0, 1);
            let b = page(512, 448, -dy, 1); // content moves by dy on screen
            let (g, m) = est(&a, &b);
            let m = m.unwrap_or_else(|| panic!("no move for dy {dy}"));
            assert_eq!((m.dx, m.dy), (0, dy));
            assert_moved_area_is_true(&a, &b, &m);
            // Most of the frame is moved content; exact tiles are fully inside.
            let moved: i64 = m.dst.iter().map(Rect::area).sum();
            assert!(moved > g.bounds().area() / 2, "dy {dy}: {moved}");
            assert!(!m.exact.is_empty());
            for &t in &m.exact {
                assert!(crate::tiles::covered_by(&g.tile_rect(t), &m.dst));
            }
        }
    }

    #[test]
    fn horizontal_scroll_is_found() {
        let a = page(448, 256, 0, 2);
        // Transpose-ish: shift every row horizontally by 24.
        let mut b = CpuImage::filled(448, 256, [255, 255, 255, 255]);
        for y in 0..256 {
            for x in 24..448 {
                b.set_pixel(x, y, a.pixel(x - 24, y));
            }
        }
        let (_, m) = est(&a, &b);
        let m = m.expect("horizontal move");
        assert_eq!((m.dx, m.dy), (24, 0));
        assert_moved_area_is_true(&a, &b, &m);
    }

    #[test]
    fn a_fixed_header_and_a_cursor_are_not_moved() {
        let a0 = page(512, 448, 0, 3);
        let b0 = page(512, 448, 30, 3);
        // A fixed header with "text" (from another page) over both.
        let header_src = page(512, 448, 900, 9);
        let header = Rect::new(0, 0, 512, 60);
        let (mut a, mut b) = (a0.clone(), b0.clone());
        paste(&mut a, &header_src, header);
        paste(&mut b, &header_src, header);
        // A cursor-like blob at a fixed place in the new frame.
        for y in 200..222 {
            for x in 300..312 {
                b.set_pixel(x, y, [0, 0, 0, 255]);
            }
        }
        let (_, m) = est(&a, &b);
        let m = m.expect("move");
        assert_eq!(m.dy, -30);
        assert_moved_area_is_true(&a, &b, &m);
        for r in &m.dst {
            let blob = Rect::new(300, 200, 12, 22);
            assert!(!r.intersects(&blob), "cursor is not moved content");
            // Header rows can only appear as flat rows (none here: it's text).
            assert!(r.intersect(&header).is_empty() || r.bottom() <= 60);
        }
    }

    #[test]
    fn repeated_identical_lines_are_never_moved_to_the_wrong_copy() {
        // Every line identical: any shift by a multiple of 20 matches.
        let mut a = CpuImage::filled(256, 256, [255, 255, 255, 255]);
        for y in 0..256u32 {
            if (4..16).contains(&(y % 20)) {
                for x in (0..256).step_by(5) {
                    a.set_pixel(x, y, [30, 30, 30, 255]);
                }
            }
        }
        let mut b = CpuImage::filled(256, 256, [255, 255, 255, 255]);
        for y in 0..256u32 {
            let cy = y + 7;
            if (4..16).contains(&(cy % 20)) {
                for x in (0..256).step_by(5) {
                    b.set_pixel(x, y, [30, 30, 30, 255]);
                }
            }
        }
        let (_, m) = est(&a, &b);
        assert!(
            m.is_none(),
            "periodic content must not be called a move: {m:?}"
        );
    }

    #[test]
    fn unrelated_changes_are_not_a_move() {
        let a = page(320, 256, 0, 4);
        let b = page(320, 256, 0, 5); // different content, nothing moved
        let (_, m) = est(&a, &b);
        assert!(m.is_none());
        let (_, m) = est(&a, &a);
        assert!(m.is_none());
    }

    #[test]
    fn the_cursor_is_bridged_but_never_proves_anything() {
        let a = page(512, 448, 0, 6);
        let mut b = page(512, 448, 24, 6);
        // The cursor sits still while the page scrolls under it.
        let cursor = Rect::new(150, 200, 20, 30);
        let mut a2 = a.clone();
        for img in [&mut a2, &mut b] {
            for y in cursor.y..cursor.bottom() {
                for x in cursor.x..cursor.right() {
                    img.set_pixel(x as u32, y as u32, [0, 0, 0, 255]);
                }
            }
        }
        let g = TileGrid::new(512, 448, 64);
        let (pa, pb) = (Sigs::from_image(&a2, &g), Sigs::from_image(&b, &g));
        let changed = changed_between(&g, &a2, &b);
        let plain = estimate(&g, &pa, &pb, &changed, Cursors::default()).expect("move");
        // Without knowing about the cursor, its column has a hole.
        let column = Rect::new(128, 180, 64, 70);
        assert!(!crate::tiles::covered_by(&column, &plain.dst));
        let cursors = Cursors {
            prev: Some(cursor),
            cur: Some(cursor),
        };
        let m = estimate(&g, &pa, &pb, &changed, cursors).expect("move");
        assert_eq!(m.dy, -24);
        // The cursor's column is one moved area through the cursor...
        assert!(crate::tiles::covered_by(&column, &m.dst));
        // ...but its tiles are never exact copies.
        let t = g.index(2, 3);
        assert!(!m.exact.contains(&t));
        assert!(m.exact.len() > plain.exact.len() / 2);
        // Everything else is still proven pixel by pixel.
        // (Rows under the cursor now, and rows taken from under it before.)
        let bridged = Rect::new(128, 176, 64, 54);
        for r in &m.dst {
            for piece in subtract(r, &bridged) {
                assert_moved_area_is_true(
                    &a2,
                    &b,
                    &Move {
                        dst: vec![piece],
                        ..m.clone()
                    },
                );
            }
        }
    }

    fn step(dy: i32, dst: Vec<Rect>, changed: Vec<Rect>) -> (Move, Rect) {
        (
            Move {
                dx: 0,
                dy,
                dst,
                exact: vec![],
                bridged: vec![],
                same: RowBits::default(),
                kept: Kept::default(),
                changed,
            },
            Rect::new(0, 0, 1000, 1000),
        )
    }

    #[test]
    fn covers_inside_the_moved_area_move_with_it() {
        // Viewport 100..900 scrolled up by 40.
        let s = step(
            -40,
            vec![Rect::new(0, 100, 800, 760)],
            vec![Rect::new(0, 100, 800, 800)],
        );
        let r = Rect::new(50, 500, 200, 20);
        assert_eq!(
            track_cover(&r, &s, Dir::Forward),
            vec![Rect::new(50, 460, 200, 20)]
        );
        assert_eq!(
            track_cover(&Rect::new(50, 460, 200, 20), &s, Dir::Backward),
            vec![r]
        );
        // Outside the moved area: stays.
        let fixed = Rect::new(850, 500, 50, 20);
        assert_eq!(track_cover(&fixed, &s, Dir::Forward), vec![fixed]);
    }

    #[test]
    fn partly_proven_covers_over_cover_both_places() {
        // The cover's middle columns weren't proven (a cursor sat there).
        let s = step(
            -40,
            vec![Rect::new(0, 100, 128, 760), Rect::new(192, 100, 608, 760)],
            vec![Rect::new(0, 100, 800, 800)],
        );
        let r = Rect::new(50, 500, 200, 20);
        let out = track_cover(&r, &s, Dir::Forward);
        let covered = |p: Rect| out.iter().any(|o| o.contains(&p));
        // Destination fully covered (proven parts plus the guess)...
        for x in 50..250 {
            assert!(covered(Rect::new(x, 460, 1, 20)), "x {x} at destination");
        }
        // ...and the unproven part also where it was.
        assert!(covered(Rect::new(128, 500, 64, 20)));
        // Unproven but static (unchanged) parts only stay.
        let s2 = step(
            -40,
            vec![Rect::new(0, 100, 128, 760)],
            vec![Rect::new(0, 100, 128, 800)],
        );
        let out = track_cover(&r, &s2, Dir::Forward);
        assert!(out.contains(&Rect::new(50, 460, 78, 20)));
        assert!(out.contains(&Rect::new(128, 500, 122, 20)));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn content_scrolling_out_of_the_moved_area_is_clipped() {
        let s = step(
            -40,
            vec![Rect::new(0, 100, 800, 760)],
            vec![Rect::new(0, 100, 800, 800)],
        );
        // A line straddling the top edge (fixed header above 100): the part
        // that stays visible moves; the part that scrolls under the header
        // is gone (the header didn't change).
        let r = Rect::new(10, 130, 100, 30);
        let out = track_cover(&r, &s, Dir::Forward);
        assert_eq!(out, vec![Rect::new(10, 100, 100, 20)]);
        // A line that scrolled out entirely leaves nothing behind: its old
        // place shows other, moved content.
        let r = Rect::new(10, 105, 100, 30);
        assert_eq!(track_cover(&r, &s, Dir::Forward), vec![]);
        // Backward, the strip revealed at the bottom has no earlier place.
        let r = Rect::new(10, 850, 100, 40);
        let out = track_cover(&r, &s, Dir::Backward);
        assert!(out.contains(&Rect::new(10, 890, 100, 10)), "{out:?}");
    }

    #[test]
    fn checked_areas_only_keep_what_is_proven() {
        let s = step(
            -40,
            vec![Rect::new(0, 100, 800, 760)],
            vec![Rect::new(0, 100, 800, 800)],
        );
        // Analyzed: the whole viewport. After the step: the moved part (minus
        // the revealed strip at the bottom, which is new content).
        let out = track_area(&[Rect::new(0, 100, 800, 800)], &s, Dir::Forward);
        let area: i64 = out.iter().map(Rect::area).sum();
        assert_eq!(area, 800 * 760);
        assert!(out.iter().all(|r| r.bottom() <= 860));
        // Static analyzed area stays analyzed.
        let out = track_area(&[Rect::new(900, 0, 50, 50)], &s, Dir::Forward);
        assert_eq!(out, vec![Rect::new(900, 0, 50, 50)]);
    }

    #[test]
    fn many_pieces_collapse_to_their_bounding_box() {
        let pieces: Vec<Rect> = (0..40)
            .map(|i| Rect::new(i * 10, (i % 2) * 50, 5, 5))
            .collect();
        let out = merge_pieces(pieces);
        assert_eq!(out, vec![Rect::new(0, 0, 395, 55)]);
        let out = merge_pieces(vec![
            Rect::new(0, 0, 10, 10),
            Rect::new(10, 0, 10, 10),
            Rect::new(0, 10, 20, 5),
            Rect::new(2, 2, 3, 3),
        ]);
        assert_eq!(out, vec![Rect::new(0, 0, 20, 15)]);
    }

    #[test]
    fn the_log_hands_out_complete_spans_only() {
        let mv = |dy| Move {
            dx: 0,
            dy,
            dst: vec![Rect::new(0, 0, 100, 100)],
            exact: vec![],
            bridged: vec![],
            same: RowBits::default(),
            kept: Kept::default(),
            changed: vec![Rect::new(0, 0, 100, 100)],
        };
        let at = Rect::new(1920, 0, 100, 100);
        let mut log = MotionLog::default();
        log.reset(10);
        log.record(11, 10, Some(MotionStep::from_move(11, &mv(-5), at)));
        log.record(12, 11, None);
        log.record(13, 12, Some(MotionStep::from_move(13, &mv(-7), at)));
        let s = log.span(10, 13);
        assert!(s.complete(10, 13));
        let dy = |v: Vec<&MotionStep>| v.iter().map(|s| s.dy).collect::<Vec<_>>();
        assert_eq!(dy(s.between(10, 13).unwrap()), vec![-5, -7]);
        assert_eq!(dy(s.between(11, 13).unwrap()), vec![-7]);
        assert_eq!(s.steps[0].dst, vec![Rect::new(1920, 0, 100, 100)]);
        assert_eq!(log.span(11, 13).steps.len(), 1);
        assert!(log.span(12, 12).complete(12, 12));
        // Not examined yet, or from before the log starts.
        assert!(!log.span(12, 14).complete(12, 14));
        assert!(log.span(9, 12).between(9, 12).is_none());
        // A gap restarts the log.
        log.record(15, 14, None);
        assert!(!log.span(12, 15).complete(12, 15));
        assert!(log.span(15, 15).complete(15, 15));
        assert_eq!(log.latest(), 15);
        // Following a cover through the steps.
        let s = log.span(10, 13);
        let r = Rect::new(1930, 50, 20, 10);
        assert!(s.between(10, 13).is_none(), "the log restarted at 15");
        let mut log = MotionLog::default();
        log.reset(10);
        log.record(11, 10, Some(MotionStep::from_move(11, &mv(-5), at)));
        let s = log.span(10, 11);
        assert_eq!(
            follow_steps(r, &s.between(10, 11).unwrap()),
            vec![Rect::new(1930, 45, 20, 10)]
        );
    }

    #[test]
    fn a_cover_stays_on_content_that_was_copied_not_moved() {
        // One line of unique marks, then the same line again a pitch below:
        // to the estimate that is a move, and the copy must be covered, but
        // the line it was copied from is still there.
        let mut a = CpuImage::filled(256, 256, [255, 255, 255, 255]);
        paste(&mut a, &page(256, 256, 0, 7), Rect::new(10, 100, 200, 20));
        let mut b = a.clone();
        for y in 100..120 {
            for x in 10..210 {
                b.set_pixel(x, y + 20, a.pixel(x, y));
            }
        }
        let (_, m) = est(&a, &b);
        let m = m.expect("reads as a move");
        assert_eq!((m.dx, m.dy), (0, 20));
        assert_moved_area_is_true(&a, &b, &m);
        assert!(!m.kept.is_empty());
        let s = (m, Rect::new(0, 0, 256, 256));
        let cover = Rect::new(8, 102, 204, 16);
        let inked = Rect::new(10, 104, 200, 12);
        let after = track_cover(&cover, &s, Dir::Forward);
        assert!(
            after.iter().any(|p| p.contains(&inked)),
            "the original line lost its cover: {after:?}"
        );
        assert!(after.contains(&cover.offset(0, 20)), "{after:?}");
        // The other way round (a cover found on the copy, shown on the
        // older frame): the original's place, and nothing made up.
        let back = track_cover(&cover.offset(0, 20), &s, Dir::Backward);
        assert!(back.iter().any(|p| p.contains(&inked)), "{back:?}");
        // Seen from another origin (the engine's desktop pixels).
        let step = MotionStep::from_move(2, &s.0, Rect::new(1920, 40, 256, 256));
        let after = track_cover(&cover.offset(1920, 40), &step, Dir::Forward);
        assert!(
            after.iter().any(|p| p.contains(&inked.offset(1920, 40))),
            "{after:?}"
        );

        // The same sideways: a word that appears again to the right of itself.
        let mut a = CpuImage::filled(256, 256, [255, 255, 255, 255]);
        for y in 70..130 {
            for x in 20..60 {
                let v = mix(mix(x) ^ (y / 2u32).wrapping_mul(K_ROW));
                if v.is_multiple_of(3) {
                    a.set_pixel(x, y, [20, 20, 20, 255]);
                }
            }
        }
        let mut b = a.clone();
        for y in 70..130 {
            for x in 20..60 {
                b.set_pixel(x + 48, y, a.pixel(x, y));
            }
        }
        let (_, m) = est(&a, &b);
        let m = m.expect("reads as a move");
        assert_eq!((m.dx, m.dy), (48, 0));
        let s = (m, Rect::new(0, 0, 256, 256));
        let cover = Rect::new(18, 68, 44, 64);
        let after = track_cover(&cover, &s, Dir::Forward);
        // Every inked pixel of the word and of its copy is under a cover
        // (flat columns of a tile row show nothing and need none).
        for y in 70..130 {
            for x in (20..60).filter(|&x| a.pixel(x, y) != [255, 255, 255, 255]) {
                for at in [(x as i32, y as i32), (x as i32 + 48, y as i32)] {
                    assert!(
                        after.iter().any(|p| p.contains_point(at.0, at.1)),
                        "({}, {}) is bare: {after:?}",
                        at.0,
                        at.1
                    );
                }
            }
        }
    }

    #[test]
    fn an_ordinary_scroll_leaves_no_cover_behind() {
        // Unique lines scrolled by 8 px: plenty of rows equal the row eight
        // further down, but the cover only keeps what it would leave.
        let (a, b) = (page(256, 256, 0, 3), page(256, 256, 8, 3));
        let (_, m) = est(&a, &b);
        let m = m.expect("a scroll");
        assert_eq!((m.dx, m.dy), (0, -8));
        let s = (m, Rect::new(0, 0, 256, 256));
        let cover = Rect::new(30, 122, 120, 16);
        assert_eq!(
            track_cover(&cover, &s, Dir::Forward),
            vec![cover.offset(0, -8)]
        );
    }

    /// A page scrolled by `scroll` with a note that stays put: a white box
    /// (x 64..192, y 96..136) holding one line of marks (rows 104..116).
    fn page_with_note(scroll: i32) -> CpuImage {
        let mut img = page(256, 256, scroll, 3);
        for y in 96..136 {
            for x in 64..192 {
                img.set_pixel(x, y, [255, 255, 255, 255]);
            }
        }
        paste(&mut img, &page(256, 256, 0, 9), Rect::new(72, 104, 112, 12));
        img
    }

    #[test]
    fn a_cover_on_text_that_stays_put_beside_a_scroll_stays_one_cover() {
        // The note shares its tiles with the scrolling page, so they change
        // on every step, and its blank rows fit any move. Neither may shed
        // pieces of the cover, however long the scroll goes on.
        let cover = Rect::new(70, 102, 116, 16);
        let bounds = Rect::new(0, 0, 256, 256);
        let mut pieces = vec![cover];
        for k in 0..40 {
            let (a, b) = (page_with_note(4 * k), page_with_note(4 * k + 4));
            let (_, m) = est(&a, &b);
            let m = m.expect("the page scrolls");
            assert_eq!((m.dx, m.dy), (0, -4));
            assert_moved_area_is_true(&a, &b, &m);
            let s = (m, bounds);
            assert!(
                s.blank(&Rect::new(70, 98, 116, 4)),
                "blank rows of the note"
            );
            assert!(!s.blank(&cover), "the note's marks");
            pieces = follow_pieces(pieces, &[&s]);
            assert_eq!(pieces, vec![cover], "after step {k}");
        }
        // A step so big that the move would put the note's line on the page
        // above it: that place changed, so it is covered as well (the tiles
        // could not say whether the line moved), and the cover stays on the
        // note. Step after step, the pieces stay few.
        let mut pieces = vec![cover];
        for k in 0..30 {
            let (a, b) = (page_with_note(60 * k), page_with_note(60 * k + 60));
            let (_, m) = est(&a, &b);
            let Some(m) = m else { continue };
            assert_eq!((m.dx, m.dy), (0, -60));
            pieces = follow_pieces(pieces, &[&(m, bounds)]);
            assert!(pieces.len() <= MAX_PIECES, "{} pieces", pieces.len());
            assert!(
                pieces
                    .iter()
                    .any(|p| p.contains(&Rect::new(72, 104, 112, 12))),
                "the note lost its cover at step {k}: {pieces:?}"
            );
        }
    }

    #[test]
    fn what_disappears_from_over_a_scroll_leaves_no_cover_on_the_blank_page() {
        // The note goes away while the page scrolls on. Its line is gone
        // and its blank rows are still blank: the cover keeps to the pixels
        // that changed and aren't the page's own moved rows (those get
        // read), and lets go of everything else at once.
        let cover = Rect::new(70, 100, 116, 20);
        let bounds = Rect::new(0, 0, 256, 256);
        // A page whose lines end before the note's columns.
        let short = |scroll: i32, note: bool| {
            let mut img = if note {
                page_with_note(scroll)
            } else {
                page(256, 256, scroll, 3)
            };
            for y in 0..256 {
                for x in 64..256 {
                    let keep = note && (104..116).contains(&y) && (72..184).contains(&x);
                    if !keep {
                        img.set_pixel(x, y, [255, 255, 255, 255]);
                    }
                }
            }
            img
        };
        let (a, b) = (short(40, true), short(44, false));
        let (_, m) = est(&a, &b);
        let m = m.expect("the page scrolls");
        assert_eq!((m.dx, m.dy), (0, -4));
        assert_moved_area_is_true(&a, &b, &m);
        let s = (m, bounds);
        assert!(s.emptied(&cover), "nothing of the note is left");
        let after = follow_pieces(vec![cover], &[&s]);
        // What is left is inside the rows the line was on, in tiles that
        // changed and aren't copies (so they are read, and the read takes
        // the cover away): nothing on the rows above and below it.
        let line = Rect::new(64, 104, 128, 12);
        assert!(!after.is_empty());
        let grid = TileGrid::new(256, 256, 64);
        for p in &after {
            assert!(line.contains(p), "{p:?} is outside the line's rows");
            assert!(crate::tiles::covered_by(p, &s.0.changed), "{p:?}");
            let range = grid.touching(p);
            for row in range.r0..range.r1 {
                for col in range.c0..range.c1 {
                    let tile = (row * grid.cols + col) as usize;
                    assert!(!s.0.exact.contains(&tile), "tile {tile} isn't read");
                }
            }
        }

        // While the note is there, its cover is kept whole (not emptied).
        let (a, b) = (short(40, true), short(44, true));
        let (_, m) = est(&a, &b);
        let s = (m.expect("the page scrolls"), bounds);
        assert!(!s.emptied(&cover));
        assert_eq!(follow_pieces(vec![cover], &[&s]), vec![cover]);
    }

    #[test]
    fn rows_that_look_unchanged_still_take_their_cover_along() {
        // A block of upright strokes scrolls down by 4. Every row of it
        // equals the row above, so most of its rows look unchanged in place.
        // In tile column 1 a fixed strip (x 64..84) shares every row segment
        // with the block, so nothing there can be matched to the move. The
        // block's last four rows still leave the cover's old place there,
        // and must be covered where they went.
        let frame = |shift: i32| {
            let mut img = page(256, 256, -shift, 5);
            for y in 0..256u32 {
                for x in 64..84u32 {
                    let v = mix(mix(y.wrapping_mul(K_ROW)) ^ x);
                    let c = if v.is_multiple_of(2) { 30 } else { 255 };
                    img.set_pixel(x, y, [c, c, c, 255]);
                }
            }
            for y in 90 + shift..150 + shift {
                for x in 84..192 {
                    let inked = (100 + shift..140 + shift).contains(&y) && (86..180).contains(&x);
                    let c = if inked && x % 6 == 0 { 20 } else { 255 };
                    img.set_pixel(x as u32, y as u32, [c, c, c, 255]);
                }
            }
            img
        };
        let (a, b) = (frame(0), frame(4));
        let (_, m) = est(&a, &b);
        let m = m.expect("the page scrolls");
        assert_eq!((m.dx, m.dy), (0, 4));
        assert_moved_area_is_true(&a, &b, &m);
        assert!(
            !m.dst
                .iter()
                .any(|d| d.intersects(&Rect::new(64, 0, 64, 256))),
            "tile column 1 cannot be matched: {:?}",
            m.dst
        );
        let s = (m, Rect::new(0, 0, 256, 256));
        let cover = Rect::new(86, 100, 94, 40);
        let after = track_cover(&cover, &s, Dir::Forward);
        for y in 104..144 {
            for x in (86..180).filter(|x| x % 6 == 0) {
                assert_eq!(b.pixel(x as u32, y as u32), [20, 20, 20, 255]);
                assert!(
                    after.iter().any(|p| p.contains_point(x, y)),
                    "({x}, {y}) is bare: {after:?}"
                );
            }
        }
    }

    #[test]
    fn what_stayed_is_known_row_by_row() {
        let (a, b) = (page_with_note(0), page_with_note(4));
        let (_, m) = est(&a, &b);
        let k = m.expect("the page scrolls").kept;
        // The note's rows didn't change; the page's did.
        assert!(k.changed_parts(&Rect::new(64, 96, 128, 40)).is_empty());
        let page_rows = Rect::new(64, 140, 128, 40);
        let parts = k.changed_parts(&page_rows);
        let mut differing = 0;
        for y in page_rows.y..page_rows.bottom() {
            for x in page_rows.x..page_rows.right() {
                if a.pixel(x as u32, y as u32) != b.pixel(x as u32, y as u32) {
                    differing += 1;
                    assert!(parts.iter().any(|p| p.contains_point(x, y)), "({x}, {y})");
                }
            }
        }
        assert!(differing > 0);
        assert!(parts.iter().all(|p| page_rows.contains(p)), "{parts:?}");
        // Seen from another origin.
        let placed = k.placed(1000, 500);
        assert!(placed.blank(&Rect::new(1070, 598, 116, 4)));
        assert!(!placed.blank(&Rect::new(1070, 602, 116, 16)));
        // Nothing is assumed where nothing is known.
        let unknown = Kept::default();
        let r = Rect::new(5, 5, 10, 10);
        assert_eq!(unknown.changed_parts(&r), vec![r]);
        assert!(!unknown.blank(&r));
    }
}
