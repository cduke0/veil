//! Finder patterns: the three nested squares in a QR code's corners.
//!
//! The picture is made black and white with a threshold per 8x8 block,
//! taken from the contrast around it, so a code in a light page, a dark
//! page, or drawn light-on-dark all come out the same way. Each row is then
//! cut into runs of one colour; five runs in the proportions 1:1:3:1:1 are a
//! finder pattern seen across, and it counts once the same proportions show
//! up and down through its middle (and across again there, for a better
//! centre). Either colour may be the middle one: light-on-dark codes are
//! found the same way.
//!
//! A finder the picture's top or bottom edge cuts through is kept too
//! ([`Cut`]): seen across through its middle, whole on one side and running
//! off the picture on the other. A code scrolling in a few rows at a time
//! may never show a finder whole inside the rows that changed.
//!
//! Cost: one pass over the pixels to make them gray and one to take each
//! block's darkest and lightest; then every third row is thresholded and cut
//! into runs (every row through a finder's middle shows the pattern, and
//! that middle is at least three rows tall). Only checks down and across a
//! candidate read single pixels after that.

/// Blocks the threshold is taken per.
const BLOCK: usize = 8;
/// Less difference than this between the darkest and lightest pixel around
/// a block means "no contrast here": a wider look decides, then a fixed
/// middle gray.
const MIN_CONTRAST: u8 = 40;
/// Near and wide neighbourhoods (in blocks, each side) for the threshold.
const NEAR: usize = 2;
const WIDE: usize = 6;
/// Rows cut into runs: every third.
const ROW_STEP: usize = 3;

/// A gray picture and the threshold that says which of its pixels are
/// dark, per block.
pub(crate) struct Picture {
    pub w: usize,
    pub h: usize,
    pub luma: Vec<u8>,
    /// Blocks per row, and the threshold per block.
    bw: usize,
    thr: Vec<u8>,
}

impl Picture {
    pub(crate) fn new(w: usize, h: usize, luma: Vec<u8>) -> Picture {
        let (bw, thr) = thresholds(&luma, w, h);
        Picture {
            w,
            h,
            luma,
            bw,
            thr,
        }
    }

    #[inline]
    pub(crate) fn is_dark(&self, x: usize, y: usize) -> bool {
        self.luma[y * self.w + x] < self.thr[(y / BLOCK) * self.bw + x / BLOCK]
    }

    #[inline]
    pub(crate) fn luma_at(&self, x: usize, y: usize) -> u8 {
        self.luma[y * self.w + x]
    }

    /// Row `y` in black and white (1 = dark).
    fn row(&self, y: usize, out: &mut Vec<u8>) {
        out.clear();
        let trow = &self.thr[(y / BLOCK) * self.bw..(y / BLOCK + 1) * self.bw];
        let src = &self.luma[y * self.w..(y + 1) * self.w];
        for (chunk, &t) in src.chunks(BLOCK).zip(trow) {
            out.extend(chunk.iter().map(|&v| u8::from(v < t)));
        }
    }
}

impl std::fmt::Debug for Picture {
    // Never print pixels.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.w, self.h)
    }
}

/// Min and max over a square neighbourhood of blocks, `r` blocks each side.
fn spread(min: &[u8], max: &[u8], bw: usize, bh: usize, r: usize) -> (Vec<u8>, Vec<u8>) {
    let mut row_min = vec![0u8; bw * bh];
    let mut row_max = vec![0u8; bw * bh];
    for y in 0..bh {
        for x in 0..bw {
            let (x0, x1) = (x.saturating_sub(r), (x + r).min(bw - 1));
            let row = y * bw;
            row_min[row + x] = min[row + x0..=row + x1].iter().copied().min().unwrap_or(0);
            row_max[row + x] = max[row + x0..=row + x1]
                .iter()
                .copied()
                .max()
                .unwrap_or(255);
        }
    }
    let mut out_min = vec![0u8; bw * bh];
    let mut out_max = vec![0u8; bw * bh];
    for y in 0..bh {
        let (y0, y1) = (y.saturating_sub(r), (y + r).min(bh - 1));
        for x in 0..bw {
            let mut lo = 255u8;
            let mut hi = 0u8;
            for yy in y0..=y1 {
                lo = lo.min(row_min[yy * bw + x]);
                hi = hi.max(row_max[yy * bw + x]);
            }
            out_min[y * bw + x] = lo;
            out_max[y * bw + x] = hi;
        }
    }
    (out_min, out_max)
}

