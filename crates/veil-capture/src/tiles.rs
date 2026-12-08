//! Tile grid math for change detection and the temporal model.
//!
//! Everything here is in **source-local pixels** (relative to the captured
//! frame's top-left). The GPU change detector writes one counter per tile; the
//! temporal model keeps per-tile state; analysis frames and `Unverified` covers
//! are built by merging tiles back into rectangles.

use veil_core::Rect;

/// Tile edge in pixels. The change-detection compute shader is compiled for
/// this size (16x16 threads, 4x4 pixels each).
pub const TILE_SIZE: u32 = 64;

/// A frame split into `cols x rows` tiles of `tile` pixels. Tiles on the right
/// and bottom edge are clipped to the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TileGrid {
    pub width: u32,
    pub height: u32,
    pub tile: u32,
    pub cols: u32,
    pub rows: u32,
}

/// Half-open range of tile columns and rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRange {
    pub c0: u32,
    pub c1: u32,
    pub r0: u32,
    pub r1: u32,
}

impl TileRange {
    pub fn is_empty(&self) -> bool {
        self.c0 >= self.c1 || self.r0 >= self.r1
    }
}

impl TileGrid {
    pub fn new(width: u32, height: u32, tile: u32) -> Self {
        let tile = tile.max(1);
        Self {
            width,
            height,
            tile,
            cols: width.div_ceil(tile),
            rows: height.div_ceil(tile),
        }
    }

    pub fn len(&self) -> usize {
        self.cols as usize * self.rows as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    #[inline]
    pub fn index(&self, col: u32, row: u32) -> usize {
        row as usize * self.cols as usize + col as usize
    }

    #[inline]
    pub fn col_row(&self, index: usize) -> (u32, u32) {
        let cols = self.cols.max(1) as usize;
        ((index % cols) as u32, (index / cols) as u32)
    }

    /// Pixel rect of one tile, clipped to the frame.
    pub fn tile_rect(&self, index: usize) -> Rect {
        let (c, r) = self.col_row(index);
        self.span_rect(c, c + 1, r, r + 1)
    }

    /// Pixel rect of a block of tiles, clipped to the frame.
    pub fn span_rect(&self, c0: u32, c1: u32, r0: u32, r1: u32) -> Rect {
        let t = self.tile as i64;
        let x0 = (c0 as i64 * t).min(self.width as i64);
        let y0 = (r0 as i64 * t).min(self.height as i64);
        let x1 = (c1 as i64 * t).min(self.width as i64);
        let y1 = (r1 as i64 * t).min(self.height as i64);
        Rect::from_ltrb(x0 as i32, y0 as i32, x1 as i32, y1 as i32)
    }

    /// Tiles that `r` touches (any overlap), clipped to the grid.
    pub fn touching(&self, r: &Rect) -> TileRange {
        let r = r.intersect(&self.bounds());
        if r.is_empty() {
            return TileRange {
                c0: 0,
                c1: 0,
                r0: 0,
                r1: 0,
            };
        }
        let t = self.tile as i32;
        TileRange {
            c0: (r.x / t) as u32,
            c1: ((r.right() + t - 1) / t) as u32,
            r0: (r.y / t) as u32,
            r1: ((r.bottom() + t - 1) / t) as u32,
        }
    }
}

/// A set of tiles (bitset).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TileSet {
    bits: Vec<u64>,
    len: usize,
}

impl TileSet {
    pub fn new(len: usize) -> Self {
        Self {
            bits: vec![0; len.div_ceil(64)],
            len,
        }
    }

    pub fn full(len: usize) -> Self {
        let mut s = Self::new(len);
        s.fill();
        s
    }

    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn insert(&mut self, i: usize) {
        if i < self.len {
            self.bits[i / 64] |= 1 << (i % 64);
        }
    }

    #[inline]
    pub fn remove(&mut self, i: usize) {
        if i < self.len {
            self.bits[i / 64] &= !(1 << (i % 64));
        }
    }

    #[inline]
    pub fn contains(&self, i: usize) -> bool {
        i < self.len && self.bits[i / 64] & (1 << (i % 64)) != 0
    }

