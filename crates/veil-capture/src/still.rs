//! Fresh still detail: something new that comes to rest on a moving picture.
//!
//! A moving picture (a video, a game) changes nearly every pixel of its
//! tiles every frame. By its changed pixels alone, a line of chat, a
//! killfeed entry or a subtitle drawn straight onto it looks like more of
//! the picture ([`crate::sweep::Sweep::is_picture`]), so it would be read
//! only at the picture's pace. What sets it apart is that it holds still
//! while the picture moves.
//!
//! The diff shader keeps, for every pixel, how many comparisons in a row it
//! has stayed within [`STILL_TOLERANCE`] of the frame before (at most
//! [`STILL_MAX`]). Per tile it counts the pixels that reach
//! [`STILL_FRAMES`] in this comparison, exactly then, and sit on an edge:
//! their luma differs from the pixel to their right, or the one below them,
//! by at least [`EDGE_CONTRAST`] (counted apart: steps across and steps
//! down). A tile with at least [`FRESH_MIN`] of each has *fresh still
//! detail*. Text strokes and the outline of something drawn over the
//! picture have edges both ways; a flat area, a slow gradient or noise has
//! none, and a flat shape sliding over the picture (whose inside holds still
//! while it covers it) only along the side it slides along. Fresh still
//! detail is something new that came to rest, and the sweep reads it at once
//! instead of at the picture's pace, and a few times more while it stays
//! ([`crate::sweep::Sweep::fresh_detail`]). Each pixel counts once per stay,
//! so text that stays costs nothing after that; text that is replaced in
//! place (a new chat line where an old one was) comes to rest again and is
//! read again.
//!
//! [`StillMap`] is the CPU reference of the shader (`win/shaders.rs`,
//! `TILE_DIFF`); the GPU test checks that the two agree.

use veil_core::frame::CpuImage;

use crate::tiles::TileGrid;

/// Comparisons in a row a pixel must hold still to count as at rest: about
/// 67 ms at 60 fps.
pub const STILL_FRAMES: u8 = 4;
/// The most a held-still pixel may change in any channel (0-255): rounding
/// and dithering, nothing more. Overlays a game or a browser draws hold
/// exactly still; a subtitle burned into a video mostly does between the
/// video's key frames, and noise that moves it by more only starts its
/// stay over (it's read once more when it settles). More tolerance than
/// this lets the slow parts of a moving picture next to text pass as
/// still, and text that stays would be read again and again.
pub const STILL_TOLERANCE: u8 = 1;
/// The least luma step (0-255) to the next pixel right or down that makes a
/// pixel detail.
pub const EDGE_CONTRAST: u32 = 48;
/// The fewest pixels of detail, with a step across and (counted apart) with
/// a step down, that must come to rest in one comparison for a tile to
/// have fresh still detail. A line of text through a tile brings dozens to
/// hundreds of each. Anti-aliased edges and see-through panels over a
/// moving picture move less than the picture does, so where it moves
/// slowly a few of their pixels pass as still now and then: in the perf
/// benchmark's video, a line of text drawn onto it gave 209 such tiles
/// with at least 4 of each, 6 with at least 16.
pub const FRESH_MIN: u32 = 16;
/// Per tile, the counts of both kinds share one word: steps across in the
/// low half, steps down in the high half (at most 4096 each).
const DOWN_SHIFT: u32 = 16;
/// Where a pixel's count of still comparisons stops (4 bits on the GPU).
pub const STILL_MAX: u8 = 15;

/// Luma of a BGRA8 pixel, 0-255 (the shader's integer formula).
pub fn luma(bgra: [u8; 4]) -> u32 {
    (77 * bgra[2] as u32 + 150 * bgra[1] as u32 + 29 * bgra[0] as u32) >> 8
}

/// Has this pixel held still from `prev` to `cur`?
pub fn holds_still(cur: [u8; 4], prev: [u8; 4]) -> bool {
    (0..3).all(|c| cur[c].abs_diff(prev[c]) <= STILL_TOLERANCE)
}

