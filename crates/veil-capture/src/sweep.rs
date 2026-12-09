//! Asking OCR again: settle re-reads of content that is still unchecked, and
//! slow periodic refreshes of everything. Pure bookkeeping, no GPU.
//!
//! **Settle re-read.** Changed tiles normally reach OCR through the dirty
//! accumulator. That can still leave a tile unverified at the newest frame:
//! a read that failed, an analysis frame dropped while sensing restarted, a
//! queue that overflowed, a check that landed in an older epoch. Such a tile
//! is asked for again once it has been quiet for [`SETTLE_MS`], unless it is
//! already queued or a request for it is still in flight. Repeated requests
//! back off exponentially (up to [`MAX_RETRY_MS`]) so a region OCR keeps
//! failing on doesn't spin; a new change starts over.
//!
//! **Moving pictures.** A tile that keeps changing with no scroll to explain
//! it (video, a game, a spinner, a shimmer, an animated emoji) would be sent
//! to OCR on every frame, forever, and nearly all of that reading finds the
//! same words or none. Such a tile heats up: every change that follows the
//! previous one within [`HEAT_FAST_GAP_MS`] (frame after frame, not key after
//! key) adds one unit, and one unit cools off every [`HEAT_COOL_MS`]. Past
//! [`HEAT_ON`] the tile counts as animated. It stays so through pauses of a
//! few seconds (it then cools only every [`HEAT_COOL_ANIMATED_MS`]), so an
//! animation that loops with a rest in between isn't read at full speed each
//! time it starts again; changes that come slowly (typing where a video just
//! was) cool it off quickly instead. Typing, scrolling and anything that
//! changes now and then never heat up.
//!
//! An animated tile that is still moving is sent once per the user's "moving
//! content" interval. The intervals are the same for every tile (they start
//! at multiples of the interval), so everything that moves on screen is read
//! together in one go, not tile by tile at times of their own. The moment a
//! tile holds still it is sent at once, so the picture a video stops on, the
//! last frame of an animation, or a window that opens over a game is read
//! without waiting for the interval. "Still" is three of the tile's own
//! frame times without a change (at least [`REST_MIN_MS`], at most
//! [`SETTLE_MS`]): 50 ms for a 60 fps video. The same goes for part of a
//! tile: when something new comes to rest on the moving picture (a line of
//! chat, a subtitle, a notification over a game; see [`crate::still`]) the
//! tile is sent at once too, with the tiles around it, and
//! [`FRESH_READS`] times in all, [`FRESH_GAP_MS`] apart, while it stays
//! ([`Sweep::fresh_detail`]); then it follows the interval again.
//!
//! **Refresh.** Content that is verified is read again, one band of the
//! frame at a time, so detections that went stale (or never happened: a read
//! cut short, text the pointer covered) get fixed. Only where it can matter:
//! a tile goes *stale* when it changes (or the mouse pointer passes over
//! it), and a band is refreshed once its stale tiles have been quiet for
//! [`REFRESH_QUIET_MS`]. Every [`REFRESH_FULL_MS`] everything goes stale
//! once, as a safety net. Bands always have the same geometry, so a band
//! whose pixels are what they were at its last read costs sensing a hash,
//! not a recognition (see veil-sense's `ocr_cache`). Bands go out only while
//! nothing else is waiting, and the gap between bands grows with the
//! measured round trip of the previous one, so refreshes take a small share
//! of OCR time. Sensing reads them at the lowest priority.

use std::collections::VecDeque;

use veil_core::Rect;
use veil_core::scene::FrameId;

use crate::tiles::TileGrid;

/// A tile must be quiet this long before it's asked for again.
pub const SETTLE_MS: u64 = 150;
/// Longest wait between two requests for the same unverified content.
pub const MAX_RETRY_MS: u64 = 8_000;
/// How often unverified tiles are looked for.
pub const SWEEP_INTERVAL_MS: u64 = 40;
/// A request older than this without an answer counts as lost.
const MAX_IN_FLIGHT_MS: u64 = 2_500;

/// One unit of heat cools off this often while a tile isn't animated: it
/// must change faster than this, for a while, to become so.
pub const HEAT_COOL_MS: u64 = 125;
/// The same once it is animated: a moving picture that pauses stays one for
/// a few seconds.
pub const HEAT_COOL_ANIMATED_MS: u64 = 400;
/// Changes at most this far apart heat a tile up (9 frames a second or
/// more; the fastest typing is slower).
pub const HEAT_FAST_GAP_MS: u64 = 110;
/// Heat an animated tile loses with each change that comes slower.
const HEAT_SLOW_PENALTY: u8 = 2;
/// Shortest time without a change after which an animated tile counts as
/// having come to rest.
pub const REST_MIN_MS: u64 = 50;
/// A moving picture changes at least this share of a tile's pixels (per
/// mille) with every change: see [`Sweep::is_picture`].
pub const PICTURE_DENSITY: u16 = 900;
/// Heat at which a tile becomes animated...
pub const HEAT_ON: u8 = 8;
/// ...and at which it stops being so.
pub const HEAT_OFF: u8 = 3;
const HEAT_MAX: u8 = 12;

