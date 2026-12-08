//! Finding the windows in a region by their edges.
//!
//! When a whole screen is shared, a region to read is a window's changed
//! tiles grown to the window's width. Tiles don't end where windows do, so
//! the region usually holds a little of what lies beside, above and below
//! the window as well: a few columns of the desktop or of another app. To
//! `bands.rs` those columns are content that runs the whole height of the
//! region, with nothing blank about it and no row of one colour from side
//! to side. A region that can't be cut is read whole on every change, and
//! none of it is ever known from before.
//!
//! So the window's own part is taken out of such a region and cut into
//! pieces by itself. What is left around it is read as four strips: the
//! rows above the window and the rows below it from side to side, the
//! columns left of it and the columns right of it from top to bottom. The
//! strips overlap in the corners, so no cut is made that the pixels don't
//! show: a line of text beside or above the window is whole in one of them.
//! A strip is a region like any other, and may hold a window of its own.
//!
//! The window's rectangle comes from the window tracker and may be a moment
//! out of date, so it only says where to look. The window's part is taken
//! out only when the pixels show every edge of it that lies in the region,
//! within a few pixels of where the tracker puts it:
//!
//! - A **wall** (left and right edges): in every row, the window's outermost
//!   column is a clear *step* away from the column next to it or the one
//!   after (a border blended with what is behind it is a column of its own).
//!   A word that reached across would have rows where all of those are its
//!   background: the rows between two lines, and those above and below its
//!   letters. A background that fades from side to side changes by less than
//!   a step from one column to the next.
//! - A **floor** (top and bottom edges): the same along the window's
//!   outermost row, or that row is one colour from side to side. A line of
//!   text standing across it would leave its background, or the strokes of
//!   its letters, the same on both sides in most columns.
//!
//! Several rows or columns next to each other can pass (the border, then the
//! first of the window's own). The innermost one that differs from its
//! outer neighbour in most places is taken, so that the window's part is
//! its own colours only: a border that lets the desktop through stays out.
//! And the window's side of an edge is *calm*: its outermost row or column
//! is the same as the next one in for the most part (a margin, a title bar,
//! a scrollbar's track), which rules out a line through a picture where
//! every pixel is a step from the next.
//!
//! Not looked at: the rows and columns next to the window's corners, which
//! are rounded (`CORNER`, `FLOOR_SIDE`). If an edge can't be shown, the
//! region stays whole and is read as before.
//!
//! Pure pixel comparisons: no text is involved.

use veil_core::Rect;
use veil_core::frame::CpuImage;

/// How far from the tracker's edge a floor or wall is looked for.
pub const NEAR: i32 = 2;
/// Two pixels are a step apart when one of their colour channels differs by
/// at least this much. Fades and dithering change by a level or two.
pub const STEP: u8 = 8;
/// Columns left out at each end of a floor: the window's rounded corners.
pub const FLOOR_SIDE: i32 = 16;
/// Rows left out at each end of a wall: the rounded corners again.
pub const CORNER: i32 = 12;
/// A wall holds over at least this many rows: no letter is that tall.
pub const WALL_ROWS: i32 = 64;
/// The window's part is at least this wide.
pub const MIN_WIDTH: i32 = 4 * FLOOR_SIDE;
/// A strip around a window is looked into for windows of its own this many
/// times over...
pub const MAX_DEPTH: usize = 3;
/// ...until a region is in this many parts.
pub const MAX_PARTS: usize = 24;

type Px = [u8; 4];

fn step(a: Px, b: Px) -> bool {
    a.iter().zip(b).take(3).any(|(a, b)| a.abs_diff(b) >= STEP)
}

/// The pixels of one region of an image.
struct View<'a> {
    img: &'a CpuImage,
    src: Rect,
}