/// Per pixel, how many comparisons in a row it has held still: the CPU
/// reference of the diff shader's state.
#[derive(Debug, Clone)]
pub struct StillMap {
    width: u32,
    height: u32,
    runs: Vec<u8>,
}

impl StillMap {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            runs: vec![0; width as usize * height as usize],
        }
    }

    /// One comparison of `cur` with `prev` (both the map's size). Returns,
    /// per tile of `grid`, the pixels of detail that came to rest in it,
    /// as the shader packs them ([`fresh_tiles`] reads them).
    pub fn step(&mut self, cur: &CpuImage, prev: &CpuImage, grid: &TileGrid) -> Vec<u32> {
        let mut fresh = vec![0u32; grid.len()];
        let (w, h) = (self.width, self.height);
        let at = |x: u32, y: u32| luma(cur.pixel(x.min(w - 1), y.min(h - 1)));
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let (c, p) = (cur.pixel(x, y), prev.pixel(x, y));
                let run = if holds_still(c, p) {
                    (self.runs[i] + 1).min(STILL_MAX)
                } else {
                    0
                };
                self.runs[i] = run;
                if run != STILL_FRAMES {
                    continue;
                }
                let l = at(x, y);
                let across = (l.abs_diff(at(x + 1, y)) >= EDGE_CONTRAST) as u32;
                let down = (l.abs_diff(at(x, y + 1)) >= EDGE_CONTRAST) as u32;
                let tile = grid.index(x / grid.tile, y / grid.tile);
                fresh[tile] += across | (down << DOWN_SHIFT);
            }
        }
        fresh
    }
}