/// About this many pixels per refresh band.
pub const REFRESH_BAND_PIXELS: i64 = 600_000;
/// A band is refreshed once its stale tiles have been quiet this long.
pub const REFRESH_QUIET_MS: u64 = 1_000;
/// Stale this long, a band is refreshed even though it keeps changing, and
/// even while changed content is queued (it still waits behind that content
/// in sensing).
pub const REFRESH_FORCE_MS: u64 = 10_000;
/// Everything goes stale this often, changed or not.
pub const REFRESH_FULL_MS: u64 = 30_000;
/// A refresh band may use at most 1/`REFRESH_DUTY` of the time: the gap
/// after a band is this many times its measured round trip.
const REFRESH_DUTY: u64 = 5;
/// Shortest gap between two bands.
const REFRESH_MIN_GAP_MS: u64 = 100;
/// Shortest gap between two reads of a moving picture for detail that came
/// to rest in it, so something that flickers isn't read on every flicker.
pub const FRESH_GAP_MS: u64 = 250;
/// Reads of a moving picture for detail that came to rest in it. One read
/// of text over a moving picture can fail where the picture behind it is
/// as light or as dark as the text; the picture keeps moving, so a later
/// read sees it against something else.
pub const FRESH_READS: u8 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TileTimes {
    changed_ms: u64,
    requested_ms: u64,
    attempts: u8,
    /// See "Moving pictures" above.
    heat: u8,
    animated: bool,
    /// When `heat` was last brought up to date.
    heat_ms: u64,
    /// The last change no scroll explained.
    moved_ms: u64,
    /// The usual time between two such changes while it moves (smoothed).
    gap_ms: u8,
    /// The first change since the tile was last sent (0 = none).
    pending_ms: u64,
    /// When the frame that change first showed in was captured (0 = none).
    shown_ms: u64,
    /// The last time its waiting changes were held back on purpose by a
    /// pace of its own ([`Sweep::defer`]; 0 = never since it was sent).
    deferred_ms: u64,
    /// Share of the tile's pixels that changed, per mille: in its last
    /// unexplained change, and smoothed over the recent ones (see
    /// [`Sweep::is_picture`]).
    last_density: u16,
    density: u16,
    /// Reads still owed to something new that came to rest on the moving
    /// picture here ([`Sweep::fresh_detail`]), and when the next is due.
    fresh_reads: u8,
    fresh_due_ms: u64,
    /// When something last came to rest here (0 = never).
    fresh_ms: u64,
}

impl TileTimes {
    fn cool_ms(&self) -> u64 {
        if self.animated {
            HEAT_COOL_ANIMATED_MS
        } else {
            HEAT_COOL_MS
        }
    }

    /// Heat units that cooled off by `now`.
    fn cooled(&self, now: u64) -> u64 {
        now.saturating_sub(self.heat_ms) / self.cool_ms()
    }

    /// How long without a change means the moving picture here has come to
    /// rest: three of its usual frame times.
    fn rest_ms(&self) -> u64 {
        match self.gap_ms {
            0 => SETTLE_MS,
            g => (3 * g as u64).clamp(REST_MIN_MS, SETTLE_MS),
        }
    }
}

/// Round-trip time (request -> verification) of analysis frames.
#[derive(Debug, Clone, Default)]
pub struct RoundTrip {
    /// (frame, issued at), oldest first.
    issued: VecDeque<(FrameId, u64)>,
    ema_ms: Option<f64>,
}

impl RoundTrip {
    pub fn issued(&mut self, frame: FrameId, now: u64) {
        if self.issued.back().is_some_and(|(f, _)| *f == frame) {
            return;
        }
        self.issued.push_back((frame, now));
        while self.issued.len() > 32 {
            self.issued.pop_front();
        }
    }

    /// A verification for `frame` arrived.
    pub fn verified(&mut self, frame: FrameId, now: u64) {
        let Some(pos) = self.issued.iter().position(|(f, _)| *f == frame) else {
            return;
        };
        let (_, at) = self.issued[pos];
        self.issued.drain(..=pos);
        let ms = now.saturating_sub(at) as f64;
        self.ema_ms = Some(match self.ema_ms {
            Some(e) => e * 0.7 + ms * 0.3,
            None => ms,
        });
    }

    /// Smoothed round trip, if any was measured.
    pub fn ms(&self) -> Option<u64> {
        self.ema_ms.map(|v| v.round() as u64)
    }
}

/// Settle re-reads of unverified tiles.
#[derive(Debug, Clone, Default)]
pub struct Sweep {
    grid: TileGrid,
    tiles: Vec<TileTimes>,
    last_ms: u64,
    pub round_trip: RoundTrip,
}

impl Sweep {
    pub fn new() -> Self {
        Self::default()
    }

    /// New grid: everything changed at `now` and nothing was asked for yet.
    pub fn reset(&mut self, grid: TileGrid, now: u64) {
        self.grid = grid;
        self.tiles = vec![
            TileTimes {
                changed_ms: now,
                ..Default::default()
            };
            grid.len()
        ];
    }

    pub fn grid(&self) -> &TileGrid {
        &self.grid
    }

    pub fn changed(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64) {
        self.changed_since(tiles, now, now);
    }

    /// [`Self::changed`], for a change first shown in a frame captured at
    /// `shown` (engine clock, at or before `now`): that's when it started
    /// waiting for its check.
    pub fn changed_since(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64, shown: u64) {
        let shown = shown.min(now).max(1);
        for i in tiles {
            if let Some(t) = self.tiles.get_mut(i) {
                t.changed_ms = now;
                t.attempts = 0;
                if t.pending_ms == 0 {
                    t.pending_ms = now.max(1);
                    t.shown_ms = shown;
                }
            }
        }
    }

    /// These tiles changed with no scroll to explain it: they heat up.
    pub fn unexplained(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64) {
        for i in tiles {
            let Some(t) = self.tiles.get_mut(i) else {
                continue;
            };
            let cooled = t.cooled(now);
            if cooled > 0 {
                let step = t.cool_ms();
                t.heat = t.heat.saturating_sub(cooled.min(u8::MAX as u64) as u8);
                t.heat_ms = if t.heat == 0 {
                    now
                } else {
                    t.heat_ms + cooled * step
                };
            }
            let gap = now.saturating_sub(t.moved_ms);
            let fast = t.moved_ms != 0 && gap <= HEAT_FAST_GAP_MS;
            t.moved_ms = now.max(1);
            if fast {
                t.gap_ms = match t.gap_ms {
                    0 => gap.max(1) as u8,
                    g => ((g as u64 * 3 + gap).div_ceil(4)).max(1) as u8,
                };
                t.heat = (t.heat + 1).min(HEAT_MAX);
            } else if t.animated {
                t.heat = t.heat.saturating_sub(HEAT_SLOW_PENALTY);
            }
            if t.heat >= HEAT_ON {
                t.animated = true;
            } else if t.heat <= HEAT_OFF {
                t.animated = false;
            }
        }
    }

