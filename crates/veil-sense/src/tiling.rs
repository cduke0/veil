//! Splitting OCR regions into engine-sized tiles, mapping tile results back
//! and removing duplicates from tile overlaps.
//!
//! Windows OCR refuses images larger than `OcrEngine::MaxImageDimension`
//! (2600 px on current builds) on either side, and one call uses one core.
//! Big regions are cut into overlapping tiles: wide overlaps across columns
//! (a long token must fit whole in at least one tile), small overlaps between
//! row bands (a line of text is short). Each tile owns a "core" (between the
//! midpoints of its overlaps) and only keeps words centred in it, so every
//! word is reported once.

use veil_core::Rect;

use crate::geom;

/// Minimum horizontal overlap between tile columns (longest token we expect
/// to read in one piece, in scaled pixels).
pub const COLUMN_OVERLAP: u32 = 512;
/// Minimum vertical overlap between tile rows (a few lines of text).
pub const ROW_OVERLAP: u32 = 96;
/// Regions above this many (scaled) pixels are split into row bands so
/// several workers can read them in parallel.
pub const PARALLEL_SPLIT_PX: u64 = 1_200_000;
/// Target pixels per tile when splitting for parallelism.
pub const TARGET_TILE_PX: u64 = 800_000;
/// Words closer than this to an interior tile edge are treated as cut off.
pub const EDGE_MARGIN: f32 = 2.0;

/// One tile of a region, in scaled region-local pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// The part of the region this tile is responsible for.
    pub core: Rect,
    /// Which tile edges are interior (another tile continues past them):
    /// left, top, right, bottom.
    pub interior: [bool; 4],
}

/// One span along an axis: start, length, core start, core end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: u32,
    len: u32,
    core_start: u32,
    core_end: u32,
}

/// Split `len` into `n` spans of equal length (<= `max`) that together cover
/// it, with overlaps of at least `overlap` shared evenly.
fn spans_n(len: u32, n: u32, overlap: u32, max: u32) -> Vec<Span> {
    let n = n.max(1);
    if n == 1 || len == 0 {
        return vec![Span {
            start: 0,
            len,
            core_start: 0,
            core_end: len,
        }];
    }
    // Each span: (len + (n-1)*overlap) / n, rounded up, plus one pixel so
    // integer start positions never shave the overlap.
    let size = ((len + (n - 1) * overlap).div_ceil(n) + 1)
        .min(len)
        .min(max);
    let step_total = len - size;
    let starts: Vec<u32> = (0..n)
        .map(|i| ((step_total as u64 * i as u64) / (n as u64 - 1)) as u32)
        .collect();
    (0..n as usize)
        .map(|i| {
            let start = starts[i];
            let core_start = if i == 0 {
                0
            } else {
                // Midpoint of the overlap with the previous span.
                let prev_end = starts[i - 1] + size;
                (start + prev_end) / 2
            };
            let core_end = if i + 1 == n as usize {
                len
            } else {
                let next_start = starts[i + 1];
                (next_start + start + size) / 2
            };
            Span {
                start,
                len: size,
                core_start,
                core_end,
            }
        })
        .collect()
}

/// How many spans of at most `max` with at least `overlap` cover `len`?
fn spans_needed(len: u32, max: u32, overlap: u32) -> u32 {
    if len <= max {
        return 1;
    }
    let step = max.saturating_sub(overlap).max(1);
    (len - overlap).div_ceil(step)
}