    pub fn fill(&mut self) {
        self.bits.fill(u64::MAX);
        let extra = self.bits.len() * 64 - self.len;
        if extra > 0
            && let Some(last) = self.bits.last_mut()
        {
            *last >>= extra;
        }
    }

    pub fn clear(&mut self) {
        self.bits.fill(0);
    }

    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|w| *w == 0)
    }

    pub fn count(&self) -> usize {
        self.bits.iter().map(|w| w.count_ones() as usize).sum()
    }

    pub fn union_with(&mut self, other: &TileSet) {
        for (a, b) in self.bits.iter_mut().zip(&other.bits) {
            *a |= *b;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.bits.iter().enumerate().flat_map(|(wi, &w)| {
            let mut w = w;
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let b = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(wi * 64 + b)
            })
        })
    }
}

/// Merge a tile set into as few rectangles as practical: runs per row, then
/// identical runs on consecutive rows are joined. Returns rects in pixels,
/// clipped to the frame, ordered top-to-bottom then left-to-right.
pub fn merge_tiles(grid: &TileGrid, set: &TileSet) -> Vec<Rect> {
    merge_tiles_where(grid, |i| set.contains(i))
}

/// Same as [`merge_tiles`] for an arbitrary predicate over tile indices.
pub fn merge_tiles_where(grid: &TileGrid, mut pred: impl FnMut(usize) -> bool) -> Vec<Rect> {
    // (c0, c1, r0) of runs that are still open (extend to the current row).
    let mut open: Vec<(u32, u32, u32)> = Vec::new();
    let mut done: Vec<(u32, u32, u32, u32)> = Vec::new();
    for row in 0..grid.rows {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        let mut col = 0;
        while col < grid.cols {
            if pred(grid.index(col, row)) {
                let start = col;
                while col < grid.cols && pred(grid.index(col, row)) {
                    col += 1;
                }
                runs.push((start, col));
            } else {
                col += 1;
            }
        }
        let mut next_open = Vec::with_capacity(runs.len());
        for (c0, c1) in runs {
            if let Some(pos) = open.iter().position(|&(a, b, _)| a == c0 && b == c1) {
                let (_, _, r0) = open.swap_remove(pos);
                next_open.push((c0, c1, r0));
            } else {
                next_open.push((c0, c1, row));
            }
        }
        for (c0, c1, r0) in open.drain(..) {
            done.push((c0, c1, r0, row));
        }
        open = next_open;
    }
    for (c0, c1, r0) in open {
        done.push((c0, c1, r0, grid.rows));
    }
    done.sort_by_key(|&(c0, _, r0, _)| (r0, c0));
    done.into_iter()
        .map(|(c0, c1, r0, r1)| grid.span_rect(c0, c1, r0, r1))
        .filter(|r| !r.is_empty())
        .collect()
}

/// One bit per pixel row and tile column of a frame: which rows of each
/// column something holds for (they hold checked content, they didn't
/// change). The default value has no rows at all.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowBits {
    words: usize,
    height: usize,
    bits: Vec<u64>,
}

impl RowBits {
    pub fn new(grid: &TileGrid) -> Self {
        Self::sized(grid.cols as usize, grid.height as usize)
    }

    /// A mask of `lines` lines of `len` positions each. The same bits serve
    /// the other axis: a line per tile row, a position per pixel column.
    pub fn sized(lines: usize, len: usize) -> Self {
        let words = len.div_ceil(64).max(1);
        Self {
            words,
            height: len,
            bits: vec![0; lines * words],
        }
    }

    /// Is any position set?
    pub fn any(&self) -> bool {
        self.bits.iter().any(|&w| w != 0)
    }