    /// How many of these tiles' pixels changed (`(tile, pixels)`, from the
    /// same unexplained changes as [`Sweep::unexplained`]).
    pub fn densities(&mut self, changes: impl IntoIterator<Item = (usize, u32)>) {
        for (i, count) in changes {
            let area = self.grid.tile_rect(i).area().max(1) as u64;
            let Some(t) = self.tiles.get_mut(i) else {
                continue;
            };
            let d = ((count as u64 * 1000) / area).min(1000) as u16;
            t.density = if t.last_density == 0 && t.density == 0 {
                d
            } else {
                (t.density + d) / 2
            };
            t.last_density = d;
        }
    }

    /// Is the tile a moving picture, by its pixels? Animated (it keeps
    /// changing frame after frame with no scroll behind it) and dense: at
    /// least [`PICTURE_DENSITY`] of its pixels changed in its last change and
    /// on average over the recent ones. Text on a background, a popup, a
    /// notification or an overlay that sits still in the tile keeps those
    /// pixels the same, so such a tile is never a picture.
    pub fn is_picture(&self, tile: usize, now: u64) -> bool {
        self.is_animated(tile, now)
            && self
                .tiles
                .get(tile)
                .is_some_and(|t| t.last_density >= PICTURE_DENSITY && t.density >= PICTURE_DENSITY)
    }

    /// Detail came to rest in these tiles ([`crate::still`]). In an
    /// animated tile with a change waiting, that's something new on the
    /// moving picture: the tile goes out at once instead of at its pace
    /// ([`Sweep::has_fresh_detail`]), [`FRESH_READS`] times in all,
    /// [`FRESH_GAP_MS`] apart (and something that comes to rest again
    /// within that gap isn't new), and so do the eight tiles around it,
    /// since a line of text runs on past the tile it came to rest in, to the
    /// side or across a tile row (OCR's context stops at a held tile, so
    /// the line would be cut there). Elsewhere it changes nothing: those
    /// tiles aren't held anyway, and in a tile with nothing waiting, what
    /// came to rest was there when it was last sent. Returns how many tiles
    /// were marked.
    pub fn fresh_detail(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64) -> usize {
        let grid = self.grid;
        let mut marked = 0;
        for i in tiles {
            if i >= grid.len() {
                continue;
            }
            let (col, row) = grid.col_row(i);
            let cols = col.saturating_sub(1)..(col + 2).min(grid.cols);
            let rows = row.saturating_sub(1)..(row + 2).min(grid.rows);
            for r in rows {
                for c in cols.clone() {
                    marked += self.mark_fresh(grid.index(c, r), now) as usize;
                }
            }
        }
        marked
    }

    fn mark_fresh(&mut self, i: usize, now: u64) -> bool {
        if !self.is_animated(i, now) {
            return false;
        }
        let Some(t) = self.tiles.get_mut(i) else {
            return false;
        };
        if t.pending_ms == 0 || (t.fresh_ms != 0 && now.saturating_sub(t.fresh_ms) < FRESH_GAP_MS) {
            return false;
        }
        t.fresh_reads = FRESH_READS;
        t.fresh_due_ms = now;
        t.fresh_ms = now.max(1);
        true
    }

    /// Is a read owed to something new that came to rest in this tile, and
    /// due? Such a tile is never held back.
    pub fn has_fresh_detail(&self, tile: usize, now: u64) -> bool {
        self.tiles
            .get(tile)
            .is_some_and(|t| t.fresh_reads > 0 && now >= t.fresh_due_ms)
    }

    /// Does the tile count as animated at `now`?
    pub fn is_animated(&self, tile: usize, now: u64) -> bool {
        self.tiles.get(tile).is_some_and(|t| {
            let cooled = t.cooled(now).min(u8::MAX as u64) as u8;
            t.animated && t.heat.saturating_sub(cooled) > HEAT_OFF
        })
    }

    /// Should this changed tile wait before it is sent? Only an animated
    /// tile that is still moving, until the interval it changed in is over
    /// (see the module docs). `interval_ms` 0 turns pacing off. Changes held
    /// back on purpose ([`Sweep::defer`]) count as waiting since then, so a
    /// tile that leaves a pace of its own goes out with the others at the
    /// next interval, not on its own.
    pub fn holds(&self, tile: usize, now: u64, interval_ms: u64) -> bool {
        self.holds_with(tile, now, interval_ms, true)
    }

    /// [`Sweep::holds`], with or without counting deferred changes.
    pub fn holds_with(&self, tile: usize, now: u64, interval_ms: u64, deferred: bool) -> bool {
        if interval_ms == 0 || !self.is_animated(tile, now) {
            return false;
        }
        let Some(t) = self.tiles.get(tile) else {
            return false;
        };
        if t.fresh_reads > 0 && now >= t.fresh_due_ms {
            return false;
        }
        let since = if deferred {
            t.pending_ms.max(t.deferred_ms)
        } else {
            t.pending_ms
        };
        t.pending_ms != 0
            && now / interval_ms == since / interval_ms
            && now.saturating_sub(t.changed_ms) < t.rest_ms()
    }

