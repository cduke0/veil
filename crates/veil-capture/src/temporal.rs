//! The temporal model: which areas of a held-back frame must be covered.
//!
//! Implements "Temporal model" in docs/architecture.md. Pure logic, no GPU.
//!
//! **Tiles.** Each tile keeps the frames it changed at and the frames whose
//! content of it was checked, for as far back as live frames need. A change at
//! frame `c` starts an *epoch*: frames `c..next change` show the same content.
//! A tile is *verified* for frame `F` only if some check happened inside `F`'s
//! epoch; a check of another epoch says nothing about `F`'s content (a later
//! check must not vouch for something that scrolled past before it). Frames
//! before the oldest remembered change count as unverified.
//!
//! **Snapshots.** When composing frame `F`, cover the union of the newest
//! snapshot with `frame <= F` and every snapshot with `frame > F` that has
//! arrived. Conservative extension: a snapshot with `frame <= F` that
//! *arrived after* that newest one (an out-of-order late arrival, e.g. a slow
//! OCR result) is included too, so a late result can never be masked by an
//! earlier-arrived snapshot with a newer stamp. Pending areas from the same
//! snapshots are intersected with the unverified tiles (category
//! `Unverified`).
//!
//! **Motion.** When a frame's change is a proven rigid move (scrolling, see
//! [`crate::motion`]), the step is recorded. Covers from a snapshot stamped
//! `s` are carried to frame `F` through the steps between them (forwards if
//! `s < F`, backwards if `s > F`), so they sit on the content in every frame,
//! not where it was when it was read. Only content-anchored regions move:
//! OCR regions follow it; UIA and Discord DOM regions (live, re-reported)
//! cover both where they were reported and where the content went; window
//! and manual regions never move. Without a complete chain of steps between
//! `s` and `F` a region stays where it is (the behaviour without motion).
//! A tile that is a pixel-exact copy of content checked in the previous frame
//! is verified too (the check moves with the content); newly revealed content
//! is never verified this way. Along a vertical scroll checks are followed
//! row by row ([`RowBits`]: which pixel rows of each tile column hold
//! checked content at the newest frame), so only the rows revealed since the
//! last check stay unverified. Followed tile by tile, a tile that took in a
//! few new rows would taint the tile above it in the next frame, and so on
//! up the page, a tile row per frame, until the whole page was read again.
//!
//! Over-covering is allowed. Under-covering is a P0 bug: every shortcut here
//! must err towards covering more.
//!
//! **Marks.** The highlight overlay on the user's own screen doesn't use
//! covers: their over-covering (copies left where a live report last saw
//! something, split pieces, tile steps) reads as trails and smears on a
//! moving screen. [`TemporalModel::marks`] gives one plain box per hidden
//! thing instead, moved rigidly with its content and, while content moves,
//! carried ahead at its recent speed to when the drawing reaches the screen.
//! Marks never decide what a stream shows.

use std::collections::VecDeque;

use veil_core::scene::{CandidateSource, FrameId, RegionSnapshot};
use veil_core::{Category, Rect};

use crate::coords::SourceMapping;
use crate::motion::{Dir, Move, merge_pieces, track_cover};
use crate::tiles::{RowBits, TileGrid, TileSet, covered_by};

/// Change frames remembered per tile. When more arrive, the oldest is
/// forgotten and frames before the remaining ones count as unverified, so the
/// cap can only over-cover. Comfortably more than one holdback window at
/// 144 fps plus analysis lag.
pub const MAX_TRACKED_CHANGES: usize = 48;

/// Check frames remembered per tile (same rule: forgetting one can only
/// over-cover).
pub const MAX_TRACKED_CHECKS: usize = 16;

/// Hard cap on stored snapshots (normally a few dozen: one holdback window).
pub const MAX_SNAPSHOTS: usize = 4096;

/// Hard cap on stored motion steps. Dropping the oldest only stops tracking
/// from snapshots older than it (they stay where they are).
pub const MAX_STEPS: usize = 1024;

/// Frame capture times remembered (for motion speed).
const MAX_TIMES: usize = 512;

/// Moves this long before a frame count towards content's speed (engine ms).
pub const SPEED_WINDOW_MS: u64 = 90;

/// No move this long before a frame: the content has stopped. Sooner when
/// it moved every few ms (1.5 of its own move interval).
pub const SPEED_STOP_MS: u64 = 45;

/// Marks are never carried further than this past their frame's capture: a
/// frame that old means nothing new arrived (the screen stopped changing).
pub const MAX_LEAD_MS: u64 = 70;

/// Marks never jump further ahead than this (px).
const MAX_AHEAD_PX: f32 = 320.0;

/// Shortest time a speed is measured over, so two close frames can't make a
/// wild guess.
const MIN_SPEED_SPAN_MS: u64 = 8;

/// One area to cover in a frame, in source-local pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cover {
    pub rect: Rect,
    pub category: Category,
}

/// What the highlight overlay draws for a frame (see [`TemporalModel::marks`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    /// Local pixels.
    pub marks: Vec<Cover>,
    /// Some box was carried ahead of its frame: the drawing changes with
    /// time until then, so redraw every display frame (and once after).
    pub moving_until: Option<u64>,
}

/// How fast a mark's content moves, and the area it moves in.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Speed {
    /// px per ms.
    vx: f32,
    vy: f32,
    /// The moving area in the frame (content leaving it is clipped away).
    area: Rect,
}

fn bbox(rects: &[Rect]) -> Option<Rect> {
    rects.iter().copied().reduce(|a, b| a.union(&b))
}

/// Area of `r` inside `areas` (disjoint rects).
fn overlap(r: &Rect, areas: &[Rect]) -> i64 {
    areas.iter().map(|a| r.intersect(a).area()).sum()
}

/// At least half of `r` is inside `areas`.
fn mostly_in(r: &Rect, areas: &[Rect]) -> bool {
    !r.is_empty() && overlap(r, areas) * 2 >= r.area()
}

/// The same thing found twice: one holds the other, or they mostly agree.
fn same_place(a: &Rect, b: &Rect) -> bool {
    let i = a.intersect(b).area();
    if i == 0 {
        return false;
    }
    let (sa, sb) = (a.area(), b.area());
    i == sa.min(sb) || i * 2 >= sa + sb - i
}