    /// The runs of set rows of `col` inside `y0..y1`, as `(first, end)`.
    pub fn runs(&self, col: usize, y0: i32, y1: i32) -> Vec<(i32, i32)> {
        let (y0, y1) = self.span(y0, y1);
        let mut out = Vec::new();
        if self.words == 0 || y0 == y1 {
            return out;
        }
        let Some(words) = self.bits.chunks(self.words).nth(col) else {
            return out;
        };
        let mut y = y0;
        while y < y1 {
            let (j, bit) = (y / 64, (y % 64) as u32);
            // Rows of this word from `y` on, as far as `y1`.
            let w = (words[j] & Self::mask(j, y, y1)) >> bit;
            if w == 0 {
                y = (j + 1) * 64;
                continue;
            }
            let start = y + w.trailing_zeros() as usize;
            let mut end = start;
            // Extend across words while the rows stay set.
            loop {
                let (j, bit) = (end / 64, (end % 64) as u32);
                if end >= y1 {
                    break;
                }
                let w = !(words[j] & Self::mask(j, end, y1)) >> bit;
                let n = (w.trailing_zeros() as usize).min(64 - bit as usize);
                end += n;
                if n < 64 - bit as usize {
                    break;
                }
            }
            let end = end.min(y1);
            out.push((start as i32, end as i32));
            y = end.max(start + 1);
        }
        out
    }

    /// The bits of word `j` that rows `y0..y1` fall on.
    fn mask(j: usize, y0: usize, y1: usize) -> u64 {
        let (lo, hi) = (y0.max(j * 64), y1.min((j + 1) * 64));
        if lo >= hi {
            return 0;
        }
        let n = hi - lo;
        let ones = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        ones << (lo - j * 64)
    }

    fn span(&self, y0: i32, y1: i32) -> (usize, usize) {
        let y0 = (y0.max(0) as usize).min(self.height);
        (y0, (y1.max(0) as usize).min(self.height).max(y0))
    }

    pub fn fill(&mut self, col: usize, y0: i32, y1: i32, on: bool) {
        let (y0, y1) = self.span(y0, y1);
        if y0 == y1 || self.words == 0 {
            return;
        }
        let Some(words) = self.bits.chunks_mut(self.words).nth(col) else {
            return;
        };
        for (j, w) in words
            .iter_mut()
            .enumerate()
            .take((y1 - 1) / 64 + 1)
            .skip(y0 / 64)
        {
            let m = Self::mask(j, y0, y1);
            *w = if on { *w | m } else { *w & !m };
        }
    }

    /// Are all of rows `y0..y1` of `col` set?
    pub fn covers(&self, col: usize, y0: i32, y1: i32) -> bool {
        let (y0, y1) = self.span(y0, y1);
        if self.words == 0 {
            return false;
        }
        let Some(words) = self.bits.chunks(self.words).nth(col) else {
            return false;
        };
        y0 < y1
            && (y0 / 64..=(y1 - 1) / 64).all(|j| {
                let m = Self::mask(j, y0, y1);
                words[j] & m == m
            })
    }

    /// Copy rows `y0..y1` of `col` from `from` (same grid) where they are
    /// set there.
    pub fn take(&mut self, from: &Self, col: usize, y0: i32, y1: i32) {
        let (y0, y1) = self.span(y0, y1);
        if y0 == y1 || self.words == 0 || from.words != self.words {
            return;
        }
        let at = col * self.words;
        if at + self.words > self.bits.len() || at + self.words > from.bits.len() {
            return;
        }
        for j in y0 / 64..=(y1 - 1) / 64 {
            self.bits[at + j] |= from.bits[at + j] & Self::mask(j, y0, y1);
        }
    }

    /// Every row moved down by `dy` pixels (up when negative); rows moved
    /// in from outside the frame are unset.
    pub fn shifted(&self, dy: i32) -> Self {
        let mut out = Self {
            words: self.words,
            height: self.height,
            bits: vec![0; self.bits.len()],
        };
        let n = self.words;
        if n == 0 {
            return out;
        }
        let by = dy.unsigned_abs() as usize;
        let (ws, bs) = (by / 64, (by % 64) as u32);
        let tail = Self::mask(n - 1, 0, self.height);
        for (src, dst) in self.bits.chunks(n).zip(out.bits.chunks_mut(n)) {
            if ws >= n {
                continue;
            }
            if dy >= 0 {
                for j in ws..n {
                    let lo = src[j - ws] << bs;
                    let hi = if bs > 0 && j > ws {
                        src[j - ws - 1] >> (64 - bs)
                    } else {
                        0
                    };
                    dst[j] = lo | hi;
                }
            } else {
                for j in 0..n - ws {
                    let lo = src[j + ws] >> bs;
                    let hi = if bs > 0 && j + ws + 1 < n {
                        src[j + ws + 1] << (64 - bs)
                    } else {
                        0
                    };
                    dst[j] = lo | hi;
                }
            }
            dst[n - 1] &= tail;
        }
        out
    }