    /// These tiles' changes are being held back on purpose right now (a
    /// pace of their own, see pace.rs).
    pub fn defer(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64) {
        for i in tiles {
            if let Some(t) = self.tiles.get_mut(i) {
                t.deferred_ms = now.max(1);
            }
        }
    }

    /// Is this tile's change still waiting for the browser extension to
    /// vouch for it (at most `wait_ms` after it came in)?
    pub fn awaits_vouch(&self, tile: usize, now: u64, wait_ms: u64) -> bool {
        self.tiles
            .get(tile)
            .is_some_and(|t| t.pending_ms != 0 && now.saturating_sub(t.pending_ms) < wait_ms)
    }

    /// The browser extension vouched for these tiles: nothing is waiting in
    /// them any more.
    pub fn vouched(&mut self, tiles: impl IntoIterator<Item = usize>) {
        for i in tiles {
            if let Some(t) = self.tiles.get_mut(i) {
                t.pending_ms = 0;
                t.shown_ms = 0;
                t.attempts = 0;
                t.fresh_reads = 0;
            }
        }
    }

    /// Was the change waiting in this tile held back on purpose (a pace of
    /// its own)? Such waits aren't the checks being slow.
    pub fn was_deferred(&self, tile: usize) -> bool {
        self.tiles.get(tile).is_some_and(|t| {
            t.deferred_ms != 0 && t.pending_ms != 0 && t.deferred_ms >= t.pending_ms
        })
    }

    /// Has the moving picture in this tile come to rest?
    pub fn settled(&self, tile: usize, now: u64) -> bool {
        self.tiles
            .get(tile)
            .is_none_or(|t| now.saturating_sub(t.changed_ms) >= t.rest_ms())
    }

    /// When held tiles are next let go, given the same `interval_ms`.
    pub fn next_release(now: u64, interval_ms: u64) -> u64 {
        match interval_ms {
            0 => now,
            i => (now / i + 1) * i,
        }
    }

    /// When the oldest change waiting in this tile since it was last sent
    /// was taken in (engine clock), if one is waiting.
    pub fn pending_since(&self, tile: usize) -> Option<u64> {
        self.tiles
            .get(tile)
            .filter(|t| t.pending_ms != 0)
            .map(|t| t.shown_ms)
            .filter(|&ms| ms != 0)
    }

    /// These tiles were just sent for analysis (as part of `frame`).
    pub fn requested(&mut self, tiles: impl IntoIterator<Item = usize>, frame: FrameId, now: u64) {
        let mut any = false;
        for i in tiles {
            if let Some(t) = self.tiles.get_mut(i) {
                t.requested_ms = now;
                t.pending_ms = 0;
                t.deferred_ms = 0;
                if t.fresh_reads > 0 && now >= t.fresh_due_ms {
                    t.fresh_reads -= 1;
                    t.fresh_due_ms = now + FRESH_GAP_MS;
                }
                any = true;
            }
        }
        if any {
            self.round_trip.issued(frame, now);
        }
    }

    pub fn verified(&mut self, frame: FrameId, now: u64) {
        self.round_trip.verified(frame, now);
    }

    /// How long a request may go unanswered before it's repeated.
    pub fn in_flight_ms(&self) -> u64 {
        let rt = self.round_trip.ms().unwrap_or(400);
        (rt * 2).clamp(SETTLE_MS * 2, MAX_IN_FLIGHT_MS)
    }

    fn wait_ms(&self, attempts: u8) -> u64 {
        let base = self.in_flight_ms();
        base.saturating_mul(1u64 << attempts.min(16))
            .min(MAX_RETRY_MS)
    }

    /// Tiles to ask for again now. `unverified(tile)` is the temporal model
    /// at the newest frame; `queued(tile)` says the tile is already waiting
    /// to be sent. Runs at most every [`SWEEP_INTERVAL_MS`].
    pub fn due(
        &mut self,
        now: u64,
        unverified: impl Fn(usize) -> bool,
        queued: impl Fn(usize) -> bool,
    ) -> Vec<usize> {
        if now.saturating_sub(self.last_ms) < SWEEP_INTERVAL_MS {
            return Vec::new();
        }
        self.last_ms = now;
        let mut out = Vec::new();
        for i in 0..self.tiles.len() {
            let t = self.tiles[i];
            if now.saturating_sub(t.changed_ms) < SETTLE_MS || !unverified(i) || queued(i) {
                continue;
            }
            let asked_since_change = t.requested_ms != 0 && t.requested_ms >= t.changed_ms;
            if asked_since_change && now.saturating_sub(t.requested_ms) < self.wait_ms(t.attempts) {
                continue;
            }
            if asked_since_change {
                self.tiles[i].attempts = t.attempts.saturating_add(1);
            }
            out.push(i);
        }
        out
    }
}

/// One refresh band to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    /// Rows reported as checked.
    pub core: Rect,
    /// Rows read (the core plus a tile row of context on each side).
    pub area: Rect,
}

/// Refresh of content that may need a second look, band by band.
#[derive(Debug, Clone, Default)]
pub struct Refresh {
    grid: TileGrid,
    next_ms: u64,
    /// Per tile: when it went stale and when it was last touched, as
    /// [`stamp`]s; (0, 0) = read since.
    stale: Vec<(u64, u64)>,
    /// When everything goes stale next.
    full_at: u64,
    /// The band the search starts at, so bands take turns.
    turn: u32,
    /// The band waiting for its answer: (frame, core, issued at).
    outstanding: Option<(FrameId, Rect, u64)>,
    pub round_trip: RoundTrip,
}

/// A time as kept per tile: one more than the engine's milliseconds, so 0
/// can mean "not stale".
fn stamp(ms: u64) -> u64 {
    ms + 1
}

impl Refresh {
    pub fn new() -> Self {
        Self::default()
    }