/// Blocks per row and a threshold per block.
fn thresholds(luma: &[u8], w: usize, h: usize) -> (usize, Vec<u8>) {
    if w == 0 || h == 0 {
        return (0, Vec::new());
    }
    let bw = w.div_ceil(BLOCK);
    let bh = h.div_ceil(BLOCK);
    let mut min = vec![255u8; bw * bh];
    let mut max = vec![0u8; bw * bh];
    for y in 0..h {
        let row = &luma[y * w..(y + 1) * w];
        let b = (y / BLOCK) * bw;
        for (bx, chunk) in row.chunks(BLOCK).enumerate() {
            let (lo, hi) = chunk
                .iter()
                .fold((255u8, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            min[b + bx] = min[b + bx].min(lo);
            max[b + bx] = max[b + bx].max(hi);
        }
    }
    let (near_min, near_max) = spread(&min, &max, bw, bh, NEAR);
    let (wide_min, wide_max) = spread(&min, &max, bw, bh, WIDE);
    let thr = (0..bw * bh)
        .map(|i| {
            if near_max[i] - near_min[i] >= MIN_CONTRAST {
                (near_min[i] as u16 + near_max[i] as u16).div_ceil(2) as u8
            } else if wide_max[i] - wide_min[i] >= MIN_CONTRAST {
                (wide_min[i] as u16 + wide_max[i] as u16).div_ceil(2) as u8
            } else {
                128
            }
        })
        .collect();
    (bw, thr)
}

/// A finder pattern's middle, size and colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Finder {
    pub x: f32,
    pub y: f32,
    /// Pixels per module.
    pub module: f32,
    /// The middle square is dark (an ordinary code); light for codes drawn
    /// light-on-dark.
    pub dark: bool,
    /// Rows that found it.
    pub hits: u32,
}

/// A finder pattern cut by the picture's top or bottom edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cut {
    /// Its middle (estimated from the side that's whole, so it may lie
    /// outside the picture), size and colour.
    pub finder: Finder,
    /// The side that's whole: 1.0 below the middle (cut at the top), -1.0
    /// above it (cut at the bottom).
    pub whole: f32,
    /// A row through its middle that's in the picture.
    pub row: f32,
}

impl Cut {
    fn hits(&self) -> u32 {
        self.finder.hits
    }
}

/// What [`find`] found.
#[derive(Debug, Default)]
pub(crate) struct Finders {
    pub whole: Vec<Finder>,
    pub cut: Vec<Cut>,
}

/// Five runs in the proportions 1:1:3:1:1?
fn proportions_ok(runs: [usize; 5]) -> bool {
    let total: usize = runs.iter().sum();
    if total < 7 {
        return false;
    }
    let unit = total as f32 / 7.0;
    let slack = unit * 0.5;
    let near = |r: usize, want: f32, tol: f32| (r as f32 - want).abs() < tol;
    near(runs[0], unit, slack)
        && near(runs[1], unit, slack)
        && near(runs[2], unit * 3.0, slack * 3.0)
        && near(runs[3], unit, slack)
        && near(runs[4], unit, slack)
}

/// Walk from (x, y) along a line (dx, dy) and measure the runs of the
/// pattern: the middle (colour `c`), then the ring of the other colour, then
/// the outer ring. Returns (middle run from the start, ring, outer ring).
/// Runs longer than `cap` give up.
fn walk(
    p: &Picture,
    (x, y): (usize, usize),
    (dx, dy): (isize, isize),
    c: bool,
    cap: usize,
) -> Option<[usize; 3]> {
    let mut out = [0usize; 3];
    let (mut cx, mut cy) = (x as isize, y as isize);
    for (i, want) in [c, !c, c].into_iter().enumerate() {
        loop {
            if cx < 0 || cy < 0 || cx >= p.w as isize || cy >= p.h as isize {
                break;
            }
            if p.is_dark(cx as usize, cy as usize) != want {
                break;
            }
            out[i] += 1;
            if out[i] > cap {
                return None;
            }
            cx += dx;
            cy += dy;
        }
        if out[i] == 0 {
            return None;
        }
    }
    Some(out)
}