impl View<'_> {
    fn px(&self, x: i32, y: i32) -> Px {
        let at = y as usize * self.img.stride as usize + x as usize * 4;
        let mut p = [0u8; 4];
        p.copy_from_slice(&self.img.data[at..at + 4]);
        p
    }

    /// Is row `y` the window's first (or last) from `x0` to `x1`? The row
    /// next to it on side `out` (-1 above, 1 below) is `a`, the one after
    /// `b`, the next one in `i`. In every column `y` is a step away from
    /// `a` or `b`, or `y` is one colour from side to side; it differs from
    /// `a` in most columns, and is the same as `i` in most.
    fn floor(&self, y: i32, out: i32, x0: i32, x1: i32) -> bool {
        let rows = self.src.y..self.src.bottom();
        let (a, b, i) = (y + out, y + 2 * out, y - out);
        if !rows.contains(&a) || !rows.contains(&i) {
            return false;
        }
        let b = rows.contains(&b).then_some(b);
        let first = self.px(x0, y);
        let (mut edge, mut blank, mut differs, mut calm) = (true, true, 0, 0);
        for x in x0..x1 {
            let (p, q) = (self.px(x, y), self.px(x, a));
            differs += (p != q) as i32;
            calm += (p == self.px(x, i)) as i32;
            edge = edge && (step(p, q) || b.is_some_and(|b| step(p, self.px(x, b))));
            blank = blank && p == first;
            if !edge && !blank {
                return false;
            }
        }
        differs * 2 >= x1 - x0 && calm * 4 >= (x1 - x0) * 3
    }

    /// Is column `x` the window's first (or last) from `y0` to `y1`? The
    /// column next to it on side `out` (-1 left, 1 right) is `a`, the one
    /// after `b`, the next one in `i`. In every row `x` is a step away from
    /// `a` or `b`; it differs from `a` in most rows, and is the same as `i`
    /// in most.
    fn wall(&self, x: i32, out: i32, y0: i32, y1: i32) -> bool {
        let cols = self.src.x..self.src.right();
        let (a, b, i) = (x + out, x + 2 * out, x - out);
        if !cols.contains(&a) || !cols.contains(&i) {
            return false;
        }
        let b = cols.contains(&b).then_some(b);
        let (mut differs, mut calm) = (0, 0);
        for y in y0..y1 {
            let (p, q) = (self.px(x, y), self.px(a, y));
            differs += (p != q) as i32;
            calm += (p == self.px(i, y)) as i32;
            if !(step(p, q) || b.is_some_and(|b| step(p, self.px(b, y)))) {
                return false;
            }
        }
        differs * 2 >= y1 - y0 && calm * 4 >= (y1 - y0) * 3
    }
}

/// The rows or columns within [`NEAR`] of `at`, innermost first (`inward`:
/// 1 when the window lies towards larger numbers, -1 otherwise).
fn near(at: i32, inward: i32) -> impl Iterator<Item = i32> {
    (-NEAR..=NEAR).rev().map(move |d| at + d * inward)
}

/// The part of `src` (image pixels) that is the window the tracker has at
/// `window`, when `src` holds more than that window and the pixels show
/// every edge of the window that lies inside `src`.
pub fn window_part(img: &CpuImage, src: Rect, window: Rect) -> Option<Rect> {
    let inside = Rect::new(0, 0, img.width as i32, img.height as i32);
    let stride = img.stride as usize;
    if src.is_empty()
        || !inside.contains(&src)
        || stride < img.width as usize * 4
        || img.data.len() < stride * img.height as usize
    {
        return None;
    }
    let hint = src.intersect(&window);
    if hint == src || hint.w < MIN_WIDTH || hint.h < WALL_ROWS {
        return None;
    }
    let view = View { img, src };

    // Across first: the window's first and last row, between its corners.
    let x0 = (window.x + FLOOR_SIDE).max(src.x);
    let x1 = (window.right() - FLOOR_SIDE).min(src.right());
    if x1 - x0 < MIN_WIDTH / 2 {
        return None;
    }
    let rows = src.y..src.bottom();
    let top = if hint.y > src.y {
        near(hint.y, 1).find(|y| rows.contains(y) && view.floor(*y, -1, x0, x1))?
    } else {
        src.y
    };
    let bottom = if hint.bottom() < src.bottom() {
        near(hint.bottom() - 1, -1).find(|y| rows.contains(y) && view.floor(*y, 1, x0, x1))? + 1
    } else {
        src.bottom()
    };

    // Then down, over the window's rows between its corners.
    let y0 = (window.y + CORNER + NEAR).max(top);
    let y1 = (window.bottom() - CORNER - NEAR).min(bottom);
    if y1 - y0 < WALL_ROWS {
        return None;
    }
    let cols = src.x..src.right();
    let left = if hint.x > src.x {
        near(hint.x, 1).find(|x| cols.contains(x) && view.wall(*x, -1, y0, y1))?
    } else {
        src.x
    };
    let right = if hint.right() < src.right() {
        near(hint.right() - 1, -1).find(|x| cols.contains(x) && view.wall(*x, 1, y0, y1))? + 1
    } else {
        src.right()
    };
    if right - left < MIN_WIDTH {
        return None;
    }
    Some(Rect::from_ltrb(left, top, right, bottom))
}