    /// New grid: everything is new, so everything gets its second look once
    /// the first read is through and the screen has been quiet.
    pub fn reset(&mut self, grid: TileGrid, now: u64) {
        self.grid = grid;
        self.stale = vec![(stamp(now), stamp(now)); grid.len()];
        self.turn = 0;
        self.outstanding = None;
        self.full_at = now + REFRESH_FULL_MS;
        self.next_ms = now + REFRESH_QUIET_MS;
    }

    fn rows_per_band(&self) -> u32 {
        let g = &self.grid;
        let row_px = g.width as i64 * g.tile as i64;
        ((REFRESH_BAND_PIXELS / row_px.max(1)).max(1) as u32).min(g.rows.max(1))
    }

    /// These tiles changed (or the pointer passed over them): what was read
    /// there may no longer hold.
    pub fn touch(&mut self, tiles: impl IntoIterator<Item = usize>, now: u64) {
        let at = stamp(now);
        for i in tiles {
            if let Some(s) = self.stale.get_mut(i) {
                *s = (if s.0 == 0 { at } else { s.0 }, at);
            }
        }
    }

    /// Everything needs a second look now (the rules changed).
    pub fn touch_all(&mut self, now: u64) {
        let at = stamp(now.saturating_sub(REFRESH_QUIET_MS));
        self.stale.iter_mut().for_each(|s| *s = (at, at));
        self.next_ms = self.next_ms.min(now);
    }

    /// Stale tiles right now.
    pub fn stale_count(&self) -> usize {
        self.stale.iter().filter(|s| s.0 != 0).count()
    }

    fn touch_rect(&mut self, rect: &Rect, at: u64) {
        let range = self.grid.touching(rect);
        let tiles: Vec<usize> = (range.r0..range.r1)
            .flat_map(|row| (range.c0..range.c1).map(move |col| (col, row)))
            .map(|(col, row)| self.grid.index(col, row))
            .collect();
        self.touch(tiles, at);
    }

    /// The next band if one is due. `busy`: changed content is waiting to
    /// be sent; then only an overdue band goes out. `animated(tile)`: the
    /// tile is being read on its own schedule and needs no refresh.
    pub fn next_band(
        &mut self,
        now: u64,
        busy: bool,
        animated: impl Fn(usize) -> bool,
    ) -> Option<Band> {
        let g = self.grid;
        if g.is_empty() {
            return None;
        }
        if let Some((_, core, at)) = self.outstanding {
            if now.saturating_sub(at) < MAX_IN_FLIGHT_MS * 2 {
                return None;
            }
            // The answer never came: the band still needs its look.
            self.outstanding = None;
            self.touch_rect(&core, at);
        }
        if now < self.next_ms {
            return None;
        }
        if now >= self.full_at {
            self.full_at = now + REFRESH_FULL_MS;
            let at = stamp(now.saturating_sub(REFRESH_QUIET_MS));
            self.stale
                .iter_mut()
                .filter(|s| s.0 == 0)
                .for_each(|s| *s = (at, at));
        }
        let per = self.rows_per_band();
        let bands = g.rows.div_ceil(per);
        for k in 0..bands {
            let b = (self.turn + k) % bands;
            let (r0, r1) = (b * per, ((b + 1) * per).min(g.rows));
            let (mut newest, mut oldest) = (0u64, u64::MAX);
            for row in r0..r1 {
                for col in 0..g.cols {
                    let i = g.index(col, row);
                    let (since, last) = self.stale[i];
                    if since != 0 && !animated(i) {
                        newest = newest.max(last);
                        oldest = oldest.min(since);
                    }
                }
            }
            if newest == 0 {
                continue;
            }
            let overdue = stamp(now).saturating_sub(oldest) >= REFRESH_FORCE_MS;
            let quiet = stamp(now).saturating_sub(newest) >= REFRESH_QUIET_MS;
            if !(overdue || quiet && !busy) {
                continue;
            }
            self.turn = (b + 1) % bands;
            return Some(Band {
                core: g.span_rect(0, g.cols, r0, r1),
                area: g.span_rect(0, g.cols, r0.saturating_sub(1), (r1 + 1).min(g.rows)),
            });
        }
        None
    }

    /// The band with `core` went out as part of `frame`.
    pub fn issued(&mut self, frame: FrameId, core: Rect, now: u64) {
        self.outstanding = Some((frame, core, now));
        self.round_trip.issued(frame, now);
        // Until the answer arrives nothing else is sent; this is the gap if
        // it never does.
        self.next_ms = now + MAX_IN_FLIGHT_MS;
        let range = self.grid.touching(&core);
        for row in range.r0..range.r1 {
            for col in range.c0..range.c1 {
                let i = self.grid.index(col, row);
                if let Some(s) = self.stale.get_mut(i) {
                    *s = (0, 0);
                }
            }
        }
    }

