//! Which pixels to hand to sensing next.
//!
//! Changed tiles accumulate here until the analysis channel accepts a frame,
//! so OCR always eventually sees everything that changed, even when it runs
//! much slower than capture. Each send reads back one bounded area (merged
//! dirty rects, at most [`MAX_ANALYSIS_PIXELS`]); whatever doesn't fit stays
//! pending for the next send.

use veil_core::Rect;
use veil_core::frame::AnalysisKind;

use crate::tiles::{TileGrid, TileSet, merge_tiles};

/// Upper bound on pixels read back per analysis frame (about 2560x1600).
pub const MAX_ANALYSIS_PIXELS: i64 = 4 * 1024 * 1024;

/// Pixels read around the dirty rects (when they fit under the cap) so OCR
/// sees whole words and lines around a small change: sensing grows each
/// dirty rect to its window's width and by 32 px vertically, but only inside
/// the area that was read back.
pub const CONTEXT_X: i32 = 256;
pub const CONTEXT_Y: i32 = 32;

/// One analysis readback, in source-local pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// Bounding box of `dirty`: the area read back.
    pub area: Rect,
    /// Changed rects inside `area` (tile aligned, clipped to the frame).
    pub dirty: Vec<Rect>,
    /// The tiles this batch takes out of the accumulator.
    pub tiles: Vec<usize>,
    /// Moving pictures held back by their pace at this frame (frame
    /// pixels, see `AnalysisFrame::paced`). Never overlaps `dirty`.
    pub paced: Vec<Rect>,
    pub kind: AnalysisKind,
}

#[derive(Debug, Clone, Default)]
pub struct DirtyAccumulator {
    grid: TileGrid,
    set: TileSet,
}

impl DirtyAccumulator {
    pub fn new(grid: TileGrid) -> Self {
        Self {
            grid,
            set: TileSet::new(grid.len()),
        }
    }

    /// New grid (source resized): everything is dirty.
    pub fn reset(&mut self, grid: TileGrid) {
        self.grid = grid;
        self.set = TileSet::full(grid.len());
    }

    pub fn grid(&self) -> &TileGrid {
        &self.grid
    }

    pub fn add(&mut self, tiles: impl IntoIterator<Item = usize>) {
        for t in tiles {
            self.set.insert(t);
        }
    }

    pub fn add_all(&mut self) {
        self.set.fill();
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn contains(&self, tile: usize) -> bool {
        self.set.contains(tile)
    }

    /// Is any waiting tile one `f` says yes to?
    pub fn any(&self, f: impl Fn(usize) -> bool) -> bool {
        self.set.iter().any(f)
    }

    pub fn pending_tiles(&self) -> usize {
        self.set.count()
    }

    /// The waiting tiles.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.set.iter()
    }