/// The first window (the tracker's rectangles, topmost first) whose part of
/// `src` shows by its edges. None when `src` lies inside one window. A
/// window with another one over it in `src` isn't looked for: what shows of
/// it may not be a rectangle.
fn first_window(img: &CpuImage, src: Rect, windows: &[Rect]) -> Option<Rect> {
    let mut above: Vec<Rect> = Vec::new();
    for w in windows {
        let hint = src.intersect(w);
        if hint.is_empty() {
            continue;
        }
        let hidden = above.iter().any(|a| a.intersects(&hint));
        above.push(hint);
        if hidden {
            continue;
        }
        if hint == src {
            // All of it is this window's.
            return None;
        }
        if let Some(part) = window_part(img, src, *w) {
            return Some(part);
        }
    }
    None
}

/// The parts of `src` (image pixels) to cut into pieces one by one, given
/// where the tracker has the windows, topmost first: `src` itself when no
/// window's edges show in it; otherwise the window's part and the strips
/// around it, each cut the same way. Together the parts hold all of `src`;
/// the strips around one window overlap in its corners.
pub fn cut(img: &CpuImage, src: Rect, windows: &[Rect]) -> Vec<Rect> {
    let mut out = Vec::new();
    cut_into(img, src, windows, MAX_DEPTH, &mut out);
    out
}