/// Like [`walk`], toward an edge of the picture that cuts the pattern:
/// the runs seen before the edge (the middle, then the ring, then the outer
/// ring), or None if the pattern ends inside the picture or isn't one.
fn run_off(
    p: &Picture,
    (x, y): (usize, usize),
    (dx, dy): (isize, isize),
    c: bool,
    cap: usize,
) -> Option<[usize; 3]> {
    let mut out = [0usize; 3];
    let (mut cx, mut cy) = (x as isize, y as isize);
    for (i, want) in [c, !c, c].into_iter().enumerate() {
        loop {
            if cx < 0 || cy < 0 || cx >= p.w as isize || cy >= p.h as isize {
                return Some(out);
            }
            if p.is_dark(cx as usize, cy as usize) != want {
                break;
            }
            out[i] += 1;
            if out[i] > cap {
                return None;
            }
            cx += dx;
            cy += dy;
        }
        if out[i] == 0 {
            return None;
        }
    }
    None
}

/// A finder pattern seen across at (x, y) (its five runs `total` long)
/// whose check down failed: is it cut by the top or bottom edge? Whole and
/// of the right proportions toward one side, running off the picture toward
/// the other with nothing seen there that a finder wouldn't show. The
/// square check on its whole side is left to `locate::square_on`.
fn cut(p: &Picture, (x, y): (usize, usize), c: bool, total: usize) -> Option<Cut> {
    let unit = total as f32 / 7.0;
    // Only rows a finder's middle-to-edge from the picture's edge.
    let near_edge = (unit * 5.5).ceil() as usize + 2;
    if y >= near_edge && y + near_edge < p.h {
        return None;
    }
    let (fx, htotal) = cross(p, (x, y), false, c, total * 2)?;
    let unit = htotal as f32 / 7.0;
    let slack = unit * 0.5;
    let cap = total * 2;
    for (toward, away) in [((0, -1), (0, 1)), ((0, 1), (0, -1))] {
        let Some(seen) = run_off(p, (x, y), toward, c, cap) else {
            continue;
        };
        let Some(rest) = walk(p, (x, y), away, c, cap) else {
            continue;
        };
        let one = |r: usize| (r as f32 - unit).abs() < slack;
        let within = |r: usize, want: f32| (r as f32) < want + slack;
        let middle = seen[0] + rest[0] - 1;
        if !one(rest[1])
            || !one(rest[2])
            || !within(middle, 3.0 * unit + 2.0 * slack)
            || !within(seen[1], unit)
            || !within(seen[2], unit)
        {
            continue;
        }
        // From the row to the whole side's outer edge, then back to the
        // middle (pixel i covers [i, i + 1)).
        let span = (rest[0] + rest[1] + rest[2]) as f32;
        let whole = away.1 as f32;
        let fy = if whole > 0.0 {
            y as f32 + span - 3.5 * unit
        } else {
            y as f32 + 1.0 - span + 3.5 * unit
        };
        return Some(Cut {
            finder: Finder {
                x: fx,
                y: fy,
                module: unit,
                dark: c,
                hits: 1,
            },
            whole,
            row: y as f32 + 0.5,
        });
    }
    None
}

/// Check the pattern along one axis through (x, y). Returns the middle of
/// the middle run along that axis and the pattern's total length.
fn cross(
    p: &Picture,
    (x, y): (usize, usize),
    vertical: bool,
    c: bool,
    cap: usize,
) -> Option<(f32, usize)> {
    let (fwd, back) = if vertical {
        ((0, 1), (0, -1))
    } else {
        ((1, 0), (-1, 0))
    };
    let a = walk(p, (x, y), back, c, cap)?;
    let b = walk(p, (x, y), fwd, c, cap)?;
    let runs = [a[2], a[1], a[0] + b[0] - 1, b[1], b[2]];
    if !proportions_ok(runs) {
        return None;
    }
    let start = if vertical { y } else { x } as f32 - (a[0] as f32 - 1.0);
    Some((start + runs[2] as f32 / 2.0, runs.iter().sum()))
}