    /// Forget the waiting tiles `keep` says no to (they were checked in the
    /// meantime and need no reading).
    pub fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        let drop: Vec<usize> = self.set.iter().filter(|&i| !keep(i)).collect();
        drop.into_iter().for_each(|i| self.set.remove(i));
    }

    /// Put a batch back (its send failed).
    pub fn restore(&mut self, batch: &Batch) {
        self.add(batch.tiles.iter().copied());
    }

    /// Take the next area to read back, at most `max_pixels` large.
    pub fn take_batch(&mut self, max_pixels: i64) -> Option<Batch> {
        self.take_batch_where(max_pixels, |_| true)
    }

    /// Like [`DirtyAccumulator::take_batch`], leaving tiles `ready` says no
    /// to where they are (they are taken by a later call).
    pub fn take_batch_where(
        &mut self,
        max_pixels: i64,
        ready: impl Fn(usize) -> bool,
    ) -> Option<Batch> {
        if self.set.is_empty() {
            return None;
        }
        let mut held = Vec::new();
        for i in 0..self.grid.len() {
            if self.set.contains(i) && !ready(i) {
                held.push(i);
            }
        }
        if held.is_empty() {
            return self.take_ready(max_pixels);
        }
        held.iter().for_each(|&i| self.set.remove(i));
        let batch = self.take_ready(max_pixels);
        held.iter().for_each(|&i| self.set.insert(i));
        batch
    }

    fn take_ready(&mut self, max_pixels: i64) -> Option<Batch> {
        let rects = merge_tiles(&self.grid, &self.set);
        let first = *rects.first()?;
        let max_pixels = max_pixels.max(1);
        let tile = self.grid.tile as i32;
        let mut selected = Vec::new();
        let mut area;
        if first.area() > max_pixels {
            // Too big on its own: take a band of whole tile rows (and, for
            // absurdly wide frames, whole tile columns).
            let rows = ((max_pixels / first.w.max(1) as i64) / tile as i64).max(1) as i32;
            let band_h = (rows * tile).min(first.h);
            let cols = ((max_pixels / band_h.max(1) as i64) / tile as i64).max(1) as i32;
            let band_w = (cols * tile).min(first.w);
            area = Rect::new(first.x, first.y, band_w, band_h);
            selected.push(area);
        } else {
            area = first;
            selected.push(first);
            for r in &rects[1..] {
                let u = area.union(r);
                if u.area() <= max_pixels {
                    area = u;
                    selected.push(*r);
                }
            }
        }
        let grown = Rect::from_ltrb(
            area.x - CONTEXT_X,
            area.y - CONTEXT_Y,
            area.right() + CONTEXT_X,
            area.bottom() + CONTEXT_Y,
        )
        .intersect(&self.grid.bounds());
        if grown.area() <= max_pixels {
            area = grown;
        }
        let mut tiles = Vec::new();
        for r in &selected {
            let range = self.grid.touching(r);
            for row in range.r0..range.r1 {
                for col in range.c0..range.c1 {
                    let i = self.grid.index(col, row);
                    if self.set.contains(i) {
                        self.set.remove(i);
                        tiles.push(i);
                    }
                }
            }
        }
        Some(Batch {
            area,
            dirty: selected,
            tiles,
            paced: Vec::new(),
            kind: AnalysisKind::Changed,
        })
    }
}

/// Areas sensing asked to have read again whole, from a newer frame: a QR
/// code it saw only part of (`Pipeline::read_again`). Source-local pixels.
/// They are read after changed content and before a refresh band, one per
/// readback, whether or not their tiles are checked already: the point is
/// to see them whole once. Losing one costs nothing but that look.
#[derive(Debug, Clone, Default)]
pub struct ReadAgain {
    areas: std::collections::VecDeque<Rect>,
}

impl ReadAgain {
    /// Most areas waiting; the oldest go first when more arrive.
    pub const MAX: usize = 8;