/// Plan tiles for a `width` x `height` (already scaled) region.
/// `max_dim` is the engine limit; `workers` hints how many tiles can run at
/// once (big regions are split into row bands to use them).
pub fn plan_tiles(width: u32, height: u32, max_dim: u32, workers: u32) -> Vec<Tile> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let max_dim = max_dim.max(ROW_OVERLAP * 2 + 64);
    let col_overlap = COLUMN_OVERLAP.min(max_dim / 2);
    let cols = spans_needed(width, max_dim, col_overlap);
    let mut rows = spans_needed(height, max_dim, ROW_OVERLAP);

    let px = width as u64 * height as u64;
    if workers > 1 && px > PARALLEL_SPLIT_PX {
        let wanted = px.div_ceil(TARGET_TILE_PX).min(workers as u64 * 2) as u32;
        let wanted_rows = wanted.div_ceil(cols).max(1);
        // Don't make bands thinner than a few overlaps.
        let max_rows = (height / (ROW_OVERLAP * 3)).max(1);
        rows = rows.max(wanted_rows.min(max_rows));
    }

    let xs = spans_n(width, cols, col_overlap, max_dim);
    let ys = spans_n(height, rows, ROW_OVERLAP, max_dim);
    let mut tiles = Vec::with_capacity(xs.len() * ys.len());
    for (yi, y) in ys.iter().enumerate() {
        for (xi, x) in xs.iter().enumerate() {
            tiles.push(Tile {
                x: x.start,
                y: y.start,
                w: x.len,
                h: y.len,
                core: Rect::from_ltrb(
                    x.core_start as i32,
                    y.core_start as i32,
                    x.core_end as i32,
                    y.core_end as i32,
                ),
                interior: [xi > 0, yi > 0, xi + 1 < xs.len(), yi + 1 < ys.len()],
            });
        }
    }
    tiles
}

/// A word as the engine reported it, in tile pixels (floating point).
#[derive(Clone, PartialEq)]
pub struct TileWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl std::fmt::Debug for TileWord {
    // Never print recognized text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TileWord({}x{} @ {},{})", self.w, self.h, self.x, self.y)
    }
}

/// Keep a tile word? Drops words cut by an interior edge and words whose
/// centre is outside the tile's core.
pub fn keep_word(tile: &Tile, word: &TileWord) -> bool {
    let (l, t, r, b) = (word.x, word.y, word.x + word.w, word.y + word.h);
    let [il, it, ir, ib] = tile.interior;
    if (il && l <= EDGE_MARGIN)
        || (it && t <= EDGE_MARGIN)
        || (ir && r >= tile.w as f32 - EDGE_MARGIN)
        || (ib && b >= tile.h as f32 - EDGE_MARGIN)
    {
        return false;
    }
    let cx = tile.x as f32 + l + word.w / 2.0;
    let cy = tile.y as f32 + t + word.h / 2.0;
    let core = tile.core;
    cx >= core.x as f32
        && cx < core.right() as f32
        && cy >= core.y as f32
        && cy < core.bottom() as f32
}

/// Map a word from tile pixels to desktop pixels. `origin` is the desktop
/// position of the region's top-left, `scale` the upscale factor used.
/// The result is rounded outwards so glyph edges stay inside.
pub fn map_word_rect(tile: &Tile, word: &TileWord, origin: (i32, i32), scale: f32) -> Rect {
    let s = if scale > 0.0 { scale } else { 1.0 };
    let l = (tile.x as f32 + word.x) / s;
    let t = (tile.y as f32 + word.y) / s;
    let r = (tile.x as f32 + word.x + word.w) / s;
    let b = (tile.y as f32 + word.y + word.h) / s;
    Rect::from_ltrb(
        origin.0 + l.floor() as i32,
        origin.1 + t.floor() as i32,
        origin.0 + r.ceil() as i32,
        origin.1 + b.ceil() as i32,
    )
}

/// Remove duplicates that survive the core rule (identical text at almost
/// the same place, e.g. from overlapping regions). Keeps the first.
pub fn dedup_words(words: Vec<(String, Rect)>) -> Vec<(String, Rect)> {
    let mut out: Vec<(String, Rect)> = Vec::with_capacity(words.len());
    for (text, rect) in words {
        let dup = out
            .iter()
            .any(|(t, r)| geom::iou(r, &rect) > 0.5 && t.eq_ignore_ascii_case(&text));
        if !dup {
            out.push((text, rect));
        }
    }
    out
}

/// Most pixels a region may have after upscaling.
const MAX_UPSCALED_PX: f32 = 2_500_000.0;

