//! Cutting a region to read into the pieces that hold something.
//!
//! A region is a changed area grown for context: usually as wide as the
//! window and a few lines of text tall. Most of it is background, and most
//! of its text is what it was a moment ago a little higher or lower (a
//! scroll), or exactly where it was (the lines around the one being typed
//! in). Read as one picture, any change anywhere makes it a new picture and
//! all of it is recognized again.
//!
//! So a region is cut before it is read:
//!
//! 1. **Sections.** Where one row is a single colour from side to side and
//!    the next row has none of that colour, two areas meet (a toolbar and
//!    the page, the page and the window's bottom border). Nothing reaches
//!    across such a row, so the rows on each side are cut by themselves.
//! 2. **Blocks.** A column that is the same in every row of a section is a
//!    stripe running straight through it (background, a window border, a
//!    divider, a scrollbar's track): nothing begins or ends in it. The other
//!    columns hold *content*. Content columns with fewer than `SIDE_GAP`
//!    stripe columns between them make a block. A *rail* is a block of its
//!    own however close it is: something narrow that fills every row of the
//!    section (a window's border ending in a rounded corner, a scrollbar's
//!    thumb), which no line of text does.
//! 3. **Bands.** In a block, a row is *blank* when it shows one colour in
//!    every content column and in the column on either side of each run of
//!    them: whatever crosses a blank row there is wider than the content
//!    around it and ends on stripes, so it is background and not a stroke.
//!    The rows between blank rows are bands.
//! 4. **What belongs together stays together.** Two bands are read apart
//!    only when the blank rows between them are tall enough (`MIN_GAP`, and
//!    more than `GAP_TENTHS` of the taller band: the dots of an `i`, an
//!    accent and an underscore sit closer than that), and they aren't two
//!    thin marks near each other (`=`, `:`). Two blocks side by side are
//!    read apart only when the stripes between them are at least as wide as
//!    their bands in the same rows are tall: the letters of a word, however
//!    large, are closer together than they are tall.
//! 5. Each piece is a band with up to `PAD` of the blank rows above and
//!    below it, as wide as the columns that change in it plus `PAD`.
//!
//! Nothing readable is lost. A pixel left out is in a blank row, or in a
//! column that is the same in every row of its band and one row beyond:
//! neither can hold part of a glyph that begins or ends in the region. What
//! can't be cut (a picture, text over a picture, lines set solid) comes back
//! as one piece and is read as before. Whenever a rule here is unsure, the
//! answer is the bigger piece.
//!
//! Each piece is then read and remembered by its own pixels (`ocr_cache.rs`),
//! so a line of text that only moved, or that sits next to the line that
//! changed, is known without being read again.
//!
//! Pure pixel comparisons: no text is involved.

use veil_core::Rect;
use veil_core::frame::CpuImage;

/// Blank rows between two bands before they are read apart: at least this
/// many...
pub const MIN_GAP: usize = 6;
/// ...and more than this many tenths of the taller band's height. The parts
/// of one line of text (dots, accents, underscores) sit within a fifth of
/// its height of each other; lines of text are usually further apart.
pub const GAP_TENTHS: usize = 3;
/// Bands no taller than this are marks (the bars of `=`, the dots of `:`):
/// too thin to be a line of text by themselves...
pub const MARK: usize = 4;
/// ...and two of them within this many times their height are one sign.
pub const MARK_REACH: usize = 8;
/// Stripe columns between two blocks before they are read apart.
pub const SIDE_GAP: usize = 24;
/// A rail is at most this wide, and this many stripe columns from what is
/// next to it.
pub const RAIL_WIDTH: usize = 20;
pub const RAIL_GAP: usize = 4;
/// Blank rows and columns kept around a piece, where there are that many.
pub const PAD: usize = 8;
/// A region that would be cut into more pieces than this is read whole: a
/// picture of specks, not text. (How many pieces are worth reading one by
/// one is the reader's business: most are usually known already.)
pub const MAX_PIECES: usize = 768;
/// Sections are looked for in regions at least this wide...
const EDGE_MIN_WIDTH: usize = 256;
/// ...leaving this many columns at each side out of the comparison: a
/// window's side borders and rounded corners.
const EDGE_SIDE: usize = 16;

