//! Turning recognized words (desktop rects) into `TextLayout`s: one per
//! window, lines in reading order.
//!
//! - Each word goes to the topmost window under its centre (z-ordered list,
//!   topmost first). For window shares every word belongs to the shared
//!   window: other windows are not in a window capture.
//! - Words on the same visual line (vertical overlap, small gaps) form a line;
//!   big horizontal gaps split columns.
//! - Lines are put in reading order by recursive XY-cut (see
//!   [`order_lines`]), so multi-line things such as PEM keys and seed phrases
//!   stay together even next to another column, and a column's lines never
//!   interleave with its neighbour's.

use veil_core::Rect;
use veil_core::detect::{OcrLine, OcrWord, TextLayout};
use veil_core::scene::{WindowId, WindowInfo};

use crate::geom;

/// Words grouped by the window they sit in (`None`: not over any known window).
pub struct WindowWords {
    pub window: Option<WindowId>,
    pub words: Vec<OcrWord>,
}

/// Assign words to windows. Keeps the order windows first appear in.
pub fn assign_to_windows(
    words: Vec<OcrWord>,
    windows: &[WindowInfo],
    shared_window: Option<WindowId>,
) -> Vec<WindowWords> {
    let mut groups: Vec<WindowWords> = Vec::new();
    for word in words {
        let window = match shared_window {
            Some(id) => Some(id),
            None => {
                let (cx, cy) = geom::center(&word.rect);
                windows
                    .iter()
                    .find(|w| w.rect.contains_point(cx, cy))
                    .map(|w| w.id)
            }
        };
        match groups.iter_mut().find(|g| g.window == window) {
            Some(g) => g.words.push(word),
            None => groups.push(WindowWords {
                window,
                words: vec![word],
            }),
        }
    }
    groups
}

struct LineBuild {
    words: Vec<OcrWord>,
    bbox: Rect,
}

impl LineBuild {
    /// Typical word height on the line (median). Numbers and lowercase words
    /// without ascenders have short boxes; one of them at the end of a line
    /// mustn't shrink the gap allowed before the next word ("1. abandon
    /// 2. ability" in a word grid).
    fn typical_height(&self) -> i32 {
        let mut hs: Vec<i32> = self.words.iter().map(|w| w.rect.h).collect();
        hs.sort_unstable();
        hs.get(hs.len() / 2).copied().unwrap_or(0)
    }
}

fn vertical_overlap(a: &Rect, b: &Rect) -> i32 {
    (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0)
}

/// Group words into lines, in reading order.
pub fn build_layout(mut words: Vec<OcrWord>) -> TextLayout {
    words.retain(|w| !w.rect.is_empty() && !w.text.trim().is_empty());
    // Left to right, so each line grows at its right end and gaps are
    // measured to the true neighbour.
    words.sort_by_key(|w| (w.rect.x, w.rect.y));

    let mut lines: Vec<LineBuild> = Vec::new();
    for word in words {
        let best = lines
            .iter_mut()
            .filter_map(|line| {
                let last = line.words.last()?.rect;
                let ov = vertical_overlap(&last, &word.rect);
                let min_h = last.h.min(word.rect.h).max(1);
                if ov * 2 < min_h {
                    return None;
                }
                let gap = word.rect.x - last.right();
                let gap_limit = 3 * last.h.max(word.rect.h).max(line.typical_height());
                // Allow a little overlap (italic/kerned boxes), not more.
                let min_gap = -(last.w.min(word.rect.w) / 2);
                (gap >= min_gap && gap <= gap_limit).then_some((ov, gap, line))
            })
            // Most vertical overlap wins; ties go to the nearest line.
            .max_by_key(|(ov, gap, _)| (*ov, -*gap))
            .map(|(_, _, line)| line);
        match best {
            Some(line) => {
                line.bbox = line.bbox.union(&word.rect);
                line.words.push(word);
            }
            None => {
                let bbox = word.rect;
                lines.push(LineBuild {
                    words: vec![word],
                    bbox,
                });
            }
        }
    }

    order_lines(lines)
}

/// Deepest XY-cut recursion; past it a group is simply read top to bottom.
const MAX_CUT_DEPTH: u32 = 256;