    /// A check of `rects` (local pixels) as of `frame` arrived. Sensing may
    /// have read the band as part of a newer frame, so any check of a frame
    /// at or after the band's that touches it counts as its answer.
    pub fn verified(&mut self, frame: FrameId, rects: &[Rect], now: u64) {
        let Some((f, core, at)) = self.outstanding else {
            return;
        };
        if frame < f || !rects.iter().any(|r| r.intersects(&core)) {
            return;
        }
        self.outstanding = None;
        self.round_trip.verified(f, now);
        let took = now.saturating_sub(at);
        self.next_ms = now + (took * REFRESH_DUTY).max(REFRESH_MIN_GAP_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{DirtyAccumulator, MAX_ANALYSIS_PIXELS};
    use crate::temporal::TemporalModel;
    use crate::tiles::TileSet;

    fn grid() -> TileGrid {
        TileGrid::new(640, 384, 64) // 10 x 6
    }

    #[test]
    fn quiet_unverified_tiles_are_asked_for_once_settled() {
        let mut s = Sweep::new();
        s.reset(grid(), 1000);
        // Still settling.
        assert!(s.due(1000 + SETTLE_MS - 1, |_| true, |_| false).is_empty());
        let due = s.due(1000 + SETTLE_MS + 50, |i| i == 7, |_| false);
        assert_eq!(due, vec![7]);
    }

    #[test]
    fn changing_queued_and_verified_tiles_are_left_alone() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        s.changed([3], 900);
        let due = s.due(1000, |i| i < 5, |i| i == 1);
        assert_eq!(due, vec![0, 2, 4], "3 is still changing, 1 is queued");
    }

    #[test]
    fn requests_wait_for_their_answer_then_back_off_up_to_a_cap() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        s.requested([5], 1, 1000);
        let inflight = s.in_flight_ms();
        let mut t = 1000 + inflight - 1;
        assert!(s.due(t, |i| i == 5, |_| false).is_empty(), "in flight");
        t = 1000 + inflight - 1 + SWEEP_INTERVAL_MS;
        assert_eq!(s.due(t, |i| i == 5, |_| false), vec![5]);
        // The pipeline sends it again; each retry waits twice as long.
        let mut last = t;
        let mut gaps = Vec::new();
        for _ in 0..8 {
            s.requested([5], 2, last);
            let mut now = last;
            loop {
                now += SWEEP_INTERVAL_MS;
                if !s.due(now, |i| i == 5, |_| false).is_empty() {
                    break;
                }
            }
            gaps.push(now - last);
            last = now;
        }
        assert!(gaps.windows(2).all(|w| w[1] >= w[0]), "{gaps:?}");
        assert!(*gaps.last().unwrap() <= MAX_RETRY_MS + SWEEP_INTERVAL_MS);
        assert!(*gaps.last().unwrap() >= MAX_RETRY_MS);
        // A new change starts over.
        s.changed([5], last);
        let now = last + SETTLE_MS + SWEEP_INTERVAL_MS;
        assert_eq!(s.due(now, |i| i == 5, |_| false), vec![5]);
    }

