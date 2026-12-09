//! What the engine currently knows about the screen, and how it turns that
//! into a `RegionSnapshot` for the compositor.
//!
//! Inputs and how they're kept:
//! - **Windows** (`SenseUpdate::Windows`): replaced wholesale.
//! - **Live candidates** (UIA, window classification): replaced per source.
//! - **OCR candidates**: an OCR result for frame *F* replaces older OCR
//!   candidates that lie fully inside the analyzed rects. New candidates are
//!   stored relative to their window, so they follow window moves until the
//!   area is rescanned.
//! - **Discord DOM regions**: CSS pixels relative to Discord's client area,
//!   mapped to desktop pixels with the window's client origin and the dpr.
//!   Re-mapped when the Discord window moves.
//! - **Discord windows pending**: a Discord window whose mod hasn't said
//!   what it shows (it just attached, isn't measuring, or lost its pipe
//!   while the window is open) is covered whole as `Unverified` until it
//!   does. Fail closed: a DM can't slip through while the gate is unknown.
//! - **Manual hides** for this session.
//! - **Reveals** for this session (click to reveal): OCR finds the user
//!   uncovered, by candidate id. A reveal follows its find (scrolling,
//!   window moves) and survives re-reads of unchanged content; it ends when
//!   the pixels under it change ([`Scene::content_changed`]).
//!
//! **Stamping.** Every input carries the frame its content came from (OCR:
//! the analyzed frame; everything else: the newest captured frame when it
//! arrived). A snapshot is stamped with the newest of those, which is what the
//! temporal model in docs/architecture.md needs: a snapshot must be valid for
//! every frame at or after its stamp. Stamping a mix of inputs with an older
//! frame could under-cover; stamping newer only ever over-covers.
//!
//! **Motion.** The compositor carries a snapshot's OCR regions from its stamp
//! along the content's motion (scrolling), so OCR candidates must be where
//! their content is *at the stamp*, not where it was when it was read. The
//! scene keeps every OCR candidate (and an incoming result's analyzed rects)
//! at one motion frame, [`Scene::motion_at`], moved forward with the
//! capture's motion log before each evaluation. Without complete motion
//! information they stay where they are (the behaviour without motion).
//! Candidates of a window that is being dragged are left to the window
//! anchor, so a drag isn't applied twice.

use std::collections::BTreeMap;

use veil_capture::motion::{Dir, MotionSpan, MotionStep, follow_pieces, follow_steps, track_area};
use veil_core::scene::{
    Candidate, CandidateSource, FrameId, ManualHide, PrivateBrowsing, Region, RegionSnapshot,
    SeeThroughWindow, WindowId, WindowInfo, WindowKind,
};
use veil_core::{Category, Rect};
use veil_protocol::CssRect;

use crate::components::PolicyEngine;

/// Bound on stored OCR candidates; beyond it the oldest are dropped. Far above
/// anything a real screen produces.
const MAX_OCR: usize = 20_000;

/// Frames after a window moved during which motion inside it is assumed to
/// be the drag itself (the window anchor moves its candidates instead).
const DRAG_FRAMES: FrameId = 90;

/// At most this many things revealed at once; the oldest is covered again.
pub const MAX_REVEALS: usize = 32;

/// How much of another find has to lie on a revealed one for the two to be
/// the same thing (see [`same_as_revealed`]).
const SAME_THING_OVERLAP: f64 = 0.6;

/// What clicking a covered spot to reveal it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealPick {
    /// This detection is shown from now on, until it changes.
    Revealed(Category),
    /// Nothing Veil hides is there.
    Nothing,
    /// Never revealed: password fields, password managers, always-hidden
    /// apps, sites and links, private windows, secrets-vault values.
    NotAllowed(Category),
    /// A cover reveal can't lift: "checking" areas, whole-window covers,
    /// Discord's own areas, the user's own hides, the Spotlight curtain,
    /// and things only found in an app's text.
    Unsupported(Category),
}

/// Can no reveal ever lift this region?
fn never_revealed(r: &Region) -> bool {
    r.source == CandidateSource::Uia || never_revealed_kind(r.category)
}

/// Kinds of thing no reveal ever lifts (nor a "not sure" Show).
fn never_revealed_kind(c: Category) -> bool {
    matches!(
        c,
        Category::Password
            | Category::PasswordManager
            | Category::BlockedApp
            | Category::BlockedSite
            | Category::PrivateWindow
            | Category::VaultSecret
    )
}

/// Text Veil found on the screen (or in an app's text), as one thing.
fn revealable(r: &Region) -> bool {
    matches!(r.source, CandidateSource::Ocr | CandidateSource::UiaText)
        && r.category.counts_as_hidden()
        && r.category != Category::Manual
}

/// Is the find at `other` the same thing as the revealed find at `found`
/// (read again, or by the app's text)? Only when it reaches no further than
/// about a character past `found` on any side, so lifting it can't show
/// anything beside it, and lies mostly on it. An app's text box holding two
/// emails is not the same thing as one of them.
fn same_as_revealed(found: &Rect, other: &Rect) -> bool {
    if other.is_empty() {
        return false;
    }
    let h = found.h.max(1);
    let (mx, my) = (h.max(4), (h / 2).max(4));
    let reach = Rect::from_ltrb(
        found.x - mx,
        found.y - my,
        found.right() + mx,
        found.bottom() + my,
    );
    reach.contains(other)
        && found.intersect(other).area() as f64 >= SAME_THING_OVERLAP * other.area() as f64
}

/// Where a stored OCR candidate sits.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Anchor {
    Desktop(Rect),
    /// Relative to a window's top-left; `last` is where it was last seen.
    Window {
        window: WindowId,
        offset: Rect,
        last: Rect,
    },
}

impl Anchor {
    fn rect(&self) -> Rect {
        match self {
            Anchor::Desktop(r) => *r,
            Anchor::Window { last, .. } => *last,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct StoredOcr {
    /// The candidate this is a piece of. Motion can split one candidate
    /// into pieces; they are kept next to each other and carried together.
    id: u64,
    frame: FrameId,
    category: Category,
    confidence: f32,
    window: Option<WindowId>,
    anchor: Anchor,
}

/// Discord DOM regions from one Discord window, in CSS pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct DomSet {
    pub dpr: f64,
    pub regions: Vec<(CssRect, Category)>,
    /// Desktop position of Discord's client area (None = unknown, not shown).
    pub origin: Option<(i32, i32)>,
}

/// What the browser extension reports for one browser window, placed on
/// the desktop (see `engine/browser.rs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrowserSet {
    /// Each top-level window it is placed on, with its page area (desktop
    /// pixels). More than one when the report can't be told apart: then it
    /// covers on all of them.
    pub placements: Vec<(WindowId, Rect)>,
    pub dpr: f64,
    /// Things to cover in the page: CSS px relative to the page area.
    pub hits: Vec<(CssRect, Category, f32)>,
    /// Things to cover outside the page (a private link's toolbar band),
    /// desktop pixels.
    pub fixed: Vec<(WindowId, Rect, Category, f32)>,
}

/// A browser window's address and private mode as the extension reports
/// them. Never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserInfo {
    pub url: Option<String>,
    pub private_browsing: PrivateBrowsing,
}