/// Put lines in reading order by recursive XY-cut: split the lines at the
/// widest band of whitespace that no line crosses, vertical (between
/// columns) or horizontal (between rows), whichever is wider, and read the
/// two sides one after the other. Columns stay whole (a card next to
/// another card, a sidebar next to content), so their lines never
/// interleave; inside a column, rows read top to bottom and the cells of a
/// row (a seed phrase grid) left to right.
fn order_lines(lines: Vec<LineBuild>) -> TextLayout {
    let boxes: Vec<Rect> = lines.iter().map(|l| l.bbox).collect();
    let mut order = Vec::with_capacity(lines.len());
    xy_cut(&boxes, (0..lines.len()).collect(), &mut order, 0);
    let mut slots: Vec<Option<LineBuild>> = lines.into_iter().map(Some).collect();
    TextLayout {
        lines: order
            .into_iter()
            .filter_map(|i| slots[i].take())
            .map(|l| OcrLine { words: l.words })
            .collect(),
    }
}

/// The widest gap in the projection of `set` on one axis (`span` gives a
/// box's start and end on it): `(width, end of the gap)`.
fn widest_gap(boxes: &[Rect], set: &[usize], span: fn(&Rect) -> (i32, i32)) -> Option<(i32, i32)> {
    let mut spans: Vec<(i32, i32)> = set.iter().map(|&i| span(&boxes[i])).collect();
    spans.sort_unstable();
    let mut best: Option<(i32, i32)> = None;
    let mut reach = spans.first()?.1;
    for &(start, end) in &spans[1..] {
        if start > reach && best.is_none_or(|(w, _)| start - reach > w) {
            best = Some((start - reach, start));
        }
        reach = reach.max(end);
    }
    best
}