/// Join boxes closer than `gap` into their bounding boxes.
fn cluster(mut boxes: Vec<Rect>, gap: i32) -> Vec<Rect> {
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                if boxes[i].inflate(gap).intersects(&boxes[j]) {
                    let b = boxes.swap_remove(j);
                    boxes[i] = boxes[i].union(&b);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    boxes
}

impl Cover {
    fn sort_key(&self) -> (i32, i32, i32, i32, Category) {
        (
            self.rect.y,
            self.rect.x,
            self.rect.w,
            self.rect.h,
            self.category,
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TileState {
    /// Ascending frames at which this tile's content changed. History before
    /// the first entry is unknown, so those frames are unverified.
    changes: Vec<FrameId>,
    /// Ascending frames whose content of this tile was checked. Only checks at
    /// or after `changes[0]` are kept (older ones can't vouch for anything).
    checks: Vec<FrameId>,
}

impl TileState {
    fn changed_at(frame: FrameId) -> Self {
        Self {
            changes: vec![frame],
            checks: Vec::new(),
        }
    }

    fn record_change(&mut self, frame: FrameId) {
        let Err(pos) = self.changes.binary_search(&frame) else {
            return;
        };
        if pos == 0 && self.changes.len() >= MAX_TRACKED_CHANGES {
            // Older than all remembered history while full: those frames are
            // already unverified, nothing to gain.
            return;
        }
        // A change reported late (after a check of a later frame) splits that
        // epoch: the check now only vouches for frames from `frame` on.
        self.changes.insert(pos, frame);
        if self.changes.len() > MAX_TRACKED_CHANGES {
            // Forget the oldest boundary. Frames before the new first change
            // become unknown (unverified), which only over-covers. Dropping any
            // other boundary would merge two epochs and could under-cover.
            self.changes.remove(0);
            self.drop_stale_checks();
        }
    }

    fn verify(&mut self, frame: FrameId) {
        if self.changes.first().is_none_or(|&c| frame < c) {
            return; // content from before known history
        }
        let Err(pos) = self.checks.binary_search(&frame) else {
            return;
        };
        self.checks.insert(pos, frame);
        if self.checks.len() > MAX_TRACKED_CHECKS {
            self.checks.remove(0);
        }
    }

    /// Forget history no frame `>= oldest_live` needs: keep the newest change
    /// at or before `oldest_live` (it starts that frame's epoch) and later ones.
    fn prune(&mut self, oldest_live: FrameId) {
        let le = self.changes.partition_point(|&c| c <= oldest_live);
        if le >= 2 {
            self.changes.drain(..le - 1);
            self.drop_stale_checks();
        }
    }

    fn drop_stale_checks(&mut self) {
        if let Some(&first) = self.changes.first() {
            let stale = self.checks.partition_point(|&v| v < first);
            self.checks.drain(..stale);
        }
    }

    /// Does the remembered history reach back to frame `after`?
    fn known_since(&self, after: FrameId) -> bool {
        self.changes.first().is_some_and(|&c| c <= after)
    }

    /// Did the tile change in a frame after `after`, up to and including
    /// `upto`?
    fn changed_in(&self, after: FrameId, upto: FrameId) -> bool {
        let i = self.changes.partition_point(|&c| c <= after);
        self.changes.get(i).is_some_and(|&c| c <= upto)
    }

    fn unverified_at(&self, frame: FrameId) -> bool {
        // Epoch of `frame`: [start, end).
        let i = self.changes.partition_point(|&c| c <= frame);
        if i == 0 {
            return true;
        }
        let start = self.changes[i - 1];
        let end = self.changes.get(i).copied().unwrap_or(FrameId::MAX);
        let j = self.checks.partition_point(|&v| v < start);
        !self.checks.get(j).is_some_and(|&v| v < end)
    }
}

#[derive(Debug, Clone)]
struct Stored {
    seq: u64,
    snap: RegionSnapshot,
}

/// A recorded rigid move: `frame`'s content in `geo.0.dst` is `prev`'s
/// content shifted. `geo.1` is the frame's bounds.
#[derive(Debug, Clone)]
struct Step {
    frame: FrameId,
    prev: FrameId,
    geo: (Move, Rect),
}

/// How a region follows motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    /// Read from the pixels: it is wherever its content is.
    Move,
    /// Reported live: where it was reported and where its content went.
    Both,
    /// Not tied to content (windows, manual hides).
    Stay,
}

fn follow(source: CandidateSource) -> Follow {
    match source {
        CandidateSource::Ocr => Follow::Move,
        CandidateSource::Uia
        | CandidateSource::UiaText
        | CandidateSource::DiscordDom
        | CandidateSource::Browser => Follow::Both,
        CandidateSource::Window | CandidateSource::Manual => Follow::Stay,
    }
}

/// Per-capture temporal state. Reset when the source changes size.
#[derive(Debug, Clone, Default)]
pub struct TemporalModel {
    grid: TileGrid,
    tiles: Vec<TileState>,
    /// Sorted by (frame, seq).
    snapshots: Vec<Stored>,
    next_seq: u64,
    /// Snapshots received since the last `clear_snapshots`.
    received: u64,
    /// Ascending by frame.
    steps: Vec<Step>,
    /// Every frame in `motion_from + 1 ..= motion_to` was examined for
    /// motion (frames without a step didn't move rigidly).
    motion_from: FrameId,
    motion_to: FrameId,
    /// The pixel rows that hold checked content at frame `checked_at` (the
    /// newest frame examined for motion). Always a subset of the truth:
    /// whatever is in doubt is left out.
    checked: RowBits,
    checked_at: FrameId,
    /// (frame, capture time), ascending. Only marks use them.
    times: VecDeque<(FrameId, u64)>,
}

impl TemporalModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn grid(&self) -> &TileGrid {
        &self.grid
    }

    /// Start a new tile grid: every tile counts as changed at `frame`.
    pub fn reset_grid(&mut self, grid: TileGrid, frame: FrameId) {
        self.grid = grid;
        self.tiles = vec![TileState::changed_at(frame); grid.len()];
        self.steps.clear();
        self.motion_from = frame;
        self.motion_to = frame;
        self.checked = RowBits::new(&grid);
        self.checked_at = frame;
    }

    /// The diff of `frame` against `prev` (the previous kept frame) was
    /// examined for motion; `mv` is what it found. Call after
    /// [`Self::record_changes`] for the same frame, for every frame in order.
    pub fn record_motion(&mut self, frame: FrameId, prev: FrameId, mv: Option<Move>) {
        let in_order = prev == self.motion_to && frame > prev;
        if !in_order {
            // A gap in the chain: nothing can be tracked across it.
            self.steps.clear();
            self.motion_from = frame;
        }
        self.motion_to = frame;
        // What the rows said at `prev`, if they are known for it.
        let mut rows = std::mem::take(&mut self.checked);
        if !in_order || self.checked_at != prev || !rows.fits(&self.grid) {
            rows = RowBits::new(&self.grid);
        }
        match mv {
            Some(mv) => {
                self.add_checked_tiles(&mut rows, prev);
                self.steps.push(Step {
                    frame,
                    prev,
                    geo: (mv, self.grid.bounds()),
                });
                let last = self.steps.len() - 1;
                rows = self.step_rows(rows, last);
                self.settle(&mut rows, frame);
                if self.steps.len() > MAX_STEPS {
                    let old = self.steps.remove(0);
                    self.motion_from = old.frame;
                }
            }
            // Nothing moved: no tile can have become whole, the changed
            // ones just lose their rows.
            None => self.drop_changed(&mut rows, prev, frame),
        }
        self.checked = rows;
        self.checked_at = frame;
    }

    /// Motion steps currently stored.
    pub fn motion_steps(&self) -> usize {
        self.steps.len()
    }

    /// Verify the exact copies of step `i` whose source was verified.
    fn transfer(&mut self, i: usize) {
        let Some(step) = self.steps.get(i) else {
            return;
        };
        let (frame, prev) = (step.frame, step.prev);
        let (dx, dy) = (step.geo.0.dx, step.geo.0.dy);
        let bounds = self.grid.bounds();
        let mut verify = Vec::new();
        for &t in &step.geo.0.exact {
            if !self.tiles.get(t).is_some_and(|s| s.unverified_at(frame)) {
                continue;
            }
            let src = self.grid.tile_rect(t).offset(-dx, -dy);
            if !bounds.contains(&src) {
                continue;
            }
            let range = self.grid.touching(&src);
            let checked = (range.r0..range.r1).all(|r| {
                (range.c0..range.c1).all(|c| !self.tiles[self.grid.index(c, r)].unverified_at(prev))
            });
            if checked {
                verify.push(t);
            }
        }
        for t in verify {
            self.tiles[t].verify(frame);
        }
    }

    /// Carry `r` (content position in `from`) to frame `to`. `None` when the
    /// steps between them aren't all known.
    fn track(&self, r: Rect, from: FrameId, to: FrameId) -> Option<Vec<Rect>> {
        if from == to {
            return Some(vec![r]);
        }
        let known = self.motion_from..=self.motion_to;
        if !known.contains(&from) || !known.contains(&to) {
            return None;
        }
        let (lo, hi) = (from.min(to), from.max(to));
        let a = self.steps.partition_point(|s| s.frame <= lo);
        let b = self.steps.partition_point(|s| s.frame <= hi);
        let steps = &self.steps[a..b];
        let mut pieces = vec![r];
        let mut apply = |step: &Step, dir: Dir| {
            pieces = merge_pieces(
                pieces
                    .iter()
                    .flat_map(|p| track_cover(p, &step.geo, dir))
                    .collect(),
            );
        };
        if from < to {
            steps.iter().for_each(|s| apply(s, Dir::Forward));
        } else {
            steps.iter().rev().for_each(|s| apply(s, Dir::Backward));
        }
        Some(pieces)
    }

    /// Tiles that changed at `frame` (compared to the previous kept frame).
    pub fn record_changes(&mut self, frame: FrameId, tiles: impl IntoIterator<Item = usize>) {
        // A change reported for a frame the checked rows are already past
        // takes the tile's rows with it.
        let late = frame <= self.checked_at;
        let cols = self.grid.cols.max(1) as usize;
        for i in tiles {
            if let Some(t) = self.tiles.get_mut(i) {
                t.record_change(frame);
                if late {
                    let r = self.grid.tile_rect(i);
                    self.checked.fill(i % cols, r.y, r.bottom(), false);
                }
            }
        }
    }

    /// Every tile changed at `frame`.
    pub fn record_all_changed(&mut self, frame: FrameId) {
        for t in &mut self.tiles {
            t.record_change(frame);
        }
        if frame <= self.checked_at {
            self.checked = RowBits::new(&self.grid);
        }
    }

    /// OCR (or another check) covered `rects` (local pixels) as of `frame`.
    /// Only tiles fully inside the union of `rects` count as verified.
    pub fn mark_verified(&mut self, frame: FrameId, rects: &[Rect]) {
        if self.tiles.is_empty() || rects.is_empty() {
            return;
        }
        let mut candidates = TileSet::new(self.grid.len());
        for r in rects {
            let range = self.grid.touching(r);
            for row in range.r0..range.r1 {
                for col in range.c0..range.c1 {
                    candidates.insert(self.grid.index(col, row));
                }
            }
        }
        for i in candidates.iter() {
            let tr = self.grid.tile_rect(i);
            if covered_by(&tr, rects) {
                self.tiles[i].verify(frame);
            }
        }
        // Content checked here may have moved on since.
        self.carry_checks(frame);
    }

    /// The rows of every tile column that hold checked content at `frame`,
    /// as far as whole tiles say.
    fn checked_rows(&self, frame: FrameId) -> RowBits {
        let mut rows = RowBits::new(&self.grid);
        self.add_checked_tiles(&mut rows, frame);
        rows
    }

    fn add_checked_tiles(&self, rows: &mut RowBits, frame: FrameId) {
        let cols = self.grid.cols.max(1) as usize;
        for (i, t) in self.tiles.iter().enumerate() {
            if !t.unverified_at(frame) {
                let r = self.grid.tile_rect(i);
                rows.fill(i % cols, r.y, r.bottom(), true);
            }
        }
    }

    /// Tiles that changed after `after`, up to `upto`, no longer hold what
    /// was checked: nothing says which of their rows still do.
    fn drop_changed(&self, rows: &mut RowBits, after: FrameId, upto: FrameId) {
        let cols = self.grid.cols.max(1) as usize;
        for (i, t) in self.tiles.iter().enumerate() {
            if t.changed_in(after, upto) {
                let r = self.grid.tile_rect(i);
                rows.fill(i % cols, r.y, r.bottom(), false);
            }
        }
    }

    /// `rows` hold checked content at `frame`: verify the tiles that are
    /// nothing but such rows, and add the rows of tiles verified already.
    fn settle(&mut self, rows: &mut RowBits, frame: FrameId) {
        let cols = self.grid.cols.max(1) as usize;
        for i in 0..self.tiles.len() {
            let r = self.grid.tile_rect(i);
            if !self.tiles[i].unverified_at(frame) {
                rows.fill(i % cols, r.y, r.bottom(), true);
            } else if rows.covers(i % cols, r.y, r.bottom()) {
                self.tiles[i].verify(frame);
            }
        }
    }

    /// The rows that hold checked content after step `i`, given the ones
    /// that did before it (`rows`, as of the step's previous frame).
    ///
    /// A vertical move is followed row by row. A row of the new frame is
    /// checked when the move provably brought it from a checked row (never
    /// inside a tile where the pointer was bridged), when its own pixels
    /// didn't change and it was checked, or when its whole tile didn't
    /// change and it was checked. A horizontal move is followed tile by
    /// tile (see [`Self::transfer`]).
    fn step_rows(&mut self, rows: RowBits, i: usize) -> RowBits {
        let Some(step) = self.steps.get(i) else {
            return RowBits::new(&self.grid);
        };
        let (frame, prev) = (step.frame, step.prev);
        let mv = &step.geo.0;
        if mv.dx != 0 {
            self.transfer(i);
            return self.checked_rows(frame);
        }
        let cols = self.grid.cols.max(1) as usize;
        let mut proven = RowBits::new(&self.grid);
        for r in &mv.dst {
            let range = self.grid.touching(r);
            for c in range.c0..range.c1 {
                let col = self.grid.span_rect(c, c + 1, 0, 1);
                if r.x <= col.x && r.right() >= col.right() {
                    proven.fill(c as usize, r.y, r.bottom(), true);
                }
            }
        }
        for &t in &mv.bridged {
            let r = self.grid.tile_rect(t);
            proven.fill(t % cols, r.y, r.bottom(), false);
        }
        let mut next = rows.shifted(mv.dy);
        next.and(&proven);
        if mv.same.fits(&self.grid) {
            next.or_both(&rows, &mv.same);
        }
        for (t, state) in self.tiles.iter().enumerate() {
            if !state.changed_in(prev, frame) {
                let r = self.grid.tile_rect(t);
                next.take(&rows, t % cols, r.y, r.bottom());
            }
        }
        next
    }

    /// A check landed at `frame`: carry it to every later frame, and verify
    /// there the tiles that hold nothing but content checked by then.
    fn carry_checks(&mut self, frame: FrameId) {
        if frame >= self.motion_to {
            if frame == self.checked_at && self.checked.fits(&self.grid) {
                let mut rows = std::mem::take(&mut self.checked);
                self.add_checked_tiles(&mut rows, frame);
                self.checked = rows;
            }
            return;
        }
        let first = self.steps.partition_point(|s| s.frame <= frame);
        if frame < self.motion_from {
            // The chain doesn't reach back to the check: tile by tile, from
            // what each step's previous frame says.
            for i in first..self.steps.len() {
                self.transfer(i);
            }
        } else {
            let mut rows = self.checked_rows(frame);
            let mut at = frame;
            for i in first..self.steps.len() {
                let (step_frame, prev) = (self.steps[i].frame, self.steps[i].prev);
                if prev != at {
                    // Frames without a move in between.
                    self.drop_changed(&mut rows, at, prev);
                    self.add_checked_tiles(&mut rows, prev);
                }
                rows = self.step_rows(rows, i);
                self.settle(&mut rows, step_frame);
                at = step_frame;
            }
            if at != self.motion_to {
                self.drop_changed(&mut rows, at, self.motion_to);
            }
            if self.checked_at == self.motion_to && self.checked.fits(&self.grid) {
                rows.or(&self.checked);
            }
            self.checked = rows;
            self.checked_at = self.motion_to;
        }
        let mut rows = std::mem::take(&mut self.checked);
        if self.checked_at != self.motion_to || !rows.fits(&self.grid) {
            rows = RowBits::new(&self.grid);
            self.checked_at = self.motion_to;
        }
        self.settle(&mut rows, self.motion_to);
        self.checked = rows;
    }

    pub fn is_unverified(&self, tile: usize, frame: FrameId) -> bool {
        self.tiles.get(tile).is_some_and(|t| t.unverified_at(frame))
    }

    /// Did new content show up under `area` (local pixels) after frame
    /// `after`, by frame `at`: changed since, and not checked as of `at`?
    /// Content that only moved here intact keeps its check, so it isn't new.
    /// Where history doesn't reach back to `after` (capture restarted,
    /// history forgotten) or there's no grid yet, it is.
    pub fn new_content_in(&self, area: &Rect, after: FrameId, at: FrameId) -> bool {
        if self.tiles.is_empty() {
            return true;
        }
        let range = self.grid.touching(area);
        (range.r0..range.r1).any(|row| {
            (range.c0..range.c1).any(|col| {
                let t = &self.tiles[self.grid.index(col, row)];
                !t.known_since(after) || (t.changed_in(after, at) && t.unverified_at(at))
            })
        })
    }

    pub fn unverified_count(&self, frame: FrameId) -> usize {
        self.tiles.iter().filter(|t| t.unverified_at(frame)).count()
    }

    pub fn submit(&mut self, snap: RegionSnapshot) {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.received += 1;
        let pos = self
            .snapshots
            .partition_point(|s| s.snap.frame <= snap.frame);
        self.snapshots.insert(pos, Stored { seq, snap });
        if self.snapshots.len() > MAX_SNAPSHOTS {
            // Only reachable if frames stop advancing while snapshots pour in.
            // Dropping the oldest stamped one is the least harmful option; its
            // regions are almost certainly repeated by newer snapshots.
            tracing::warn!(
                count = self.snapshots.len(),
                "region snapshot backlog over cap; dropping oldest"
            );
            self.snapshots.remove(0);
        }
    }

    /// Number of snapshots received since the last [`Self::clear_snapshots`].
    pub fn snapshots_received(&self) -> u64 {
        self.received
    }

    pub fn snapshot_count(&self) -> usize {
        self.snapshots.len()
    }

    /// The tiles touching a pending area of any stored snapshot: where
    /// content is covered until it has been checked. `map` as in
    /// [`Self::covers`].
    pub fn pending_tiles(&self, map: &SourceMapping) -> TileSet {
        let mut out = TileSet::new(self.grid.len());
        for stored in &self.snapshots {
            for area in &stored.snap.pending_areas {
                let Some(rect) = map.cover_to_local(area) else {
                    continue;
                };
                let range = self.grid.touching(&rect);
                for row in range.r0..range.r1 {
                    for col in range.c0..range.c1 {
                        out.insert(self.grid.index(col, row));
                    }
                }
            }
        }
        out
    }

    pub fn clear_snapshots(&mut self) {
        self.snapshots.clear();
        self.received = 0;
    }

    /// Indices (into `snapshots`) that apply to frame `f`.
    fn selected(&self, f: FrameId) -> impl Iterator<Item = &RegionSnapshot> {
        let le = self.snapshots.partition_point(|s| s.snap.frame <= f);
        let base_seq = if le > 0 {
            Some(self.snapshots[le - 1].seq)
        } else {
            None
        };
        self.snapshots
            .iter()
            .enumerate()
            .filter(move |(i, s)| {
                if *i >= le {
                    return true; // frame > f
                }
                match base_seq {
                    Some(b) => s.seq >= b, // the base itself, or a late arrival
                    None => false,
                }
            })
            .map(|(_, s)| &s.snap)
    }

    /// Drop snapshots and tile history that no frame `>= oldest_live` needs.
    pub fn prune(&mut self, oldest_live: FrameId) {
        for t in &mut self.tiles {
            t.prune(oldest_live);
        }
        let le = self
            .snapshots
            .partition_point(|s| s.snap.frame <= oldest_live);
        if le == 0 {
            return;
        }
        let base_seq = self.snapshots[le - 1].seq;
        let mut i = 0;
        self.snapshots.retain(|s| {
            let keep = i >= le || s.seq >= base_seq;
            i += 1;
            keep
        });
        // Steps are needed from the oldest kept snapshot on.
        let floor = self
            .snapshots
            .first()
            .map_or(oldest_live, |s| s.snap.frame.min(oldest_live));
        let old = self.steps.partition_point(|s| s.frame <= floor);
        if old > 0 {
            self.steps.drain(..old);
            self.motion_from = self.motion_from.max(floor.min(self.motion_to));
        }
    }

    /// Areas to cover in frame `frame`, in local pixels. `map` is the source
    /// mapping that was current when `frame` was captured.
    pub fn covers(&self, frame: FrameId, map: &SourceMapping) -> Vec<Cover> {
        let mut out = Vec::new();
        let mut pending: Vec<Rect> = Vec::new();
        for snap in self.selected(frame) {
            for region in &snap.regions {
                let Some(rect) = map.cover_to_local(&region.rect) else {
                    continue;
                };
                let category = region.category;
                let how = follow(region.source);
                let moved = match how {
                    Follow::Stay => None,
                    _ => self.track(rect, snap.frame, frame),
                };
                match moved {
                    Some(pieces) => {
                        if how == Follow::Both {
                            out.push(Cover { rect, category });
                        }
                        out.extend(pieces.into_iter().map(|rect| Cover { rect, category }));
                    }
                    None => out.push(Cover { rect, category }),
                }
            }
            for area in &snap.pending_areas {
                if let Some(rect) = map.cover_to_local(area) {
                    pending.push(rect);
                }
            }
        }
        pending.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
        pending.dedup();
        if !self.tiles.is_empty() {
            for p in &pending {
                self.unverified_in(frame, p, &mut out);
            }
        }
        out.sort_unstable_by_key(Cover::sort_key);
        out.dedup();
        out
    }

    /// Unverified tiles inside `area`, merged and clipped to `area`.
    fn unverified_in(&self, frame: FrameId, area: &Rect, out: &mut Vec<Cover>) {
        let range = self.grid.touching(area);
        if range.is_empty() {
            return;
        }
        let g = &self.grid;
        let rects = crate::tiles::merge_tiles_where(g, |i| {
            let (c, r) = g.col_row(i);
            c >= range.c0
                && c < range.c1
                && r >= range.r0
                && r < range.r1
                && self.tiles[i].unverified_at(frame)
        });
        for r in rects {
            let clipped = r.intersect(area);
            if !clipped.is_empty() {
                out.push(Cover {
                    rect: clipped,
                    category: Category::Unverified,
                });
            }
        }
    }
}

impl TemporalModel {
    /// `frame` was captured at `ms` (engine clock). Marks use capture times
    /// to tell how fast content moves.
    pub fn note_frame_time(&mut self, frame: FrameId, ms: u64) {
        if self.times.back().is_some_and(|&(f, _)| f >= frame) {
            return;
        }
        self.times.push_back((frame, ms));
        while self.times.len() > MAX_TIMES {
            self.times.pop_front();
        }
    }

    /// When `frame` was captured, if remembered.
    /// The newest frame captured at or before `ms` (engine clock).
    pub fn frame_at_or_before(&self, ms: u64) -> Option<FrameId> {
        let i = self.times.partition_point(|&(_, t)| t <= ms);
        i.checked_sub(1)
            .and_then(|i| self.times.get(i))
            .map(|&(f, _)| f)
    }

    pub fn frame_time(&self, frame: FrameId) -> Option<u64> {
        let i = self.times.partition_point(|&(f, _)| f < frame);
        self.times
            .get(i)
            .filter(|&&(f, _)| f == frame)
            .map(|&(_, t)| t)
    }

    /// What the highlight overlay shows for `frame`, in local pixels: one
    /// box per hidden thing, where its content is. Never used for a stream.
    ///
    /// Regions that follow content move rigidly with the content under most
    /// of them, and disappear once it scrolled out of its pane. The same
    /// thing reported twice (OCR and UIA, an old and a new snapshot) shows
    /// once, newest first. Unchecked areas show as a few plain boxes.
    ///
    /// With `at_ms` (engine clock: when the drawing will be on screen),
    /// content that is moving is carried on at its recent speed past
    /// `frame`, so boxes keep up with a scroll instead of trailing it.
    pub fn marks(&self, frame: FrameId, map: &SourceMapping, at_ms: Option<u64>) -> Marks {
        let bounds = (!self.tiles.is_empty()).then(|| self.grid.bounds());
        let frame_ms = self.frame_time(frame);
        let lead = match (at_ms, frame_ms) {
            (Some(at), Some(tf)) if at.saturating_sub(tf) <= MAX_LEAD_MS => {
                Some(at.saturating_sub(tf))
            }
            _ => None,
        };
        let snaps: Vec<&RegionSnapshot> = self.selected(frame).collect();
        let mut out: Vec<Cover> = Vec::new();
        let mut moving_until: Option<u64> = None;
        for snap in snaps.iter().rev() {
            for region in &snap.regions {
                let Some(mut rect) = map.cover_to_local(&region.rect) else {
                    continue;
                };
                if follow(region.source) != Follow::Stay {
                    if let Some(r) = self.carry(rect, snap.frame, frame) {
                        rect = r;
                    }
                    if let (Some(lead), Some(tf)) = (lead, frame_ms)
                        && !rect.is_empty()
                        && let Some(v) = self.speed(&rect, frame, tf)
                    {
                        let ahead = |speed: f32| {
                            (speed * lead as f32)
                                .clamp(-MAX_AHEAD_PX, MAX_AHEAD_PX)
                                .round() as i32
                        };
                        let (dx, dy) = (ahead(v.vx), ahead(v.vy));
                        if lead > 0 {
                            moving_until = moving_until.max(Some(tf + MAX_LEAD_MS));
                        }
                        let moved = rect.offset(dx, dy);
                        rect = if v.area.contains(&rect) {
                            moved.intersect(&v.area)
                        } else {
                            moved
                        };
                    }
                }
                if let Some(b) = bounds {
                    rect = rect.intersect(&b);
                }
                if rect.is_empty() {
                    continue;
                }
                let category = region.category;
                let mut dup = false;
                for o in out.iter_mut().filter(|o| o.category == category) {
                    if same_place(&o.rect, &rect) {
                        // Keep the newer box, unless the older one holds it.
                        if rect.contains(&o.rect) && rect != o.rect {
                            o.rect = rect;
                        }
                        dup = true;
                        break;
                    }
                }
                if !dup {
                    out.push(Cover { rect, category });
                }
            }
        }
        if !self.tiles.is_empty() {
            let mut pending: Vec<Rect> = snaps
                .iter()
                .flat_map(|s| s.pending_areas.iter())
                .filter_map(|a| map.cover_to_local(a))
                .collect();
            pending.sort_unstable_by_key(|r| (r.y, r.x, r.w, r.h));
            pending.dedup();
            let gap = self.grid.tile as i32;
            for p in &pending {
                let mut tiles = Vec::new();
                self.unverified_in(frame, p, &mut tiles);
                let boxes: Vec<Rect> = tiles.iter().map(|c| c.rect).collect();
                for rect in cluster(boxes, gap) {
                    let rect = rect.intersect(p);
                    if !rect.is_empty()
                        && !out
                            .iter()
                            .any(|o| o.category == Category::Unverified && o.rect.contains(&rect))
                    {
                        out.push(Cover {
                            rect,
                            category: Category::Unverified,
                        });
                    }
                }
            }
        }
        out.sort_unstable_by_key(Cover::sort_key);
        out.dedup();
        Marks {
            marks: out,
            moving_until,
        }
    }

    /// Carry `r` (content position in `from`) rigidly to frame `to`: it moves
    /// with each step that moved most of it. `None` when the steps between
    /// aren't all known; an empty rect when its content left the view.
    fn carry(&self, r: Rect, from: FrameId, to: FrameId) -> Option<Rect> {
        if from == to {
            return Some(r);
        }
        let known = self.motion_from..=self.motion_to;
        if !known.contains(&from) || !known.contains(&to) {
            return None;
        }
        let (lo, hi) = (from.min(to), from.max(to));
        let a = self.steps.partition_point(|s| s.frame <= lo);
        let b = self.steps.partition_point(|s| s.frame <= hi);
        let steps = &self.steps[a..b];
        let mut r = r;
        let mut apply = |step: &Step, dir: Dir| {
            if r.is_empty() {
                return;
            }
            let (dx, dy) = (step.geo.0.dx, step.geo.0.dy);
            let dst = &step.geo.0.dst;
            let src: Vec<Rect> = dst.iter().map(|d| d.offset(-dx, -dy)).collect();
            let (from, to, (sx, sy)) = match dir {
                Dir::Forward => (&src, dst, (dx, dy)),
                Dir::Backward => (dst, &src, (-dx, -dy)),
            };
            if mostly_in(&r, from) {
                let area = bbox(to).unwrap_or_default();
                r = r.offset(sx, sy).intersect(&area);
            } else if mostly_in(&r, to) {
                // Other content moved over it: its own scrolled away.
                r = Rect::default();
            }
        };
        if from < to {
            steps.iter().for_each(|s| apply(s, Dir::Forward));
        } else {
            steps.iter().rev().for_each(|s| apply(s, Dir::Backward));
        }
        Some(r)
    }

    /// How fast the content at `r` (in `frame`, captured at `frame_ms`)
    /// moved just before it; `None` when it didn't recently.
    fn speed(&self, r: &Rect, frame: FrameId, frame_ms: u64) -> Option<Speed> {
        let end = self.steps.partition_point(|s| s.frame <= frame);
        let mut r = *r;
        let (mut sx, mut sy) = (0i64, 0i64);
        let mut newest: Option<(u64, Rect)> = None;
        let mut start: Option<u64> = None;
        let mut moves = 0u64;
        for step in self.steps[..end].iter().rev() {
            let Some(t) = self.frame_time(step.frame) else {
                break;
            };
            if frame_ms.saturating_sub(t) > SPEED_WINDOW_MS {
                break;
            }
            let dst = &step.geo.0.dst;
            if !mostly_in(&r, dst) {
                continue;
            }
            let (dx, dy) = (step.geo.0.dx, step.geo.0.dy);
            sx += dx as i64;
            sy += dy as i64;
            if newest.is_none() {
                newest = Some((t, bbox(dst).unwrap_or_default()));
            }
            start = self.frame_time(step.prev).or(start);
            moves += 1;
            r = r.offset(-dx, -dy);
        }
        let (t, area) = newest?;
        if sx == 0 && sy == 0 {
            return None;
        }
        // It moved every `interval` ms; a frame that much later without
        // moving means it stopped.
        let interval = t.saturating_sub(start.unwrap_or(t)) / moves.max(1);
        let stop = (interval * 3 / 2).clamp(MIN_SPEED_SPAN_MS, SPEED_STOP_MS);
        if frame_ms.saturating_sub(t) > stop {
            return None;
        }
        let span = frame_ms
            .saturating_sub(start.unwrap_or(t))
            .clamp(MIN_SPEED_SPAN_MS, SPEED_WINDOW_MS) as f32;
        Some(Speed {
            vx: sx as f32 / span,
            vy: sy as f32 / span,
            area,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_core::scene::{CandidateSource, Region};

    fn grid() -> TileGrid {
        TileGrid::new(256, 256, 64)
    }

    fn region(rect: Rect, category: Category) -> Region {
        Region {
            rect,
            category,
            source: CandidateSource::Ocr,
            window: None,
        }
    }

    fn snap(frame: FrameId, regions: Vec<Region>, pending: Vec<Rect>) -> RegionSnapshot {
        RegionSnapshot {
            frame,
            regions,
            pending_areas: pending,
        }
    }

    fn map() -> SourceMapping {
        SourceMapping::unscaled(Rect::new(0, 0, 256, 256))
    }

    #[test]
    fn tile_unverified_until_checked() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        // Everything starts unverified.
        assert_eq!(t.unverified_count(1), 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        assert_eq!(t.unverified_count(1), 0);
        // Tile 5 changes at frame 4.
        t.record_changes(4, [5]);
        assert!(
            !t.is_unverified(5, 3),
            "frames before the change stay verified"
        );
        assert!(t.is_unverified(5, 4));
        assert!(t.is_unverified(5, 9));
        // Checking frame 3 doesn't help frame 4.
        t.mark_verified(3, &[Rect::new(0, 0, 256, 256)]);
        assert!(t.is_unverified(5, 4));
        // Checking frame 6 does (for every frame up to 6 and later until the next change).
        t.mark_verified(6, &[Rect::new(0, 0, 256, 256)]);
        assert!(!t.is_unverified(5, 4));
        assert!(!t.is_unverified(5, 10));
    }

    #[test]
    fn held_back_frames_use_their_own_history() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        t.record_changes(10, [0]);
        t.record_changes(12, [0]);
        t.mark_verified(10, &[Rect::new(0, 0, 64, 64)]);
        assert!(!t.is_unverified(0, 9));
        assert!(!t.is_unverified(0, 10));
        assert!(!t.is_unverified(0, 11));
        assert!(
            t.is_unverified(0, 12),
            "change at 12 is after verification at 10"
        );
        assert!(t.is_unverified(0, 13));
    }

    #[test]
    fn late_change_report_splits_the_checked_epoch() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(8, &[Rect::new(0, 0, 256, 256)]);
        // A change at frame 5 resolved after the frame-8 check: frame 8's
        // content (from 5 on) was checked, the content before 5 was not.
        t.record_changes(5, [3]);
        assert!(!t.is_unverified(3, 5));
        assert!(!t.is_unverified(3, 6));
        assert!(!t.is_unverified(3, 20));
        assert!(t.is_unverified(3, 4));
    }

    #[test]
    fn a_later_check_does_not_vouch_for_content_that_changed_before_it() {
        // Something shows up at 10 and is gone at 12 (a flash, or text
        // scrolling past). OCR only ever sees frame 13.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        t.record_changes(10, [0]);
        t.record_changes(12, [0]);
        t.mark_verified(13, &[Rect::new(0, 0, 256, 256)]);
        assert!(!t.is_unverified(0, 9), "checked at 1, unchanged until 10");
        assert!(t.is_unverified(0, 10), "frames 10..12 were never checked");
        assert!(t.is_unverified(0, 11));
        assert!(!t.is_unverified(0, 12), "13 checked the content from 12 on");
        assert!(!t.is_unverified(0, 30));
        // An untouched tile is still fine everywhere.
        assert!(!t.is_unverified(1, 11));
    }

    #[test]
    fn continuously_changing_tile_is_only_verified_on_checked_frames() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        for f in 2..=20 {
            t.record_changes(f, [0]);
        }
        t.mark_verified(15, &[Rect::new(0, 0, 64, 64)]);
        for f in 1..=20 {
            assert_eq!(t.is_unverified(0, f), f != 15, "frame {f}");
        }
    }

    #[test]
    fn prune_keeps_the_epoch_of_the_oldest_live_frame() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(2, &[Rect::new(0, 0, 256, 256)]);
        t.record_changes(5, [0]);
        t.record_changes(9, [0]);
        t.mark_verified(6, &[Rect::new(0, 0, 256, 256)]);
        let before: Vec<bool> = (7..=12).map(|f| t.is_unverified(0, f)).collect();
        t.prune(7);
        let after: Vec<bool> = (7..=12).map(|f| t.is_unverified(0, f)).collect();
        assert_eq!(before, after);
        assert_eq!(after, vec![false, false, true, true, true, true]);
        // Pruned history reads as unknown, never as verified.
        assert!(t.is_unverified(0, 3));
    }

    #[test]
    fn partial_verification_does_not_verify_a_tile() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 63, 64)]);
        assert!(t.is_unverified(0, 1));
        t.mark_verified(1, &[Rect::new(0, 0, 32, 64), Rect::new(32, 0, 32, 64)]);
        assert!(!t.is_unverified(0, 1));
        assert!(t.is_unverified(1, 1));
    }

    #[test]
    fn overflowing_change_history_stays_conservative() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 64, 64)]);
        let last = MAX_TRACKED_CHANGES as u64 + 30;
        for f in 2..=last {
            t.record_changes(f, [0]);
        }
        // More changes than remembered: the oldest boundaries are forgotten
        // and their frames read as unverified, even the one checked at 1.
        assert!(t.is_unverified(0, 1));
        assert!(t.is_unverified(0, 2));
        t.mark_verified(20, &[Rect::new(0, 0, 64, 64)]);
        assert!(t.is_unverified(0, 20), "20 is before remembered history");
        t.mark_verified(last - 5, &[Rect::new(0, 0, 64, 64)]);
        assert!(!t.is_unverified(0, last - 5));
        for f in last - 4..=last {
            assert!(t.is_unverified(0, f), "frame {f} must stay unverified");
        }
        t.mark_verified(last, &[Rect::new(0, 0, 64, 64)]);
        assert!(!t.is_unverified(0, last + 5));
    }

    #[test]
    fn out_of_order_change_before_full_history_is_ignored_safely() {
        let mut s = TileState::default();
        for f in 10..10 + MAX_TRACKED_CHANGES as u64 {
            s.record_change(f);
        }
        s.record_change(5);
        assert_eq!(s.changes[0], 10);
        assert!(s.unverified_at(5));
        assert!(s.unverified_at(4));
        // With room, an out-of-order change is inserted in place.
        let mut s = TileState::changed_at(10);
        s.verify(12);
        s.record_change(11);
        assert!(s.unverified_at(10), "10's content was never checked");
        assert!(!s.unverified_at(11));
    }

    #[test]
    fn pending_tiles_are_the_ones_any_stored_pending_area_touches() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        assert_eq!(t.pending_tiles(&map()).count(), 0);
        // A popup in one snapshot, a terminal in the next.
        t.submit(snap(5, vec![], vec![Rect::new(70, 70, 20, 20)]));
        t.submit(snap(8, vec![], vec![Rect::new(120, 0, 100, 10)]));
        let got = t.pending_tiles(&map());
        let g = grid();
        let want = [g.index(1, 1), g.index(1, 0), g.index(2, 0), g.index(3, 0)];
        assert_eq!(got.count(), want.len());
        assert!(want.iter().all(|&i| got.contains(i)));
        // Areas outside the captured source count for nothing.
        t.submit(snap(9, vec![], vec![Rect::new(5000, 5000, 50, 50)]));
        assert_eq!(t.pending_tiles(&map()).count(), want.len());
        t.clear_snapshots();
        assert_eq!(t.pending_tiles(&map()).count(), 0);
    }

    #[test]
    fn snapshot_rule_newest_at_or_before_plus_all_after() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(20, 0, 10, 10);
        let c = Rect::new(40, 0, 10, 10);
        t.submit(snap(5, vec![region(a, Category::Email)], vec![]));
        t.submit(snap(8, vec![region(b, Category::Phone)], vec![]));
        t.submit(snap(12, vec![region(c, Category::ApiKey)], vec![]));
        let rects = |f| {
            t.covers(f, &map())
                .into_iter()
                .map(|c| c.rect)
                .collect::<Vec<_>>()
        };
        // Before every snapshot: all arrived snapshots apply.
        assert_eq!(rects(3), vec![a, b, c]);
        // Frame 6: newest <= 6 is @5, plus @8 and @12.
        assert_eq!(rects(6), vec![a, b, c]);
        // Frame 9: @8 (not @5) plus @12.
        assert_eq!(rects(9), vec![b, c]);
        // Frame 12 and later: only @12.
        assert_eq!(rects(12), vec![c]);
        assert_eq!(rects(100), vec![c]);
    }

    #[test]
    fn late_arrival_with_older_stamp_is_not_masked() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        let live = Rect::new(0, 0, 10, 10);
        let ocr = Rect::new(100, 100, 10, 10);
        t.submit(snap(12, vec![region(live, Category::Password)], vec![]));
        // OCR result for frame 10 arrives after the live snapshot for 12.
        t.submit(snap(10, vec![region(ocr, Category::Email)], vec![]));
        let covers = t.covers(12, &map());
        assert!(covers.iter().any(|c| c.rect == live));
        assert!(covers.iter().any(|c| c.rect == ocr));
        // A newer snapshot supersedes both.
        t.submit(snap(13, vec![], vec![]));
        assert!(t.covers(13, &map()).is_empty());
        // ...but frame 12 still needs them.
        assert_eq!(t.covers(12, &map()).len(), 2);
    }

    #[test]
    fn prune_keeps_everything_live_frames_need() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        for f in [2u64, 4, 6, 8, 10] {
            t.submit(snap(
                f,
                vec![region(Rect::new(f as i32, 0, 1, 1), Category::Email)],
                vec![],
            ));
        }
        let before: Vec<_> = (6..=12).map(|f| t.covers(f, &map())).collect();
        t.prune(6);
        assert_eq!(t.snapshot_count(), 3); // @6, @8, @10
        let after: Vec<_> = (6..=12).map(|f| t.covers(f, &map())).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn pending_areas_cover_only_unverified_tiles_inside_them() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        // Tiles (0,0) and (1,0) change at frame 3; (3,3) too.
        t.record_changes(3, [0, 1, 15]);
        let pending = Rect::new(10, 10, 100, 100); // overlaps tiles 0,1,4,5
        t.submit(snap(3, vec![], vec![pending]));
        let covers = t.covers(3, &map());
        assert_eq!(
            covers,
            vec![Cover {
                rect: Rect::new(10, 10, 100, 54),
                category: Category::Unverified
            }]
        );
        // Tile 15 is unverified but outside any pending area: not covered.
        // Frame 2 predates the change: nothing unverified.
        assert!(t.covers(2, &map()).is_empty());
    }

    #[test]
    fn regions_are_mapped_and_clipped_to_the_source() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        let m = SourceMapping::unscaled(Rect::new(1000, 1000, 256, 256));
        t.submit(snap(
            1,
            vec![
                region(Rect::new(990, 990, 20, 20), Category::Email),
                region(Rect::new(0, 0, 20, 20), Category::Phone),
            ],
            vec![],
        ));
        let covers = t.covers(1, &m);
        assert_eq!(
            covers,
            vec![Cover {
                rect: Rect::new(0, 0, 10, 10),
                category: Category::Email
            }]
        );
    }

    #[test]
    fn whole_frame_pending_after_reset_covers_everything() {
        let mut t = TemporalModel::new();
        t.reset_grid(TileGrid::new(200, 100, 64), 7);
        t.submit(snap(7, vec![], vec![Rect::new(-50, -50, 1000, 1000)]));
        let covers = t.covers(7, &SourceMapping::unscaled(Rect::new(0, 0, 200, 100)));
        assert_eq!(
            covers,
            vec![Cover {
                rect: Rect::new(0, 0, 200, 100),
                category: Category::Unverified
            }]
        );
    }

    // ---- motion ----------------------------------------------------------

    /// The whole 256x256 frame scrolled up by `64 * rows` pixels: the top
    /// `256 - 64 * rows` rows are the previous frame's lower rows (exact
    /// copies), the bottom is newly revealed.
    fn scrolled(rows: i32) -> Move {
        let kept = 4 - rows as u32;
        Move {
            dx: 0,
            dy: -64 * rows,
            dst: vec![Rect::new(0, 0, 256, 64 * kept as i32)],
            exact: (0..kept * 4).map(|i| i as usize).collect(),
            bridged: vec![],
            same: RowBits::default(),
            kept: Default::default(),
            changed: vec![Rect::new(0, 0, 256, 256)],
        }
    }

    fn sourced(rect: Rect, source: CandidateSource) -> Region {
        Region {
            rect,
            category: Category::Email,
            source,
            window: None,
        }
    }

    fn scroll_at(t: &mut TemporalModel, frame: FrameId, rows: i32) {
        t.record_changes(frame, 0..16);
        t.record_motion(frame, frame - 1, Some(scrolled(rows)));
    }

    fn rects(covers: &[Cover]) -> Vec<Rect> {
        covers.iter().map(|c| c.rect).collect()
    }

    #[test]
    fn covers_follow_recorded_motion_both_ways() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        let item = Rect::new(10, 100, 50, 20);
        // Read in frame 1, shown in frame 2: it moved up with the page.
        t.submit(snap(1, vec![region(item, Category::Email)], vec![]));
        assert_eq!(rects(&t.covers(2, &map())), vec![Rect::new(10, 36, 50, 20)]);
        assert_eq!(rects(&t.covers(1, &map())), vec![item]);
        // Read in frame 2, applied to the held-back frame 1: back down.
        let mut t2 = TemporalModel::new();
        t2.reset_grid(grid(), 1);
        scroll_at(&mut t2, 2, 1);
        t2.submit(snap(
            2,
            vec![region(Rect::new(10, 36, 50, 20), Category::Email)],
            vec![],
        ));
        assert_eq!(rects(&t2.covers(1, &map())), vec![item]);
    }

    #[test]
    fn only_content_anchored_regions_move() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        let r = Rect::new(10, 100, 50, 20);
        let moved = Rect::new(10, 36, 50, 20);
        for (source, want) in [
            (CandidateSource::Ocr, vec![moved]),
            (CandidateSource::Uia, vec![moved, r]),
            (CandidateSource::UiaText, vec![moved, r]),
            (CandidateSource::DiscordDom, vec![moved, r]),
            (CandidateSource::Manual, vec![r]),
            (CandidateSource::Window, vec![r]),
        ] {
            t.clear_snapshots();
            t.submit(snap(1, vec![sourced(r, source)], vec![]));
            assert_eq!(rects(&t.covers(2, &map())), want, "{source:?}");
        }
    }

    #[test]
    fn without_a_complete_chain_regions_stay_put() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        // Frame 2 was never examined: frame 3's step can't be chained to 1.
        t.record_changes(3, 0..16);
        t.record_motion(3, 2, Some(scrolled(1)));
        let r = Rect::new(10, 100, 50, 20);
        t.submit(snap(1, vec![region(r, Category::Email)], vec![]));
        assert_eq!(rects(&t.covers(3, &map())), vec![r]);
        // Frames after the gap chain again.
        scroll_at(&mut t, 4, 1);
        t.clear_snapshots();
        t.submit(snap(3, vec![region(r, Category::Email)], vec![]));
        assert_eq!(rects(&t.covers(4, &map())), vec![Rect::new(10, 36, 50, 20)]);
    }

    #[test]
    fn verification_moves_with_exact_copies_only() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        scroll_at(&mut t, 2, 1);
        for i in 0..16 {
            // Rows 0..3 are copies of checked content; row 3 is new.
            assert_eq!(t.is_unverified(i, 2), i >= 12, "tile {i}");
        }
        // Paranoid's pending area only covers the revealed strip.
        let covers = t.covers(2, &map());
        assert!(covers.is_empty());
        t.submit(snap(2, vec![], vec![Rect::new(0, 0, 256, 256)]));
        assert_eq!(
            rects(&t.covers(2, &map())),
            vec![Rect::new(0, 192, 256, 64)]
        );
    }

    #[test]
    fn a_late_check_reaches_later_copies_unless_the_content_changed() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        scroll_at(&mut t, 3, 1);
        assert_eq!(t.unverified_count(3), 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        // Rows 0..2 of frame 3 are rows 2..4 of frame 1.
        for i in 0..16 {
            assert_eq!(t.is_unverified(i, 3), i >= 8, "tile {i}");
        }

        // Tile (0, 1) is edited in frame 2 without being checked: the copy of
        // it in frame 3 (tile (0, 0)) isn't vouched for.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.record_changes(2, [4]);
        t.record_motion(2, 1, None);
        scroll_at(&mut t, 3, 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        assert!(t.is_unverified(0, 3));
        assert!(!t.is_unverified(1, 3));
    }

    /// The whole 256x256 frame scrolled up by `px` pixels (not a whole
    /// number of tiles): rows `0..256 - px` are the previous frame's rows
    /// `px..256`, the rest is newly revealed.
    fn nudged(px: i32, bridged: Vec<usize>) -> Move {
        let kept = 256 - px;
        Move {
            dx: 0,
            dy: -px,
            dst: vec![Rect::new(0, 0, 256, kept)],
            exact: (0..(kept / 64) as usize * 4).collect(),
            bridged,
            same: RowBits::default(),
            kept: Default::default(),
            changed: vec![Rect::new(0, 0, 256, 256)],
        }
    }

    fn nudge_at(t: &mut TemporalModel, frame: FrameId, px: i32) {
        t.record_changes(frame, 0..16);
        t.record_motion(frame, frame - 1, Some(nudged(px, vec![])));
    }

    fn unverified(t: &TemporalModel, frame: FrameId) -> Vec<usize> {
        (0..16).filter(|&i| t.is_unverified(i, frame)).collect()
    }

    #[test]
    fn checked_rows_shift_and_cover_across_word_edges() {
        let g = TileGrid::new(128, 200, 64);
        let mut rows = RowBits::new(&g);
        rows.fill(0, 60, 130, true);
        assert!(rows.covers(0, 60, 130) && rows.covers(0, 64, 128));
        assert!(!rows.covers(0, 59, 61) && !rows.covers(0, 129, 131));
        assert!(!rows.covers(1, 60, 130), "other columns are untouched");
        let down = rows.shifted(70);
        assert!(down.covers(0, 130, 200) && !down.covers(0, 129, 131));
        // Rows pushed past the bottom are gone, also after shifting back.
        let back = down.shifted(-70);
        assert!(back.covers(0, 60, 130) && !back.covers(0, 59, 61));
        let up = rows.shifted(-64);
        assert!(up.covers(0, 0, 66) && !up.covers(0, 66, 67));
        assert_eq!(rows.shifted(-300), RowBits::new(&g));
        rows.fill(0, 64, 128, false);
        assert!(rows.covers(0, 60, 64) && rows.covers(0, 128, 130) && !rows.covers(0, 63, 65));
        let mut part = RowBits::new(&g);
        part.take(&rows, 0, 0, 64);
        assert!(part.covers(0, 60, 64) && !part.covers(0, 128, 130));
    }

    #[test]
    fn a_late_check_follows_a_slow_scroll_row_by_row() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        // Four frames, 16 px each: tile by tile nothing above the bottom row
        // is ever a whole copy of whole checked tiles.
        for f in 2..=5 {
            nudge_at(&mut t, f, 16);
        }
        assert_eq!(t.unverified_count(5), 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        // In every frame only the tiles holding newly revealed rows are
        // left: the bottom row.
        for f in 2..=5 {
            assert_eq!(unverified(&t, f), vec![12, 13, 14, 15], "frame {f}");
        }
        // The next frame is carried tile by tile (the row above takes in
        // rows of the unread bottom row), until the bottom row's own check
        // lands and is carried precisely again.
        nudge_at(&mut t, 6, 16);
        assert_eq!(unverified(&t, 6), (8..16).collect::<Vec<_>>());
        t.mark_verified(5, &[Rect::new(0, 192, 256, 64)]);
        assert_eq!(unverified(&t, 6), vec![12, 13, 14, 15]);
    }

    #[test]
    fn a_carried_check_never_vouches_for_edits_new_rows_or_bridged_tiles() {
        // Tile 5 (column 1, rows 64..128) is edited in frame 3, between two
        // nudges, and never checked.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        nudge_at(&mut t, 2, 16);
        t.record_changes(3, [5]);
        t.record_motion(3, 2, None);
        nudge_at(&mut t, 4, 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        assert_eq!(unverified(&t, 3), vec![5, 12, 13, 14, 15]);
        // In frame 4 its rows sit 16 px higher, in tiles 1 and 5.
        assert_eq!(unverified(&t, 4), vec![1, 5, 12, 13, 14, 15]);

        // A tile the pointer was bridged in proves nothing, and the tiles
        // its rows move into later stay unverified with it.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.record_changes(2, 0..16);
        t.record_motion(2, 1, Some(nudged(16, vec![6])));
        nudge_at(&mut t, 3, 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        assert_eq!(unverified(&t, 2), vec![6, 12, 13, 14, 15]);
        assert_eq!(unverified(&t, 3), vec![2, 6, 12, 13, 14, 15]);

        // A check that only covered part of the frame carries only that.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        nudge_at(&mut t, 2, 16);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 128)]);
        // Rows 0..112 of frame 2 are checked: only the top tile row is whole.
        assert_eq!(unverified(&t, 2), (4..16).collect::<Vec<_>>());
    }

    #[test]
    fn rows_the_scroll_left_as_they_were_keep_their_check() {
        // In text a few rows of every line look the same after a small
        // scroll (stems). The move leaves them out of what it proves; they
        // are still what was checked.
        let moved = |same: bool| {
            let mut mv = nudged(16, vec![]);
            mv.dst = vec![Rect::new(0, 0, 256, 100), Rect::new(0, 104, 256, 136)];
            mv.exact = (0..4).chain(8..12).collect();
            if same {
                let mut rows = RowBits::new(&grid());
                (0..4).for_each(|c| rows.fill(c, 100, 104, true));
                mv.same = rows;
            }
            mv
        };
        for same in [false, true] {
            let mut t = TemporalModel::new();
            t.reset_grid(grid(), 1);
            t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
            t.record_changes(2, 0..16);
            t.record_motion(2, 1, Some(moved(same)));
            let second_row: Vec<usize> = (4..8).collect();
            let bottom: Vec<usize> = (12..16).collect();
            let expect = if same {
                bottom
            } else {
                [second_row, bottom].concat()
            };
            assert_eq!(unverified(&t, 2), expect, "same rows known: {same}");
        }
        // Rows that stayed as they were but were never checked prove nothing.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 64), Rect::new(0, 128, 256, 128)]);
        t.record_changes(2, 0..16);
        t.record_motion(2, 1, Some(moved(true)));
        // Frame 1's second tile row (64..128) is unread: its rows are now at
        // 48..112, in the first and second tile rows.
        assert_eq!(unverified(&t, 2), (0..8).chain(12..16).collect::<Vec<_>>());
    }

    #[test]
    fn checked_rows_are_kept_from_frame_to_frame() {
        // Everything is read, then the page scrolls 16 px a frame with no
        // further check: only the rows revealed since are unverified, however
        // many frames it takes.
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.mark_verified(1, &[Rect::new(0, 0, 256, 256)]);
        for f in 2..=5 {
            nudge_at(&mut t, f, 16);
            assert_eq!(unverified(&t, f), vec![12, 13, 14, 15], "frame {f}");
        }
        // 80 px in all: the revealed rows reach into the third tile row.
        nudge_at(&mut t, 6, 16);
        assert_eq!(unverified(&t, 6), (8..16).collect::<Vec<_>>());
        // A frame in which one tile changes on its own, then more scrolling:
        // that tile's rows are unread wherever they go.
        t.record_changes(7, [1]);
        t.record_motion(7, 6, None);
        assert_eq!(unverified(&t, 7), [vec![1], (8..16).collect()].concat());
        nudge_at(&mut t, 8, 64);
        // Tile 1's rows left the frame at the top; rows 0..112 are read.
        assert_eq!(unverified(&t, 8), (4..16).collect::<Vec<_>>());
        // A change reported again for a frame already passed takes the rows
        // of its (partly read) tile with it: tile 4 held rows 64..112.
        t.record_changes(8, [4]);
        nudge_at(&mut t, 9, 16);
        assert!(t.is_unverified(0, 9), "rows 64..80 moved into tile 0");
        assert!(!t.is_unverified(1, 9), "the next column is untouched");
        // A gap in the frames: nothing is carried across it.
        t.record_changes(20, 0..16);
        t.record_motion(20, 18, Some(nudged(16, vec![])));
        assert_eq!(t.unverified_count(20), 16);
    }

    // ---- marks (the overlay) ---------------------------------------------

    fn marked(m: &Marks) -> Vec<Rect> {
        m.marks.iter().map(|c| c.rect).collect()
    }

    #[test]
    fn marks_move_rigidly_and_show_live_reports_once() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        let r = Rect::new(10, 100, 50, 20);
        t.submit(snap(1, vec![sourced(r, CandidateSource::Uia)], vec![]));
        // The stream covers both places; the overlay shows where it is.
        assert_eq!(t.covers(2, &map()).len(), 2);
        let m = t.marks(2, &map(), None);
        assert_eq!(marked(&m), vec![Rect::new(10, 36, 50, 20)]);
        assert_eq!(m.moving_until, None);
        // Windows and manual hides stay put.
        t.clear_snapshots();
        t.submit(snap(1, vec![sourced(r, CandidateSource::Manual)], vec![]));
        assert_eq!(marked(&t.marks(2, &map(), None)), vec![r]);
    }

    #[test]
    fn marks_leave_with_content_that_scrolled_out() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        // In the top row: scrolled out of view at frame 2.
        t.submit(snap(
            1,
            vec![sourced(Rect::new(10, 20, 50, 20), CandidateSource::Ocr)],
            vec![],
        ));
        assert!(t.marks(2, &map(), None).marks.is_empty());
    }

    #[test]
    fn the_same_thing_found_twice_is_one_mark() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        scroll_at(&mut t, 2, 1);
        t.submit(snap(
            1,
            vec![sourced(Rect::new(10, 100, 50, 20), CandidateSource::Ocr)],
            vec![],
        ));
        // A live report of the same thing, a pixel off, from a newer frame.
        t.submit(snap(
            2,
            vec![sourced(Rect::new(10, 37, 50, 20), CandidateSource::Uia)],
            vec![],
        ));
        t.submit(snap(
            1,
            vec![sourced(Rect::new(10, 100, 50, 20), CandidateSource::Ocr)],
            vec![],
        ));
        assert_eq!(
            marked(&t.marks(2, &map(), None)),
            vec![Rect::new(10, 37, 50, 20)]
        );
    }

    #[test]
    fn moving_marks_keep_up_and_settle_when_it_stops() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.note_frame_time(1, 1_000);
        t.note_frame_time(2, 1_016);
        // 64 px up in 16 ms: 4 px per ms.
        scroll_at(&mut t, 2, 1);
        let r = Rect::new(10, 100, 50, 20);
        t.submit(snap(2, vec![sourced(r, CandidateSource::Ocr)], vec![]));
        // Drawn for 10 ms after frame 2: 40 px further up.
        let m = t.marks(2, &map(), Some(1_026));
        assert_eq!(marked(&m), vec![Rect::new(10, 60, 50, 20)]);
        assert_eq!(m.moving_until, Some(1_016 + MAX_LEAD_MS));
        // Nothing new for longer than a frame can be late: it stopped.
        let m = t.marks(2, &map(), Some(1_016 + MAX_LEAD_MS + 1));
        assert_eq!(marked(&m), vec![r]);
        assert_eq!(m.moving_until, None);
        // Aimed at the frame itself: nothing to carry, nothing to redraw.
        let m = t.marks(2, &map(), Some(1_016));
        assert_eq!(marked(&m), vec![r]);
        assert_eq!(m.moving_until, None);
        // It moved every 16 ms; a frame 25 ms later that didn't move means
        // it stopped: no guessing.
        t.note_frame_time(3, 1_016 + 25);
        t.record_changes(3, [0]);
        t.record_motion(3, 2, None);
        let m = t.marks(3, &map(), Some(1_016 + 27));
        assert_eq!(marked(&m), vec![r]);
        assert_eq!(m.moving_until, None);
        // Without a time for the frame there's no guess at all.
        let mut u = TemporalModel::new();
        u.reset_grid(grid(), 1);
        scroll_at(&mut u, 2, 1);
        u.submit(snap(2, vec![sourced(r, CandidateSource::Ocr)], vec![]));
        assert_eq!(marked(&u.marks(2, &map(), Some(1_026))), vec![r]);
    }

    #[test]
    fn unchecked_areas_are_plain_boxes() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        // Everything but the top-left 2x2 tiles is unchecked: an L of tiles.
        t.mark_verified(1, &[Rect::new(0, 0, 128, 128)]);
        t.submit(snap(1, vec![], vec![Rect::new(0, 0, 256, 256)]));
        assert!(t.covers(1, &map()).len() > 1);
        let m = t.marks(1, &map(), None);
        assert_eq!(
            m.marks,
            vec![Cover {
                rect: Rect::new(0, 0, 256, 256),
                category: Category::Unverified
            }]
        );
    }

    #[test]
    fn pruning_keeps_the_steps_kept_snapshots_need() {
        let mut t = TemporalModel::new();
        t.reset_grid(grid(), 1);
        t.submit(snap(
            1,
            vec![region(Rect::new(10, 200, 50, 20), Category::Email)],
            vec![],
        ));
        scroll_at(&mut t, 2, 1);
        scroll_at(&mut t, 3, 1);
        t.prune(3);
        assert_eq!(t.motion_steps(), 2);
        assert_eq!(rects(&t.covers(3, &map())), vec![Rect::new(10, 72, 50, 20)]);
        // A newer snapshot replaces it; old steps go.
        t.submit(snap(3, vec![], vec![]));
        t.prune(3);
        assert_eq!(t.motion_steps(), 0);
    }

    /// A window with a title bar over a page of fake text, scrolled up by
    /// `scroll` pixels: letters made of stems and bars, so plenty of rows
    /// look like the rows a few pixels further down.
    fn titled_page(w: u32, h: u32, scroll: i32) -> veil_core::frame::CpuImage {
        use crate::motion::mix;
        let mut img = veil_core::frame::CpuImage::filled(w, h, [255, 255, 255, 255]);
        for y in 0..31 {
            for x in 0..w {
                let ink = x < 150 && (x * 7 + y * 13) % 5 == 0;
                let px = if ink {
                    [10, 10, 10, 255]
                } else {
                    [200, 200, 200, 255]
                };
                img.set_pixel(x, y, px);
            }
        }
        for y in 31..h as i32 {
            let cy = y - 31 + scroll;
            let (line, row) = (cy.div_euclid(26), cy.rem_euclid(26));
            if !(5..19).contains(&row) {
                continue;
            }
            let len = 200 + mix(line as u32 ^ 0x51) % (w - 240);
            for x in 24..len {
                let (letter, col) = ((x - 24) / 9, (x - 24) % 9);
                let v = mix(mix(line as u32 ^ 0x9E37) ^ letter);
                if v.is_multiple_of(7) || col > 6 {
                    continue; // a space, or the gap between letters
                }
                let stem = col == 0 && v & 8 != 0 || col == 6 && v & 16 != 0;
                let bar = row as u32 == 5 + (v >> 8) % 14 || row as u32 == 5 + (v >> 12) % 14;
                if stem || bar {
                    img.set_pixel(x, y as u32, [30, 30, 30, 255]);
                }
            }
        }
        img
    }

    #[test]
    fn a_scroll_under_a_title_bar_leaves_only_the_new_rows_to_read() {
        use crate::motion::{Cursors, Sigs, estimate};
        // Lines end in different tile columns, so the columns near their
        // ends hold little: a lone mark there proves no move by itself.
        let (w, h) = (320u32, 380u32);
        let g = TileGrid::new(w, h, 64);
        let cols = g.cols as usize;
        for late in [1u64, 3] {
            let mut t = TemporalModel::new();
            t.reset_grid(g, 1);
            t.mark_verified(1, &[g.bounds()]);
            let mut prev_img = titled_page(w, h, 0);
            let mut prev = Sigs::from_image(&prev_img, &g);
            let mut pending: Option<(FrameId, Vec<Rect>)> = None;
            for f in 2..40u64 {
                let img = titled_page(w, h, (f as i32 - 1) * 4);
                let sigs = Sigs::from_image(&img, &g);
                let mut changed = TileSet::new(g.len());
                for i in 0..g.len() {
                    let r = g.tile_rect(i);
                    let differs = (r.y..r.bottom()).any(|y| {
                        (r.x..r.right()).any(|x| {
                            img.pixel(x as u32, y as u32) != prev_img.pixel(x as u32, y as u32)
                        })
                    });
                    if differs {
                        changed.insert(i);
                    }
                }
                let mv = estimate(&g, &prev, &sigs, &changed, Cursors::default());
                let mv = mv.unwrap_or_else(|| panic!("frame {f} is a scroll"));
                assert_eq!((mv.dx, mv.dy), (0, -4));
                // What it calls moved really is the old content, 4 px up.
                for r in &mv.dst {
                    for y in r.y..r.bottom() {
                        for x in r.x..r.right() {
                            assert_eq!(
                                img.pixel(x as u32, y as u32),
                                prev_img.pixel(x as u32, y as u32 + 4),
                                "frame {f} ({x},{y})"
                            );
                        }
                    }
                }
                t.record_changes(f, changed.iter());
                t.record_motion(f, f - 1, Some(mv));
                if let Some((at, rects)) = &pending
                    && f >= at + late
                {
                    t.mark_verified(*at, rects);
                    pending = None;
                }
                let open: Vec<usize> = (0..g.len()).filter(|&i| t.is_unverified(i, f)).collect();
                // Nothing but the bottom tile row (the last 60 px) ever
                // waits: at most 12 new pixel rows are unread at a time.
                let last_row = g.len() / cols - 1;
                assert!(
                    open.iter().all(|&i| i / cols == last_row),
                    "late {late}, frame {f}: tiles {open:?} wait to be read"
                );
                if pending.is_none() && !open.is_empty() {
                    pending = Some((f, open.iter().map(|&i| g.tile_rect(i)).collect()));
                }
                prev_img = img;
                prev = sigs;
            }
        }
    }
}