#[derive(Debug, Default)]
pub struct Scene {
    windows: Vec<WindowInfo>,
    windows_seen: bool,
    /// Windows that don't hide what's under them (`SenseUpdate::SeeThrough`),
    /// for Spotlight.
    see_through: Vec<SeeThroughWindow>,
    live: Vec<(CandidateSource, Vec<Candidate>)>,
    dom: BTreeMap<WindowId, DomSet>,
    /// Discord windows covered whole until their mod reports; the rect is the
    /// window's bounds when marked, used when sensing doesn't list it.
    dom_pending: BTreeMap<WindowId, Option<Rect>>,
    /// Browser extension reports, by (connection, the browser's window id).
    browser: BTreeMap<(u64, i64), BrowserSet>,
    /// Addresses and private modes the extension reports, by top-level
    /// window: they replace what sensing found.
    browser_info: BTreeMap<WindowId, BrowserInfo>,
    ocr: Vec<StoredOcr>,
    /// The last [`StoredOcr::id`] given out.
    ocr_ids: u64,
    manual: Vec<ManualHide>,
    /// OCR finds the user revealed (`StoredOcr::id`), oldest first.
    revealed: Vec<u64>,
    /// For each revealed find, the frame whose pixels it was first read
    /// from (kept when a re-read takes a reveal over). Capture covers it
    /// again once anything new shows up there after that frame.
    revealed_since: BTreeMap<u64, FrameId>,
    stamp: FrameId,
    dirty: bool,
    /// The frame OCR candidate positions refer to.
    motion_at: FrameId,
    /// When each window last moved.
    moved_at: BTreeMap<WindowId, FrameId>,
}

