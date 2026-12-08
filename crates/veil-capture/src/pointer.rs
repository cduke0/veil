//! Changes that are only the mouse pointer.
//!
//! Capture includes the pointer, so moving the mouse changes the tiles under
//! it on every frame. Nothing about the content changed, yet each of those
//! frames would send a strip the width of the window to OCR: reading the
//! same paragraph again with an arrow drawn over it, dozens of times a
//! second, for as long as the mouse moves.
//!
//! A tile's change counts as pointer-only when the pixels prove it:
//! - the pointer moved (or appeared, vanished, changed shape) between the
//!   recent frames; a pointer at rest explains nothing;
//! - every pixel row and column of the tile whose signature changed lies in
//!   the box the pointer was drawn in during those frames (plus a small
//!   margin), so nothing outside that box changed; and
//! - no more pixels changed in those tiles together than two pointers hold
//!   (one erased where it was, one drawn where it is).
//!
//! Such a tile keeps its checked state and its covers: what was read there
//! still stands, the arrow is not content. It is marked stale instead, so
//! the refresh reads it again once the pointer has gone or come to rest (see
//! `sweep.rs`), which costs next to nothing when the pixels are what they
//! were before.
//!
//! None of this applies inside pending areas (everything in Paranoid; new
//! windows, popups, terminals and code editors in Balanced): content there
//! is covered until it has been checked, so the pointer's tiles are read
//! like any other change (the pipeline filters them out).
//!
//! What this cannot see: a change of at most a pointer's size, right where
//! the pointer is, in a frame where it moves. That waits for the refresh
//! (about a second after things go quiet) instead of being read at once.
//! Anything larger, anywhere else, or with the pointer at rest takes the
//! normal path.

use veil_core::Rect;

use crate::motion::Sigs;
use crate::tiles::TileGrid;

/// Margin around the pointer's box (capture and our reading of the pointer's
/// position are a few milliseconds apart).
pub const POINTER_PAD: i32 = 8;
/// Largest pointer this applies to (accessibility pointers can be far
/// larger; those take the normal path).
pub const MAX_POINTER_SIDE: i32 = 96;
/// Farthest the pointer may have travelled over the frames looked at.
/// Faster movement takes the normal path: the box would be too large to
/// prove anything.
pub const MAX_TRAVEL: i32 = 160;

/// Where the pointer may have been drawn, and how many pixels it can
/// account for per tile. `samples`: the pointer's rect as it was read when
/// each of the last few frames arrived (oldest first, `None` = not shown),
/// ending with the frame being looked at.
pub fn pointer_box(samples: &[Option<Rect>]) -> Option<(Rect, u32)> {
    if samples.len() < 2 || samples.windows(2).all(|w| w[0] == w[1]) {
        // No history, or the pointer didn't move.
        return None;
    }
    let shown = || samples.iter().flatten();
    let hull = shown().copied().reduce(|a, b| a.union(&b))?;
    let side = shown().map(|r| r.w.max(r.h)).max()?;
    let area = shown().map(|r| r.area()).max()?;
    if side <= 0 || side > MAX_POINTER_SIDE {
        return None;
    }
    if hull.w > side + MAX_TRAVEL || hull.h > side + MAX_TRAVEL {
        return None;
    }
    Some((
        hull.inflate(POINTER_PAD),
        (2 * area).clamp(0, u32::MAX as i64) as u32,
    ))
}