    #[test]
    fn round_trip_is_measured_and_bounds_the_in_flight_wait() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        s.requested([1], 10, 1000);
        s.verified(10, 1600);
        assert_eq!(s.round_trip.ms(), Some(600));
        assert_eq!(s.in_flight_ms(), 1200);
        // Unknown frames don't count.
        s.verified(99, 5000);
        assert_eq!(s.round_trip.ms(), Some(600));
    }

    /// A burst of changes, then quiet, against an OCR that is slow and loses
    /// some of what it's sent (the way dropped analysis frames used to). The
    /// newest frame's content must end up read and verified.
    #[test]
    fn after_a_burst_of_changes_the_final_content_is_read_and_verified() {
        for lose_every in [0u64, 2, 3] {
            let g = grid();
            let mut temporal = TemporalModel::new();
            let mut acc = DirtyAccumulator::new(g);
            let mut sweep = Sweep::new();
            temporal.reset_grid(g, 1);
            acc.reset(g);
            sweep.reset(g, 0);
            // (deliver at ms, frame, rects) of reads OCR will finish.
            let mut ocr: Vec<(u64, FrameId, Vec<Rect>)> = Vec::new();
            let mut sent = 0u64;
            let mut frame: FrameId = 1;
            let mut quiet_since = None;
            let mut done_at = None;
            for step in 0..400u64 {
                let now = step * 16;
                // Frames 2..=60 change a moving set of tiles (scrolling).
                if step < 60 {
                    frame += 1;
                    let changed: Vec<usize> = (0..g.len())
                        .filter(|i| !(i + step as usize).is_multiple_of(3))
                        .collect();
                    temporal.record_changes(frame, changed.iter().copied());
                    acc.add(changed.iter().copied());
                    sweep.changed(changed, now);
                } else if quiet_since.is_none() {
                    quiet_since = Some(now);
                }
                // OCR answers.
                let (ready, waiting): (Vec<_>, Vec<_>) =
                    ocr.drain(..).partition(|(at, _, _)| *at <= now);
                ocr = waiting;
                for (_, f, rects) in ready {
                    temporal.mark_verified(f, &rects);
                    sweep.verified(f, now);
                }
                // Sweep, then send one batch if OCR is idle.
                let due = sweep.due(now, |i| temporal.is_unverified(i, frame), |_| false);
                acc.add(due);
                if ocr.is_empty()
                    && let Some(b) = acc.take_batch(MAX_ANALYSIS_PIXELS)
                {
                    sweep.requested(b.tiles.iter().copied(), frame, now);
                    sent += 1;
                    let lost = lose_every > 0 && sent.is_multiple_of(lose_every);
                    if !lost {
                        ocr.push((now + 180, frame, b.dirty.clone()));
                    }
                }
                if quiet_since.is_some()
                    && done_at.is_none()
                    && temporal.unverified_count(frame) == 0
                {
                    done_at = Some(now);
                }
            }
            let quiet = quiet_since.unwrap();
            let done = done_at.unwrap_or_else(|| {
                panic!(
                    "lose_every {lose_every}: {} tiles never verified",
                    temporal.unverified_count(frame)
                )
            });
            assert!(
                done - quiet <= 3000,
                "lose_every {lose_every}: verified {} ms after quiet",
                done - quiet
            );
        }
    }

    #[test]
    fn only_fast_sustained_changes_make_a_tile_animated() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        // Typing: eight changes a second for ten seconds never heats up.
        let mut now = 1_000;
        for _ in 0..80 {
            s.changed([1], now);
            s.unexplained([1], now);
            assert!(!s.is_animated(1, now));
            now += 125;
        }
        // A video at 60 fps is animated within a quarter of a second.
        let start = now;
        let mut at = None;
        for f in 0..60u64 {
            now = start + f * 16;
            s.changed([2], now);
            s.unexplained([2], now);
            if at.is_none() && s.is_animated(2, now) {
                at = Some(now - start);
            }
        }
        assert!(at.is_some_and(|ms| ms <= 250), "{at:?}");
        // 15 fps takes longer but gets there.
        let start = now;
        let mut at = None;
        for f in 0..60u64 {
            now = start + f * 66;
            s.unexplained([3], now);
            if at.is_none() && s.is_animated(3, now) {
                at = Some(now - start);
            }
        }
        assert!(at.is_some_and(|ms| ms <= 2_000), "{at:?}");
        // Once it stops it stays animated for a pause, then cools off.
        assert!(s.is_animated(3, now + 2_000));
        assert!(!s.is_animated(3, now + 5_000));
        s.unexplained([3], now + 5_000);
        assert!(
            !s.is_animated(3, now + 5_000),
            "one change doesn't bring it back"
        );
    }

    #[test]
    fn a_looping_animation_stays_animated_but_typing_cools_it_off() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        // A shimmer passes over the tile for a third of a second, every two
        // seconds.
        let mut now = 1_000;
        for round in 0..5 {
            for _ in 0..20 {
                s.unexplained([6], now);
                if round > 0 {
                    assert!(s.is_animated(6, now), "round {round}");
                }
                now += 16;
            }
            assert!(s.is_animated(6, now));
            now += 1_700;
        }
        // Someone types where a video just played: a few keys and the tile
        // is read key by key again.
        for _ in 0..30 {
            s.unexplained([7], now);
            now += 16;
        }
        assert!(s.is_animated(7, now));
        for _ in 0..6 {
            now += 200;
            s.unexplained([7], now);
        }
        assert!(!s.is_animated(7, now));
        // And typing there doesn't heat it up again.
        for _ in 0..40 {
            now += 150;
            s.unexplained([7], now);
            assert!(!s.is_animated(7, now));
        }
    }

    #[test]
    fn animated_tiles_are_read_together_once_per_interval_and_when_they_settle() {
        let mut s = Sweep::new();
        s.reset(grid(), 0);
        // Two videos start, a little apart. While they heat up every change
        // is sent as it comes.
        let mut sends: Vec<(usize, u64)> = Vec::new();
        let mut now = 1_000;
        while now < 2_600 {
            for tile in [4usize, 9] {
                if tile == 9 && now < 1_100 {
                    continue;
                }
                s.changed([tile], now);
                s.unexplained([tile], now);
                if !s.holds(tile, now, 500) {
                    sends.push((tile, now));
                    s.requested([tile], 1, now);
                }
                // Pacing off: never held. Other tiles: never held.
                assert!(!s.holds(tile, now, 0));
                assert!(!s.holds(5, now, 500));
            }
            now += 16;
        }
        assert!(s.is_animated(4, now) && s.is_animated(9, now));
        // Once animated, both go at the same moments: when an interval ends.
        for tile in [4usize, 9] {
            let late: Vec<u64> = sends
                .iter()
                .filter(|(t, at)| *t == tile && *at >= 1_500)
                .map(|(_, at)| *at)
                .collect();
            assert_eq!(late.len(), 3, "{late:?}");
            assert!(late.iter().all(|at| at % 500 < 16), "{late:?}");
        }
        assert_eq!(Sweep::next_release(1_480, 500), 1_500);
        assert_eq!(Sweep::next_release(1_500, 500), 2_000);
        assert_eq!(Sweep::next_release(1_480, 0), 1_480);
        // It stops: sent as soon as it has been still for three of its
        // frame times, whatever the interval.
        let last = now;
        s.changed([4], last);
        s.unexplained([4], last);
        assert!(s.holds(4, last + REST_MIN_MS - 1, 500));
        assert!(!s.settled(4, last + REST_MIN_MS - 1));
        assert!(!s.holds(4, last + REST_MIN_MS, 500));
        assert!(s.settled(4, last + REST_MIN_MS));
        // A slower animation (15 frames a second) needs longer to tell.
        let mut now = 10_000;
        for _ in 0..40 {
            s.changed([11], now);
            s.unexplained([11], now);
            if s.is_animated(11, now) && !s.holds(11, now, 500) {
                s.requested([11], 2, now);
            }
            now += 66;
        }
        let last = now;
        assert_eq!(last / 500, (last + SETTLE_MS) / 500, "inside one interval");
        s.changed([11], last);
        s.unexplained([11], last);
        assert!(s.is_animated(11, last));
        assert!(s.holds(11, last + 66, 500), "the next frame may still come");
        assert!(s.holds(11, last + SETTLE_MS - 1, 500));
        assert!(!s.holds(11, last + SETTLE_MS, 500));
    }

    #[test]
    fn refresh_reads_what_went_stale_once_it_is_quiet() {
        let g = TileGrid::new(1920, 1080, 64);
        let mut r = Refresh::new();
        r.reset(g, 0);
        // A new frame: everything gets a second look, after the quiet time.
        assert_eq!(r.stale_count(), g.len());
        assert!(
            r.next_band(REFRESH_QUIET_MS - 1, false, |_| false)
                .is_none()
        );
        let mut covered = TileSet::new(g.len());
        let mut now = REFRESH_QUIET_MS;
        let mut bands = 0;
        loop {
            let b = r.next_band(now, false, |_| false).expect("band due");
            assert!(b.area.contains(&b.core));
            assert!(b.core.area() <= REFRESH_BAND_PIXELS + 1920 * 64);
            for i in 0..g.len() {
                if b.core.contains(&g.tile_rect(i)) {
                    assert!(!covered.contains(i), "band read twice");
                    covered.insert(i);
                }
            }
            bands += 1;
            r.issued(bands, b.core, now);
            // Nothing else while it's out.
            assert!(r.next_band(now + 100, false, |_| false).is_none());
            r.verified(bands, &[b.core], now + 100);
            now += 100;
            if covered.count() == g.len() {
                break;
            }
            // Next band after REFRESH_DUTY round trips.
            assert!(
                r.next_band(now + 100 * REFRESH_DUTY - 1, false, |_| false)
                    .is_none()
            );
            now += 100 * REFRESH_DUTY;
        }
        assert!(bands >= 3);
        assert_eq!(r.stale_count(), 0);
        // A static screen: nothing more until the safety net.
        assert!(r.next_band(now + 10_000, false, |_| false).is_none());
        assert!(r.next_band(REFRESH_FULL_MS - 1, false, |_| false).is_none());
        assert!(r.next_band(REFRESH_FULL_MS, false, |_| false).is_some());
        assert_eq!(r.stale_count(), g.len());
    }

    fn fresh(g: TileGrid) -> Refresh {
        let mut r = Refresh::new();
        r.reset(g, 0);
        let mut frame = 0;
        let mut now = REFRESH_QUIET_MS;
        while let Some(b) = r.next_band(now, false, |_| false) {
            frame += 1;
            r.issued(frame, b.core, now);
            r.verified(frame, &[b.core], now + 1);
            now += 1_000;
        }
        assert_eq!(r.stale_count(), 0);
        r
    }

    #[test]
    fn a_change_is_refreshed_once_quiet_and_only_its_band() {
        let g = TileGrid::new(1920, 1080, 64);
        let mut r = fresh(g);
        let tile = g.index(7, 9);
        r.touch([tile], 20_000);
        assert!(
            r.next_band(20_000 + REFRESH_QUIET_MS - 1, false, |_| false)
                .is_none()
        );
        // Still changing: it waits.
        r.touch([tile], 20_900);
        assert!(
            r.next_band(20_000 + REFRESH_QUIET_MS, false, |_| false)
                .is_none()
        );
        let b = r
            .next_band(20_900 + REFRESH_QUIET_MS, false, |_| false)
            .expect("band");
        assert!(b.core.contains(&g.tile_rect(tile)));
        r.issued(1, b.core, 22_000);
        r.verified(1, &[b.core], 22_050);
        assert_eq!(r.stale_count(), 0);
        assert!(r.next_band(25_000, false, |_| false).is_none());
    }

    #[test]
    fn refresh_waits_for_changed_content_unless_overdue() {
        let g = TileGrid::new(1920, 1080, 64);
        let mut r = fresh(g);
        r.touch([3], 20_000);
        // Quiet, but changed content is queued elsewhere.
        assert!(
            r.next_band(20_000 + REFRESH_QUIET_MS, true, |_| false)
                .is_none()
        );
        assert!(
            r.next_band(20_000 + REFRESH_FORCE_MS, true, |_| false)
                .is_some()
        );
        // A tile that never goes quiet is read anyway in the end.
        let mut r = fresh(g);
        let mut now = 20_000;
        while now < 20_000 + REFRESH_FORCE_MS {
            r.touch([3], now);
            assert!(r.next_band(now, false, |_| false).is_none());
            now += 500;
        }
        assert!(
            r.next_band(20_000 + REFRESH_FORCE_MS, false, |_| false)
                .is_some()
        );
    }

    #[test]
    fn animated_tiles_need_no_refresh_and_lost_answers_are_asked_again() {
        let g = TileGrid::new(1920, 1080, 64);
        let mut r = fresh(g);
        r.touch([5], 10_000);
        assert!(r.next_band(12_000, false, |i| i == 5).is_none());
        let b = r.next_band(12_000, false, |_| false).expect("band");
        // The answer is lost: nothing for a while, then the band again.
        r.issued(5, b.core, 12_000);
        assert_eq!(r.stale_count(), 0);
        assert!(
            r.next_band(12_000 + MAX_IN_FLIGHT_MS, false, |_| false)
                .is_none()
        );
        let again = r
            .next_band(12_000 + MAX_IN_FLIGHT_MS * 2, false, |_| false)
            .expect("asked again");
        assert_eq!(again.core, b.core);
        // The rules changed: everything, now.
        let mut r = fresh(g);
        r.touch_all(50_000);
        assert_eq!(r.stale_count(), g.len());
        assert!(r.next_band(50_000, false, |_| false).is_some());
    }

    #[test]
    fn slow_refresh_answers_stretch_the_gap() {
        let g = TileGrid::new(1920, 1080, 64);
        let mut r = Refresh::new();
        r.reset(g, 0);
        let b = r.next_band(REFRESH_QUIET_MS, false, |_| false).unwrap();
        r.issued(1, b.core, REFRESH_QUIET_MS);
        let fresh_count = r.stale_count();
        // Unrelated checks aren't its answer.
        r.verified(1, &[Rect::new(0, 2000, 10, 10)], REFRESH_QUIET_MS + 100);
        r.verified(0, &[b.core], REFRESH_QUIET_MS + 100);
        assert!(
            r.next_band(REFRESH_QUIET_MS + 4000, false, |_| false)
                .is_none()
        );
        assert_eq!(r.stale_count(), fresh_count, "still waiting for its answer");
        // Read as part of a newer frame.
        r.verified(3, &[b.area], REFRESH_QUIET_MS + 900);
        let after = REFRESH_QUIET_MS + 900;
        assert!(
            r.next_band(after + 900 * REFRESH_DUTY - 1, false, |_| false)
                .is_none()
        );
        assert!(
            r.next_band(after + 900 * REFRESH_DUTY, false, |_| false)
                .is_some()
        );
    }
}