/// One piece of a region to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// What to read, in image pixels: the content and the blank rows and
    /// columns kept around it.
    pub rect: Rect,
    /// `rect` without the blank rows above and below the content. Those
    /// depend on where the region ends, the content doesn't: a line that
    /// reaches the region's edge has less room around it and is still the
    /// same line (see `OcrCache`).
    pub core: Rect,
    /// Its content touches the region's top or bottom edge, so it may go on
    /// outside the region.
    pub cut: bool,
}

type Px = [u8; 4];

/// The region's pixels, rows and columns counted from its top-left.
struct View<'a> {
    img: &'a CpuImage,
    src: Rect,
}

impl View<'_> {
    fn row(&self, y: usize) -> &[Px] {
        let start = (self.src.y as usize + y) * self.img.stride as usize + self.src.x as usize * 4;
        self.img.data[start..start + self.src.w as usize * 4]
            .as_chunks()
            .0
    }
}

/// The one colour `row` shows in the columns of `mask`, if it shows only one.
fn one_colour(row: &[Px], mask: &[(usize, usize)]) -> Option<Px> {
    let first = row[mask.first()?.0];
    mask.iter()
        .all(|&(a, b)| row[a..b].iter().all(|p| *p == first))
        .then_some(first)
}

/// Do two areas meet between these rows? One of them is a single colour
/// from side to side and the other has none of that colour.
fn areas_meet(above: &[Px], below: &[Px]) -> bool {
    if above.len() < EDGE_MIN_WIDTH {
        return false;
    }
    let (a, b) = (EDGE_SIDE, above.len() - EDGE_SIDE);
    let none_of = |row: &[Px], colour: Px| row[a..b].iter().all(|p| *p != colour);
    one_colour(above, &[(a, b)]).is_some_and(|c| none_of(below, c))
        || one_colour(below, &[(a, b)]).is_some_and(|c| none_of(above, c))
}

/// Are bands `a` and `b` (rows, `b` below `a`) far enough apart to be read
/// one by one?
fn apart(a: (usize, usize), b: (usize, usize)) -> bool {
    let gap = b.0 - a.1;
    let taller = (a.1 - a.0).max(b.1 - b.0);
    let marks = taller <= MARK && gap <= MARK_REACH * taller;
    gap >= MIN_GAP && gap * 10 > GAP_TENTHS * taller && !marks
}

/// The bands of a block: its rows that aren't blank, joined where they
/// belong together. `first` is the row `blank[0]` stands for.
fn bands_of(blank: &[Option<Px>], first: usize) -> Vec<(usize, usize)> {
    let mut bands: Vec<(usize, usize)> = Vec::new();
    // The rows joined to a band last, as they were: what a band has grown
    // to says nothing about how tall its letters are. (Measured against the
    // whole band, one tall thing would take every line below it along, each
    // making it taller for the next.)
    let mut joined: Option<(usize, usize)> = None;
    let mut y = 0;
    while y < blank.len() {
        if blank[y].is_some() {
            y += 1;
            continue;
        }
        let top = y;
        while y < blank.len() && blank[y].is_none() {
            y += 1;
        }
        let rows = (first + top, first + y);
        match (bands.last_mut(), joined) {
            (Some(last), Some(above)) if !apart(above, rows) => last.1 = rows.1,
            _ => bands.push(rows),
        }
        joined = Some(rows);
    }
    bands
}

/// Columns `x0..x1` of a section that hold content.
struct Block {
    x0: usize,
    x1: usize,
    /// For each row of the section: the one colour it shows where the
    /// block's content is, when the row is blank.
    blank: Vec<Option<Px>>,
    /// Rows `(top, end)` of the region.
    bands: Vec<(usize, usize)>,
}

impl Block {
    /// Narrow, and something in every row `y0..y1`.
    fn is_rail(&self, y0: usize, y1: usize) -> bool {
        self.x1 - self.x0 <= RAIL_WIDTH && self.bands == [(y0, y1)]
    }
}

/// One section of a region: rows `y0..y1`.
struct Section<'a> {
    view: &'a View<'a>,
    /// Row `y` is identical to row `y - 1`.
    same: &'a [bool],
    y0: usize,
    y1: usize,
}