fn xy_cut(boxes: &[Rect], mut set: Vec<usize>, out: &mut Vec<usize>, depth: u32) {
    if set.len() > 1 && depth < MAX_CUT_DEPTH {
        let gx = widest_gap(boxes, &set, |r| (r.x, r.right()));
        let gy = widest_gap(boxes, &set, |r| (r.y, r.bottom()));
        // (between columns, where)
        let cut = match (gx, gy) {
            (Some((wx, at)), Some((wy, _))) if wx >= wy => Some((true, at)),
            (Some((_, at)), None) => Some((true, at)),
            (_, Some((_, at))) => Some((false, at)),
            (None, None) => None,
        };
        if let Some((columns, at)) = cut {
            let start = |r: &Rect| if columns { r.x } else { r.y };
            let (first, second): (Vec<usize>, Vec<usize>) =
                set.into_iter().partition(|&i| start(&boxes[i]) < at);
            xy_cut(boxes, first, out, depth + 1);
            xy_cut(boxes, second, out, depth + 1);
            return;
        }
    }
    // Nothing separates these lines (they overlap both ways): top to bottom.
    set.sort_by_key(|&i| (boxes[i].y, boxes[i].x));
    out.extend(set);
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::scene::{AppIdentity, WindowKind};

    fn w(text: &str, x: i32, y: i32, width: i32, h: i32) -> OcrWord {
        OcrWord {
            text: text.into(),
            rect: Rect::new(x, y, width, h),
        }
    }

    fn texts(layout: &TextLayout) -> Vec<String> {
        layout
            .lines
            .iter()
            .map(|l| {
                l.words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    fn window(id: WindowId, z: u32, rect: Rect) -> WindowInfo {
        WindowInfo {
            id,
            pid: 1,
            rect,
            z,
            app: AppIdentity::default(),
            kind: WindowKind::Normal,
            url: None,
            private_browsing: Default::default(),
            foreground: false,
            verified: false,
            first_seen_ms: 0,
        }
    }

    #[test]
    fn words_form_lines_left_to_right() {
        let words = vec![
            w("world", 70, 11, 50, 14),
            w("second", 10, 40, 60, 14),
            w("hello", 10, 10, 50, 14),
            w("line", 80, 41, 40, 14),
        ];
        let layout = build_layout(words);
        assert_eq!(texts(&layout), vec!["hello world", "second line"]);
    }

    #[test]
    fn columns_are_separate_blocks() {
        // Left column: a 3-line block. Right column far away: another block.
        let words = vec![
            w("L1", 10, 10, 40, 14),
            w("R1", 600, 10, 40, 14),
            w("L2", 10, 30, 40, 14),
            w("R2", 600, 30, 40, 14),
            w("L3", 10, 50, 40, 14),
        ];
        let layout = build_layout(words);
        assert_eq!(texts(&layout), vec!["L1", "L2", "L3", "R1", "R2"]);
    }

    #[test]
    fn grid_cells_read_together_next_to_another_column() {
        // A 3 x 3 word grid (cells too far apart to be one line, rows too far
        // apart to stack) next to a card whose lines sit between the grid's
        // rows. The grid must not interleave with the card.
        let mut words = vec![w("Heading", 10, 0, 120, 10)];
        for row in 0..3 {
            for col in 0..3 {
                let text = format!("c{}", row * 3 + col + 1);
                words.push(w(&text, 10 + col * 110, 30 + row * 27, 60, 10));
            }
        }
        words.push(w("Card", 420, 0, 60, 10));
        words.push(w("verification", 420, 37, 100, 11));
        words.push(w("Server", 420, 72, 60, 10));
        let layout = build_layout(words);
        let order: Vec<String> = texts(&layout)
            .iter()
            .flat_map(|l| l.split(' ').map(String::from).collect::<Vec<_>>())
            .collect();
        let cells: Vec<usize> = (0..order.len())
            .filter(|&i| order[i].starts_with('c') && order[i].len() == 2)
            .collect();
        // All nine cells, one after the other (columns read whole).
        assert_eq!(cells.len(), 9, "{order:?}");
        assert_eq!(cells[8] - cells[0], 8, "{order:?}");
    }

    #[test]
    fn stacked_lines_keep_their_order() {
        // A key block: lines read top to bottom even with a right-aligned
        // line beside its first row.
        let words = vec![
            w("BEGIN", 10, 0, 80, 10),
            w("Copy", 400, 0, 40, 10),
            w("body1", 10, 18, 300, 10),
            w("body2", 10, 36, 300, 10),
            w("END", 10, 54, 80, 10),
        ];
        let order = texts(&build_layout(words));
        let pos = |s: &str| order.iter().position(|l| l == s).unwrap();
        assert!(pos("BEGIN") < pos("body1") && pos("body1") < pos("body2"));
        assert!(pos("body2") < pos("END"));
    }

    #[test]
    fn slight_baseline_jitter_stays_one_line() {
        let words = vec![
            w("4111", 10, 100, 40, 16),
            w("1111", 55, 102, 40, 16),
            w("1111", 100, 99, 40, 16),
            w("1111", 145, 101, 40, 16),
        ];
        let layout = build_layout(words);
        assert_eq!(layout.lines.len(), 1);
        assert_eq!(layout.lines[0].words.len(), 4);
    }

    #[test]
    fn empty_and_blank_words_dropped() {
        let layout = build_layout(vec![w(" ", 0, 0, 10, 10), w("x", 0, 0, 0, 10)]);
        assert!(layout.lines.is_empty());
    }

    #[test]
    fn assignment_uses_topmost_window() {
        let windows = vec![
            window(1, 0, Rect::new(100, 100, 200, 200)), // on top
            window(2, 1, Rect::new(0, 0, 1000, 1000)),
        ];
        let words = vec![
            w("top", 150, 150, 20, 10),
            w("under", 500, 500, 20, 10),
            w("nowhere", 2000, 2000, 20, 10),
        ];
        let groups = assign_to_windows(words, &windows, None);
        let find = |id: Option<WindowId>| {
            groups
                .iter()
                .find(|g| g.window == id)
                .map(|g| g.words.len())
                .unwrap_or(0)
        };
        assert_eq!(find(Some(1)), 1);
        assert_eq!(find(Some(2)), 1);
        assert_eq!(find(None), 1);
    }

    #[test]
    fn window_share_assigns_everything_to_shared_window() {
        let windows = vec![window(1, 0, Rect::new(0, 0, 100, 100))];
        let words = vec![w("a", 10, 10, 10, 10), w("b", 500, 500, 10, 10)];
        let groups = assign_to_windows(words, &windows, Some(9));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].window, Some(9));
        assert_eq!(groups[0].words.len(), 2);
    }
}