    /// Queue an area (clipped to `bounds`). One inside an area already
    /// waiting adds nothing; areas inside the new one are dropped.
    pub fn push(&mut self, area: Rect, bounds: Rect) {
        let area = area.intersect(&bounds);
        if area.is_empty() || self.areas.iter().any(|a| a.contains(&area)) {
            return;
        }
        self.areas.retain(|a| !area.contains(a));
        self.areas.push_back(area);
        while self.areas.len() > Self::MAX {
            self.areas.pop_front();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    pub fn clear(&mut self) {
        self.areas.clear();
    }

    /// The next area as a batch: itself as what is read, with context
    /// around it when that fits under `max_pixels`. An area bigger than
    /// that is read in bands, the rest waiting its turn.
    pub fn take(&mut self, bounds: Rect, max_pixels: i64) -> Option<Batch> {
        let mut core = self.areas.pop_front()?.intersect(&bounds);
        if core.is_empty() {
            return self.take(bounds, max_pixels);
        }
        if core.area() > max_pixels {
            let rows = (max_pixels / core.w.max(1) as i64).max(1) as i32;
            let rest = Rect::new(core.x, core.y + rows, core.w, core.h - rows);
            core.h = rows;
            if !rest.is_empty() {
                self.areas.push_front(rest);
            }
        }
        let grown = Rect::from_ltrb(
            core.x - CONTEXT_X,
            core.y - CONTEXT_Y,
            core.right() + CONTEXT_X,
            core.bottom() + CONTEXT_Y,
        )
        .intersect(&bounds);
        let area = if grown.area() <= max_pixels {
            grown
        } else {
            core
        };
        Some(Batch {
            area,
            dirty: vec![core],
            tiles: Vec::new(),
            paced: Vec::new(),
            kind: AnalysisKind::Recheck,
        })
    }

    /// A batch taken from here that couldn't be sent: its area waits again.
    pub fn restore(&mut self, batch: &Batch) {
        if batch.tiles.is_empty()
            && batch.kind == AnalysisKind::Recheck
            && let Some(core) = batch.dirty.first()
        {
            self.areas.push_front(*core);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_again_reads_whole_areas_once() {
        let bounds = Rect::new(0, 0, 1920, 1080);
        let mut r = ReadAgain::default();
        assert!(r.take(bounds, MAX_ANALYSIS_PIXELS).is_none());
        r.push(Rect::new(100, 100, 400, 400), bounds);
        // Inside one waiting: nothing new. Outside the screen: clipped.
        r.push(Rect::new(150, 150, 100, 100), bounds);
        r.push(Rect::new(1800, 1000, 400, 400), bounds);
        let b = r.take(bounds, MAX_ANALYSIS_PIXELS).expect("batch");
        assert_eq!(b.dirty, vec![Rect::new(100, 100, 400, 400)]);
        let grown = Rect::from_ltrb(
            100 - CONTEXT_X,
            100 - CONTEXT_Y,
            500 + CONTEXT_X,
            500 + CONTEXT_Y,
        );
        assert_eq!(b.area, grown.intersect(&bounds));
        assert!(b.tiles.is_empty());
        assert_eq!(b.kind, AnalysisKind::Recheck);
        // A failed send puts it back first.
        r.restore(&b);
        assert_eq!(
            r.take(bounds, MAX_ANALYSIS_PIXELS).map(|b| b.dirty),
            Some(vec![Rect::new(100, 100, 400, 400)])
        );
        let b = r.take(bounds, MAX_ANALYSIS_PIXELS).expect("batch");
        assert_eq!(b.dirty, vec![Rect::new(1800, 1000, 120, 80)]);
        assert!(r.is_empty());
        // A bigger area swallows the ones inside it; the queue is bounded.
        r.push(Rect::new(10, 10, 10, 10), bounds);
        r.push(Rect::new(0, 0, 100, 100), bounds);
        assert_eq!(
            r.take(bounds, MAX_ANALYSIS_PIXELS).map(|b| b.dirty),
            Some(vec![Rect::new(0, 0, 100, 100)])
        );
        for i in 0..20 {
            r.push(Rect::new(i * 90, 0, 80, 80), bounds);
        }
        let mut n = 0;
        while r.take(bounds, MAX_ANALYSIS_PIXELS).is_some() {
            n += 1;
        }
        assert_eq!(n, ReadAgain::MAX);
        // Too big for one readback: read in bands, nothing lost.
        r.push(bounds, bounds);
        let first = r.take(bounds, 1_000_000).expect("band");
        assert!(first.area.area() <= 1_000_000);
        let mut rows = first.dirty[0].h;
        while let Some(b) = r.take(bounds, 1_000_000) {
            rows += b.dirty[0].h;
        }
        assert_eq!(rows, 1080);
        // Refresh bands and changed-tile batches aren't put back here.
        r.restore(&Batch {
            area: bounds,
            dirty: vec![bounds],
            tiles: Vec::new(),
            paced: Vec::new(),
            kind: AnalysisKind::Refresh,
        });
        assert!(r.is_empty());
    }

    #[test]
    fn accumulates_until_taken() {
        let g = TileGrid::new(640, 480, 64);
        let mut acc = DirtyAccumulator::new(g);
        assert!(acc.take_batch(MAX_ANALYSIS_PIXELS).is_none());
        acc.add([0, 1]);
        acc.add([1, g.index(5, 5)]);
        let b = acc.take_batch(MAX_ANALYSIS_PIXELS).unwrap();
        assert_eq!(
            b.dirty,
            vec![Rect::new(0, 0, 128, 64), Rect::new(320, 320, 64, 64)]
        );
        // The dirty rects plus context around them, inside the frame.
        assert_eq!(b.area, Rect::new(0, 0, 384 + CONTEXT_X, 384 + CONTEXT_Y));
        assert!(acc.is_empty());
        // Context never pushes a batch over the cap.
        acc.add([g.index(9, 7)]);
        let b = acc.take_batch(64 * 64).unwrap();
        assert_eq!(b.area, Rect::new(576, 448, 64, 32));
    }

    #[test]
    fn tiles_that_are_not_ready_stay_behind() {
        let g = TileGrid::new(640, 480, 64);
        let mut acc = DirtyAccumulator::new(g);
        let (a, b, c) = (g.index(1, 1), g.index(2, 1), g.index(8, 6));
        acc.add([a, b, c]);
        // `b` is held: its neighbour and the far tile go without it.
        let batch = acc
            .take_batch_where(MAX_ANALYSIS_PIXELS, |i| i != b)
            .unwrap();
        assert_eq!(batch.tiles, vec![a, c]);
        assert_eq!(
            batch.dirty,
            vec![Rect::new(64, 64, 64, 64), Rect::new(512, 384, 64, 64)]
        );
        assert!(acc.contains(b) && !acc.contains(a) && !acc.contains(c));
        // Nothing ready: nothing taken, nothing lost.
        assert!(
            acc.take_batch_where(MAX_ANALYSIS_PIXELS, |_| false)
                .is_none()
        );
        assert_eq!(acc.pending_tiles(), 1);
        let batch = acc.take_batch(MAX_ANALYSIS_PIXELS).unwrap();
        assert_eq!(batch.tiles, vec![b]);
        assert!(acc.is_empty());
    }

    #[test]
    fn tiles_checked_while_they_waited_are_forgotten() {
        let g = TileGrid::new(640, 480, 64);
        let mut acc = DirtyAccumulator::new(g);
        acc.add([3, 4, 12]);
        acc.retain(|i| i != 4);
        assert_eq!(acc.pending_tiles(), 2);
        assert!(acc.contains(3) && !acc.contains(4) && acc.contains(12));
        let b = acc.take_batch(MAX_ANALYSIS_PIXELS).unwrap();
        assert_eq!(b.tiles, vec![3, 12]);
        acc.add([7]);
        acc.retain(|_| false);
        assert!(acc.is_empty() && acc.take_batch(MAX_ANALYSIS_PIXELS).is_none());
    }

    #[test]
    fn restore_after_failed_send() {
        let g = TileGrid::new(640, 480, 64);
        let mut acc = DirtyAccumulator::new(g);
        acc.add([3]);
        let b = acc.take_batch(MAX_ANALYSIS_PIXELS).unwrap();
        assert!(acc.is_empty());
        acc.restore(&b);
        assert_eq!(acc.pending_tiles(), 1);
    }

    #[test]
    fn cap_splits_large_changes_across_sends() {
        let g = TileGrid::new(3840, 2160, 64);
        let mut acc = DirtyAccumulator::new(g);
        acc.reset(g); // everything dirty
        let mut total = 0usize;
        let mut sends = 0;
        while let Some(b) = acc.take_batch(MAX_ANALYSIS_PIXELS) {
            assert!(b.area.area() <= MAX_ANALYSIS_PIXELS, "{:?}", b.area);
            for d in &b.dirty {
                assert!(b.area.contains(d));
            }
            total += b.tiles.len();
            sends += 1;
            assert!(sends < 100);
        }
        assert_eq!(total, g.len());
        assert!(sends >= 2);
    }

    #[test]
    fn far_apart_rects_that_exceed_cap_wait_for_next_send() {
        let g = TileGrid::new(3840, 2160, 64);
        let mut acc = DirtyAccumulator::new(g);
        acc.add([g.index(0, 0), g.index(59, 33)]);
        // Cap smaller than the bounding box of both tiles.
        let b = acc.take_batch(64 * 64 * 4).unwrap();
        assert_eq!(b.dirty, vec![Rect::new(0, 0, 64, 64)]);
        let b = acc.take_batch(64 * 64 * 4).unwrap();
        assert_eq!(b.dirty, vec![Rect::new(3776, 2112, 64, 48)]);
        assert!(acc.take_batch(64 * 64 * 4).is_none());
    }
}