fn anchor_for(rect: Rect, window: Option<WindowId>, windows: &[WindowInfo]) -> Anchor {
    match window.and_then(|id| windows.iter().find(|w| w.id == id)) {
        Some(w) => Anchor::Window {
            window: w.id,
            offset: rect.offset(-w.rect.x, -w.rect.y),
            last: rect,
        },
        None => Anchor::Desktop(rect),
    }
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    /// Newest content frame of anything in the scene.
    pub fn stamp(&self) -> FrameId {
        self.stamp
    }

    /// Something changed since the last evaluation.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// Record that something changed as of `frame`.
    pub fn touch(&mut self, frame: FrameId) {
        self.stamp = self.stamp.max(frame);
        self.dirty = true;
    }

    /// Sensing has reported the window list at least once.
    pub fn primed(&self) -> bool {
        self.windows_seen
    }

    pub fn windows(&self) -> &[WindowInfo] {
        &self.windows
    }

    pub fn window(&self, id: WindowId) -> Option<&WindowInfo> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// Sensing's see-through windows (only Spotlight uses them).
    pub fn set_see_through(&mut self, list: Vec<SeeThroughWindow>, frame: FrameId) {
        if self.see_through != list {
            self.see_through = list;
            self.touch(frame);
        }
    }

    pub fn set_windows(&mut self, windows: Vec<WindowInfo>, frame: FrameId) {
        for w in &windows {
            let before = self.windows.iter().find(|o| o.id == w.id);
            if before.is_some_and(|o| (o.rect.x, o.rect.y) != (w.rect.x, w.rect.y)) {
                self.moved_at.insert(w.id, frame);
            }
        }
        self.moved_at
            .retain(|id, _| windows.iter().any(|w| w.id == *id));
        self.windows = windows;
        self.windows_seen = true;
        Self::apply_browser_info(&mut self.windows, &self.browser_info);
        // OCR candidates follow their windows.
        for o in &mut self.ocr {
            if let Anchor::Window {
                window,
                offset,
                last,
            } = &mut o.anchor
                && let Some(w) = self.windows.iter().find(|w| w.id == *window)
            {
                *last = offset.offset(w.rect.x, w.rect.y);
            }
        }
        self.touch(frame);
    }

    /// Full replacement of one live source's candidates.
    pub fn set_live(
        &mut self,
        source: CandidateSource,
        candidates: Vec<Candidate>,
        frame: FrameId,
    ) {
        match self.live.iter_mut().find(|(s, _)| *s == source) {
            Some((_, c)) => *c = candidates,
            None => self.live.push((source, candidates)),
        }
        self.touch(frame);
    }

    /// The frame OCR candidate positions refer to.
    pub fn motion_at(&self) -> FrameId {
        self.motion_at
    }

    /// Is motion inside `window` probably the window being dragged?
    fn dragging(&self, window: Option<WindowId>, since: FrameId) -> bool {
        window
            .and_then(|w| self.moved_at.get(&w))
            .is_some_and(|&f| f + DRAG_FRAMES > since)
    }

    /// Carry OCR candidates from [`Self::motion_at`] to `to` along `span`
    /// (the capture's motion from `motion_at` on). Without complete motion
    /// they stay where they are.
    pub fn follow_motion(&mut self, span: &MotionSpan, to: FrameId) {
        let from = self.motion_at;
        if to <= from {
            return;
        }
        self.motion_at = to;
        let Some(steps) = span.between(from, to) else {
            return;
        };
        if steps.is_empty() {
            return;
        }
        let touched = |r: &Rect, s: &MotionStep| {
            let (dx, dy) = (s.dx, s.dy);
            s.dst
                .iter()
                .any(|d| d.intersects(r) || d.offset(-dx, -dy).intersects(r))
        };
        let stored = std::mem::take(&mut self.ocr);
        let mut out = Vec::with_capacity(stored.len());
        // One candidate at a time, all its pieces together: pieces carried
        // apart would never be joined again, and every step could add to
        // them.
        for group in stored.chunk_by(|a, b| a.id == b.id) {
            let first = &group[0];
            let rects: Vec<Rect> = group.iter().map(|o| o.anchor.rect()).collect();
            let moved = rects.iter().any(|r| steps.iter().any(|s| touched(r, s)));
            if !moved || self.dragging(first.window, from) {
                out.extend_from_slice(group);
                continue;
            }
            for piece in follow_pieces(rects, &steps) {
                out.push(StoredOcr {
                    anchor: anchor_for(piece, first.window, &self.windows),
                    ..first.clone()
                });
            }
            self.dirty = true;
        }
        self.ocr = out;
    }

    /// OCR finished for `analyzed` of `frame`.
    pub fn apply_ocr(&mut self, frame: FrameId, analyzed: &[Rect], candidates: Vec<Candidate>) {
        self.apply_ocr_moved(frame, analyzed, candidates, &MotionSpan::default());
    }

    /// OCR finished for `analyzed` of `frame`; `span` is the motion from
    /// `frame` to [`Self::motion_at`] (call [`Self::follow_motion`] first
    /// when `frame` is newer), so the result lands where its content is now.
    pub fn apply_ocr_moved(
        &mut self,
        frame: FrameId,
        analyzed: &[Rect],
        candidates: Vec<Candidate>,
        span: &MotionSpan,
    ) {
        let steps = (frame < self.motion_at)
            .then(|| span.between(frame, self.motion_at))
            .flatten()
            .filter(|s| !s.is_empty());
        // Every candidate gets an id of its own, shared by the pieces
        // motion splits it into.
        let first_id = self.ocr_ids + 1;
        self.ocr_ids += candidates.len() as u64;
        let candidates = candidates.into_iter().zip(first_id..);
        let (analyzed, candidates): (Vec<Rect>, Vec<(Candidate, u64)>) = match steps {
            Some(steps) => {
                // What was read is only vouched for where it provably still is.
                let mut area = analyzed.to_vec();
                for s in &steps {
                    area = track_area(&area, *s, Dir::Forward);
                }
                let mut moved = Vec::new();
                for (c, id) in candidates {
                    if self.dragging(c.window, frame) {
                        moved.push((c, id));
                        continue;
                    }
                    for piece in follow_steps(c.rect, &steps) {
                        moved.push((
                            Candidate {
                                rect: piece,
                                ..c.clone()
                            },
                            id,
                        ));
                    }
                }
                (area, moved)
            }
            None => (analyzed.to_vec(), candidates.collect()),
        };
        let analyzed = &analyzed[..];
        // A revealed find read again unchanged stays revealed: its pixels
        // didn't change (a change would have ended the reveal before this
        // read, see `content_changed`), so the new find of the same thing
        // takes it over.
        // It keeps the frame it was first read at: if anything new showed up
        // there since, capture covers it again whatever this read says.
        let gone_reveals: Vec<(Category, Option<WindowId>, Rect, FrameId)> = self
            .ocr
            .iter()
            .filter(|o| {
                self.revealed.contains(&o.id)
                    && o.frame <= frame
                    && (fully_covered(&o.anchor.rect(), analyzed)
                        || candidates.iter().any(|(c, _)| same_find(o, c)))
            })
            .map(|o| (o.category, o.window, o.anchor.rect(), self.since_of(o)))
            .collect();
        let carried: Vec<(u64, FrameId)> = candidates
            .iter()
            .filter_map(|(c, id)| {
                gone_reveals
                    .iter()
                    .filter(|(cat, w, r, _)| {
                        *cat == c.category && *w == c.window && same_as_revealed(r, &c.rect)
                    })
                    .map(|g| g.3)
                    .min()
                    .map(|since| (*id, since))
            })
            .collect();
        // Seen again: a region is read with everything on its lines, so a
        // read keeps finding what didn't change beside what did, outside
        // the area it vouches for. The new find takes the place of the
        // older ones it covers whole (same kind, same window), keeping the
        // surest of them; they would only pile up otherwise.
        let mut candidates = candidates;
        for (c, _) in &mut candidates {
            for o in &self.ocr {
                if o.frame <= frame && same_find(o, c) {
                    c.confidence = c.confidence.max(o.confidence);
                }
            }
        }
        self.ocr.retain(|o| {
            o.frame > frame
                || !(fully_covered(&o.anchor.rect(), analyzed)
                    || candidates.iter().any(|(c, _)| same_find(o, c)))
        });
        for (c, id) in candidates {
            let anchor = anchor_for(c.rect, c.window, &self.windows);
            self.ocr.push(StoredOcr {
                id,
                frame,
                category: c.category,
                confidence: c.confidence,
                window: c.window,
                anchor,
            });
        }
        if self.ocr.len() > MAX_OCR {
            self.join_oldest();
        }
        for (id, since) in carried {
            self.revealed.push(id);
            self.revealed_since.insert(id, since);
        }
        self.prune_reveals();
        self.touch(frame);
    }

    // -- reveals (click to reveal) ------------------------------------------

    /// Reveal the detection at desktop point (`x`, `y`): `regions` is what
    /// covers the stream now (the last snapshot). Only an OCR find can be
    /// revealed, and only where nothing that can't be revealed covers the
    /// spot too; app text finds of the same thing are left uncovered with
    /// it. The smallest detection under the point is the one revealed.
    pub fn reveal_at(&mut self, regions: &[Region], x: i32, y: i32, frame: FrameId) -> RevealPick {
        let at: Vec<&Region> = regions
            .iter()
            .filter(|r| r.rect.contains_point(x, y))
            .collect();
        if let Some(r) = at.iter().find(|r| never_revealed(r)) {
            return RevealPick::NotAllowed(r.category);
        }
        if let Some(r) = at.iter().find(|r| !revealable(r)) {
            return RevealPick::Unsupported(r.category);
        }
        let Some(region) = at.iter().min_by_key(|r| r.rect.area()) else {
            return RevealPick::Nothing;
        };
        let same = |o: &&StoredOcr| o.category == region.category;
        let id = self
            .ocr
            .iter()
            .filter(same)
            .filter(|o| o.anchor.rect().inflate(2).contains_point(x, y))
            .min_by_key(|o| o.anchor.rect().area())
            .or_else(|| {
                self.ocr
                    .iter()
                    .filter(same)
                    .max_by_key(|o| o.anchor.rect().intersect(&region.rect).area())
                    .filter(|o| o.anchor.rect().intersects(&region.rect))
            })
            .map(|o| o.id);
        let Some(id) = id else {
            // Found only in the app's text: no pixels-backed find to follow.
            return RevealPick::Unsupported(region.category);
        };
        // App text covering more than this one thing (a text box with two
        // emails) stays: lifting the find alone would show nothing.
        if let Some(find) = self.ocr.iter().find(|o| o.id == id) {
            let rect = find.anchor.rect();
            let wider = self
                .live
                .iter()
                .filter(|(source, _)| *source == CandidateSource::UiaText)
                .flat_map(|(_, c)| c)
                .find(|c| {
                    c.rect.intersects(&rect)
                        && !(c.category == find.category
                            && c.window == find.window
                            && same_as_revealed(&rect, &c.rect))
                });
            if let Some(c) = wider {
                return RevealPick::Unsupported(c.category);
            }
        }
        if !self.revealed.contains(&id) {
            let since = self.ocr.iter().find(|o| o.id == id).map_or(0, |o| o.frame);
            self.revealed.push(id);
            self.revealed_since.insert(id, since);
            if self.revealed.len() > MAX_REVEALS {
                self.revealed.remove(0);
            }
            self.sync_since();
        }
        self.touch(frame);
        RevealPick::Revealed(region.category)
    }

    /// The pixels in `rects` changed: what was revealed there is covered
    /// again (a new thing may be there now). Returns how many reveals ended.
    pub fn content_changed(&mut self, rects: &[Rect], frame: FrameId) -> usize {
        if self.revealed.is_empty() {
            return 0;
        }
        let hit: Vec<u64> = self
            .ocr
            .iter()
            .filter(|o| self.revealed.contains(&o.id))
            .filter(|o| rects.iter().any(|r| r.intersects(&o.anchor.rect())))
            .map(|o| o.id)
            .collect();
        self.end_reveals(&hit, frame)
    }

    /// Capture covered these revealed finds again (new content under them,
    /// `PipelineEvent::RevealsChanged`): they end. Returns how many did.
    pub fn end_reveals(&mut self, ids: &[u64], frame: FrameId) -> usize {
        let before = self.revealed.len();
        self.revealed.retain(|id| !ids.contains(id));
        self.sync_since();
        let ended = before - self.revealed.len();
        if ended > 0 {
            self.touch(frame);
        }
        ended
    }

    /// What capture watches for click to reveal: each revealed find, with
    /// the app text finds lifted with it, and the frame it was read at.
    pub fn reveal_watches(&self) -> Vec<veil_capture::RevealWatch> {
        self.revealed
            .iter()
            .filter_map(|id| {
                let o = self.ocr.iter().find(|o| o.id == *id)?;
                let found = o.anchor.rect();
                let rect = self
                    .live
                    .iter()
                    .filter(|(source, _)| *source == CandidateSource::UiaText)
                    .flat_map(|(_, c)| c)
                    .filter(|c| {
                        c.category == o.category
                            && c.window == o.window
                            && same_as_revealed(&found, &c.rect)
                    })
                    .fold(found, |acc, c| acc.union(&c.rect));
                Some(veil_capture::RevealWatch {
                    id: *id,
                    rect,
                    category: o.category,
                    since: self.since_of(o),
                })
            })
            .collect()
    }

    fn since_of(&self, o: &StoredOcr) -> FrameId {
        self.revealed_since.get(&o.id).copied().unwrap_or(o.frame)
    }

    fn sync_since(&mut self) {
        let revealed = &self.revealed;
        self.revealed_since.retain(|id, _| revealed.contains(id));
    }

    /// Cover everything revealed again. Returns the finds that were shown.
    pub fn clear_reveals(&mut self, frame: FrameId) -> Vec<u64> {
        if self.revealed.is_empty() {
            return Vec::new();
        }
        let shown = std::mem::take(&mut self.revealed);
        self.revealed_since.clear();
        self.touch(frame);
        shown
    }

    /// Reveal these OCR finds by id (a "not sure" Show), like click to
    /// reveal: they show until their pixels change. Ids that are gone are
    /// skipped. Returns how many are newly revealed.
    pub fn reveal_finds(&mut self, ids: &[u64], frame: FrameId) -> usize {
        let mut added = 0;
        for id in ids {
            if self.revealed.contains(id) || !self.ocr.iter().any(|o| o.id == *id) {
                continue;
            }
            let since = self.ocr.iter().find(|o| o.id == *id).map_or(0, |o| o.frame);
            self.revealed.push(*id);
            self.revealed_since.insert(*id, since);
            if self.revealed.len() > MAX_REVEALS {
                self.revealed.remove(0);
            }
            added += 1;
        }
        self.sync_since();
        if added > 0 {
            self.touch(frame);
        }
        added
    }

    /// OCR finds covered only because Veil isn't sure about them
    /// (`Config::is_not_sure`) that the user may be asked to show: one per
    /// find (its pieces joined), not revealed, not a kind reveal refuses,
    /// not also found surely (another read, app text) where it is, covered
    /// in `regions` (what the stream shows now) by a region of its kind, and
    /// not under anything a reveal can't lift (whole windows, "checking",
    /// Discord's areas, the user's own hides, the Spotlight curtain).
    pub fn not_sure_finds(
        &self,
        config: &veil_core::Config,
        regions: &[Region],
    ) -> Vec<crate::not_sure::NotSureFind> {
        use crate::not_sure::NotSureFind;
        let min = config.strictness.min_confidence();
        // NaN counts as sure: it stays covered.
        let sure = |c: f32| c >= min || c.is_nan();
        let mut out: Vec<NotSureFind> = Vec::new();
        for o in &self.ocr {
            if !config.is_not_sure(o.confidence)
                || never_revealed_kind(o.category)
                || self.revealed.contains(&o.id)
            {
                continue;
            }
            let rect = o.anchor.rect();
            match out.iter_mut().find(|f| f.id == o.id) {
                Some(f) => f.rect = f.rect.union(&rect),
                None => out.push(NotSureFind {
                    id: o.id,
                    category: o.category,
                    window: o.window,
                    rect,
                }),
            }
        }
        if out.is_empty() {
            return out;
        }
        out.retain(|f| {
            let sure_ocr = self.ocr.iter().any(|o| {
                o.id != f.id
                    && o.category == f.category
                    && sure(o.confidence)
                    && !self.revealed.contains(&o.id)
                    && o.anchor.rect().intersects(&f.rect)
            });
            let sure_live = self.live.iter().flat_map(|(_, c)| c).any(|c| {
                c.category == f.category && sure(c.confidence) && c.rect.intersects(&f.rect)
            });
            if sure_ocr || sure_live {
                return false;
            }
            let mut covered = false;
            for r in regions.iter().filter(|r| r.rect.intersects(&f.rect)) {
                if never_revealed(r) || !revealable(r) {
                    return false;
                }
                covered |= r.category == f.category;
            }
            covered
        });
        out
    }

    /// How many things are revealed right now.
    pub fn revealed_count(&self) -> usize {
        self.revealed.len()
    }

    /// Forget reveals whose find is gone (re-read as something else,
    /// nothing found any more, joined to make room).
    fn prune_reveals(&mut self) {
        if self.revealed.is_empty() {
            return;
        }
        let ocr = &self.ocr;
        self.revealed.retain(|id| ocr.iter().any(|o| o.id == *id));
        self.sync_since();
    }

    /// Too many candidates to keep apart: the older half become one cover
    /// per window and category, over everything they covered. A cover is
    /// never forgotten to make room.
    fn join_oldest(&mut self) {
        let mut joined: Vec<StoredOcr> = Vec::new();
        for o in self.ocr.drain(..MAX_OCR / 2) {
            let same = joined
                .iter_mut()
                .find(|j| j.category == o.category && j.window == o.window);
            match same {
                Some(j) => {
                    let rect = j.anchor.rect().union(&o.anchor.rect());
                    j.anchor = anchor_for(rect, j.window, &self.windows);
                    j.frame = j.frame.max(o.frame);
                    j.confidence = j.confidence.max(o.confidence);
                }
                None => joined.push(o),
            }
        }
        for j in &mut joined {
            self.ocr_ids += 1;
            j.id = self.ocr_ids;
        }
        self.ocr.splice(0..0, joined);
    }

    /// Number of stored OCR candidates (tests and diagnostics).
    pub fn ocr_len(&self) -> usize {
        self.ocr.len()
    }

    /// What the browser extension reports for one browser window (`key`:
    /// connection and the browser's window id).
    pub fn set_browser(&mut self, key: (u64, i64), set: BrowserSet, frame: FrameId) {
        if self.browser.get(&key) != Some(&set) {
            self.browser.insert(key, set);
            self.touch(frame);
        }
    }

    pub fn browser_keys(&self) -> Vec<(u64, i64)> {
        self.browser.keys().copied().collect()
    }

    /// Windows that don't hide what's under them, yet draw over it.
    pub fn see_through(&self) -> &[SeeThroughWindow] {
        &self.see_through
    }

    pub fn clear_browser(&mut self, key: (u64, i64), frame: FrameId) {
        if self.browser.remove(&key).is_some() {
            self.touch(frame);
        }
    }

    /// Addresses and private modes the extension reports now, by top-level
    /// window (replacing the last ones).
    pub fn set_browser_info(&mut self, info: BTreeMap<WindowId, BrowserInfo>, frame: FrameId) {
        if self.browser_info == info {
            return;
        }
        self.browser_info = info;
        Self::apply_browser_info(&mut self.windows, &self.browser_info);
        self.touch(frame);
    }

    fn apply_browser_info(windows: &mut [WindowInfo], info: &BTreeMap<WindowId, BrowserInfo>) {
        if info.is_empty() {
            return;
        }
        for w in windows.iter_mut() {
            if let Some(i) = info.get(&w.id) {
                w.url.clone_from(&i.url);
                w.private_browsing = i.private_browsing;
            }
        }
    }

    pub fn set_dom(&mut self, discord_window: WindowId, set: DomSet, frame: FrameId) {
        self.dom.insert(discord_window, set);
        self.touch(frame);
    }

    pub fn clear_dom(&mut self, discord_window: WindowId, frame: FrameId) {
        if self.dom.remove(&discord_window).is_some() {
            self.touch(frame);
        }
    }

    pub fn dom_windows(&self) -> Vec<WindowId> {
        self.dom.keys().copied().collect()
    }

    /// Cover a Discord window whole until its mod says what's on screen.
    pub fn set_dom_pending(
        &mut self,
        discord_window: WindowId,
        bounds: Option<Rect>,
        frame: FrameId,
    ) {
        if self.dom_pending.insert(discord_window, bounds) != Some(bounds) {
            self.touch(frame);
        }
    }

    /// The mod reported: its regions alone decide what's covered.
    pub fn clear_dom_pending(&mut self, discord_window: WindowId, frame: FrameId) {
        if self.dom_pending.remove(&discord_window).is_some() {
            self.touch(frame);
        }
    }

    pub fn is_dom_pending(&self, discord_window: WindowId) -> bool {
        self.dom_pending.contains_key(&discord_window)
    }

    /// Update where a Discord window's client area is. Returns true if it moved.
    pub fn set_dom_origin(
        &mut self,
        discord_window: WindowId,
        origin: Option<(i32, i32)>,
        frame: FrameId,
    ) -> bool {
        let moved = match self.dom.get_mut(&discord_window) {
            Some(set) if set.origin != origin => {
                set.origin = origin;
                true
            }
            _ => false,
        };
        if moved {
            self.touch(frame);
        }
        moved
    }

    pub fn manual(&self) -> &[ManualHide] {
        &self.manual
    }

    pub fn add_manual(&mut self, hide: ManualHide, frame: FrameId) {
        self.manual.push(hide);
        self.touch(frame);
    }

    pub fn clear_manual(&mut self, frame: FrameId) {
        self.manual.clear();
        self.touch(frame);
    }

    /// Forget what idle sensing reported (the window list and live
    /// candidates): it is out of date once sensing stops looking. Until a
    /// new list arrives the scene isn't primed, so a session that starts
    /// covers everything changing, as at the very first start.
    pub fn forget_sensing(&mut self, frame: FrameId) {
        self.windows.clear();
        self.windows_seen = false;
        self.moved_at.clear();
        self.live.retain(|(source, _)| {
            !matches!(
                source,
                CandidateSource::Uia | CandidateSource::UiaText | CandidateSource::Window
            )
        });
        self.touch(frame);
    }

    /// Forget session-specific state (manual hides, reveals, OCR results).
    pub fn end_session(&mut self, frame: FrameId) {
        self.manual.clear();
        self.revealed.clear();
        self.revealed_since.clear();
        self.ocr.clear();
        self.touch(frame);
    }

    /// Every candidate from every source, in desktop pixels. Revealed finds
    /// (and app text finds of the same things) are left out.
    pub fn candidates(&self) -> Vec<Candidate> {
        let revealed: Vec<(Category, Option<WindowId>, Rect)> = self
            .ocr
            .iter()
            .filter(|o| self.revealed.contains(&o.id))
            .map(|o| (o.category, o.window, o.anchor.rect()))
            .collect();
        let twin = |c: &Candidate| {
            revealed.iter().any(|(cat, w, r)| {
                *cat == c.category && *w == c.window && same_as_revealed(r, &c.rect)
            })
        };
        let mut out: Vec<Candidate> = self
            .live
            .iter()
            .flat_map(|(source, c)| {
                c.iter()
                    .filter(move |c| *source != CandidateSource::UiaText || !twin(c))
                    .cloned()
            })
            .collect();
        out.extend(
            self.ocr
                .iter()
                .filter(|o| !self.revealed.contains(&o.id))
                .map(|o| Candidate {
                    rect: o.anchor.rect(),
                    category: o.category,
                    confidence: o.confidence,
                    source: CandidateSource::Ocr,
                    window: o.window,
                }),
        );
        for (window, bounds) in &self.dom_pending {
            // Sensing's rect follows moves and resizes; the marked bounds
            // cover the time before it lists the window.
            let rect = self
                .windows
                .iter()
                .find(|w| w.id == *window)
                .map(|w| w.rect)
                .or(*bounds);
            if let Some(rect) = rect.filter(|r| !r.is_empty()) {
                out.push(Candidate {
                    rect,
                    category: Category::Unverified,
                    confidence: 1.0,
                    source: CandidateSource::DiscordDom,
                    window: Some(*window),
                });
            }
        }
        for set in self.browser.values() {
            for &(window, page) in &set.placements {
                for (css, category, confidence) in &set.hits {
                    let Some(rect) = css_to_desktop((page.x, page.y), set.dpr, css)
                        .map(|r| r.intersect(&page))
                        .filter(|r| !r.is_empty())
                    else {
                        continue;
                    };
                    out.push(Candidate {
                        rect,
                        category: *category,
                        confidence: *confidence,
                        source: CandidateSource::Browser,
                        window: Some(window),
                    });
                }
            }
            for &(window, rect, category, confidence) in &set.fixed {
                if !rect.is_empty() {
                    out.push(Candidate {
                        rect,
                        category,
                        confidence,
                        source: CandidateSource::Browser,
                        window: Some(window),
                    });
                }
            }
        }
        for (window, set) in &self.dom {
            let Some(origin) = set.origin else { continue };
            for (css, category) in &set.regions {
                if let Some(rect) = css_to_desktop(origin, set.dpr, css) {
                    out.push(Candidate {
                        rect,
                        category: *category,
                        confidence: 1.0,
                        source: CandidateSource::DiscordDom,
                        window: Some(*window),
                    });
                }
            }
        }
        out
    }
}