impl Section<'_> {
    fn block(&self, content: &[bool], x0: usize, x1: usize) -> Block {
        // Content columns, and the column on either side of each run.
        let mut mask: Vec<(usize, usize)> = Vec::new();
        let mut x = x0;
        while x < x1 {
            if !content[x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < x1 && content[x] {
                x += 1;
            }
            let (a, b) = (start.saturating_sub(1), (x + 1).min(content.len()));
            match mask.last_mut() {
                Some(last) if last.1 >= a => last.1 = b,
                _ => mask.push((a, b)),
            }
        }
        let mut blank: Vec<Option<Px>> = Vec::with_capacity(self.y1 - self.y0);
        for y in self.y0..self.y1 {
            let verdict = match blank.last() {
                Some(above) if self.same[y] => *above,
                _ => one_colour(self.view.row(y), &mask),
            };
            blank.push(verdict);
        }
        let bands = bands_of(&blank, self.y0);
        Block {
            x0,
            x1,
            blank,
            bands,
        }
    }

    /// The columns that change in rows `top..end` of `block` and one row
    /// beyond each end: what the band holds.
    fn span(&self, block: &Block, top: usize, end: usize) -> Option<(usize, usize)> {
        let differs = |(p, q): (&Px, &Px)| p != q;
        let (mut lo, mut hi) = (usize::MAX, 0);
        for y in top.max(self.y0 + 1)..(end + 1).min(self.y1) {
            if self.same[y] {
                continue;
            }
            let above = &self.view.row(y - 1)[block.x0..block.x1];
            let cur = &self.view.row(y)[block.x0..block.x1];
            let Some(first) = above.iter().zip(cur).position(differs) else {
                continue;
            };
            let last = above.iter().zip(cur).rposition(differs).unwrap_or(first);
            lo = lo.min(block.x0 + first);
            hi = hi.max(block.x0 + last + 1);
        }
        (lo < hi).then_some((lo, hi))
    }

    fn cut(&self, out: &mut Vec<Piece>) {
        let (w, h) = (self.view.src.w as usize, self.view.src.h as usize);
        let mut content = vec![false; w];
        for y in self.y0 + 1..self.y1 {
            if self.same[y] {
                continue;
            }
            let (above, cur) = (self.view.row(y - 1), self.view.row(y));
            for ((c, a), b) in content.iter_mut().zip(above).zip(cur) {
                *c |= a != b;
            }
        }

        // Runs of content columns, then the ones that belong together.
        let mut blocks: Vec<Block> = Vec::new();
        let mut x = 0;
        while x < w {
            if !content[x] {
                x += 1;
                continue;
            }
            let (start, mut end) = (x, x + 1);
            x = end;
            while x < w && x - end < RAIL_GAP {
                if content[x] {
                    end = x + 1;
                }
                x += 1;
            }
            let block = self.block(&content, start, end);
            // Nothing but blank rows: bars meeting, holding nothing.
            if !block.bands.is_empty() {
                blocks.push(block);
            }
        }
        let mut i = 0;
        while i + 1 < blocks.len() {
            let (a, b) = (&blocks[i], &blocks[i + 1]);
            let gap = b.x0 - a.x1;
            // Bands in the same rows that are taller than the stripes
            // between them are wide may be letters of one word.
            let one_line = || {
                a.bands.iter().any(|&(t, e)| {
                    b.bands
                        .iter()
                        .any(|&(u, f)| t < f && u < e && gap < (e - t).min(f - u))
                })
            };
            let rail = a.is_rail(self.y0, self.y1) || b.is_rail(self.y0, self.y1);
            if rail || !(gap < SIDE_GAP || one_line()) {
                i += 1;
                continue;
            }
            let next = blocks.remove(i + 1);
            let block = &mut blocks[i];
            block.x1 = next.x1;
            for (mine, theirs) in block.blank.iter_mut().zip(next.blank) {
                if *mine != theirs {
                    *mine = None;
                }
            }
            block.bands = bands_of(&block.blank, self.y0);
            i = i.saturating_sub(1);
        }

        let src = self.view.src;
        for block in &blocks {
            for (i, &(top, end)) in block.bands.iter().enumerate() {
                let Some((left, right)) = self.span(block, top, end) else {
                    continue;
                };
                let above = match i.checked_sub(1).and_then(|p| block.bands.get(p)) {
                    Some(prev) => top - prev.1,
                    None => top - self.y0,
                };
                let below = match block.bands.get(i + 1) {
                    Some(next) => next.0 - end,
                    None => self.y1 - end,
                };
                let (x0, x1) = (
                    src.x + left.saturating_sub(PAD) as i32,
                    src.x + (right + PAD).min(w) as i32,
                );
                out.push(Piece {
                    rect: Rect::from_ltrb(
                        x0,
                        src.y + (top - above.min(PAD)) as i32,
                        x1,
                        src.y + (end + below.min(PAD)) as i32,
                    ),
                    core: Rect::from_ltrb(x0, src.y + top as i32, x1, src.y + end as i32),
                    cut: top == 0 || end == h,
                });
            }
        }
    }
}

