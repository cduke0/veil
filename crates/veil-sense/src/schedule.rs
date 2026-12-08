//! OCR scheduling: which parts of a frame to read, in what order, and how
//! frames waiting for a busy OCR are queued (newer pixels win where areas
//! overlap; no dirty area is ever dropped).
//!
//! A dirty rect from capture is usually a few 64 px tiles. Reading only that
//! would cut words in half, so each dirty rect grows to an OCR region:
//! - horizontally to the bounds of the window under it (text runs along
//!   lines; window edges are natural text boundaries), or by a fixed margin
//!   over the desktop;
//! - vertically by a margin of about two lines;
//! - never into a moving picture capture holds back by its pace
//!   (`AnalysisFrame::paced`, game mode and skipping videos and gameplay):
//!   the context stops at its edge. The tiles along a held picture's edges
//!   are read as usual, and without this their context would take in the
//!   whole picture.
//!
//! Overlapping regions merge, unless the merged region would take in held
//! picture neither of them reads (they are then read apart, overlap and
//! all). Regions that stay apart are read apart, however
//! much of the frame they add up to: each is cut into pieces of its own
//! (`panes.rs`, `bands.rs`), and one region around all of them would hold
//! what lies between them as well. Regions over the foreground window get
//! priority 0 and are read (and reported) first.
//!
//! `analyzed` (what the engine is told was checked) is the dirty rects
//! themselves, not the grown regions: those rects were read with full
//! context around them (up to any held picture).

use veil_core::Rect;
use veil_core::config::{AppAction, Config};
use veil_core::frame::{AnalysisFrame, AnalysisKind};
use veil_core::scene::{WindowId, WindowInfo, WindowKind};

use crate::geom;

#[derive(Debug, Clone, Copy)]
pub struct PlanParams {
    /// Extra rows read above and below a dirty rect.
    pub v_margin: i32,
    /// Extra columns read left and right when no window is under the rect.
    pub h_margin: i32,
    /// Smallest region side (the engine needs some context).
    pub min_side: i32,
    /// Regions closer than this merge.
    pub merge_gap: i32,
}

impl Default for PlanParams {
    fn default() -> Self {
        Self {
            v_margin: 32,
            h_margin: 320,
            min_side: 48,
            merge_gap: 8,
        }
    }
}

/// What one analysis frame asks to have read.
#[derive(Debug, Clone, Copy)]
pub struct PlanInput<'a> {
    /// The frame's area.
    pub area: Rect,
    /// What changed inside it (empty: all of it).
    pub dirty: &'a [Rect],
    /// Moving pictures held back by their pace: context stops at them.
    pub paced: &'a [Rect],
}

/// One area to read.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrRegion {
    /// Desktop rect to read (inside the frame's area).
    pub rect: Rect,
    /// Desktop rects reported as checked once this region is read.
    pub analyzed: Vec<Rect>,
    /// 0 = read first (foreground window), 1 = after.
    pub priority: u8,
}