/// Every finder pattern in the picture, and those its top or bottom edge
/// cuts.
pub(crate) fn find(p: &Picture) -> Finders {
    let mut found: Vec<Finder> = Vec::new();
    let mut cuts: Vec<Cut> = Vec::new();
    let mut runs: Vec<(usize, usize)> = Vec::with_capacity(256);
    let mut row: Vec<u8> = Vec::with_capacity(p.w);
    // Every row through a finder's middle square (3 modules, so at least 3
    // rows) shows the pattern: every third row meets each one.
    for y in (1..p.h).step_by(ROW_STEP) {
        p.row(y, &mut row);
        runs.clear();
        let mut start = 0;
        for x in 1..=row.len() {
            if x == row.len() || row[x] != row[start] {
                runs.push((start, x - start));
                start = x;
            }
        }
        if runs.len() < 5 {
            continue;
        }
        for k in 0..runs.len() - 4 {
            let lens = [
                runs[k].1,
                runs[k + 1].1,
                runs[k + 2].1,
                runs[k + 3].1,
                runs[k + 4].1,
            ];
            if !proportions_ok(lens) {
                continue;
            }
            let total: usize = lens.iter().sum();
            let (mid_start, mid_len) = runs[k + 2];
            let c = row[mid_start] != 0;
            let cx = mid_start + mid_len / 2;
            // Up and down through the middle, then across again there.
            let cap = total;
            let Some((fy, vtotal)) = cross(p, (cx, y), true, c, cap) else {
                if let Some(k) = cut(p, (cx, y), c, total) {
                    add_cut(&mut cuts, k);
                }
                continue;
            };
            let ratio = vtotal as f32 / total as f32;
            if !(0.6..=1.6).contains(&ratio) {
                continue;
            }
            let ry = (fy as usize).min(p.h - 1);
            let Some((fx, htotal)) = cross(p, (cx, ry), false, c, cap * 2) else {
                continue;
            };
            let module = (vtotal + htotal) as f32 / 14.0;
            add(
                &mut found,
                Finder {
                    x: fx,
                    y: fy,
                    module,
                    dark: c,
                    hits: 1,
                },
            );
        }
    }
    // A cut pattern can also read as the other colour's, bigger, with the
    // inner ring as its middle and the quiet zone as its outer ring (the
    // cut hides what would tell them apart): keep the one more rows saw.
    let busier = |k: &Cut| {
        cuts.iter().any(|g| {
            g.hits() > k.hits()
                && (g.finder.x - k.finder.x).abs() < g.finder.module * 1.5
                && (g.finder.y - k.finder.y).abs() < g.finder.module * 1.5
        })
    };
    let cut = cuts.iter().filter(|k| !busier(k)).copied().collect();
    Finders { whole: found, cut }
}

/// Two sightings of one finder?
fn same(g: &Finder, f: &Finder) -> bool {
    let m = g.module.max(f.module);
    let ratio = g.module.max(f.module) / g.module.min(f.module);
    g.dark == f.dark && (g.x - f.x).abs() < m * 2.0 && (g.y - f.y).abs() < m * 2.0 && ratio < 1.5
}

fn merge(g: &mut Finder, f: Finder) {
    let n = g.hits as f32;
    g.x = (g.x * n + f.x) / (n + 1.0);
    g.y = (g.y * n + f.y) / (n + 1.0);
    g.module = (g.module * n + f.module) / (n + 1.0);
    g.hits += 1;
}

/// Merge a sighting into the finder it belongs to, or keep it as new.
fn add(found: &mut Vec<Finder>, f: Finder) {
    match found.iter_mut().find(|g| same(g, &f)) {
        Some(g) => merge(g, f),
        None => found.push(f),
    }
}