/// Map a CSS rect (relative to the client area) to desktop physical pixels.
/// Rounds outwards so a region is never smaller than what it covers.
pub fn css_to_desktop(origin: (i32, i32), dpr: f64, r: &CssRect) -> Option<Rect> {
    const LIMIT: f64 = 1.0e6;
    if !(dpr.is_finite() && dpr > 0.0 && dpr <= 16.0) {
        return None;
    }
    let vals = [r.x, r.y, r.w, r.h];
    if vals.iter().any(|v| !v.is_finite() || v.abs() > LIMIT) || r.w <= 0.0 || r.h <= 0.0 {
        return None;
    }
    let left = (r.x * dpr).floor() as i32;
    let top = (r.y * dpr).floor() as i32;
    let right = ((r.x + r.w) * dpr).ceil() as i32;
    let bottom = ((r.y + r.h) * dpr).ceil() as i32;
    let rect = Rect::from_ltrb(
        origin.0.saturating_add(left),
        origin.1.saturating_add(top),
        origin.0.saturating_add(right),
        origin.1.saturating_add(bottom),
    );
    (!rect.is_empty()).then_some(rect)
}

/// `a` minus `b`, as up to four rects.
pub fn subtract(a: &Rect, b: &Rect) -> Vec<Rect> {
    let i = a.intersect(b);
    if i.is_empty() {
        return vec![*a];
    }
    let mut out = Vec::with_capacity(4);
    if i.y > a.y {
        out.push(Rect::from_ltrb(a.x, a.y, a.right(), i.y));
    }
    if i.bottom() < a.bottom() {
        out.push(Rect::from_ltrb(a.x, i.bottom(), a.right(), a.bottom()));
    }
    if i.x > a.x {
        out.push(Rect::from_ltrb(a.x, i.y, i.x, i.bottom()));
    }
    if i.right() < a.right() {
        out.push(Rect::from_ltrb(i.right(), i.y, a.right(), i.bottom()));
    }
    out
}