/// The tiles with fresh still detail, from the per-tile counts.
pub fn fresh_tiles(counts: &[u32]) -> Vec<usize> {
    counts
        .iter()
        .enumerate()
        .filter(|&(_, &n)| (n & 0xFFFF) >= FRESH_MIN && (n >> DOWN_SHIFT) >= FRESH_MIN)
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A smooth picture that moves every frame: every pixel changes by more
    /// than the tolerance, and no two neighbours differ by an edge.
    pub(crate) fn moving(w: u32, h: u32, frame: u32) -> CpuImage {
        let mut img = CpuImage::filled(w, h, [0, 0, 0, 255]);
        for y in 0..h {
            for x in 0..w {
                let v = ((x + y + frame * 9) % 200) as u8 + 20;
                img.set_pixel(x, y, [v, v / 2 + 40, 255 - v, 255]);
            }
        }
        img
    }

    /// White strokes with a dark outline, like a line of game chat.
    pub(crate) fn draw_text(img: &mut CpuImage, x0: u32, y0: u32, w: u32) {
        for y in y0..y0 + 12 {
            for x in x0..x0 + w {
                let stroke = (x - x0) % 6 < 2 && (y - y0) % 12 < 10;
                let outline = (x - x0) % 6 == 2;
                if stroke {
                    img.set_pixel(x, y, [255, 255, 255, 255]);
                } else if outline {
                    img.set_pixel(x, y, [10, 10, 10, 255]);
                }
            }
        }
    }

    fn run(frames: &[CpuImage], grid: &TileGrid) -> Vec<Vec<u32>> {
        let mut map = StillMap::new(grid.width, grid.height);
        frames
            .windows(2)
            .map(|f| map.step(&f[1], &f[0], grid))
            .collect()
    }

    #[test]
    fn text_that_comes_to_rest_on_a_moving_picture_is_fresh_once() {
        let (w, h) = (192, 128);
        let grid = TileGrid::new(w, h, 64);
        let frames: Vec<CpuImage> = (0..10)
            .map(|f| {
                let mut img = moving(w, h, f);
                if f >= 2 {
                    draw_text(&mut img, 70, 20, 40);
                }
                img
            })
            .collect();
        let fresh = run(&frames, &grid);
        // The text shows from frame 2: it has held still for four
        // comparisons at frame 6 (comparison index 5), and only then.
        let text_tile = grid.index(1, 0);
        for (k, counts) in fresh.iter().enumerate() {
            let tiles = fresh_tiles(counts);
            if k == 5 {
                assert_eq!(tiles, vec![text_tile], "comparison {k}");
            } else {
                assert!(tiles.is_empty(), "comparison {k}: {tiles:?}");
            }
        }
    }

    #[test]
    fn only_detail_that_comes_to_rest_is_fresh() {
        let (w, h) = (128, 128);
        let grid = TileGrid::new(w, h, 64);
        let moving_frames: Vec<CpuImage> = (0..12).map(|f| moving(w, h, f)).collect();
        assert!(
            run(&moving_frames, &grid)
                .iter()
                .all(|c| fresh_tiles(c).is_empty())
        );
        // A flat box that comes to rest on a moving picture: its inside
        // isn't detail, its outline is, so it's fresh once.
        let flat: Vec<CpuImage> = (0..12)
            .map(|f| {
                let mut img = moving(w, h, f);
                for y in 10..50 {
                    for x in 10..50 {
                        img.set_pixel(x, y, [30, 30, 30, 255]);
                    }
                }
                img
            })
            .collect();
        let counts = run(&flat, &grid);
        let tiles: Vec<usize> = counts.iter().flat_map(|c| fresh_tiles(c)).collect();
        assert_eq!(tiles, vec![0]);
        // A screen where nothing moves comes to rest once, as a whole.
        let still: Vec<CpuImage> = (0..12)
            .map(|_| {
                let mut img = moving(w, h, 0);
                draw_text(&mut img, 4, 4, 100);
                img
            })
            .collect();
        let counts = run(&still, &grid);
        assert!(counts[..3].iter().all(|c| fresh_tiles(c).is_empty()));
        assert!(!fresh_tiles(&counts[3]).is_empty());
        assert!(counts[4..].iter().all(|c| fresh_tiles(c).is_empty()));
    }

    #[test]
    fn a_flat_shape_sliding_over_a_moving_picture_is_never_fresh() {
        // Its inside holds still while it covers the picture, so its lower
        // edge keeps coming to rest, ten pixels a comparison: but only with
        // steps down, never across.
        let (w, h) = (256, 64);
        let grid = TileGrid::new(w, h, 64);
        let frames: Vec<CpuImage> = (0..14)
            .map(|f| {
                let mut img = moving(w, h, f);
                for y in 20..40 {
                    for x in 4 + f * 10..64 + f * 10 {
                        img.set_pixel(x, y, [10, 10, 10, 255]);
                    }
                }
                img
            })
            .collect();
        let counts = run(&frames, &grid);
        assert!(counts.iter().any(|c| c.iter().any(|&n| n >> 16 >= 10)));
        assert!(counts.iter().all(|c| fresh_tiles(c).is_empty()));
    }

    #[test]
    fn small_changes_hold_still_and_text_replaced_in_place_is_fresh_again() {
        assert!(holds_still([100, 100, 100, 255], [101, 99, 100, 255]));
        assert!(!holds_still([100, 100, 100, 255], [102, 100, 100, 255]));
        let (w, h) = (128, 64);
        let grid = TileGrid::new(w, h, 64);
        let frames: Vec<CpuImage> = (0..16)
            .map(|f| {
                let mut img = moving(w, h, f);
                // One line, then another one in the same place.
                let x = if f < 8 { 10 } else { 13 };
                draw_text(&mut img, x, 20, 36);
                img
            })
            .collect();
        let counts = run(&frames, &grid);
        let fresh: Vec<usize> = counts
            .iter()
            .enumerate()
            .filter(|(_, c)| !fresh_tiles(c).is_empty())
            .map(|(k, _)| k)
            .collect();
        assert_eq!(fresh, vec![3, 11]);
    }
}