fn add_cut(found: &mut Vec<Cut>, k: Cut) {
    match found
        .iter_mut()
        .find(|g| g.whole == k.whole && same(&g.finder, &k.finder))
    {
        Some(g) => merge(&mut g.finder, k.finder),
        None => found.push(k),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Picture {
        let luma = (0..w * h).map(|i| f(i % w, i / w)).collect();
        Picture::new(w, h, luma)
    }

    /// A finder pattern of `m` px modules at (x0, y0), on white.
    fn finder_at(x0: usize, y0: usize, m: usize) -> impl Fn(usize, usize) -> u8 {
        move |x, y| {
            if x < x0 || y < y0 {
                return 255;
            }
            let (mx, my) = ((x - x0) / m, (y - y0) / m);
            if mx > 6 || my > 6 {
                return 255;
            }
            let ring = mx.min(my).min(6 - mx).min(6 - my);
            if ring == 1 { 255 } else { 0 }
        }
    }

    #[test]
    fn proportions() {
        assert!(proportions_ok([1, 1, 3, 1, 1]));
        assert!(proportions_ok([4, 4, 12, 4, 4]));
        assert!(proportions_ok([3, 4, 11, 4, 3]));
        assert!(!proportions_ok([1, 1, 1, 1, 1]));
        assert!(!proportions_ok([4, 4, 4, 4, 4]));
        assert!(!proportions_ok([2, 1, 3, 1, 1]));
        assert!(!proportions_ok([1, 1, 2, 1, 1]));
    }

    #[test]
    fn finds_one_pattern_at_several_sizes() {
        for m in [1usize, 2, 3, 5, 8] {
            let p = picture(20 + 7 * m + 20, 20 + 7 * m + 20, finder_at(20, 20, m));
            let f = find(&p).whole;
            assert_eq!(f.len(), 1, "m={m}");
            let want = 20.0 + 3.5 * m as f32;
            assert!(
                (f[0].x - want).abs() <= 1.0 && (f[0].y - want).abs() <= 1.0,
                "m={m} {:?}",
                f[0]
            );
            assert!((f[0].module - m as f32).abs() < 0.5, "m={m}");
            assert!(f[0].dark);
        }
    }

    #[test]
    fn finds_light_on_dark_patterns() {
        let base = finder_at(16, 16, 4);
        let p = picture(80, 80, |x, y| 255 - base(x, y));
        let f = find(&p).whole;
        assert_eq!(f.len(), 1);
        assert!(!f[0].dark);
    }

    #[test]
    fn flat_and_striped_pictures_have_none() {
        let none = |p: &Picture| {
            let f = find(p);
            f.whole.is_empty() && f.cut.is_empty()
        };
        assert!(none(&picture(64, 64, |_, _| 200)));
        assert!(none(&picture(64, 64, |x, _| if x % 2 == 0 {
            0
        } else {
            255
        })));
        // Concentric bars in one direction only (a barcode-like strip).
        let bars = finder_at(10, 10, 4);
        assert!(none(&picture(60, 60, |x, _| bars(x, 22))));
    }

    #[test]
    fn finds_patterns_cut_by_the_top_or_bottom_edge() {
        for m in [3usize, 5, 8] {
            let side = 7 * m;
            // Only the bottom 4.5 modules of a pattern made it into the
            // picture: its middle row is cut off the top.
            let top = (side as f32 - 4.5 * m as f32) as usize;
            let full = finder_at(20, 0, m);
            let p = picture(20 + side + 20, side - top + 20, |x, y| full(x, y + top));
            let f = find(&p);
            assert!(f.whole.is_empty(), "m={m}");
            assert_eq!(f.cut.len(), 1, "m={m} {:?}", f.cut);
            let k = f.cut[0];
            assert_eq!(k.whole, 1.0);
            let want = (20.0 + 3.5 * m as f32, 3.5 * m as f32 - top as f32);
            assert!(
                (k.finder.x - want.0).abs() <= 1.0 && (k.finder.y - want.1).abs() <= 1.0,
                "m={m} {k:?}, want {want:?}"
            );
            assert!((k.finder.module - m as f32).abs() < 0.5);
            // The same pattern cut at the bottom.
            let p = picture(20 + side + 20, 20 + side - top, finder_at(20, 20, m));
            let f = find(&p);
            assert!(f.whole.is_empty(), "m={m}");
            assert_eq!(f.cut.len(), 1, "m={m}");
            assert_eq!(f.cut[0].whole, -1.0);
            assert!((f.cut[0].finder.y - (20.0 + 3.5 * m as f32)).abs() <= 1.0);
        }
        // A whole pattern touching the edge isn't cut.
        let p = picture(80, 60, finder_at(20, 0, 4));
        let f = find(&p);
        assert_eq!(f.whole.len(), 1);
        assert!(f.cut.is_empty());
    }
}