/// The scale a region of `px` pixels is read at when time is no object.
pub fn best_scale(px: u64) -> f32 {
    choose_scale(px, 0.0, f32::INFINITY)
}

/// Upscale factor for a region of `px` pixels. Small UI text (11-14 px) reads
/// much better at 2x; big regions stay at 1x to keep within the time budget.
/// `ms_per_mpx` is the measured engine cost (milliseconds per megapixel),
/// `budget_ms` what this region may spend.
pub fn choose_scale(px: u64, ms_per_mpx: f32, budget_ms: f32) -> f32 {
    let mpx = px as f32 / 1_000_000.0;
    for scale in [2.0f32, 1.5] {
        let scaled = mpx * scale * scale;
        if scaled * 1_000_000.0 <= MAX_UPSCALED_PX && scaled * ms_per_mpx <= budget_ms {
            return scale;
        }
    }
    1.0
}

/// The upscale factor for `calls` pieces of one region, `px` pixels in all,
/// that share `budget_ms`: what [`choose_scale`] gives one region, with the
/// engine's fixed cost per call (`ms_per_call`) counted for every piece. A
/// piece is read at this or at its own [`best_scale`], whichever is less.
pub fn shared_scale(
    px: u64,
    calls: usize,
    ms_per_mpx: f32,
    ms_per_call: f32,
    budget_ms: f32,
) -> f32 {
    let mpx = px as f32 / 1_000_000.0;
    let fixed = calls as f32 * ms_per_call;
    [2.0f32, 1.5]
        .into_iter()
        .find(|s| fixed + mpx * s * s * ms_per_mpx <= budget_ms)
        .unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_share_the_budget_of_their_region() {
        // One line of text: as before.
        assert_eq!(shared_scale(50_000, 1, 90.0, 5.0, 1000.0), 2.0);
        // Thirty of them still fit at 2x; sixty don't, nor at 1.5x.
        assert_eq!(shared_scale(30 * 50_000, 30, 90.0, 5.0, 1000.0), 2.0);
        assert_eq!(shared_scale(60 * 100_000, 60, 90.0, 5.0, 1000.0), 1.0);
        assert_eq!(shared_scale(36 * 100_000, 36, 90.0, 5.0, 1000.0), 1.5);
        // The calls alone can use the budget up.
        assert_eq!(shared_scale(1_000, 300, 90.0, 5.0, 1000.0), 1.0);
    }

    fn word(text: &str, x: f32, y: f32, w: f32, h: f32) -> TileWord {
        TileWord {
            text: text.into(),
            x,
            y,
            w,
            h,
        }
    }

    #[test]
    fn small_region_is_one_tile() {
        let t = plan_tiles(800, 600, 2600, 3);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].core, Rect::new(0, 0, 800, 600));
        assert_eq!(t[0].interior, [false; 4]);
    }

    #[test]
    fn wide_region_tiles_fit_engine_limit_with_overlap() {
        let (w, h, max) = (7680, 2160, 2600);
        let tiles = plan_tiles(w, h, max, 1);
        assert!(tiles.len() >= 4);
        for t in &tiles {
            assert!(t.w <= max && t.h <= max);
            assert!(t.x + t.w <= w && t.y + t.h <= h);
        }
        // Neighbouring columns overlap by at least COLUMN_OVERLAP.
        let row0: Vec<_> = tiles.iter().filter(|t| t.y == 0).collect();
        for pair in row0.windows(2) {
            let overlap = (pair[0].x + pair[0].w) as i64 - pair[1].x as i64;
            assert!(overlap >= COLUMN_OVERLAP as i64, "overlap {overlap}");
        }
    }

    #[test]
    fn cores_partition_the_region() {
        for (w, h, max, workers) in [
            (3840, 2160, 2600, 1),
            (5120, 1440, 2600, 3),
            (1920, 1080, 2600, 3),
            (2600, 2601, 2600, 2),
        ] {
            let tiles = plan_tiles(w, h, max, workers);
            let cores: Vec<Rect> = tiles.iter().map(|t| t.core).collect();
            let full = Rect::new(0, 0, w as i32, h as i32);
            assert!(geom::covers(&cores, &full), "{w}x{h}");
            assert_eq!(geom::union_area(&cores), full.area(), "{w}x{h}");
            for t in &tiles {
                let tile_rect = Rect::new(t.x as i32, t.y as i32, t.w as i32, t.h as i32);
                assert!(tile_rect.contains(&t.core));
            }
        }
    }

    #[test]
    fn big_regions_split_for_parallel_workers() {
        let tiles = plan_tiles(1920, 1080, 2600, 3);
        assert!(tiles.len() >= 2, "got {}", tiles.len());
        assert!(tiles.iter().all(|t| t.w == 1920));
        let single = plan_tiles(1920, 1080, 2600, 1);
        assert_eq!(single.len(), 1);
    }

    #[test]
    fn overlap_word_kept_exactly_once() {
        let tiles = plan_tiles(4000, 100, 2600, 1);
        assert_eq!(tiles.len(), 2);
        // A word at x=2000..2300 (region coords) is whole in both tiles.
        let (a, b) = (tiles[0], tiles[1]);
        let in_a = word("secret", 2000.0 - a.x as f32, 10.0, 300.0, 20.0);
        let in_b = word("secret", 2000.0 - b.x as f32, 10.0, 300.0, 20.0);
        let kept = [keep_word(&a, &in_a), keep_word(&b, &in_b)];
        assert_eq!(kept.iter().filter(|k| **k).count(), 1, "{kept:?}");
    }

    #[test]
    fn word_cut_by_interior_edge_is_dropped() {
        let tiles = plan_tiles(4000, 100, 2600, 1);
        let a = tiles[0];
        let cut = word("half", a.w as f32 - 50.0, 10.0, 50.0, 20.0);
        assert!(!keep_word(&a, &cut));
        // The region's own outer edge doesn't count as a cut.
        let left = word("edge", 0.0, 10.0, 40.0, 20.0);
        assert!(keep_word(&a, &left));
    }

    #[test]
    fn mapping_back_to_desktop_rounds_outwards() {
        let tiles = plan_tiles(4000, 100, 2600, 1);
        let b = tiles[1];
        let w = word("x", 10.5, 4.2, 20.0, 9.6);
        let r = map_word_rect(&b, &w, (100, -50), 2.0);
        let expect_l = 100 + ((b.x as f32 + 10.5) / 2.0).floor() as i32;
        assert_eq!(r.x, expect_l);
        assert_eq!(r.y, -50 + 2);
        assert_eq!(r.bottom(), -50 + 7);
        let unscaled = map_word_rect(&tiles[0], &word("y", 3.0, 4.0, 5.0, 6.0), (0, 0), 1.0);
        assert_eq!(unscaled, Rect::new(3, 4, 5, 6));
    }

    #[test]
    fn dedup_keeps_distinct_words() {
        let words = vec![
            ("alpha".to_string(), Rect::new(0, 0, 50, 10)),
            ("ALPHA".to_string(), Rect::new(1, 0, 50, 10)),
            ("alpha".to_string(), Rect::new(0, 40, 50, 10)),
            ("beta".to_string(), Rect::new(0, 0, 50, 10)),
        ];
        let out = dedup_words(words);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn scale_choice_respects_size_and_budget() {
        // A dirty strip: upscale 2x.
        assert_eq!(choose_scale(300_000, 60.0, 200.0), 2.0);
        // Full 1440p screen: too big to upscale.
        assert_eq!(choose_scale(2560 * 1440, 60.0, 400.0), 1.0);
        // Medium region with a slow engine: 1.5x.
        assert_eq!(choose_scale(500_000, 150.0, 200.0), 1.5);
        // Very slow engine: no upscaling.
        assert_eq!(choose_scale(300_000, 1000.0, 100.0), 1.0);
    }
}