/// The pieces of `src` (image pixels) to read. Empty when nothing in it
/// could be text; `src` itself when it can't be cut.
pub fn split(img: &CpuImage, src: Rect) -> Vec<Piece> {
    let whole = |rect| {
        vec![Piece {
            rect,
            core: rect,
            cut: false,
        }]
    };
    let inside = Rect::new(0, 0, img.width as i32, img.height as i32);
    if src.is_empty() || !inside.contains(&src) {
        return whole(src);
    }
    let stride = img.stride as usize;
    if stride < img.width as usize * 4 || img.data.len() < stride * img.height as usize {
        return whole(src);
    }
    let view = View { img, src };
    let h = src.h as usize;

    let mut same = vec![false; h];
    let mut sections = vec![0];
    for (y, same) in same.iter_mut().enumerate().skip(1) {
        let (above, cur) = (view.row(y - 1), view.row(y));
        *same = above == cur;
        if !*same && areas_meet(above, cur) {
            sections.push(y);
        }
    }
    sections.push(h);

    let mut out = Vec::new();
    for rows in sections.windows(2) {
        let section = Section {
            view: &view,
            same: &same,
            y0: rows[0],
            y1: rows[1],
        };
        section.cut(&mut out);
    }
    if out.len() > MAX_PIECES {
        let all = out.iter().fold(out[0].rect, |a, p| a.union(&p.rect));
        return whole(all);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr_cache::PixelHasher;

    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const INK: [u8; 4] = [20, 20, 20, 255];
    const GREY: [u8; 4] = [170, 170, 170, 255];

    /// A "line of text" `h` rows tall at `(x, y)`: marks that differ from
    /// row to row and column to column, the same for the same `seed`.
    fn line(img: &mut CpuImage, x: u32, y: u32, w: u32, h: u32, seed: u32) {
        for dy in 0..h {
            for dx in 0..w {
                let v = (dx / 3 + seed)
                    .wrapping_mul(2_654_435_761)
                    .wrapping_add((dy / 2).wrapping_mul(40_503));
                if (v >> 7) % 3 == 0 {
                    img.set_pixel(x + dx, y + dy, INK);
                }
            }
        }
    }

    fn fill(img: &mut CpuImage, r: Rect, colour: [u8; 4]) {
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                img.set_pixel(x as u32, y as u32, colour);
            }
        }
    }

    fn page() -> CpuImage {
        CpuImage::filled(400, 120, WHITE)
    }

    const PAGE: Rect = Rect {
        x: 0,
        y: 0,
        w: 400,
        h: 120,
    };

    fn rects(img: &CpuImage, src: Rect) -> Vec<Rect> {
        split(img, src).into_iter().map(|p| p.rect).collect()
    }

    /// Every pixel of `colour` in `area` is inside a piece.
    fn assert_all_inside(img: &CpuImage, area: Rect, colour: [u8; 4], pieces: &[Rect]) {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                if img.pixel(x as u32, y as u32) == colour {
                    assert!(
                        pieces.iter().any(|p| p.contains_point(x, y)),
                        "({x}, {y}) was left out of {pieces:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_flat_region_and_plain_stripes_need_no_reading() {
        let mut img = page();
        assert_eq!(split(&img, PAGE), vec![]);
        // A border and a scrollbar track: the same in every row.
        fill(&mut img, Rect::new(0, 0, 1, 120), INK);
        fill(&mut img, Rect::new(380, 0, 20, 120), [240, 240, 240, 255]);
        assert_eq!(split(&img, PAGE), vec![]);
        // White above grey, and a thick rule: bars from side to side.
        let mut img = page();
        fill(&mut img, Rect::new(0, 60, 400, 60), [230, 230, 230, 255]);
        fill(&mut img, Rect::new(0, 20, 400, 8), INK);
        assert_eq!(split(&img, PAGE), vec![]);
    }

    #[test]
    fn a_region_outside_the_image_is_left_alone() {
        let img = page();
        for r in [Rect::new(300, 100, 200, 50), Rect::new(0, 0, 0, 0)] {
            assert_eq!(
                split(&img, r),
                vec![Piece {
                    rect: r,
                    core: r,
                    cut: false
                }]
            );
        }
    }

    #[test]
    fn lines_of_text_become_pieces_with_a_little_background() {
        let mut img = page();
        line(&mut img, 30, 20, 200, 14, 1);
        line(&mut img, 30, 50, 120, 14, 2);
        line(&mut img, 30, 80, 260, 14, 3);
        // A scrollbar track at the right, the same in every row.
        fill(&mut img, Rect::new(380, 0, 20, 120), [240, 240, 240, 255]);
        let pieces = split(&img, PAGE);
        assert_eq!(pieces.len(), 3);
        for (p, (y, w)) in pieces.iter().zip([(20, 200), (50, 120), (80, 260)]) {
            // The inked rows, with 8 px of background around them.
            let r = p.rect;
            assert_eq!((r.y, r.bottom()), (y - 8, y + 14 + 8), "{p:?}");
            assert!(r.x >= 30 - 8 - 3 && r.x <= 30, "{p:?}");
            assert!(r.right() >= 30 + w && r.right() <= 30 + w + 8 + 3, "{p:?}");
            assert!(!p.cut);
        }
        assert_all_inside(&img, PAGE, INK, &rects(&img, PAGE));
    }

    #[test]
    fn something_tall_does_not_take_the_lines_below_it_along() {
        // A pointer (or a picture, or a heading) standing across two lines
        // makes them one band, tall enough to take the next line along: its
        // gap is small next to what stands above it. The lines after that
        // are measured against a line, not against all that was joined.
        let mut img = CpuImage::filled(400, 300, WHITE);
        let page = Rect::new(0, 0, 400, 300);
        for i in 0..9 {
            line(&mut img, 30, 10 + 30 * i, 200 + 10 * i, 20, i);
        }
        let lines = split(&img, page).len();
        assert_eq!(lines, 9);
        fill(&mut img, Rect::new(120, 18, 6, 34), INK);
        let pieces = split(&img, page);
        assert_eq!(pieces.len(), lines - 2, "{pieces:?}");
        assert_eq!(pieces[0].core.h, 30 * 2 + 20);
        for p in &pieces[1..] {
            assert_eq!(p.core.h, 20, "{p:?}");
        }
        assert_all_inside(&img, page, INK, &rects(&img, page));
    }

    #[test]
    fn a_line_that_moved_is_the_same_piece_pixel_for_pixel() {
        let hasher = PixelHasher::new();
        let key_of = |shift: u32| {
            let mut img = page();
            line(&mut img, 30, 4 + shift, 200, 14, 1);
            line(&mut img, 30, 34 + shift, 150, 14, 2);
            line(&mut img, 30, 64 + shift, 240, 14, 3);
            let pieces = rects(&img, PAGE);
            assert_eq!(pieces.len(), 3);
            hasher.key(&img, pieces[1]).expect("inside the image")
        };
        // Scrolled by a few rows, the middle line is cut out the same.
        assert_eq!(key_of(0), key_of(4));
        assert_eq!(key_of(0), key_of(13));
        // And moved sideways.
        let mut img = page();
        line(&mut img, 90, 40, 150, 14, 2);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        let mut other = page();
        line(&mut other, 30, 34, 150, 14, 2);
        let there = rects(&other, PAGE);
        assert_eq!(hasher.key(&img, pieces[0]), hasher.key(&other, there[0]));
    }

    #[test]
    fn a_line_keeps_its_piece_while_the_next_one_scrolls_in() {
        // The bottom of a window: a border from side to side under the
        // page, corners rounded, and a line of text cut off by it.
        let hasher = PixelHasher::new();
        let key_of = |shift: i32| {
            let mut img = CpuImage::filled(400, 90, WHITE);
            fill(&mut img, Rect::new(0, 0, 1, 90), GREY);
            fill(&mut img, Rect::new(399, 0, 1, 90), GREY);
            for (k, seed) in [(0, 1), (1, 2), (2, 3)] {
                let y = 30 * k - shift;
                let (top, end) = (y.max(0), (y + 14).min(88));
                if top < end {
                    // Drawn from its own top, so that it is cut, not squeezed.
                    let mut whole = CpuImage::filled(400, 14, WHITE);
                    line(&mut whole, 26, 0, 200, 14, seed);
                    for row in top..end {
                        for x in 26..226 {
                            let px = whole.pixel(x, (row - y) as u32);
                            img.set_pixel(x, row as u32, px);
                        }
                    }
                }
            }
            fill(&mut img, Rect::new(0, 88, 400, 2), GREY);
            for (x, y) in [
                (0, 85),
                (0, 86),
                (0, 87),
                (1, 87),
                (0, 88),
                (1, 88),
                (2, 88),
            ] {
                img.set_pixel(x, y, [0, 0, 0, 255]);
                img.set_pixel(399 - x, y, [0, 0, 0, 255]);
            }
            let pieces = split(&img, Rect::new(0, 0, 400, 90));
            // The middle line (seed 2) by itself, whatever is under it.
            let top = 30 - shift;
            let mine: Vec<&Piece> = pieces
                .iter()
                .filter(|p| p.rect.y == top - 8 && p.rect.x > 10)
                .collect();
            assert_eq!(mine.len(), 1, "shift {shift}: {pieces:?}");
            assert_eq!(mine[0].rect.bottom(), top + 14 + 8, "shift {shift}");
            assert!(!mine[0].cut);
            hasher.key(&img, mine[0].rect).expect("inside the image")
        };
        // The line below it is cut off by the border, then whole; the one
        // above it leaves through the top. The border and its corner, 24
        // columns from the text, are a rail: they don't hold the lines
        // together.
        let first = key_of(-20);
        for shift in [-16, -9, -2, 0, 5, 11, 19] {
            assert_eq!(key_of(shift), first, "shift {shift}");
        }
    }

    #[test]
    fn a_line_near_the_edge_is_the_same_line_with_less_room() {
        let hasher = PixelHasher::new();
        let at = |y: u32| {
            let mut img = page();
            line(&mut img, 30, y, 200, 14, 4);
            let pieces = split(&img, PAGE);
            assert_eq!(pieces.len(), 1, "{pieces:?}");
            let p = pieces[0];
            assert_eq!((p.core.y, p.core.h), (y as i32, 14), "{p:?}");
            assert_eq!((p.core.x, p.core.w), (p.rect.x, p.rect.w), "{p:?}");
            let room = (p.core.y - p.rect.y, p.rect.bottom() - p.core.bottom());
            (
                hasher.key(&img, p.core),
                hasher.key(&img, p.rect),
                room,
                p.cut,
            )
        };
        let (core, whole, room, cut) = at(50);
        assert_eq!((room, cut), ((8, 8), false));
        // Three rows from the top, then five from the bottom.
        for (y, want) in [(3, (3, 8)), (101, (8, 5))] {
            let (c, w, room, cut) = at(y);
            assert_eq!((room, cut), (want, false));
            assert_eq!(c, core, "the content is the same picture");
            assert_ne!(w, whole, "what is read is not");
        }
        // At the very edge it may go on outside.
        assert!(at(0).3);
    }

    #[test]
    fn the_parts_of_one_line_stay_together() {
        // Dots two rows above the letters, an underscore three rows below.
        let mut img = page();
        line(&mut img, 30, 40, 200, 14, 1);
        for x in (40..200).step_by(17) {
            img.set_pixel(x, 36, INK);
            img.set_pixel(x, 37, INK);
        }
        fill(&mut img, Rect::new(60, 57, 30, 1), INK);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (36 - 8, 58 + 8));

        // Lines set tightly (4 blank rows between them) are read together.
        let mut img = page();
        line(&mut img, 30, 20, 200, 14, 1);
        line(&mut img, 30, 38, 200, 14, 2);
        assert_eq!(split(&img, PAGE).len(), 1);
        // Big text needs a bigger gap: 8 rows between 40 px lines isn't one.
        let mut img = page();
        line(&mut img, 30, 10, 200, 40, 1);
        line(&mut img, 30, 58, 200, 40, 2);
        assert_eq!(split(&img, PAGE).len(), 1);

        // Two thin bars near each other are one sign (`=`, `:`), however
        // few rows they are; a rule far under a line of text is not part
        // of it.
        let mut img = page();
        fill(&mut img, Rect::new(50, 40, 12, 2), INK);
        fill(&mut img, Rect::new(50, 49, 12, 2), INK);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (32, 59));
        let mut img = page();
        line(&mut img, 30, 20, 200, 14, 1);
        fill(&mut img, Rect::new(30, 46, 90, 1), INK);
        assert_eq!(split(&img, PAGE).len(), 2);
    }

    #[test]
    fn what_runs_straight_down_does_not_stop_the_cut() {
        // A divider down the middle, a border at the left whose corner is
        // rounded at the bottom, and a scrollbar with its thumb ending
        // half way down.
        let mut img = page();
        line(&mut img, 30, 20, 100, 14, 1);
        line(&mut img, 200, 60, 100, 14, 2);
        for y in 0..120 {
            img.set_pixel(160, y, INK);
            if y < 116 {
                img.set_pixel(0, y, INK);
            } else {
                img.set_pixel(y - 115, y, INK);
            }
            let thumb = if y < 45 {
                [90, 90, 90, 255]
            } else {
                [240, 240, 240, 255]
            };
            fill(&mut img, Rect::new(390, y as i32, 10, 1), thumb);
        }
        let pieces = split(&img, PAGE);
        // The corner and the scrollbar are narrow pieces of their own (the
        // same pixels until the thumb moves); each line is cut clear of
        // them and of the divider.
        assert_eq!(pieces.len(), 4, "{pieces:?}");
        let [corner, first, second, bar] = [pieces[0], pieces[1], pieces[2], pieces[3]];
        assert_eq!((corner.rect.x, corner.rect.y, corner.rect.h), (0, 0, 120));
        assert!(corner.rect.right() <= 13 && corner.cut, "{corner:?}");
        assert_eq!((first.rect.y, first.rect.bottom()), (12, 42));
        assert!(first.rect.x >= 19 && first.rect.right() <= 141 && !first.cut);
        assert_eq!((second.rect.y, second.rect.bottom()), (52, 82));
        assert!(second.rect.x >= 189 && second.rect.right() <= 311);
        assert!(bar.rect.x >= 381 && bar.rect.right() == 400 && bar.cut);
        let all: Vec<Rect> = pieces.iter().map(|p| p.rect).collect();
        assert_all_inside(&img, Rect::new(20, 0, 140, 120), INK, &all);
        assert_all_inside(&img, Rect::new(161, 0, 229, 120), INK, &all);
    }

    #[test]
    fn strokes_that_run_straight_are_not_blank_rows() {
        // Tall letters made of stems: a top, twenty identical rows of
        // nothing but stems, a foot.
        let stems = |img: &mut CpuImage, y0: u32, y1: u32| {
            for y in y0..y1 {
                for x in (32..230).step_by(11) {
                    img.set_pixel(x, y, INK);
                    img.set_pixel(x + 1, y, INK);
                }
            }
        };
        let mut img = page();
        line(&mut img, 30, 20, 200, 4, 1);
        stems(&mut img, 24, 44);
        line(&mut img, 30, 44, 200, 4, 2);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (12, 56));

        // Nothing but stems (`lll`): one piece, top to foot.
        let mut img = page();
        stems(&mut img, 30, 70);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (22, 78));
        assert_all_inside(&img, PAGE, INK, &pieces);

        // Stems cut by the region at both ends: stripes, not text.
        let mut img = page();
        stems(&mut img, 0, 120);
        assert_eq!(split(&img, PAGE), vec![]);
    }

    #[test]
    fn what_cannot_be_cut_is_read_whole() {
        // A picture: no two rows alike.
        let mut img = page();
        for y in 0..120 {
            for x in 0..400 {
                let v = (x * 7 + y * 13) as u8;
                img.set_pixel(x, y, [v, v.wrapping_mul(3), v ^ 0x55, 255]);
            }
        }
        assert_eq!(
            split(&img, PAGE),
            vec![Piece {
                rect: PAGE,
                core: PAGE,
                cut: true
            }]
        );
        // Text over a picture that differs from column to column: the rows
        // between the lines aren't blank.
        let mut img = page();
        for y in 0..120 {
            for x in 0..400 {
                let v = 200 + (x / 9) as u8;
                img.set_pixel(x, y, [v, v, v, 255]);
            }
        }
        line(&mut img, 30, 20, 200, 14, 1);
        line(&mut img, 30, 70, 200, 14, 2);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (0, 120));
        assert_all_inside(&img, PAGE, INK, &pieces);

        // Text cut by the region's top and bottom edges keeps its rows.
        let mut img = page();
        line(&mut img, 30, 0, 200, 120, 5);
        let pieces = split(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].rect.y, pieces[0].rect.h), (0, 120));
        assert!(pieces[0].cut);
    }

    #[test]
    fn a_background_that_changes_under_the_text_is_not_a_place_to_cut() {
        // A shaded background, a step darker every 5 rows, behind text
        // whose strokes are the same on every step: a step between two
        // lines is a place to cut, a step through a line is not.
        let mut img = page();
        for y in 0..120 {
            let v = 200 + (y / 5) as u8;
            fill(&mut img, Rect::new(0, y, 400, 1), [v, v, v, 255]);
        }
        line(&mut img, 30, 22, 200, 14, 1);
        line(&mut img, 30, 72, 200, 14, 2);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 2);
        for (p, y) in pieces.iter().zip([22, 72]) {
            assert!(p.y <= y - 2 && p.bottom() > y + 14, "{p:?}");
        }
        assert_all_inside(&img, PAGE, INK, &pieces);
        // A rule from side to side through a line (struck out): no cut.
        let mut img = page();
        line(&mut img, 4, 40, 392, 14, 1);
        fill(&mut img, Rect::new(0, 46, 400, 1), INK);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert_eq!((pieces[0].y, pieces[0].bottom()), (32, 62));
    }

    #[test]
    fn blocks_side_by_side_are_read_apart_but_never_the_letters_of_a_word() {
        // Two columns of text 60 px apart: one piece each.
        let mut img = page();
        line(&mut img, 20, 40, 100, 14, 1);
        line(&mut img, 180, 43, 100, 14, 2);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].right() <= 131 && pieces[1].x >= 169, "{pieces:?}");
        // "Letters" 60 px tall and 30 px apart stay one piece.
        let mut img = page();
        line(&mut img, 20, 30, 50, 60, 1);
        line(&mut img, 100, 30, 50, 60, 2);
        line(&mut img, 180, 30, 50, 60, 3);
        let pieces = rects(&img, PAGE);
        assert_eq!(pieces.len(), 1);
        assert!(pieces[0].x <= 20 && pieces[0].right() >= 228, "{pieces:?}");
        // A tall thing beside a short line is not its neighbour letter.
        let mut img = page();
        line(&mut img, 20, 10, 50, 100, 1);
        line(&mut img, 100, 50, 150, 14, 2);
        assert_eq!(split(&img, PAGE).len(), 2);
    }

    #[test]
    fn too_many_pieces_are_read_as_one() {
        // Short lines in four columns, 40 columns of background apart.
        let rows = MAX_PIECES as u32 / 4 + 2;
        let mut img = CpuImage::filled(400, rows * 16, WHITE);
        let fill_rows = |img: &mut CpuImage, rows: u32| {
            for i in 0..rows {
                for c in 0..4 {
                    line(img, 10 + c * 100, i * 16, 60, 6, i * 4 + c);
                }
            }
        };
        fill_rows(&mut img, rows);
        let all = Rect::new(0, 0, 400, (rows * 16) as i32);
        let pieces = rects(&img, all);
        assert_eq!(pieces.len(), 1);
        assert_eq!(
            (pieces[0].y, pieces[0].bottom()),
            (0, ((rows - 1) * 16 + 6 + 8) as i32)
        );
        // A page of ordinary length is cut line by line.
        let mut img = CpuImage::filled(400, rows * 16, WHITE);
        fill_rows(&mut img, 40);
        assert_eq!(rects(&img, all).len(), 160);
    }

    #[test]
    fn a_region_inside_a_bigger_image_is_cut_in_its_own_columns() {
        let mut img = page();
        line(&mut img, 0, 0, 400, 10, 9); // outside the region
        line(&mut img, 130, 60, 80, 14, 1);
        let pieces = rects(&img, Rect::new(100, 30, 250, 80));
        assert_eq!(pieces.len(), 1);
        let p = pieces[0];
        assert_eq!((p.y, p.bottom()), (52, 82));
        assert!(
            (119..=130).contains(&p.x) && (210..=221).contains(&p.right()),
            "{p:?}"
        );
    }
}