fn cut_into(img: &CpuImage, src: Rect, windows: &[Rect], depth: usize, out: &mut Vec<Rect>) {
    let part = (depth > 0 && out.len() + 5 <= MAX_PARTS)
        .then(|| first_window(img, src, windows))
        .flatten();
    let Some(part) = part else {
        out.push(src);
        return;
    };
    out.push(part);
    let strips = [
        Rect::from_ltrb(src.x, src.y, src.right(), part.y),
        Rect::from_ltrb(src.x, part.bottom(), src.right(), src.bottom()),
        Rect::from_ltrb(src.x, src.y, part.x, src.bottom()),
        Rect::from_ltrb(part.right(), src.y, src.right(), src.bottom()),
    ];
    for strip in strips {
        if !strip.is_empty() {
            cut_into(img, strip, windows, depth - 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Px = [255, 255, 255, 255];
    const INK: Px = [32, 32, 32, 255];
    const TITLE: Px = [40, 60, 90, 255];

    fn fill(img: &mut CpuImage, r: Rect, colour: Px) {
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                img.set_pixel(x as u32, y as u32, colour);
            }
        }
    }

    /// A desktop that is different in every pixel (a photo), and nowhere
    /// near white or the colour of a title bar.
    fn desktop(w: u32, h: u32) -> CpuImage {
        let mut img = CpuImage::filled(w, h, WHITE);
        for y in 0..h {
            for x in 0..w {
                let v = (x.wrapping_mul(31) ^ y.wrapping_mul(17)).wrapping_mul(2_654_435_761);
                let c = |s: u32| 100 + ((v >> s) as u8) % 100;
                img.set_pixel(x, y, [c(8), c(16), c(24), 255]);
            }
        }
        img
    }

    /// Lines of "text" in `r`: marks that differ row by row, with rows of
    /// background between the lines.
    fn text(img: &mut CpuImage, r: Rect, pitch: i32) {
        for line in 0..r.h / pitch {
            for row in 0..pitch / 2 {
                let y = r.y + line * pitch + row;
                for x in (r.x..r.right() - 9).step_by(11) {
                    if (x + row + line) % 3 != 0 {
                        fill(img, Rect::new(x, y, 7, 1), INK);
                    }
                }
            }
        }
    }

    /// A window at `r` the way the tracker reports one: a border one pixel
    /// wide that lets half of what is behind it through, rounded corners, a
    /// title bar, a white page of text.
    fn window(img: &mut CpuImage, r: Rect) {
        let back = img.clone();
        fill(img, Rect::new(r.x + 1, r.y + 1, r.w - 2, 30), TITLE);
        fill(img, Rect::new(r.x + 1, r.y + 31, r.w - 2, r.h - 32), WHITE);
        text(img, Rect::new(r.x + 24, r.y + 51, r.w - 60, r.h - 72), 20);
        // The border, and the corners: what was behind shows through.
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let edge = x == r.x || y == r.y || x == r.right() - 1 || y == r.bottom() - 1;
                let dx = (x - r.x).min(r.right() - 1 - x);
                let dy = (y - r.y).min(r.bottom() - 1 - y);
                let behind = back.pixel(x as u32, y as u32);
                if dx + dy < 6 {
                    img.set_pixel(x as u32, y as u32, behind);
                } else if edge {
                    let half = |c: u8| c / 2 + 60;
                    let p = [half(behind[0]), half(behind[1]), half(behind[2]), 255];
                    img.set_pixel(x as u32, y as u32, p);
                }
            }
        }
    }

    #[test]
    fn a_window_in_a_region_is_found_by_its_edges() {
        let mut img = desktop(700, 500);
        let win = Rect::new(67, 40, 500, 400);
        window(&mut img, win);
        let src = Rect::new(64, 0, 576, 480);
        // Its part ends where its own colours do: inside the border.
        let part = Rect::new(68, 41, 498, 398);
        assert_eq!(window_part(&img, src, win), Some(part));
        // Around it: the rows above and below from side to side, the
        // columns beside it from top to bottom.
        assert_eq!(
            cut(&img, src, &[win]),
            vec![
                part,
                Rect::from_ltrb(64, 0, 640, 41),
                Rect::from_ltrb(64, 439, 640, 480),
                Rect::from_ltrb(64, 0, 68, 480),
                Rect::from_ltrb(566, 0, 640, 480),
            ]
        );
        // No window, or one the region lies inside of: the region itself.
        assert_eq!(cut(&img, src, &[]), vec![src]);
        assert_eq!(cut(&img, src, &[src.inflate(8)]), vec![src]);
    }

    /// Every pixel of `src` is in a part, and whatever lies beside or above
    /// a window in one piece is in one part whole.
    #[test]
    fn the_parts_hold_everything_and_cut_nothing_in_two() {
        let mut img = desktop(700, 500);
        let win = Rect::new(67, 40, 500, 400);
        window(&mut img, win);
        let src = Rect::new(0, 0, 700, 500);
        let parts = cut(&img, src, &[win]);
        for y in (0..500).step_by(7) {
            for x in (0..700).step_by(7) {
                assert!(parts.iter().any(|p| p.contains_point(x, y)), "{x} {y}");
            }
        }
        // A line of text on the desktop: left of the window, above it, and
        // running from above it to beside it (its end hidden by the window).
        for line in [
            Rect::new(4, 200, 60, 14),
            Rect::new(100, 10, 400, 14),
            Rect::new(4, 30, 60, 14),
            Rect::new(580, 430, 110, 14),
        ] {
            assert!(parts.iter().any(|p| p.contains(&line)), "{line:?}");
        }
    }

    #[test]
    fn only_the_edges_inside_the_region_are_needed() {
        let mut img = desktop(700, 500);
        let win = Rect::new(67, 40, 500, 400);
        window(&mut img, win);
        // The window's lower left part, and what is left of and below it.
        let src = Rect::new(0, 192, 320, 308);
        assert_eq!(
            window_part(&img, src, win),
            Some(Rect::from_ltrb(68, 192, 320, 439))
        );
        // A region inside the window has nothing else in it.
        let src = Rect::new(128, 128, 256, 192);
        assert_eq!(window_part(&img, src, win), None);
        assert_eq!(cut(&img, src, &[win]), vec![src]);
        // A region that starts on the window's first row: its corners are
        // still left out of the walls.
        let src = Rect::new(0, 40, 640, 300);
        assert_eq!(
            window_part(&img, src, win),
            Some(Rect::from_ltrb(68, 40, 566, 340))
        );
    }

    #[test]
    fn the_tracker_only_says_where_to_look() {
        let mut img = desktop(700, 500);
        let win = Rect::new(67, 40, 500, 400);
        window(&mut img, win);
        let src = Rect::new(0, 0, 700, 500);
        let part = window_part(&img, src, win);
        assert!(part.is_some());
        // A pixel out, the same edges are found.
        assert_eq!(window_part(&img, src, win.offset(1, -1)), part);
        assert_eq!(window_part(&img, src, win.offset(-1, 1)), part);
        // Further out there is no edge to find: the region stays whole.
        assert_eq!(window_part(&img, src, win.offset(6, 0)), None);
        assert_eq!(window_part(&img, src, win.offset(0, -6)), None);
        // The window gone and the tracker a moment behind: nothing, though
        // every pixel of this desktop is a step from the next.
        let img = desktop(700, 500);
        assert_eq!(window_part(&img, src, win), None);
    }

    #[test]
    fn text_is_not_an_edge() {
        // A page of text over all of the image; the tracker (out of date)
        // has a window in the middle of it. Wherever its edges fall, the
        // rows between the lines are background on both sides.
        let mut img = CpuImage::filled(700, 500, WHITE);
        text(&mut img, Rect::new(10, 10, 680, 480), 20);
        let src = Rect::new(0, 0, 700, 500);
        for dx in 0..24 {
            for dy in 0..24 {
                let win = Rect::new(120 + dx, 90 + dy, 400, 300);
                assert_eq!(window_part(&img, src, win), None, "{dx} {dy}");
            }
        }
        // Letters as tall as the window: a stem has background beside it
        // above and below.
        let mut img = CpuImage::filled(700, 500, WHITE);
        fill(&mut img, Rect::new(200, 60, 30, 380), INK);
        fill(&mut img, Rect::new(520, 60, 30, 380), INK);
        assert_eq!(window_part(&img, src, Rect::new(230, 40, 290, 420)), None);
        // A background that fades from side to side, in bands a few pixels
        // wide: no band is a step from the next.
        let mut img = CpuImage::filled(700, 500, WHITE);
        for x in 0..700 {
            let v = 60 + (x / 4) as u8;
            fill(&mut img, Rect::new(x, 0, 1, 500), [v, v, v, 255]);
        }
        text(&mut img, Rect::new(10, 10, 680, 480), 20);
        for dx in 0..8 {
            let win = Rect::new(120 + dx, 0, 400, 500);
            assert_eq!(window_part(&img, src, win), None, "{dx}");
        }
    }

    #[test]
    fn what_fills_a_window_to_its_edge_still_ends_there() {
        // No border, no padding: text down to the last row of the window,
        // on a desktop of one colour. The last row is no row of one colour,
        // but every column of it is a step from what is below.
        let mut img = CpuImage::filled(700, 500, [150, 110, 70, 255]);
        let win = Rect::new(100, 50, 400, 300);
        fill(&mut img, win, WHITE);
        text(&mut img, Rect::new(124, 60, 340, 280), 20);
        for x in (130..470).step_by(5) {
            img.set_pixel(x, 349, INK);
        }
        let src = Rect::new(64, 0, 512, 448);
        assert_eq!(window_part(&img, src, win), Some(win));
        // Next to something of its own colour there is no step, and no wall.
        let mut img = CpuImage::filled(700, 500, WHITE);
        text(&mut img, Rect::new(124, 60, 340, 280), 20);
        assert_eq!(window_part(&img, src, win), None);
    }

    #[test]
    fn windows_are_found_one_by_one_and_only_where_all_of_them_shows() {
        let mut img = desktop(1000, 500);
        let (back, left, right) = (
            Rect::new(300, 20, 400, 300),
            Rect::new(20, 40, 420, 400),
            Rect::new(560, 60, 420, 400),
        );
        // `back` is behind both of the others.
        window(&mut img, back);
        window(&mut img, left);
        window(&mut img, right);
        let src = Rect::new(0, 0, 1000, 500);
        let parts = cut(&img, src, &[left, right, back]);
        // The second one is found in the strip to the right of the first.
        let (first, second) = (Rect::new(21, 41, 418, 398), Rect::new(561, 61, 418, 398));
        assert_eq!(parts[0], first);
        assert!(parts.contains(&second), "{parts:?}");
        assert!(parts.len() <= MAX_PARTS);
        for p in &parts {
            assert!(src.contains(p) && !p.is_empty());
            assert!(*p == first || *p == second || !p.contains(&second.inflate(-40)));
        }
        // The same windows the other way up: `back` is over the others now
        // as far as the tracker knows, so they aren't looked for, and where
        // it should be whole the pixels say otherwise.
        assert_eq!(cut(&img, src, &[back, left, right]), vec![src]);
    }

    #[test]
    fn a_region_outside_the_image_is_left_alone() {
        let img = desktop(200, 200);
        let win = Rect::new(20, 20, 150, 150);
        assert_eq!(window_part(&img, Rect::new(0, 0, 300, 200), win), None);
        assert_eq!(window_part(&img, Rect::new(0, 0, 0, 0), win), None);
        let out = Rect::new(0, 0, 300, 200);
        assert_eq!(cut(&img, out, &[win]), vec![out]);
    }
}