/// The tiles of `changed` whose change is only the pointer (see the module
/// docs). `counts[k]` is the number of changed pixels of `changed[k]`;
/// `prev` and `cur` are the signatures of the two frames compared.
pub fn pointer_only(
    grid: &TileGrid,
    prev: &Sigs,
    cur: &Sigs,
    changed: &[usize],
    counts: &[u32],
    samples: &[Option<Rect>],
) -> Vec<usize> {
    let Some((hull, budget)) = pointer_box(samples) else {
        return Vec::new();
    };
    if !prev.fits(grid) || !cur.fits(grid) || counts.len() != changed.len() {
        return Vec::new();
    }
    let t = grid.tile as usize;
    let rows_len = grid.rows as usize * t;
    let cols_len = grid.cols as usize * t;
    let mut out = Vec::new();
    let mut total = 0u64;
    for (&i, &count) in changed.iter().zip(counts) {
        if i >= grid.len() {
            continue;
        }
        let rect = grid.tile_rect(i);
        if !rect.intersects(&hull) {
            continue;
        }
        let (col, row) = grid.col_row(i);
        let (col, row) = (col as usize, row as usize);
        let rows_ok = (rect.y..rect.bottom()).all(|y| {
            let at = col * rows_len + y as usize;
            prev.rows[at] == cur.rows[at] || (hull.y <= y && y < hull.bottom())
        });
        let cols_ok = (rect.x..rect.right()).all(|x| {
            let at = row * cols_len + x as usize;
            prev.cols[at] == cur.cols[at] || (hull.x <= x && x < hull.right())
        });
        if rows_ok && cols_ok {
            out.push(i);
            total += count as u64;
        }
    }
    // More changed in the pointer's box than a pointer can change:
    // something else is going on there.
    if total > budget as u64 {
        return Vec::new();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::frame::CpuImage;

    const W: u32 = 320;
    const H: u32 = 256;

    fn grid() -> TileGrid {
        TileGrid::new(W, H, 64)
    }

    /// A page of "text": dark dashes on light.
    fn page() -> CpuImage {
        let mut img = CpuImage::filled(W, H, [245, 245, 245, 255]);
        for y in (8..H).step_by(16) {
            for x in 0..W {
                if (x / 7 + y / 16) % 3 != 0 {
                    for dy in 0..6 {
                        img.set_pixel(x, y + dy, [30, 30, 30, 255]);
                    }
                }
            }
        }
        img
    }

    fn draw(img: &mut CpuImage, r: Rect, bgra: [u8; 4]) {
        for y in r.y.max(0)..r.bottom().min(H as i32) {
            for x in r.x.max(0)..r.right().min(W as i32) {
                img.set_pixel(x as u32, y as u32, bgra);
            }
        }
    }

    /// An arrow-ish pointer: a filled triangle inside its 32x32 box.
    fn pointer(img: &mut CpuImage, at: Rect) {
        for dy in 0..20 {
            draw(
                img,
                Rect::new(at.x, at.y + dy, (dy / 2 + 1).min(12), 1),
                [0, 0, 0, 255],
            );
        }
    }

    /// Changed tiles and their pixel counts, as the GPU diff reports them.
    fn diff(a: &CpuImage, b: &CpuImage) -> (Vec<usize>, Vec<u32>) {
        let g = grid();
        let mut counts = vec![0u32; g.len()];
        for y in 0..H {
            for x in 0..W {
                if a.pixel(x, y) != b.pixel(x, y) {
                    counts[g.index(x / 64, y / 64)] += 1;
                }
            }
        }
        let changed: Vec<usize> = (0..g.len()).filter(|i| counts[*i] != 0).collect();
        let counts = changed.iter().map(|i| counts[*i]).collect();
        (changed, counts)
    }

    fn only(a: &CpuImage, b: &CpuImage, samples: &[Option<Rect>]) -> (Vec<usize>, Vec<usize>) {
        let g = grid();
        let (changed, counts) = diff(a, b);
        let got = pointer_only(
            &g,
            &Sigs::from_image(a, &g),
            &Sigs::from_image(b, &g),
            &changed,
            &counts,
            samples,
        );
        (changed, got)
    }

    #[test]
    fn a_moving_pointer_explains_the_tiles_it_crosses() {
        let (p0, p1) = (Rect::new(50, 40, 32, 32), Rect::new(70, 52, 32, 32));
        let (mut a, mut b) = (page(), page());
        pointer(&mut a, p0);
        pointer(&mut b, p1);
        let (changed, got) = only(&a, &b, &[Some(p0), Some(p0), Some(p1)]);
        assert!(changed.len() >= 2, "the pointer crossed a tile edge");
        assert_eq!(got, changed);
        // Appearing and vanishing count as moving.
        let plain = page();
        let (changed, got) = only(&plain, &b, &[None, None, Some(p1)]);
        assert_eq!(got, changed);
        let (changed, got) = only(&b, &plain, &[Some(p1), Some(p1), None]);
        assert_eq!(got, changed);
    }

    #[test]
    fn a_pointer_at_rest_explains_nothing() {
        let p = Rect::new(50, 40, 32, 32);
        let (mut a, mut b) = (page(), page());
        pointer(&mut a, p);
        pointer(&mut b, p);
        // Something small changes right under the resting pointer (a typed
        // character next to the caret the pointer sits on).
        draw(&mut b, Rect::new(60, 60, 6, 8), [200, 0, 0, 255]);
        let (changed, got) = only(&a, &b, &[Some(p), Some(p), Some(p)]);
        assert!(!changed.is_empty());
        assert!(got.is_empty());
        assert!(pointer_box(&[Some(p)]).is_none(), "no history");
        assert!(pointer_box(&[None, None, None]).is_none());
    }

    #[test]
    fn anything_outside_the_pointers_box_is_a_real_change() {
        let (p0, p1) = (Rect::new(50, 40, 32, 32), Rect::new(60, 46, 32, 32));
        let (mut a, mut b) = (page(), page());
        pointer(&mut a, p0);
        pointer(&mut b, p1);
        // A word appears in the same tile, away from the pointer.
        draw(&mut b, Rect::new(4, 100, 40, 9), [10, 10, 10, 255]);
        let g = grid();
        let word_tile = g.index(0, 1);
        let (changed, got) = only(&a, &b, &[Some(p0), Some(p0), Some(p1)]);
        assert!(changed.contains(&word_tile));
        assert!(!got.contains(&word_tile));
        // The pointer's own tile (0,0) is still explained.
        assert!(got.contains(&g.index(0, 0)));

        // A line of text revealed through the pointer's rows (hover reveal):
        // its columns reach far outside the box.
        let mut c = page();
        pointer(&mut c, p1);
        draw(&mut c, Rect::new(0, 56, W as i32, 8), [10, 10, 10, 255]);
        let (changed, got) = only(&a, &c, &[Some(p0), Some(p0), Some(p1)]);
        let top_row: Vec<usize> = (0..g.cols as usize).collect();
        assert!(top_row.iter().all(|i| changed.contains(i)));
        assert!(top_row.iter().all(|i| !got.contains(i)), "{got:?}");
    }

    #[test]
    fn large_changes_fast_travel_and_huge_pointers_take_the_normal_path() {
        let (p0, p1) = (Rect::new(50, 40, 32, 32), Rect::new(60, 46, 32, 32));
        // More pixels than two pointers hold, all inside the box.
        let (mut a, mut b) = (page(), page());
        pointer(&mut a, p0);
        draw(&mut b, Rect::new(46, 36, 54, 50), [0, 90, 200, 255]);
        let (changed, got) = only(&a, &b, &[Some(p0), Some(p0), Some(p1)]);
        assert!(!changed.is_empty());
        assert!(got.is_empty());
        // Travel too far to prove anything.
        let far = Rect::new(50 + MAX_TRAVEL + 40, 40, 32, 32);
        assert!(pointer_box(&[Some(p0), Some(far)]).is_none());
        assert!(pointer_box(&[Some(p0), Some(Rect::new(50 + MAX_TRAVEL, 40, 32, 32))]).is_some());
        // An oversized pointer.
        let big = Rect::new(0, 0, MAX_POINTER_SIDE + 1, 64);
        assert!(pointer_box(&[Some(big), Some(big.offset(4, 0))]).is_none());
        // The box and the pixel budget.
        let (hull, budget) = pointer_box(&[Some(p0), Some(p1)]).unwrap();
        assert_eq!(hull, Rect::new(42, 32, 58, 54));
        assert_eq!(budget, 2 * 32 * 32);
    }

    #[test]
    fn mismatched_inputs_explain_nothing() {
        let g = grid();
        let a = page();
        let sigs = Sigs::from_image(&a, &g);
        let moved = [Some(Rect::new(0, 0, 32, 32)), Some(Rect::new(8, 8, 32, 32))];
        assert!(pointer_only(&g, &Sigs::default(), &sigs, &[0], &[10], &moved).is_empty());
        assert!(pointer_only(&g, &sigs, &sigs, &[0, 1], &[10], &moved).is_empty());
        assert!(pointer_only(&g, &sigs, &sigs, &[9999], &[10], &moved).is_empty());
    }
}