    /// Is this a mask for `grid` (and not the empty default)?
    pub fn fits(&self, grid: &TileGrid) -> bool {
        self.words != 0
            && self.height == grid.height as usize
            && self.bits.len() == grid.cols as usize * self.words
    }

    pub fn and(&mut self, other: &Self) {
        if other.bits.len() != self.bits.len() {
            self.bits.fill(0);
            return;
        }
        self.bits
            .iter_mut()
            .zip(&other.bits)
            .for_each(|(a, b)| *a &= b);
    }

    pub fn or(&mut self, other: &Self) {
        if other.bits.len() == self.bits.len() {
            self.bits
                .iter_mut()
                .zip(&other.bits)
                .for_each(|(a, b)| *a |= b);
        }
    }

    /// Set every row that is set in both `a` and `b`.
    pub fn or_both(&mut self, a: &Self, b: &Self) {
        if a.bits.len() == self.bits.len() && b.bits.len() == self.bits.len() {
            for (i, w) in self.bits.iter_mut().enumerate() {
                *w |= a.bits[i] & b.bits[i];
            }
        }
    }
}

/// Is `target` completely covered by the union of `rects`?
pub fn covered_by(target: &Rect, rects: &[Rect]) -> bool {
    if target.is_empty() {
        return true;
    }
    let clipped: Vec<Rect> = rects
        .iter()
        .map(|r| r.intersect(target))
        .filter(|r| !r.is_empty())
        .collect();
    if clipped.is_empty() {
        return false;
    }
    if clipped.iter().any(|r| r == target) {
        return true;
    }
    let mut xs: Vec<i32> = Vec::with_capacity(clipped.len() * 2 + 2);
    xs.push(target.x);
    xs.push(target.right());
    for r in &clipped {
        xs.push(r.x);
        xs.push(r.right());
    }
    xs.sort_unstable();
    xs.dedup();
    for slab in xs.windows(2) {
        let (x0, x1) = (slab[0], slab[1]);
        if x0 >= x1 {
            continue;
        }
        let mut spans: Vec<(i32, i32)> = clipped
            .iter()
            .filter(|r| r.x <= x0 && r.right() >= x1)
            .map(|r| (r.y, r.bottom()))
            .collect();
        spans.sort_unstable();
        let mut reach = target.y;
        for (y0, y1) in spans {
            if y0 > reach {
                break;
            }
            reach = reach.max(y1);
        }
        if reach < target.bottom() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_dimensions_round_up() {
        let g = TileGrid::new(3840, 2160, 64);
        assert_eq!((g.cols, g.rows), (60, 34));
        assert_eq!(g.len(), 2040);
        let edge = g.tile_rect(g.index(59, 33));
        assert_eq!(edge, Rect::new(3776, 2112, 64, 48));
        let g = TileGrid::new(100, 70, 64);
        assert_eq!((g.cols, g.rows), (2, 2));
        assert_eq!(g.tile_rect(3), Rect::new(64, 64, 36, 6));
    }

    #[test]
    fn touching_clips_to_grid() {
        let g = TileGrid::new(256, 256, 64);
        let r = g.touching(&Rect::new(60, 10, 10, 10));
        assert_eq!((r.c0, r.c1, r.r0, r.r1), (0, 2, 0, 1));
        let r = g.touching(&Rect::new(-100, -100, 50, 50));
        assert!(r.is_empty());
        let r = g.touching(&Rect::new(200, 200, 500, 500));
        assert_eq!((r.c0, r.c1, r.r0, r.r1), (3, 4, 3, 4));
        // Exactly on a boundary does not touch the next tile.
        let r = g.touching(&Rect::new(0, 0, 64, 64));
        assert_eq!((r.c0, r.c1, r.r0, r.r1), (0, 1, 0, 1));
    }

    #[test]
    fn tile_set_ops() {
        let mut s = TileSet::new(130);
        assert!(s.is_empty());
        s.insert(0);
        s.insert(64);
        s.insert(129);
        s.insert(500); // ignored
        assert_eq!(s.count(), 3);
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 64, 129]);
        s.remove(64);
        assert!(!s.contains(64));
        let full = TileSet::full(130);
        assert_eq!(full.count(), 130);
        s.union_with(&full);
        assert_eq!(s.count(), 130);
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn merge_joins_rows_and_columns() {
        let g = TileGrid::new(256, 256, 64);
        let mut s = TileSet::new(g.len());
        for (c, r) in [(0, 0), (1, 0), (0, 1), (1, 1), (3, 3)] {
            s.insert(g.index(c, r));
        }
        let rects = merge_tiles(&g, &s);
        assert_eq!(
            rects,
            vec![Rect::new(0, 0, 128, 128), Rect::new(192, 192, 64, 64)]
        );
    }

    #[test]
    fn merge_covers_exactly_the_set() {
        let g = TileGrid::new(300, 200, 64);
        let mut s = TileSet::new(g.len());
        for i in [0usize, 2, 3, 5, 6, 7, 9, 14] {
            s.insert(i);
        }
        let rects = merge_tiles(&g, &s);
        for i in 0..g.len() {
            let tr = g.tile_rect(i);
            let inside = rects.iter().any(|r| r.contains(&tr));
            assert_eq!(inside, s.contains(i), "tile {i}");
        }
        // Merged rects never overlap.
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersects(b));
            }
        }
    }

    #[test]
    fn coverage_needs_the_whole_target() {
        let t = Rect::new(0, 0, 64, 64);
        assert!(covered_by(&t, &[Rect::new(-10, -10, 100, 100)]));
        assert!(covered_by(
            &t,
            &[Rect::new(0, 0, 32, 64), Rect::new(32, 0, 32, 64)]
        ));
        assert!(covered_by(
            &t,
            &[
                Rect::new(0, 0, 64, 20),
                Rect::new(0, 15, 40, 49),
                Rect::new(30, 10, 34, 60)
            ]
        ));
        assert!(!covered_by(
            &t,
            &[Rect::new(0, 0, 32, 64), Rect::new(33, 0, 31, 64)]
        ));
        assert!(!covered_by(&t, &[Rect::new(0, 0, 64, 63)]));
        assert!(!covered_by(&t, &[]));
    }

    #[test]
    fn row_runs_are_found_across_word_edges_and_inside_a_range() {
        let mut rows = RowBits::sized(2, 200);
        assert!(!rows.any());
        rows.fill(1, 3, 5, true);
        rows.fill(1, 60, 130, true);
        rows.fill(1, 131, 132, true);
        rows.fill(1, 199, 200, true);
        assert!(rows.any());
        assert_eq!(rows.runs(0, 0, 200), vec![]);
        assert_eq!(
            rows.runs(1, 0, 200),
            vec![(3, 5), (60, 130), (131, 132), (199, 200)]
        );
        assert_eq!(rows.runs(1, 4, 100), vec![(4, 5), (60, 100)]);
        assert_eq!(rows.runs(1, 64, 128), vec![(64, 128)]);
        assert_eq!(rows.runs(1, 130, 131), vec![]);
        assert_eq!(rows.runs(1, -10, 900), rows.runs(1, 0, 200));
        assert_eq!(rows.runs(7, 0, 200), vec![]);
        assert_eq!(RowBits::default().runs(0, 0, 10), vec![]);
        let mut full = RowBits::sized(1, 192);
        full.fill(0, 0, 192, true);
        assert_eq!(full.runs(0, 0, 192), vec![(0, 192)]);
    }
}