/// Is `new` the same find as `old`, at least as large?
fn same_find(old: &StoredOcr, new: &Candidate) -> bool {
    old.category == new.category
        && old.window == new.window
        && new.rect.contains(&old.anchor.rect())
}

/// Is `rect` completely inside the union of `by`?
pub fn fully_covered(rect: &Rect, by: &[Rect]) -> bool {
    if rect.is_empty() {
        return true;
    }
    let mut remaining = vec![*rect];
    for b in by.iter().filter(|b| !b.is_empty()) {
        remaining = remaining.iter().flat_map(|r| subtract(r, b)).collect();
        if remaining.is_empty() {
            return true;
        }
        if remaining.len() > 512 {
            // Pathological input: keep the old candidate (over-cover).
            return false;
        }
    }
    remaining.is_empty()
}

/// What the scene is evaluated against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EvalContext {
    /// Desktop rect being captured.
    pub scope: Rect,
    pub shared_window: Option<WindowId>,
    /// Fail closed: treat the whole scope as pending (sensing stalled,
    /// crashed, or hasn't reported yet).
    pub whole_scope_pending: bool,
}

/// Run the policy over the scene and stamp the result.
pub fn evaluate(policy: &dyn PolicyEngine, scene: &Scene, ctx: EvalContext) -> RegionSnapshot {
    let candidates = scene.candidates();
    let input = veil_core::policy::PolicyInput {
        frame: scene.stamp(),
        scope: ctx.scope,
        shared_window: ctx.shared_window,
        windows: scene.windows(),
        candidates: &candidates,
        manual: scene.manual(),
    };
    let mut snapshot = policy.evaluate(&input);
    snapshot.frame = scene.stamp();
    if ctx.whole_scope_pending {
        snapshot.pending_areas.push(ctx.scope);
    }
    snapshot
}

/// The Spotlight curtain over this scene (`veil_core::policy::spotlight_curtain`).
pub fn spotlight_regions(
    config: &veil_core::Config,
    scene: &Scene,
    ctx: &EvalContext,
    spot: &veil_core::policy::Spotlight,
) -> Vec<Region> {
    let input = veil_core::policy::PolicyInput {
        frame: scene.stamp(),
        scope: ctx.scope,
        shared_window: ctx.shared_window,
        windows: scene.windows(),
        candidates: &[],
        manual: &[],
    };
    veil_core::policy::spotlight_curtain(config, &input, spot, &scene.see_through)
}

/// The snapshot while protection is off (`control.protectionOff`): nothing
/// covered, nothing pending.
pub fn uncovered_snapshot(frame: FrameId) -> RegionSnapshot {
    RegionSnapshot {
        frame,
        regions: Vec::new(),
        pending_areas: Vec::new(),
    }
}

