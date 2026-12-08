//! Rectangle-set helpers used by scheduling and verification tracking.

use veil_core::Rect;

/// `a` minus `b`, as up to four disjoint rects (top band, bottom band, left
/// and right pieces of the middle band).
pub fn subtract(a: &Rect, b: &Rect) -> Vec<Rect> {
    if a.is_empty() {
        return Vec::new();
    }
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

/// Remove `cut` from every rect in `region`.
pub fn subtract_from_all(region: &[Rect], cut: &Rect) -> Vec<Rect> {
    region.iter().flat_map(|r| subtract(r, cut)).collect()
}

/// Intersect every rect in `region` with `clip`, dropping empties.
pub fn clip_all(region: &[Rect], clip: &Rect) -> Vec<Rect> {
    region
        .iter()
        .map(|r| r.intersect(clip))
        .filter(|r| !r.is_empty())
        .collect()
}

/// Turn an arbitrary list into disjoint rects covering the same area.
#[cfg(test)]
pub fn disjoint(rects: &[Rect]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for r in rects.iter().filter(|r| !r.is_empty()) {
        let mut pieces = vec![*r];
        for existing in &out {
            pieces = subtract_from_all(&pieces, existing);
            if pieces.is_empty() {
                break;
            }
        }
        out.extend(pieces);
    }
    out
}

/// Exact area of the union of `rects`.
#[cfg(test)]
pub fn union_area(rects: &[Rect]) -> i64 {
    disjoint(rects).iter().map(Rect::area).sum()
}

/// Is every point of `target` inside the union of `cover`?
pub fn covers(cover: &[Rect], target: &Rect) -> bool {
    let mut remaining = vec![*target];
    for c in cover {
        remaining = subtract_from_all(&remaining, c);
        if remaining.is_empty() {
            return true;
        }
    }
    remaining.is_empty()
}

/// Distance between two rects along the axis where they are furthest apart
/// (0 when they touch or overlap).
pub fn gap_between(a: &Rect, b: &Rect) -> i32 {
    let dx = (b.x - a.right()).max(a.x - b.right()).max(0);
    let dy = (b.y - a.bottom()).max(a.y - b.bottom()).max(0);
    dx.max(dy)
}

/// Merge rects that overlap, touch or sit within `gap` pixels of each other
/// into their bounding boxes, until nothing more merges.
pub fn merge_close(rects: &[Rect], gap: i32) -> Vec<Rect> {
    let mut out: Vec<Rect> = rects.iter().copied().filter(|r| !r.is_empty()).collect();
    loop {
        let mut merged_any = false;
        let mut i = 0;
        while i < out.len() {
            let mut j = i + 1;
            while j < out.len() {
                if gap_between(&out[i], &out[j]) <= gap {
                    let b = out.swap_remove(j);
                    out[i] = out[i].union(&b);
                    merged_any = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !merged_any {
            return out;
        }
    }
}

/// Intersection-over-union of two rects (0.0 when either is empty).
pub fn iou(a: &Rect, b: &Rect) -> f32 {
    let inter = a.intersect(b).area();
    if inter == 0 {
        return 0.0;
    }
    let union = a.area() + b.area() - inter;
    if union <= 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

/// Centre point of a rect.
pub fn center(r: &Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtract_middle_leaves_frame() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(3, 3, 4, 4);
        let pieces = subtract(&a, &b);
        assert_eq!(pieces.len(), 4);
        assert_eq!(pieces.iter().map(Rect::area).sum::<i64>(), 100 - 16);
        for p in &pieces {
            assert!(!p.intersects(&b));
            assert!(a.contains(p));
        }
    }

    #[test]
    fn subtract_disjoint_and_full() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(subtract(&a, &Rect::new(20, 20, 5, 5)), vec![a]);
        assert!(subtract(&a, &Rect::new(-1, -1, 12, 12)).is_empty());
    }

    #[test]
    fn union_area_counts_overlap_once() {
        let rects = [Rect::new(0, 0, 10, 10), Rect::new(5, 0, 10, 10)];
        assert_eq!(union_area(&rects), 150);
    }

    #[test]
    fn covers_needs_every_pixel() {
        let target = Rect::new(0, 0, 100, 20);
        let halves = [Rect::new(0, 0, 50, 20), Rect::new(50, 0, 50, 20)];
        assert!(covers(&halves, &target));
        let gappy = [Rect::new(0, 0, 49, 20), Rect::new(50, 0, 50, 20)];
        assert!(!covers(&gappy, &target));
    }

    #[test]
    fn merge_close_joins_neighbours_only() {
        let rects = [
            Rect::new(0, 0, 10, 10),
            Rect::new(14, 0, 10, 10),
            Rect::new(100, 100, 5, 5),
        ];
        let merged = merge_close(&rects, 5);
        assert_eq!(merged.len(), 2);
        assert!(merged.contains(&Rect::new(0, 0, 24, 10)));
        assert!(merged.contains(&Rect::new(100, 100, 5, 5)));
    }

    #[test]
    fn merge_close_is_transitive() {
        // a touches b, b touches c, a doesn't touch c.
        let rects = [
            Rect::new(0, 0, 10, 10),
            Rect::new(40, 0, 10, 10),
            Rect::new(10, 0, 30, 10),
        ];
        assert_eq!(merge_close(&rects, 0), vec![Rect::new(0, 0, 50, 10)]);
    }

    #[test]
    fn iou_basic() {
        let a = Rect::new(0, 0, 10, 10);
        assert!((iou(&a, &a) - 1.0).abs() < 1e-6);
        assert_eq!(iou(&a, &Rect::new(20, 0, 10, 10)), 0.0);
        let half = iou(&a, &Rect::new(5, 0, 10, 10));
        assert!((half - 50.0 / 150.0).abs() < 1e-6);
    }
}
