//! Desktop <-> source-local coordinate mapping, plus window placement math.
//!
//! Desktop rects (everything outside this crate) are virtual-desktop physical
//! pixels. Source-local rects are relative to the captured frame's top-left:
//! the monitor rect for screen shares, the window's DWM extended frame bounds
//! for window shares. If the captured content size differs from the desktop
//! rect (it normally doesn't for a per-monitor-DPI-aware v2 process), the
//! mapping scales.
//!
//! Rounding direction matters for safety: rects to **cover** round outward
//! (over-cover), rects that **verify** content round inward (never verify a
//! pixel nobody looked at).

use std::collections::VecDeque;

use veil_core::Rect;
use veil_core::scene::FrameId;

/// How one captured source maps to the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceMapping {
    /// Desktop rect of the source (monitor rect or DWM extended frame bounds).
    pub source: Rect,
    /// Captured content size in pixels.
    pub content_w: u32,
    pub content_h: u32,
}

impl SourceMapping {
    pub fn new(source: Rect, content_w: u32, content_h: u32) -> Self {
        Self {
            source,
            content_w,
            content_h,
        }
    }

    /// Identity-scale mapping: content is exactly the source rect.
    pub fn unscaled(source: Rect) -> Self {
        Self::new(source, source.w.max(0) as u32, source.h.max(0) as u32)
    }

    fn content_rect(&self) -> Rect {
        Rect::new(0, 0, self.content_w as i32, self.content_h as i32)
    }

    fn is_unscaled(&self) -> bool {
        self.source.w == self.content_w as i32 && self.source.h == self.content_h as i32
    }

    fn scale(&self) -> (f64, f64) {
        let sx = if self.source.w > 0 {
            self.content_w as f64 / self.source.w as f64
        } else {
            1.0
        };
        let sy = if self.source.h > 0 {
            self.content_h as f64 / self.source.h as f64
        } else {
            1.0
        };
        (sx, sy)
    }

    /// Desktop rect -> local rect to cover (rounded outward, clipped to the
    /// content). `None` if it misses the source entirely.
    pub fn cover_to_local(&self, desktop: &Rect) -> Option<Rect> {
        if desktop.is_empty() {
            return None;
        }
        let local = if self.is_unscaled() {
            desktop.offset(-self.source.x, -self.source.y)
        } else {
            let (sx, sy) = self.scale();
            let x0 = ((desktop.x - self.source.x) as f64 * sx).floor() as i32;
            let y0 = ((desktop.y - self.source.y) as f64 * sy).floor() as i32;
            let x1 = ((desktop.right() - self.source.x) as f64 * sx).ceil() as i32;
            let y1 = ((desktop.bottom() - self.source.y) as f64 * sy).ceil() as i32;
            Rect::from_ltrb(x0, y0, x1, y1)
        };
        let clipped = local.intersect(&self.content_rect());
        (!clipped.is_empty()).then_some(clipped)
    }

    /// Desktop rect -> local rect that was verified (rounded inward).
    pub fn verified_to_local(&self, desktop: &Rect) -> Option<Rect> {
        if desktop.is_empty() {
            return None;
        }
        let local = if self.is_unscaled() {
            desktop.offset(-self.source.x, -self.source.y)
        } else {
            let (sx, sy) = self.scale();
            let x0 = ((desktop.x - self.source.x) as f64 * sx).ceil() as i32;
            let y0 = ((desktop.y - self.source.y) as f64 * sy).ceil() as i32;
            let x1 = ((desktop.right() - self.source.x) as f64 * sx).floor() as i32;
            let y1 = ((desktop.bottom() - self.source.y) as f64 * sy).floor() as i32;
            Rect::from_ltrb(x0, y0, x1, y1)
        };
        let clipped = local.intersect(&self.content_rect());
        (!clipped.is_empty()).then_some(clipped)
    }