/// The snapshot used before anything has been evaluated: everything pending.
pub fn initial_snapshot(frame: FrameId, area: Rect) -> RegionSnapshot {
    RegionSnapshot {
        frame,
        regions: Vec::new(),
        pending_areas: vec![area],
    }
}

/// Turn a click-to-hide point into a manual hide: the element under the
/// cursor (anchored to its window) when it's clearly smaller than the window,
/// otherwise the whole window. Returns the hide and a label for `pickResult`.
pub fn manual_from_point(
    window: Option<&WindowInfo>,
    element: Option<Rect>,
) -> Option<(ManualHide, &'static str)> {
    let window = window.filter(|w| w.kind != WindowKind::VeilOwn);
    let element = element.filter(|e| !e.is_empty());
    match (window, element) {
        (Some(w), Some(e)) if e.area() * 10 < w.rect.area() * 9 => Some((
            ManualHide::Element {
                window: w.id,
                offset: e.offset(-w.rect.x, -w.rect.y),
            },
            "element",
        )),
        (Some(w), _) => Some((ManualHide::Window { window: w.id }, "window")),
        (None, Some(e)) => Some((ManualHide::Rect { rect: e }, "area")),
        (None, None) => None,
    }
}

/// Hidden counts for the status, plus an approximate "distinct things hidden
/// this session": a region counts as new when nothing in the previous
/// snapshot looks like the same thing (same category and overlapping, or same
/// window and about the same size).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct HiddenStats {
    prev: Vec<Region>,
    pub hidden_count: u32,
    pub by_category: BTreeMap<Category, u32>,
    pub session_total: u32,
}

impl HiddenStats {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Clear the current counts but keep the session total.
    pub fn clear_current(&mut self) {
        self.prev.clear();
        self.hidden_count = 0;
        self.by_category.clear();
    }

    /// Count what this snapshot hides. Returns the things that are new
    /// (nothing in the previous snapshot looks like the same thing).
    pub fn observe(&mut self, regions: &[Region]) -> Vec<Region> {
        let counted: Vec<Region> = regions
            .iter()
            .filter(|r| r.category.counts_as_hidden() && !r.rect.is_empty())
            .cloned()
            .collect();
        self.hidden_count = counted.len() as u32;
        self.by_category.clear();
        for r in &counted {
            *self.by_category.entry(r.category).or_insert(0) += 1;
        }
        let new: Vec<Region> = counted
            .iter()
            .filter(|r| !self.prev.iter().any(|p| same_thing(p, r)))
            .cloned()
            .collect();
        self.session_total = self.session_total.saturating_add(new.len() as u32);
        self.prev = counted;
        new
    }
}

fn same_thing(a: &Region, b: &Region) -> bool {
    if a.category != b.category {
        return false;
    }
    if a.rect.intersects(&b.rect) {
        return true;
    }
    match (a.window, b.window) {
        (Some(x), Some(y)) if x == y => similar(a.rect.w, b.rect.w) && similar(a.rect.h, b.rect.h),
        _ => false,
    }
}