/// Plan the OCR regions for one frame.
pub fn plan_regions(
    input: PlanInput<'_>,
    windows: &[WindowInfo],
    foreground: Option<WindowId>,
    shared_window: Option<WindowId>,
    boost: bool,
    p: &PlanParams,
) -> Vec<OcrRegion> {
    let PlanInput { area, dirty, paced } = input;
    if area.is_empty() {
        return Vec::new();
    }
    if dirty.is_empty() {
        return vec![OcrRegion {
            rect: area,
            analyzed: vec![area],
            priority: 0,
        }];
    }
    let clipped = geom::clip_all(dirty, &area);
    if clipped.is_empty() {
        return Vec::new();
    }

    let mut regions: Vec<(Rect, Vec<Rect>)> = clipped
        .iter()
        .map(|d| (grow(d, &area, paced, windows, shared_window, p), vec![*d]))
        .collect();

    // Merge overlapping / touching regions until stable.
    loop {
        let mut merged_any = false;
        let mut i = 0;
        while i < regions.len() {
            let mut j = i + 1;
            while j < regions.len() {
                if geom::gap_between(&regions[i].0, &regions[j].0) <= p.merge_gap
                    && !takes_in_paced(&regions[i].0, &regions[j].0, paced)
                {
                    let (r, a) = regions.swap_remove(j);
                    regions[i].0 = regions[i].0.union(&r);
                    regions[i].1.extend(a);
                    merged_any = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
        if !merged_any {
            break;
        }
    }

    let fg_rect = foreground
        .and_then(|id| windows.iter().find(|w| w.id == id))
        .map(|w| w.rect);
    let mut out: Vec<OcrRegion> = regions
        .into_iter()
        .map(|(rect, analyzed)| {
            let first =
                boost || shared_window.is_some() || fg_rect.is_some_and(|f| f.intersects(&rect));
            let priority = if first { 0 } else { 1 };
            OcrRegion {
                rect,
                analyzed: geom::merge_close(&analyzed, 0),
                priority,
            }
        })
        .collect();
    out.sort_by_key(|r| (r.priority, r.rect.y, r.rect.x));
    out
}

/// Does the user's rule for this window's app throw away everything text
/// recognition could find in it? (The policy drops every OCR candidate in a
/// "never touch" app and in the ordinary windows of a "notifications only"
/// app, and covers an "always hide" app whole whatever is found.)
fn rule_discards_text(w: &WindowInfo, config: &Config) -> bool {
    let exe = w
        .app
        .exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&w.app.exe)
        .trim()
        .to_ascii_lowercase();
    match config.app_rule(&exe) {
        Some(AppAction::NeverTouch | AppAction::AlwaysHide) => true,
        Some(AppAction::NotificationsOnly) => !matches!(
            w.kind,
            WindowKind::Popup | WindowKind::Toast | WindowKind::AutofillPopup
        ),
        None => false,
    }
}

/// Reading `rect` would be wasted work: every word in it would belong to a
/// window whose app rule discards what OCR finds (see
/// [`rule_discards_text`]). True only when one such window holds the whole
/// rect and nothing above it reaches into it, so no word in the rect can
/// belong to any other window. `windows` is topmost first, as words are
/// assigned (`textlayout::assign_to_windows`).
pub fn reading_is_moot(
    rect: &Rect,
    windows: &[WindowInfo],
    shared_window: Option<WindowId>,
    config: &Config,
) -> bool {
    if config.app_rules.is_empty() || rect.is_empty() {
        return false;
    }
    if let Some(id) = shared_window {
        // Window shares: every word belongs to the shared window.
        return windows
            .iter()
            .find(|w| w.id == id)
            .is_some_and(|w| rule_discards_text(w, config));
    }
    for w in windows {
        if w.rect.contains(rect) {
            return rule_discards_text(w, config);
        }
        if w.rect.intersects(rect) {
            // Something else reaches into it: read it.
            return false;
        }
    }
    false
}

/// Grow one dirty rect into the region to read.
fn grow(
    d: &Rect,
    area: &Rect,
    paced: &[Rect],
    windows: &[WindowInfo],
    shared_window: Option<WindowId>,
    p: &PlanParams,
) -> Rect {
    let (cx, cy) = geom::center(d);
    let (mut left, mut right) = if shared_window.is_some() {
        (area.x, area.right())
    } else {
        match windows.iter().find(|w| w.rect.contains_point(cx, cy)) {
            Some(w) => (w.rect.x.min(d.x), w.rect.right().max(d.right())),
            None => (d.x - p.h_margin, d.right() + p.h_margin),
        }
    };
    let (mut top, mut bottom) = (d.y - p.v_margin, d.bottom() + p.v_margin);
    // The context stops at held pictures: first along the rect's own rows,
    // then above and below it, within the columns it now spans.
    for q in paced {
        if q.y < d.bottom() && q.bottom() > d.y {
            if q.right() <= d.x {
                left = left.max(q.right());
            } else if q.x >= d.right() {
                right = right.min(q.x);
            }
        }
    }
    for q in paced {
        if q.x < right && q.right() > left {
            if q.bottom() <= d.y {
                top = top.max(q.bottom());
            } else if q.y >= d.bottom() {
                bottom = bottom.min(q.y);
            }
        }
    }
    let grown = Rect::from_ltrb(left, top, right, bottom);
    let mut r = grown.intersect(area);
    // Enforce a minimum size, growing inside the area.
    if r.h < p.min_side {
        let need = p.min_side - r.h;
        r = Rect::from_ltrb(
            r.x,
            r.y - need / 2 - need % 2,
            r.right(),
            r.bottom() + need / 2,
        );
    }
    if r.w < p.min_side {
        let need = p.min_side - r.w;
        r = Rect::from_ltrb(
            r.x - need / 2 - need % 2,
            r.y,
            r.right() + need / 2,
            r.bottom(),
        );
    }
    r.intersect(area)
}

/// Would one region around `a` and `b` read held picture that neither of
/// them reads on its own?
fn takes_in_paced(a: &Rect, b: &Rect, paced: &[Rect]) -> bool {
    if paced.is_empty() {
        return false;
    }
    let u = a.union(b);
    paced.iter().any(|q| {
        let inside = u.intersect(q);
        !inside.is_empty() && !geom::covers(&[*a, *b], &inside)
    })
}

/// Most frames kept waiting for OCR. Frames only stay queued while some of
/// their dirty area isn't inside any newer frame, so this is rarely reached;
/// beyond it the oldest lowest-priority frame is dropped and capture's
/// verification sweep asks for that area again (it is still unverified).
pub const MAX_PENDING_FRAMES: usize = 8;

/// Dirty lists longer than this are compacted (over-approximated) so a busy
/// screen can't grow them without bound.
const MAX_DIRTY_RECTS: usize = 64;

/// A frame waiting for OCR, plus whether earlier work was deferred.
#[derive(Debug, Clone)]
pub struct PendingFrame {
    /// `dirty` is never empty here: "everything" is spelled out as `[area]`.
    pub frame: AnalysisFrame,
    /// Set when regions were put back because a round ran out of time: the
    /// next round reads everything at once so nothing starves.
    pub boost: bool,
}

/// Frames waiting for OCR. Never loses a dirty area.
///
/// Every analysis frame only carries the pixels of its own `area`. When a
/// newer frame arrives, the parts of older frames' dirty areas that lie
/// inside the newer frame's area move to it (newer pixels are read instead);
/// whatever lies outside stays queued with the older frame's pixels, which
/// are still current there (capture would have sent a newer frame for those
/// tiles otherwise). Frames are read oldest first within a priority, so no
/// area starves behind a stream of changes elsewhere; `Refresh` frames go
/// last and never take work from more urgent frames.
#[derive(Debug, Default)]
pub struct PendingQueue {
    /// Sorted by frame id, oldest first.
    frames: Vec<PendingFrame>,
    dropped: u64,
}

impl PendingQueue {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Frames dropped because the queue was full.
    #[cfg(test)]
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Something more urgent than a refresh is waiting.
    pub fn has_urgent(&self) -> bool {
        self.frames
            .iter()
            .any(|p| p.frame.kind.priority() > AnalysisKind::Refresh.priority())
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// Queue a new frame from capture.
    pub fn submit(&mut self, frame: AnalysisFrame) {
        let Some(mut new) = normalized(frame, false) else {
            return;
        };
        let prio = new.frame.kind.priority();
        for p in &mut self.frames {
            if p.frame.kind.priority() > prio {
                continue;
            }
            absorb(&mut new, p);
        }
        self.frames.retain(|p| !p.frame.dirty.is_empty());
        compact(&mut new.frame);
        let pos = self
            .frames
            .partition_point(|p| p.frame.frame <= new.frame.frame);
        self.frames.insert(pos, new);
        self.enforce_cap();
    }

    /// The next frame to read: the oldest of the most urgent kind.
    pub fn take(&mut self) -> Option<PendingFrame> {
        let best = self.frames.iter().map(|p| p.frame.kind.priority()).max()?;
        let i = self
            .frames
            .iter()
            .position(|p| p.frame.kind.priority() == best)?;
        Some(self.frames.remove(i))
    }

    /// Put rects of `current` (already taken) that weren't read back in line.
    /// Parts inside newer frames of at least the same priority are read from
    /// their newer pixels; the rest waits with `current`'s pixels.
    pub fn requeue(&mut self, current: &AnalysisFrame, rects: Vec<Rect>) {
        if rects.is_empty() {
            return;
        }
        let frame = AnalysisFrame {
            dirty: rects,
            ..current.clone()
        };
        let Some(mut back) = normalized(frame, true) else {
            return;
        };
        let prio = back.frame.kind.priority();
        for p in &mut self.frames {
            if p.frame.frame < back.frame.frame || p.frame.kind.priority() < prio {
                continue;
            }
            let inside = geom::clip_all(&back.frame.dirty, &p.frame.area);
            if inside.is_empty() {
                continue;
            }
            back.frame.dirty = geom::subtract_from_all(&back.frame.dirty, &p.frame.area);
            p.frame.dirty.extend(inside);
            p.boost = true;
            compact(&mut p.frame);
        }
        if back.frame.dirty.is_empty() {
            return;
        }
        compact(&mut back.frame);
        let pos = self
            .frames
            .partition_point(|p| p.frame.frame < back.frame.frame);
        self.frames.insert(pos, back);
        self.enforce_cap();
    }

    fn enforce_cap(&mut self) {
        while self.frames.len() > MAX_PENDING_FRAMES {
            let lowest = self
                .frames
                .iter()
                .map(|p| p.frame.kind.priority())
                .min()
                .unwrap_or(0);
            let Some(i) = self
                .frames
                .iter()
                .position(|p| p.frame.kind.priority() == lowest)
            else {
                return;
            };
            self.frames.remove(i);
            self.dropped += 1;
            tracing::debug!("OCR queue full; oldest frame left to capture's re-check");
        }
    }
}

/// Clip `dirty` to the area and spell "everything" out. `None` if nothing
/// of it is inside the image.
fn normalized(mut frame: AnalysisFrame, boost: bool) -> Option<PendingFrame> {
    let image = Rect::new(
        frame.area.x,
        frame.area.y,
        frame.image.width as i32,
        frame.image.height as i32,
    );
    let area = frame.area.intersect(&image);
    if area.is_empty() {
        return None;
    }
    frame.dirty = if frame.dirty.is_empty() {
        vec![area]
    } else {
        geom::clip_all(&frame.dirty, &area)
    };
    if frame.dirty.is_empty() {
        return None;
    }
    Some(PendingFrame { frame, boost })
}

/// Move the parts of `old`'s dirty area inside `new`'s area over to `new`.
fn absorb(new: &mut PendingFrame, old: &mut PendingFrame) {
    let inside = geom::clip_all(&old.frame.dirty, &new.frame.area);
    if inside.is_empty() {
        return;
    }
    old.frame.dirty = geom::subtract_from_all(&old.frame.dirty, &new.frame.area);
    new.frame.dirty.extend(inside);
    new.boost |= old.boost;
}

/// Keep dirty lists short: drop exact duplicates and rects inside others,
/// then merge neighbours (only ever growing the area, inside `area`).
fn compact(frame: &mut AnalysisFrame) {
    let d = &mut frame.dirty;
    d.retain(|r| !r.is_empty());
    d.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
    d.dedup();
    if d.len() > 1 {
        let all = d.clone();
        d.retain(|r| !all.iter().any(|o| o != r && o.contains(r)));
    }
    if d.len() > MAX_DIRTY_RECTS {
        *d = geom::clip_all(&geom::merge_close(d, 16), &frame.area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use veil_core::config::AppRule;
    use veil_core::frame::CpuImage;
    use veil_core::scene::AppIdentity;

    const AREA: Rect = Rect::new(0, 0, 1920, 1080);

    fn app_window(id: WindowId, rect: Rect, exe: &str, kind: WindowKind) -> WindowInfo {
        let mut w = window(id, rect);
        w.app.exe = exe.into();
        w.kind = kind;
        w
    }

    fn rules(rules: &[(&str, AppAction)]) -> Config {
        Config {
            app_rules: rules
                .iter()
                .map(|(exe, action)| AppRule {
                    exe: exe.to_string(),
                    action: *action,
                })
                .collect(),
            ..Config::default()
        }
    }

    #[test]
    fn reading_is_moot_only_when_one_ruled_window_owns_the_whole_rect() {
        let game = Rect::new(0, 0, 1920, 1080);
        let chat = Rect::new(1400, 200, 400, 600);
        let config = rules(&[("game.exe", AppAction::NeverTouch)]);
        // Topmost first: a chat window over the game.
        let windows = vec![
            app_window(2, chat, r"C:\Apps\chat.exe", WindowKind::Normal),
            app_window(1, game, r"C:\Games\Game.EXE", WindowKind::Normal),
        ];
        let inside_game = Rect::new(100, 100, 600, 300);
        assert!(reading_is_moot(&inside_game, &windows, None, &config));
        // The chat window's own content is read.
        assert!(!reading_is_moot(
            &Rect::new(1450, 250, 100, 100),
            &windows,
            None,
            &config
        ));
        // So is anything the chat window reaches into.
        assert!(!reading_is_moot(
            &Rect::new(1300, 250, 200, 100),
            &windows,
            None,
            &config
        ));
        // Not wholly inside the game (part of it is desktop): read.
        let wide = vec![app_window(
            1,
            Rect::new(0, 0, 800, 600),
            "game.exe",
            WindowKind::Normal,
        )];
        assert!(!reading_is_moot(
            &Rect::new(700, 100, 300, 100),
            &wide,
            None,
            &config
        ));
        // No rule, no windows, empty rect: read.
        assert!(!reading_is_moot(
            &inside_game,
            &windows,
            None,
            &Config::default()
        ));
        assert!(!reading_is_moot(&inside_game, &[], None, &config));
        assert!(!reading_is_moot(&Rect::default(), &windows, None, &config));
    }

    #[test]
    fn reading_is_moot_follows_each_rule_and_the_shared_window() {
        let r = Rect::new(0, 0, 800, 600);
        let inside = Rect::new(10, 10, 100, 100);
        let one = |kind| vec![app_window(7, r, "app.exe", kind)];
        let hide = rules(&[("app.exe", AppAction::AlwaysHide)]);
        assert!(reading_is_moot(
            &inside,
            &one(WindowKind::Normal),
            None,
            &hide
        ));
        // "Notifications only" keeps what is found in the app's popups.
        let notif = rules(&[("app.exe", AppAction::NotificationsOnly)]);
        assert!(reading_is_moot(
            &inside,
            &one(WindowKind::Normal),
            None,
            &notif
        ));
        assert!(!reading_is_moot(
            &inside,
            &one(WindowKind::Popup),
            None,
            &notif
        ));
        assert!(!reading_is_moot(
            &inside,
            &one(WindowKind::Toast),
            None,
            &notif
        ));
        // Window shares: all words belong to the shared window, whatever
        // else is on the desktop.
        let never = rules(&[("app.exe", AppAction::NeverTouch)]);
        let windows = vec![
            app_window(9, r, "other.exe", WindowKind::Normal),
            app_window(7, r, "app.exe", WindowKind::Normal),
        ];
        assert!(reading_is_moot(&inside, &windows, Some(7), &never));
        assert!(!reading_is_moot(&inside, &windows, Some(9), &never));
        assert!(!reading_is_moot(&inside, &windows, Some(1234), &never));
    }

    fn window(id: WindowId, rect: Rect) -> WindowInfo {
        WindowInfo {
            id,
            pid: 1,
            rect,
            z: 0,
            app: AppIdentity::default(),
            kind: WindowKind::Normal,
            url: None,
            private_browsing: Default::default(),
            foreground: false,
            verified: false,
            first_seen_ms: 0,
        }
    }

    fn frame(id: u64, dirty: Vec<Rect>) -> AnalysisFrame {
        AnalysisFrame {
            frame: id,
            captured_ms: id * 10,
            area: AREA,
            dirty,
            paced: Vec::new(),
            image: Arc::new(CpuImage::new(AREA.w as u32, AREA.h as u32)),
            kind: AnalysisKind::Changed,
        }
    }

    #[test]
    fn empty_dirty_reads_everything() {
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &[],
                paced: &[],
            },
            &[],
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rect, AREA);
        assert_eq!(r[0].analyzed, vec![AREA]);
    }

    #[test]
    fn dirty_tile_grows_to_window_width() {
        let windows = vec![window(5, Rect::new(100, 100, 800, 600))];
        let dirty = [Rect::new(400, 300, 64, 64)];
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &windows,
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rect, Rect::new(100, 268, 800, 128));
        assert_eq!(r[0].analyzed, vec![dirty[0]]);
    }

    #[test]
    fn dirty_over_desktop_uses_margin_and_clips() {
        let dirty = [Rect::new(10, 1060, 64, 20)];
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &[],
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 1);
        assert!(AREA.contains(&r[0].rect));
        assert_eq!(r[0].rect.x, 0);
        assert_eq!(r[0].rect.right(), 10 + 64 + 320);
        assert!(r[0].rect.h >= 48);
    }

    #[test]
    fn nearby_regions_merge_and_far_ones_dont() {
        let windows = vec![window(5, Rect::new(0, 0, 900, 1080))];
        let dirty = [
            Rect::new(100, 100, 64, 64),
            Rect::new(300, 150, 64, 64),
            Rect::new(100, 800, 64, 64),
        ];
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &windows,
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 2);
        let first = r.iter().find(|x| x.rect.y < 500).unwrap();
        assert_eq!(first.analyzed.len(), 2);
    }

    #[test]
    fn foreground_regions_go_first() {
        let windows = vec![
            window(1, Rect::new(0, 0, 900, 1080)),
            window(2, Rect::new(1000, 0, 900, 1080)),
        ];
        let dirty = [Rect::new(100, 100, 64, 64), Rect::new(1200, 900, 64, 64)];
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &windows,
            Some(2),
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].priority, 0);
        assert!(r[0].rect.x >= 1000);
        assert_eq!(r[1].priority, 1);
        // Boost flattens priorities.
        let b = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &windows,
            Some(2),
            None,
            true,
            &PlanParams::default(),
        );
        assert!(b.iter().all(|x| x.priority == 0));
    }

    #[test]
    fn large_dirty_union_reads_whole_frame() {
        let dirty: Vec<Rect> = (0..12).map(|i| Rect::new(0, i * 90, 1920, 64)).collect();
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &[],
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rect, AREA);
    }

    #[test]
    fn regions_that_stay_apart_are_read_apart_however_large() {
        // A window that changed all over, in a frame a little larger than
        // it: the region is the window's, not the frame's.
        let win = window(1, Rect::new(67, 40, 1502, 892));
        let area = Rect::new(0, 0, 1856, 960);
        let dirty = [Rect::new(64, 0, 64, 960), Rect::new(1536, 0, 64, 960)];
        let r = plan_regions(
            PlanInput {
                area,
                dirty: &dirty,
                paced: &[],
            },
            std::slice::from_ref(&win),
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rect, Rect::new(64, 0, 1536, 960));
        // Two changes far apart stay two regions.
        let dirty = [Rect::new(0, 0, 1920, 500), Rect::new(0, 700, 1920, 380)];
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &dirty,
                paced: &[],
            },
            &[],
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn window_share_reads_full_width() {
        let area = Rect::new(200, 100, 1000, 700);
        let dirty = [Rect::new(600, 400, 64, 64)];
        let r = plan_regions(
            PlanInput {
                area,
                dirty: &dirty,
                paced: &[],
            },
            &[],
            None,
            Some(7),
            false,
            &PlanParams::default(),
        );
        assert_eq!(r[0].rect.x, 200);
        assert_eq!(r[0].rect.right(), 1200);
        assert_eq!(r[0].priority, 0);
    }

    #[test]
    fn dirty_outside_area_is_ignored() {
        let r = plan_regions(
            PlanInput {
                area: AREA,
                dirty: &[Rect::new(5000, 5000, 10, 10)],
                paced: &[],
            },
            &[],
            None,
            None,
            false,
            &PlanParams::default(),
        );
        assert!(r.is_empty());
    }

    fn framed(id: u64, area: Rect, dirty: Vec<Rect>, kind: AnalysisKind) -> AnalysisFrame {
        AnalysisFrame {
            frame: id,
            captured_ms: id * 10,
            area,
            dirty,
            paced: Vec::new(),
            image: Arc::new(CpuImage::new(area.w.max(0) as u32, area.h.max(0) as u32)),
            kind,
        }
    }

    fn queued_dirty(q: &PendingQueue) -> Vec<Rect> {
        q.frames
            .iter()
            .flat_map(|p| p.frame.dirty.iter().copied())
            .collect()
    }

    #[test]
    fn newer_frames_take_over_dirty_areas_inside_them() {
        let mut q = PendingQueue::new();
        q.submit(frame(1, vec![Rect::new(0, 0, 10, 10)]));
        q.submit(frame(2, vec![Rect::new(100, 100, 10, 10)]));
        assert_eq!(q.len(), 1);
        let p = q.take().unwrap();
        assert_eq!(p.frame.frame, 2, "newest pixels win");
        assert_eq!(p.frame.dirty.len(), 2);
        assert!(q.take().is_none());

        // "Everything" is spelled out and absorbs what's inside it.
        q.submit(frame(3, vec![Rect::new(1, 1, 5, 5)]));
        q.submit(frame(4, vec![]));
        let p = q.take().unwrap();
        assert!(geom::covers(&p.frame.dirty, &AREA));
        assert!(q.is_empty());
    }

    #[test]
    fn dirty_areas_outside_a_newer_frame_stay_queued_with_their_own_pixels() {
        // The bug this replaces: capture sends one small area (a caret) and
        // then another far away (a clock); merging into the newer frame's
        // area dropped the caret for good.
        let mut q = PendingQueue::new();
        let caret = Rect::new(0, 0, 64, 64);
        let clock = Rect::new(1000, 500, 64, 64);
        q.submit(framed(1, caret, vec![caret], AnalysisKind::Changed));
        q.submit(framed(2, clock, vec![clock], AnalysisKind::Changed));
        assert_eq!(q.len(), 2);
        let first = q.take().unwrap();
        assert_eq!(
            (first.frame.frame, first.frame.dirty.clone()),
            (1, vec![caret])
        );
        let second = q.take().unwrap();
        assert_eq!((second.frame.frame, second.frame.dirty), (2, vec![clock]));
    }

    #[test]
    fn partly_overlapping_areas_split_the_older_dirty_area() {
        let mut q = PendingQueue::new();
        let a = Rect::new(0, 0, 300, 100);
        let b = Rect::new(200, 0, 300, 100);
        q.submit(framed(1, a, vec![a], AnalysisKind::Changed));
        q.submit(framed(2, b, vec![b], AnalysisKind::Changed));
        let old = q.take().unwrap();
        assert_eq!(old.frame.frame, 1);
        assert_eq!(old.frame.dirty, vec![Rect::new(0, 0, 200, 100)]);
        let new = q.take().unwrap();
        assert!(geom::covers(&new.frame.dirty, &b));
        assert_eq!(geom::union_area(&new.frame.dirty), b.area());
    }

    /// Tiny deterministic generator for the property test.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, n: i32) -> i32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % n.max(1) as u64) as i32
        }
    }

    #[test]
    fn no_dirty_area_is_ever_lost() {
        let mut rng = Lcg(7);
        for round in 0..500 {
            let mut q = PendingQueue::new();
            let mut submitted: Vec<Rect> = Vec::new();
            let mut taken: Vec<Rect> = Vec::new();
            // Stay under the cap: dropping is covered by its own test.
            for id in 1..MAX_PENDING_FRAMES as u64 {
                let x = rng.next(30) * 64;
                let y = rng.next(16) * 64;
                let area = Rect::new(x, y, (1 + rng.next(8)) * 64, (1 + rng.next(4)) * 64)
                    .intersect(&AREA);
                let mut dirty = Vec::new();
                for _ in 0..1 + rng.next(3) {
                    let d = Rect::new(
                        area.x + rng.next(area.w / 64) * 64,
                        area.y + rng.next(area.h / 64) * 64,
                        64,
                        64,
                    )
                    .intersect(&area);
                    dirty.push(d);
                }
                submitted.extend(dirty.iter().copied());
                q.submit(framed(id, area, dirty, AnalysisKind::Changed));
                if rng.next(4) == 0
                    && let Some(p) = q.take()
                {
                    // Half of a taken frame fails and comes back.
                    let (done, failed) = p.frame.dirty.split_at(p.frame.dirty.len() / 2);
                    taken.extend(done.iter().copied());
                    q.requeue(&p.frame, failed.to_vec());
                }
                let mut held = queued_dirty(&q);
                held.extend(taken.iter().copied());
                for s in &submitted {
                    assert!(
                        geom::covers(&held, s),
                        "round {round}: lost {s:?} after frame {id} (dropped {})",
                        q.dropped()
                    );
                }
                // Every queued dirty rect is inside its frame's pixels.
                for p in &q.frames {
                    for d in &p.frame.dirty {
                        assert!(p.frame.area.contains(d));
                    }
                }
            }
            assert_eq!(q.dropped(), 0);
        }
    }

    #[test]
    fn requeued_rects_prefer_newer_pixels_and_go_first() {
        let mut q = PendingQueue::new();
        q.submit(frame(
            5,
            vec![Rect::new(0, 0, 640, 64), Rect::new(0, 900, 640, 64)],
        ));
        let current = q.take().unwrap();
        // A newer frame arrives for the top band only.
        let top = Rect::new(0, 0, 1920, 128);
        q.submit(framed(
            6,
            top,
            vec![Rect::new(1000, 0, 64, 64)],
            AnalysisKind::Changed,
        ));
        // The round ran out of time for both bands.
        q.requeue(&current.frame, current.frame.dirty.clone());
        let first = q.take().unwrap();
        assert_eq!(first.frame.frame, 5, "older leftovers go first");
        assert_eq!(first.frame.dirty, vec![Rect::new(0, 900, 640, 64)]);
        assert!(first.boost);
        let second = q.take().unwrap();
        assert_eq!(second.frame.frame, 6);
        assert!(geom::covers(&second.frame.dirty, &Rect::new(0, 0, 640, 64)));
        assert!(second.boost);
        // Nothing to requeue: nothing queued.
        q.requeue(&current.frame, vec![]);
        assert!(q.is_empty());
    }

    #[test]
    fn refreshes_go_last_and_never_take_urgent_work() {
        let mut q = PendingQueue::new();
        let band = Rect::new(0, 0, 1920, 256);
        q.submit(framed(1, band, vec![], AnalysisKind::Refresh));
        let changed = Rect::new(64, 64, 64, 64);
        q.submit(framed(2, changed, vec![changed], AnalysisKind::Changed));
        // A newer refresh over the changed area doesn't take it.
        q.submit(framed(3, band, vec![], AnalysisKind::Refresh));
        assert!(q.has_urgent());
        let p = q.take().unwrap();
        assert_eq!((p.frame.frame, p.frame.kind), (2, AnalysisKind::Changed));
        assert!(!q.has_urgent());
        let p = q.take().unwrap();
        assert_eq!(
            p.frame.frame, 3,
            "the newer refresh took the older one's area"
        );
        assert!(q.is_empty());
        // A changed frame absorbs a refresh inside its area.
        q.submit(framed(4, band, vec![], AnalysisKind::Refresh));
        q.submit(framed(5, AREA, vec![], AnalysisKind::Recheck));
        assert_eq!(q.len(), 1);
        assert_eq!(q.take().unwrap().frame.kind, AnalysisKind::Recheck);
    }

    #[test]
    fn a_full_queue_drops_the_oldest_least_urgent_frame() {
        let mut q = PendingQueue::new();
        q.submit(framed(
            1,
            Rect::new(0, 1000, 64, 64),
            vec![],
            AnalysisKind::Refresh,
        ));
        for id in 2..=(MAX_PENDING_FRAMES as u64 + 2) {
            let r = Rect::new(id as i32 * 64, 0, 64, 64);
            q.submit(framed(id, r, vec![r], AnalysisKind::Changed));
        }
        assert_eq!(q.len(), MAX_PENDING_FRAMES);
        assert_eq!(q.dropped(), 2);
        assert!(
            q.frames
                .iter()
                .all(|p| p.frame.kind == AnalysisKind::Changed)
        );
        assert_eq!(q.take().unwrap().frame.frame, 3);
    }

    #[test]
    fn long_dirty_lists_are_compacted_without_shrinking() {
        let mut q = PendingQueue::new();
        let dirty: Vec<Rect> = (0..200)
            .map(|i| Rect::new((i % 25) * 70, (i / 25) * 70, 64, 64))
            .collect();
        q.submit(frame(1, dirty.clone()));
        let p = q.take().unwrap();
        assert!(p.frame.dirty.len() <= MAX_DIRTY_RECTS);
        for d in &dirty {
            assert!(geom::covers(&p.frame.dirty, d));
        }
    }

    /// The ring of tiles along a held video's edges (a window share): what
    /// a skipped video leaves to read.
    const VIDEO: Rect = Rect::new(320, 320, 640, 384);
    const RING: [Rect; 4] = [
        Rect::new(256, 256, 768, 64),
        Rect::new(256, 320, 64, 384),
        Rect::new(960, 320, 64, 384),
        Rect::new(256, 704, 768, 64),
    ];

    fn plan_share(dirty: &[Rect], paced: &[Rect]) -> Vec<OcrRegion> {
        let windows = [window(7, AREA)];
        plan_regions(
            PlanInput {
                area: AREA,
                dirty,
                paced,
            },
            &windows,
            None,
            Some(7),
            false,
            &PlanParams::default(),
        )
    }

    #[test]
    fn context_stops_at_a_held_picture() {
        let r = plan_share(&RING, &[VIDEO]);
        for region in &r {
            assert!(
                !region.rect.intersects(&VIDEO),
                "{:?} reads into the held video",
                region.rect
            );
        }
        // Every edge tile is still read, with context everywhere else: the
        // whole line beside the video and the rows above and below it.
        let read: Vec<Rect> = r.iter().map(|x| x.rect).collect();
        for d in &RING {
            assert!(geom::covers(&read, d));
        }
        let analyzed: Vec<Rect> = r.iter().flat_map(|x| x.analyzed.clone()).collect();
        assert_eq!(geom::union_area(&analyzed), geom::union_area(&RING));
        assert!(geom::covers(&read, &Rect::new(0, 400, 320, 64)));
        assert!(geom::covers(&read, &Rect::new(1024, 400, 896, 64)));
        assert!(geom::covers(&read, &Rect::new(0, 224, 1920, 32)));
    }

    #[test]
    fn without_held_pictures_the_edges_read_the_whole_video() {
        let r = plan_share(&RING, &[]);
        assert!(r.iter().any(|x| x.rect.contains(&VIDEO)));
    }

    #[test]
    fn changed_pixels_inside_a_held_picture_are_still_read() {
        // A rect carried over from an older frame can lie in what is held
        // now: it is read all the same, with its context.
        let d = Rect::new(448, 448, 64, 64);
        let r = plan_share(&[d], &[VIDEO]);
        let read: Vec<Rect> = r.iter().map(|x| x.rect).collect();
        assert!(geom::covers(&read, &d));
        assert!(r.iter().any(|x| x.rect.w == AREA.w));
    }

    #[test]
    fn held_pictures_elsewhere_change_nothing() {
        let windows = vec![window(5, Rect::new(100, 100, 800, 600))];
        let dirty = [Rect::new(400, 300, 64, 64)];
        let far = Rect::new(1200, 700, 400, 300);
        let plan = |paced: &[Rect]| {
            plan_regions(
                PlanInput {
                    area: AREA,
                    dirty: &dirty,
                    paced,
                },
                &windows,
                None,
                None,
                false,
                &PlanParams::default(),
            )
        };
        assert_eq!(plan(&[far]), plan(&[]));
    }
}