    /// Local rect -> desktop rect (rounded outward).
    pub fn local_to_desktop(&self, local: &Rect) -> Rect {
        if self.is_unscaled() {
            return local.offset(self.source.x, self.source.y);
        }
        let (sx, sy) = self.scale();
        let x0 = (local.x as f64 / sx).floor() as i32 + self.source.x;
        let y0 = (local.y as f64 / sy).floor() as i32 + self.source.y;
        let x1 = (local.right() as f64 / sx).ceil() as i32 + self.source.x;
        let y1 = (local.bottom() as f64 / sy).ceil() as i32 + self.source.y;
        Rect::from_ltrb(x0, y0, x1, y1)
    }
}

/// Which mapping applied to which frames. Window shares move; held-back
/// frames, analysis frames and late verifications must use the mapping that
/// was current when *their* frame was captured.
#[derive(Debug, Clone, Default)]
pub struct MappingHistory {
    /// (first frame, mapping), ascending by frame.
    entries: VecDeque<(FrameId, SourceMapping)>,
}

impl MappingHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Record the mapping for `frame` (and later frames) if it changed.
    pub fn record(&mut self, frame: FrameId, mapping: SourceMapping) {
        if self.entries.back().map(|(_, m)| *m) == Some(mapping) {
            return;
        }
        while self.entries.back().is_some_and(|(f, _)| *f >= frame) {
            self.entries.pop_back();
        }
        self.entries.push_back((frame, mapping));
    }

    /// Mapping in effect for `frame` (the oldest known one for older frames).
    pub fn at(&self, frame: FrameId) -> Option<SourceMapping> {
        self.entries
            .iter()
            .rev()
            .find(|(f, _)| *f <= frame)
            .or_else(|| self.entries.front())
            .map(|(_, m)| *m)
    }

    pub fn latest(&self) -> Option<SourceMapping> {
        self.entries.back().map(|(_, m)| *m)
    }

    /// Forget mappings no frame >= `oldest_live` can need.
    pub fn prune(&mut self, oldest_live: FrameId) {
        while self.entries.len() > 1 && self.entries[1].0 <= oldest_live {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Largest Windows window coordinate we place anything at (window positions
/// travel through 16-bit fields in some messages).
pub const MAX_WINDOW_COORD: i32 = 32_000;

/// Where to put the output window so no part of it is on any monitor:
/// just right of the virtual desktop, or just left of it if that would
/// overflow the coordinate range. `margin` keeps shadows and rounding off-screen.
pub fn offscreen_origin(virtual_desktop: &Rect, w: i32, h: i32, margin: i32) -> (i32, i32) {
    let right = virtual_desktop.right() + margin;
    let y = virtual_desktop.y;
    if right + w <= MAX_WINDOW_COORD {
        return (right, y);
    }
    let left = virtual_desktop.x - margin - w;
    if left >= -MAX_WINDOW_COORD {
        return (left, y);
    }
    // Both sides overflow (absurd virtual desktops): below it.
    (
        virtual_desktop.x,
        (virtual_desktop.bottom() + margin).min(MAX_WINDOW_COORD - h),
    )
}

/// Biggest rect with `content`'s aspect ratio centered in `target` (letterbox).
pub fn letterbox(target_w: u32, target_h: u32, content_w: u32, content_h: u32) -> Rect {
    if target_w == 0 || target_h == 0 || content_w == 0 || content_h == 0 {
        return Rect::new(0, 0, target_w as i32, target_h as i32);
    }
    let sx = target_w as f64 / content_w as f64;
    let sy = target_h as f64 / content_h as f64;
    let s = sx.min(sy);
    let w = ((content_w as f64 * s).round() as i32).clamp(1, target_w as i32);
    let h = ((content_h as f64 * s).round() as i32).clamp(1, target_h as i32);
    Rect::new((target_w as i32 - w) / 2, (target_h as i32 - h) / 2, w, h)
}

/// Where a desktop point lands on the viewer preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewHit {
    /// Not on the preview window: the point stands for itself.
    Outside,
    /// On the preview's picture, over this desktop point of what it shows.
    Shows(i32, i32),
    /// On the preview window but over nothing it shows (letterbox bars, its
    /// frame, nothing captured): the desktop behind it is hidden from the
    /// user there, so the point stands for nothing.
    Blank,
}

/// [`PreviewHit`] for desktop point (`x`, `y`): `window` is the preview
/// window's bounds, `client` its image area and `source` what it shows
/// (`None`: nothing captured).
pub fn preview_hit(window: Rect, client: Rect, source: Option<Rect>, x: i32, y: i32) -> PreviewHit {
    if !window.contains_point(x, y) && !client.contains_point(x, y) {
        return PreviewHit::Outside;
    }
    match source.and_then(|s| preview_to_desktop(client, s, x, y)) {
        Some((dx, dy)) => PreviewHit::Shows(dx, dy),
        None => PreviewHit::Blank,
    }
}

/// A point on the viewer preview (`client`: where the preview's image area
/// is on the desktop) to the desktop point it shows of `source` (the
/// captured desktop rect). The preview letterboxes the output the same way
/// [`letterbox`] does; points on the bars or outside the preview map to
/// `None`.
pub fn preview_to_desktop(client: Rect, source: Rect, x: i32, y: i32) -> Option<(i32, i32)> {
    if source.is_empty() || client.is_empty() || !client.contains_point(x, y) {
        return None;
    }
    let vp = letterbox(
        client.w as u32,
        client.h as u32,
        source.w as u32,
        source.h as u32,
    );
    let (lx, ly) = (x - client.x - vp.x, y - client.y - vp.y);
    if lx < 0 || ly < 0 || lx >= vp.w || ly >= vp.h {
        return None;
    }
    // The centre of the preview pixel, in source pixels.
    let sx = ((f64::from(lx) + 0.5) * f64::from(source.w) / f64::from(vp.w)).floor() as i32;
    let sy = ((f64::from(ly) + 0.5) * f64::from(source.h) / f64::from(vp.h)).floor() as i32;
    Some((
        source.x + sx.clamp(0, source.w - 1),
        source.y + sy.clamp(0, source.h - 1),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_points_map_to_what_they_show() {
        // A 1920x1080 monitor at (-1920, 0) shown in a 480x300 preview at
        // (100, 50): letterboxed to 480x270, 15 px bars top and bottom.
        let source = Rect::new(-1920, 0, 1920, 1080);
        let client = Rect::new(100, 50, 480, 300);
        assert_eq!(
            preview_to_desktop(client, source, 100, 65),
            Some((-1920 + 2, 2))
        );
        assert_eq!(
            preview_to_desktop(client, source, 100 + 240, 65 + 135),
            Some((-1920 + 962, 542))
        );
        assert_eq!(
            preview_to_desktop(client, source, 579, 334),
            Some((-2, 1078)),
            "the last preview pixel shows the last 4x4 block"
        );
        assert_eq!(preview_to_desktop(client, source, 300, 55), None, "bar");
        assert_eq!(preview_to_desktop(client, source, 300, 340), None, "bar");
        assert_eq!(preview_to_desktop(client, source, 99, 100), None, "outside");
        assert_eq!(
            preview_to_desktop(client, Rect::new(0, 0, 0, 0), 200, 100),
            None
        );
        // Same size: one to one.
        let same = Rect::new(0, 0, 800, 600);
        assert_eq!(
            preview_to_desktop(same, Rect::new(1000, 200, 800, 600), 10, 20),
            Some((1010, 220))
        );
    }

    #[test]
    fn preview_hits_say_what_the_user_saw_there() {
        let source = Rect::new(-1920, 0, 1920, 1080);
        let client = Rect::new(100, 50, 480, 300);
        let window = Rect::new(92, 20, 496, 338);
        let hit = |x, y| preview_hit(window, client, Some(source), x, y);
        assert_eq!(hit(10, 10), PreviewHit::Outside);
        assert_eq!(hit(100, 65), PreviewHit::Shows(-1920 + 2, 2));
        // The letterbox bar and the window's own frame show nothing.
        assert_eq!(hit(300, 55), PreviewHit::Blank);
        assert_eq!(hit(300, 30), PreviewHit::Blank);
        assert_eq!(hit(95, 200), PreviewHit::Blank);
        // Nothing captured: the whole preview is blank.
        assert_eq!(
            preview_hit(window, client, None, 300, 200),
            PreviewHit::Blank
        );
    }

    #[test]
    fn unscaled_mapping_offsets_and_clips() {
        let m = SourceMapping::unscaled(Rect::new(-1920, 0, 1920, 1080));
        assert_eq!(
            m.cover_to_local(&Rect::new(-1900, 10, 100, 50)),
            Some(Rect::new(20, 10, 100, 50))
        );
        // Partly outside: clipped.
        assert_eq!(
            m.cover_to_local(&Rect::new(-50, 1000, 200, 200)),
            Some(Rect::new(1870, 1000, 50, 80))
        );
        // Entirely on another monitor.
        assert_eq!(m.cover_to_local(&Rect::new(0, 0, 100, 100)), None);
        assert_eq!(
            m.local_to_desktop(&Rect::new(20, 10, 100, 50)),
            Rect::new(-1900, 10, 100, 50)
        );
    }

    #[test]
    fn scaled_mapping_rounds_outward_for_covers_and_inward_for_verification() {
        // Content is 2x the desktop rect (e.g. a DPI-virtualized window).
        let m = SourceMapping::new(Rect::new(100, 100, 50, 50), 100, 100);
        let d = Rect::new(101, 101, 3, 3);
        assert_eq!(m.cover_to_local(&d), Some(Rect::new(2, 2, 6, 6)));
        // Content is 2/3 of the desktop rect.
        let m = SourceMapping::new(Rect::new(0, 0, 300, 300), 200, 200);
        let d = Rect::new(10, 10, 20, 20); // 6.67..20 in local space
        assert_eq!(m.cover_to_local(&d), Some(Rect::new(6, 6, 14, 14)));
        assert_eq!(m.verified_to_local(&d), Some(Rect::new(7, 7, 13, 13)));
        let back = m.local_to_desktop(&Rect::new(6, 6, 14, 14));
        assert!(back.contains(&d));
    }

    #[test]
    fn history_picks_mapping_per_frame() {
        let a = SourceMapping::unscaled(Rect::new(0, 0, 100, 100));
        let b = SourceMapping::unscaled(Rect::new(50, 0, 100, 100));
        let mut h = MappingHistory::new();
        assert_eq!(h.at(1), None);
        h.record(1, a);
        h.record(2, a); // unchanged: no new entry
        h.record(5, b);
        assert_eq!(h.len(), 2);
        assert_eq!(h.at(1), Some(a));
        assert_eq!(h.at(4), Some(a));
        assert_eq!(h.at(5), Some(b));
        assert_eq!(h.at(99), Some(b));
        assert_eq!(h.at(0), Some(a)); // older than history: oldest
        h.prune(6);
        assert_eq!(h.len(), 1);
        assert_eq!(h.at(6), Some(b));
    }

    #[test]
    fn offscreen_never_overlaps_desktop() {
        let vd = Rect::new(-1920, 0, 1920 + 2560, 1440);
        let (x, y) = offscreen_origin(&vd, 2560, 1440, 64);
        let placed = Rect::new(x, y, 2560, 1440);
        assert!(!placed.intersects(&vd));
        assert_eq!((x, y), (2560 + 64, 0));
        // Huge desktop: falls back to the left side.
        let vd = Rect::new(0, 0, 30_000, 2160);
        let (x, _) = offscreen_origin(&vd, 3840, 2160, 64);
        assert!(x + 3840 <= 0);
        assert!(!Rect::new(x, 0, 3840, 2160).intersects(&vd));
    }

    #[test]
    fn letterbox_keeps_aspect() {
        assert_eq!(letterbox(480, 270, 3840, 2160), Rect::new(0, 0, 480, 270));
        assert_eq!(letterbox(400, 400, 1920, 1080), Rect::new(0, 87, 400, 225));
        assert_eq!(letterbox(400, 100, 1000, 1000), Rect::new(150, 0, 100, 100));
    }
}