fn similar(a: i32, b: i32) -> bool {
    let (a, b) = (a.max(1) as f32, b.max(1) as f32);
    (a / b) > 0.8 && (a / b) < 1.25
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{PassthroughPolicy, window_info};
    use veil_capture::motion::MotionLog;

    fn cand(rect: Rect, category: Category, window: Option<WindowId>) -> Candidate {
        Candidate {
            rect,
            category,
            confidence: 0.9,
            source: CandidateSource::Ocr,
            window,
        }
    }

    fn region(rect: Rect, category: Category, window: Option<WindowId>) -> Region {
        Region {
            rect,
            category,
            source: CandidateSource::Ocr,
            window,
        }
    }

    #[test]
    fn css_mapping_uses_origin_and_dpr_and_rounds_outwards() {
        let r = CssRect {
            x: 10.5,
            y: 20.0,
            w: 100.25,
            h: 30.0,
        };
        // 125% scale: 10.5*1.25=13.125 -> 13, (110.75*1.25)=138.4375 -> 139
        assert_eq!(
            css_to_desktop((1000, -500), 1.25, &r),
            Some(Rect::from_ltrb(1013, -475, 1139, -437))
        );
        assert_eq!(
            css_to_desktop((0, 0), 1.0, &r),
            Some(Rect::from_ltrb(10, 20, 111, 50))
        );
    }

    #[test]
    fn css_mapping_rejects_garbage() {
        let ok = CssRect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(css_to_desktop((0, 0), 0.0, &ok).is_none());
        assert!(css_to_desktop((0, 0), f64::NAN, &ok).is_none());
        assert!(css_to_desktop((0, 0), 100.0, &ok).is_none());
        let bad = CssRect { w: -1.0, ..ok };
        assert!(css_to_desktop((0, 0), 1.0, &bad).is_none());
        let inf = CssRect {
            x: f64::INFINITY,
            ..ok
        };
        assert!(css_to_desktop((0, 0), 1.0, &inf).is_none());
        let huge = CssRect { x: 1.0e9, ..ok };
        assert!(css_to_desktop((0, 0), 1.0, &huge).is_none());
    }

    #[test]
    fn subtract_and_coverage() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(subtract(&a, &Rect::new(20, 20, 5, 5)), vec![a]);
        assert!(subtract(&a, &Rect::new(-1, -1, 20, 20)).is_empty());
        let pieces = subtract(&a, &Rect::new(3, 3, 4, 4));
        assert_eq!(pieces.iter().map(|r| r.area()).sum::<i64>(), 100 - 16);
        assert!(fully_covered(
            &a,
            &[Rect::new(0, 0, 5, 10), Rect::new(5, 0, 5, 10)]
        ));
        assert!(!fully_covered(
            &a,
            &[Rect::new(0, 0, 5, 10), Rect::new(6, 0, 4, 10)]
        ));
        assert!(!fully_covered(&a, &[]));
    }

    #[test]
    fn ocr_results_replace_only_inside_analyzed_rects() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        s.apply_ocr(
            5,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![
                cand(Rect::new(10, 10, 50, 10), Category::Email, None),
                cand(Rect::new(500, 500, 50, 10), Category::Phone, None),
            ],
        );
        assert_eq!(s.ocr_len(), 2);
        // Rescan of the top-left quadrant finds nothing there.
        s.apply_ocr(6, &[Rect::new(0, 0, 400, 400)], vec![]);
        let c = s.candidates();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].category, Category::Phone);
        // A candidate only partly inside the analyzed area stays (over-cover).
        s.apply_ocr(7, &[Rect::new(0, 0, 520, 520)], vec![]);
        assert_eq!(s.ocr_len(), 1);
        // Split coverage across several rects counts as covered.
        s.apply_ocr(
            8,
            &[Rect::new(0, 0, 525, 1000), Rect::new(525, 0, 500, 1000)],
            vec![],
        );
        assert_eq!(s.ocr_len(), 0);
        assert_eq!(s.stamp(), 8);
    }

    #[test]
    fn older_ocr_results_never_remove_newer_candidates() {
        let mut s = Scene::new();
        s.apply_ocr(
            10,
            &[Rect::new(0, 0, 100, 100)],
            vec![cand(Rect::new(1, 1, 5, 5), Category::ApiKey, None)],
        );
        s.apply_ocr(9, &[Rect::new(0, 0, 100, 100)], vec![]);
        assert_eq!(s.ocr_len(), 1);
        assert_eq!(s.stamp(), 10, "stamp never goes backwards");
    }

    #[test]
    fn ocr_candidates_follow_their_window_until_rescanned() {
        let mut s = Scene::new();
        let w = window_info(7, Rect::new(100, 100, 400, 300));
        s.set_windows(vec![w.clone()], 1);
        s.apply_ocr(
            2,
            &[Rect::new(100, 100, 400, 300)],
            vec![cand(Rect::new(150, 120, 80, 12), Category::Email, Some(7))],
        );
        // Window moves by (+50, +30).
        let moved = window_info(7, Rect::new(150, 130, 400, 300));
        s.set_windows(vec![moved], 3);
        assert_eq!(s.candidates()[0].rect, Rect::new(200, 150, 80, 12));
        // Window disappears: the candidate stays where it was last seen.
        s.set_windows(vec![], 4);
        assert_eq!(s.candidates()[0].rect, Rect::new(200, 150, 80, 12));
        // Rescan of that area clears it.
        s.apply_ocr(5, &[Rect::new(150, 130, 400, 300)], vec![]);
        assert!(s.candidates().is_empty());
    }

    #[test]
    fn dom_regions_map_and_follow_the_discord_window() {
        let mut s = Scene::new();
        s.set_dom(
            42,
            DomSet {
                dpr: 2.0,
                regions: vec![(
                    CssRect {
                        x: 0.0,
                        y: 10.0,
                        w: 240.0,
                        h: 600.0,
                    },
                    Category::DiscordDms,
                )],
                origin: Some((100, 50)),
            },
            3,
        );
        let c = s.candidates();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].rect, Rect::new(100, 70, 480, 1200));
        assert_eq!(c[0].source, CandidateSource::DiscordDom);
        assert_eq!(c[0].window, Some(42));
        s.clear_dirty();
        assert!(!s.set_dom_origin(42, Some((100, 50)), 4));
        assert!(!s.is_dirty());
        assert!(s.set_dom_origin(42, Some((300, 50)), 5));
        assert_eq!(s.candidates()[0].rect.x, 300);
        assert!(s.set_dom_origin(42, None, 6));
        assert!(s.candidates().is_empty(), "unknown origin: nothing to map");
        s.clear_dom(42, 7);
        assert!(s.dom_windows().is_empty());
    }

    #[test]
    fn pending_discord_windows_are_covered_whole_and_follow_the_window() {
        let mut s = Scene::new();
        s.set_dom_pending(42, Some(Rect::new(100, 50, 800, 600)), 3);
        assert!(s.is_dom_pending(42));
        let c = s.candidates();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].rect, Rect::new(100, 50, 800, 600));
        assert_eq!(c[0].category, Category::Unverified);
        assert_eq!(c[0].window, Some(42));

        // Sensing's rect wins: the cover follows moves and resizes.
        s.set_windows(vec![window_info(42, Rect::new(300, 60, 1000, 700))], 4);
        assert_eq!(s.candidates()[0].rect, Rect::new(300, 60, 1000, 700));

        // Marking again with the same bounds isn't a change.
        s.clear_dirty();
        s.set_dom_pending(42, Some(Rect::new(100, 50, 800, 600)), 5);
        assert!(!s.is_dirty());

        s.clear_dom_pending(42, 6);
        assert!(s.is_dirty());
        assert!(!s.is_dom_pending(42));
        assert!(s.candidates().is_empty());

        // Nothing known about where it is: nothing to place.
        s.set_windows(Vec::new(), 7);
        s.set_dom_pending(43, None, 8);
        assert!(s.candidates().is_empty());
    }

    #[test]
    fn live_sources_replace_wholesale() {
        let mut s = Scene::new();
        let uia = |r| Candidate {
            rect: r,
            category: Category::Password,
            confidence: 1.0,
            source: CandidateSource::Uia,
            window: None,
        };
        s.set_live(
            CandidateSource::Uia,
            vec![uia(Rect::new(0, 0, 1, 1)), uia(Rect::new(5, 5, 1, 1))],
            1,
        );
        s.set_live(CandidateSource::Window, vec![], 1);
        assert_eq!(s.candidates().len(), 2);
        s.set_live(CandidateSource::Uia, vec![uia(Rect::new(9, 9, 1, 1))], 2);
        assert_eq!(s.candidates().len(), 1);
    }

    #[test]
    fn evaluation_is_stamped_with_the_newest_input_and_fails_closed_on_request() {
        let mut s = Scene::new();
        s.set_windows(vec![window_info(1, Rect::new(0, 0, 100, 100))], 40);
        s.apply_ocr(
            35,
            &[Rect::new(0, 0, 100, 100)],
            vec![cand(Rect::new(1, 1, 10, 10), Category::Email, Some(1))],
        );
        let scope = Rect::new(0, 0, 1920, 1080);
        let snap = evaluate(
            &PassthroughPolicy,
            &s,
            EvalContext {
                scope,
                shared_window: None,
                whole_scope_pending: false,
            },
        );
        assert_eq!(
            snap.frame, 40,
            "OCR from frame 35 can't pull the stamp back"
        );
        assert_eq!(snap.regions.len(), 1);
        assert!(snap.pending_areas.is_empty());
        let closed = evaluate(
            &PassthroughPolicy,
            &s,
            EvalContext {
                scope,
                shared_window: None,
                whole_scope_pending: true,
            },
        );
        assert!(closed.pending_areas.contains(&scope));
        let init = initial_snapshot(3, scope);
        assert_eq!(init.pending_areas, vec![scope]);
        assert!(init.regions.is_empty());
    }

    #[test]
    fn picking_prefers_elements_then_windows() {
        let w = window_info(9, Rect::new(100, 100, 800, 600));
        let (hide, label) =
            manual_from_point(Some(&w), Some(Rect::new(150, 160, 100, 20))).unwrap();
        assert_eq!(label, "element");
        assert_eq!(
            hide,
            ManualHide::Element {
                window: 9,
                offset: Rect::new(50, 60, 100, 20)
            }
        );
        let (hide, label) =
            manual_from_point(Some(&w), Some(Rect::new(100, 100, 800, 600))).unwrap();
        assert_eq!((hide, label), (ManualHide::Window { window: 9 }, "window"));
        let (hide, label) = manual_from_point(None, Some(Rect::new(1, 2, 3, 4))).unwrap();
        assert_eq!(
            (hide, label),
            (
                ManualHide::Rect {
                    rect: Rect::new(1, 2, 3, 4)
                },
                "area"
            )
        );
        assert!(manual_from_point(None, None).is_none());
        let mut own = w.clone();
        own.kind = WindowKind::VeilOwn;
        assert!(manual_from_point(Some(&own), None).is_none());
    }

    #[test]
    fn hidden_stats_count_distinct_things() {
        let mut st = HiddenStats::default();
        let email = region(Rect::new(0, 0, 100, 10), Category::Email, Some(1));
        let phone = region(Rect::new(0, 50, 100, 10), Category::Phone, Some(1));
        let pending = region(Rect::new(0, 0, 10, 10), Category::Unverified, None);
        let new = st.observe(&[email.clone(), phone.clone(), pending]);
        assert_eq!(new, vec![email.clone(), phone.clone()]);
        assert_eq!(st.hidden_count, 2);
        assert_eq!(st.by_category.get(&Category::Email), Some(&1));
        assert_eq!(st.session_total, 2);
        // Same things, slightly moved (window drag): not new.
        let email_moved = region(Rect::new(300, 200, 100, 10), Category::Email, Some(1));
        assert!(st.observe(&[email_moved.clone(), phone.clone()]).is_empty());
        assert_eq!(st.session_total, 2);
        // A new email elsewhere in another window: new.
        let email2 = region(Rect::new(900, 900, 60, 10), Category::Email, Some(2));
        st.observe(&[email_moved, phone, email2]);
        assert_eq!(st.session_total, 3);
        st.clear_current();
        assert_eq!(st.hidden_count, 0);
        assert_eq!(st.session_total, 3);
        st.reset();
        assert_eq!(st.session_total, 0);
    }

    // ---- motion -------------------------------------------------------

    /// A log where every frame in `from+1..=to` was examined and the page
    /// (viewport y 100..900) scrolled up by 40 at each of `scrolls`.
    fn scrolling(from: FrameId, to: FrameId, scrolls: &[FrameId]) -> MotionLog {
        let mut log = MotionLog::default();
        log.reset(from);
        for f in from + 1..=to {
            let step = scrolls.contains(&f).then(|| MotionStep {
                frame: f,
                dx: 0,
                dy: -40,
                dst: vec![Rect::new(0, 100, 1000, 760)],
                changed: vec![Rect::new(0, 100, 1000, 800)],
                bounds: Rect::new(0, 0, 1000, 1000),
                kept: Default::default(),
            });
            log.record(f, f - 1, step);
        }
        log
    }

    #[test]
    fn ocr_candidates_follow_the_content_to_the_stamp() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        s.follow_motion(&MotionSpan::default(), 5);
        s.apply_ocr(
            5,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![
                cand(Rect::new(10, 500, 80, 12), Category::Email, None),
                cand(Rect::new(10, 20, 80, 12), Category::Phone, None), // fixed header
            ],
        );
        let log = scrolling(5, 7, &[6, 7]);
        s.clear_dirty();
        s.follow_motion(&log.span(5, 7), 7);
        assert_eq!(s.motion_at(), 7);
        assert!(s.is_dirty());
        let mut rects: Vec<Rect> = s.candidates().iter().map(|c| c.rect).collect();
        rects.sort_by_key(|r| r.y);
        assert_eq!(
            rects,
            vec![Rect::new(10, 20, 80, 12), Rect::new(10, 420, 80, 12)]
        );
    }

    #[test]
    fn a_late_ocr_result_lands_where_its_content_is_now() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        s.follow_motion(&MotionSpan::default(), 5);
        s.apply_ocr(
            5,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![cand(Rect::new(10, 500, 80, 12), Category::Email, None)],
        );
        let log = scrolling(5, 8, &[7, 8]);
        s.follow_motion(&log.span(5, 8), 8);
        // Frame 6 was read before the scroll: the email is still there and a
        // phone number appeared lower down. Both are now 80 px higher.
        s.apply_ocr_moved(
            6,
            &[Rect::new(0, 100, 1000, 800)],
            vec![
                cand(Rect::new(10, 500, 80, 12), Category::Email, None),
                cand(Rect::new(10, 700, 80, 12), Category::Phone, None),
            ],
            &log.span(6, 8),
        );
        let mut c = s.candidates();
        c.sort_by_key(|c| c.rect.y);
        let got: Vec<(Rect, Category)> = c.iter().map(|c| (c.rect, c.category)).collect();
        assert_eq!(
            got,
            vec![
                (Rect::new(10, 420, 80, 12), Category::Email),
                (Rect::new(10, 620, 80, 12), Category::Phone),
            ],
            "the old email was replaced, not duplicated"
        );
    }

    #[test]
    fn without_complete_motion_candidates_stay_put() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        s.follow_motion(&MotionSpan::default(), 5);
        let r = Rect::new(10, 500, 80, 12);
        s.apply_ocr(
            5,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![cand(r, Category::Email, None)],
        );
        // The log only starts at 6.
        let log = scrolling(6, 8, &[7, 8]);
        s.follow_motion(&log.span(5, 8), 8);
        assert_eq!(s.motion_at(), 8);
        assert_eq!(s.candidates()[0].rect, r);
    }

    #[test]
    fn a_dragged_window_moves_by_its_anchor_only() {
        let mut s = Scene::new();
        s.set_windows(vec![window_info(7, Rect::new(0, 0, 1000, 1000))], 1);
        s.follow_motion(&MotionSpan::default(), 4);
        s.apply_ocr(
            4,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![cand(Rect::new(10, 500, 80, 12), Category::Email, Some(7))],
        );
        // The window is dragged up by 40; the capture sees that as motion too.
        s.set_windows(vec![window_info(7, Rect::new(0, -40, 1000, 1000))], 5);
        let log = scrolling(4, 5, &[5]);
        s.follow_motion(&log.span(4, 5), 5);
        assert_eq!(s.candidates()[0].rect, Rect::new(10, 460, 80, 12));
    }

    #[test]
    fn a_candidate_split_by_motion_stays_a_few_pieces() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        s.follow_motion(&MotionSpan::default(), 5);
        s.apply_ocr(
            5,
            &[Rect::new(0, 0, 1000, 1000)],
            vec![cand(Rect::new(450, 800, 100, 12), Category::Email, None)],
        );
        // Only the left half of the page is proven to scroll (up by 4 a
        // frame); the right half changes too, so that half of the candidate
        // stays and is also covered where the move would have put it. One
        // frame at a time, as the engine does it.
        let mut log = MotionLog::default();
        log.reset(5);
        for f in 6..=125 {
            let step = MotionStep {
                frame: f,
                dx: 0,
                dy: -4,
                dst: vec![Rect::new(0, 100, 500, 796)],
                changed: vec![Rect::new(0, 100, 1000, 800)],
                bounds: Rect::new(0, 0, 1000, 1000),
                kept: Default::default(),
            };
            log.record(f, f - 1, Some(step));
            s.follow_motion(&log.span(f - 1, f), f);
            assert!(
                s.ocr_len() <= veil_capture::motion::MAX_PIECES,
                "{} pieces at frame {f}",
                s.ocr_len()
            );
        }
        let rects: Vec<Rect> = s.candidates().iter().map(|c| c.rect).collect();
        // The half that moved is on its content, the other is still
        // covered where it was.
        for part in [Rect::new(450, 320, 50, 12), Rect::new(500, 800, 50, 12)] {
            assert!(
                rects.iter().any(|r| r.contains(&part)),
                "{part:?} in {rects:?}"
            );
        }
    }

    #[test]
    fn a_find_seen_again_replaces_itself() {
        // Every read of a region finds the unchanged text on its lines
        // again, outside the area it vouches for.
        let mut s = Scene::default();
        let at = Rect::new(400, 300, 200, 28);
        let elsewhere = [Rect::new(0, 0, 64, 64)];
        for frame in 1..=50 {
            s.apply_ocr(frame, &elsewhere, vec![cand(at, Category::Email, None)]);
        }
        assert_eq!(s.ocr_len(), 1);
        // Another kind in the same place is another find.
        s.apply_ocr(51, &elsewhere, vec![cand(at, Category::Phone, None)]);
        assert_eq!(s.ocr_len(), 2);
        // A smaller find doesn't take a larger one's place: what it leaves
        // out stays covered until a read vouches for it.
        let part = Rect::new(400, 300, 120, 28);
        s.apply_ocr(52, &elsewhere, vec![cand(part, Category::Email, None)]);
        assert_eq!(s.ocr_len(), 3);
        assert!(
            s.candidates()
                .iter()
                .any(|c| c.category == Category::Email && c.rect == at)
        );
        // A larger one does.
        let more = Rect::new(396, 296, 208, 36);
        s.apply_ocr(53, &elsewhere, vec![cand(more, Category::Email, None)]);
        assert_eq!(s.ocr_len(), 2);
        // An older read never replaces a newer find.
        s.apply_ocr(40, &elsewhere, vec![cand(more, Category::Phone, None)]);
        assert_eq!(s.ocr_len(), 3);
    }

    #[test]
    fn too_many_candidates_are_joined_never_forgotten() {
        let mut s = Scene::new();
        s.set_windows(vec![], 1);
        let at = |i: i32| Rect::new(i % 200 * 9, i / 200 * 9, 8, 8);
        let n = MAX_OCR as i32 + 40;
        let found = (0..n)
            .map(|i| {
                let category = if i % 2 == 0 {
                    Category::Email
                } else {
                    Category::Phone
                };
                cand(at(i), category, None)
            })
            .collect();
        s.apply_ocr(5, &[], found);
        assert!(s.ocr_len() < MAX_OCR);
        let now = s.candidates();
        for i in 0..n {
            let category = if i % 2 == 0 {
                Category::Email
            } else {
                Category::Phone
            };
            assert!(
                now.iter()
                    .any(|c| c.category == category && c.rect.contains(&at(i))),
                "candidate {i} is gone"
            );
        }
    }
}
