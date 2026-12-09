//! Moving pictures read at a pace of their own: game mode (the focused
//! game's picture read less often) and skip videos and gameplay (playing
//! video and the game picture not read while they keep moving). Pure
//! bookkeeping, no GPU.
//!
//! The engine hands over [`PacedArea`]s (desktop pixels): the focused game's
//! visible part, the visible parts of windows that may play video. Nothing
//! drawn over them is part of an area (see `veil_core::games`). Here an
//! area only ever applies to a changed tile when all of these hold:
//!
//! - the tile lies wholly inside the area ([`PaceMap`]);
//! - its pixels prove a moving picture ([`Sweep::is_picture`]): it keeps
//!   changing frame after frame with no scroll behind it, and nearly all of
//!   its pixels change every time, so nothing in it sits still: no line of
//!   text on a background, no popup, notification or overlay;
//! - for [`Pace::VideoAtRest`], it belongs to a solid block of such tiles at
//!   least [`VIDEO_MIN_COLS`] by [`VIDEO_MIN_ROWS`] ([`video_blocks`]): the
//!   shape of a video;
//! - it isn't inside a pending area (the pipeline checks this first: what is
//!   covered until checked is always read at once);
//! - it isn't under a cover: a picture with something hidden on it is read
//!   as usual, so a detection that is still there stays covered and one
//!   that is gone takes its cover with it;
//! - nothing new has come to rest on it since it was last read
//!   ([`Sweep::has_fresh_detail`], see [`crate::still`]): a line of chat, a
//!   killfeed entry or a subtitle drawn straight onto the picture is read
//!   about four frames after it appears (and twice more while it stays),
//!   then the tile is held again while only the picture around it moves.
//!
//! Every other tile is read exactly as before (see sweep.rs, "Moving
//! pictures"), and a held tile goes out the moment it holds still. While a
//! tile is held by its pace its changes count as deferred
//! ([`Sweep::defer`]): when it stops qualifying it goes out with every
//! other moving picture at the next interval, not on its own.
//!
//! The tiles held at a frame also go to sensing with the changed tiles
//! ([`held_rects`], `AnalysisFrame::paced`): OCR reads a line of context
//! around each changed rect, and without them that context would run
//! straight through the held picture (the tiles along a video's edges are
//! read as usual, and their context would take in the whole video). Every
//! changed tile is still read; only the context stops at the held ones.

use veil_core::Rect;
use veil_core::games::Pace;

use crate::coords::SourceMapping;
use crate::sweep::Sweep;
use crate::tiles::{TileGrid, TileSet, merge_tiles};

pub use veil_core::games::PacedArea;

/// The smallest block of moving-picture tiles that counts as a video.
pub const VIDEO_MIN_COLS: u32 = 3;
pub const VIDEO_MIN_ROWS: u32 = 2;

/// Per tile: the pace of the area it lies wholly inside, if any.
#[derive(Debug, Clone, Default)]
pub struct PaceMap {
    tiles: Vec<Option<Pace>>,
    video: bool,
    any: bool,
}

/// Of two paces for the same tile, the one that reads more. The
/// extension's pace only holds a tile while the extension may vouch for it,
/// so any other pace (which holds only moving pictures) reads more.
fn more_reading(a: Pace, b: Pace) -> Pace {
    match (a, b) {
        (Pace::Extension(x), Pace::Extension(y)) => Pace::Extension(x.min(y)),
        (Pace::Extension(_), p) | (p, Pace::Extension(_)) => p,
        (Pace::Every(x), Pace::Every(y)) => Pace::Every(x.min(y)),
        (Pace::Every(x), _) | (_, Pace::Every(x)) => Pace::Every(x),
        (Pace::VideoAtRest, _) | (_, Pace::VideoAtRest) => Pace::VideoAtRest,
        (Pace::AtRest, Pace::AtRest) => Pace::AtRest,
    }
}

impl PaceMap {
    /// Map `areas` (desktop pixels) onto `grid` with `mapping`. A tile gets
    /// an area's pace only when it lies wholly inside the area (mapped
    /// inwards): a tile that also shows something next to the area is read
    /// as usual.
    pub fn new(grid: &TileGrid, mapping: &SourceMapping, areas: &[PacedArea]) -> Self {
        let mut tiles: Vec<Option<Pace>> = vec![None; grid.len()];
        for area in areas {
            let Some(local) = mapping.verified_to_local(&area.rect) else {
                continue;
            };
            let range = grid.touching(&local);
            for row in range.r0..range.r1 {
                for col in range.c0..range.c1 {
                    let i = grid.index(col, row);
                    if !local.contains(&grid.tile_rect(i)) {
                        continue;
                    }
                    tiles[i] = Some(match tiles[i] {
                        Some(p) => more_reading(p, area.pace),
                        None => area.pace,
                    });
                }
            }
        }
        let any = tiles.iter().any(Option::is_some);
        let video = tiles.contains(&Some(Pace::VideoAtRest));
        Self { tiles, video, any }
    }

    pub fn get(&self, tile: usize) -> Option<Pace> {
        self.tiles.get(tile).copied().flatten()
    }

    /// No tile has a pace of its own.
    pub fn is_empty(&self) -> bool {
        !self.any
    }

    /// Some tile may be left alone if it is part of a video.
    pub fn has_video(&self) -> bool {
        self.video
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }
}

/// Most rects of held pictures handed to sensing. Past this the hint is
/// left out: sensing then reads context as usual, which only costs time.
pub const MAX_HELD_RECTS: usize = 64;

/// The tiles held back by their pace, as rects in frame pixels for
/// sensing; none when nothing is held or when there are too many.
pub fn held_rects(grid: &TileGrid, held: &TileSet) -> Vec<Rect> {
    if held.is_empty() {
        return Vec::new();
    }
    let rects = merge_tiles(grid, held);
    if rects.len() > MAX_HELD_RECTS {
        Vec::new()
    } else {
        rects
    }
}

/// The tiles of `candidate` that form a video: 4-connected groups whose
/// bounding box is at least [`VIDEO_MIN_COLS`] x [`VIDEO_MIN_ROWS`] tiles and
/// which fill at least three quarters of it.
pub fn video_blocks(grid: &TileGrid, candidate: impl Fn(usize) -> bool) -> TileSet {
    let mut out = TileSet::new(grid.len());
    let mut seen = TileSet::new(grid.len());
    let mut stack = Vec::new();
    let mut group = Vec::new();
    for start in 0..grid.len() {
        if seen.contains(start) || !candidate(start) {
            continue;
        }
        seen.insert(start);
        stack.push(start);
        group.clear();
        let (mut c0, mut c1, mut r0, mut r1) = (u32::MAX, 0, u32::MAX, 0);
        while let Some(i) = stack.pop() {
            group.push(i);
            let (col, row) = grid.col_row(i);
            (c0, c1, r0, r1) = (c0.min(col), c1.max(col), r0.min(row), r1.max(row));
            let mut visit = |c: u32, r: u32| {
                let j = grid.index(c, r);
                if !seen.contains(j) && candidate(j) {
                    seen.insert(j);
                    stack.push(j);
                }
            };
            if col > 0 {
                visit(col - 1, row);
            }
            if col + 1 < grid.cols {
                visit(col + 1, row);
            }
            if row > 0 {
                visit(col, row - 1);
            }
            if row + 1 < grid.rows {
                visit(col, row + 1);
            }
        }
        let (w, h) = (c1 - c0 + 1, r1 - r0 + 1);
        let box_tiles = (w * h) as usize;
        if w >= VIDEO_MIN_COLS && h >= VIDEO_MIN_ROWS && group.len() * 4 >= box_tiles * 3 {
            group.iter().for_each(|&i| out.insert(i));
        }
    }
    out
}

/// Does the tile's own pace decide about it right now, and if so, does it
/// hold the tile? `None`: the ordinary rule applies (no area, not a
/// picture by its pixels, not part of a video block).
pub fn paced_hold(
    sweep: &Sweep,
    tile: usize,
    now: u64,
    pace: Option<Pace>,
    in_video: bool,
) -> Option<bool> {
    let pace = match pace? {
        Pace::VideoAtRest if !in_video => return None,
        // Any change, picture or not: the extension reads the page itself.
        Pace::Extension(ms) => return Some(sweep.awaits_vouch(tile, now, u64::from(ms))),
        p => p,
    };
    if !sweep.is_picture(tile, now) {
        return None;
    }
    if sweep.has_fresh_detail(tile, now) {
        return Some(false);
    }
    Some(match pace {
        Pace::Every(ms) => sweep.holds_with(tile, now, ms as u64, false),
        Pace::AtRest | Pace::VideoAtRest => !sweep.settled(tile, now),
        Pace::Extension(_) => false,
    })
}

/// Should this changed tile wait before it is read? `interval_ms` is
/// `performance.motionCheckMs`, `pace` the tile's area's, `in_video`
/// whether it is part of a video block. Tiles that aren't moving pictures
/// by their pixels follow the ordinary rule ([`Sweep::holds`]).
pub fn holds(
    sweep: &Sweep,
    tile: usize,
    now: u64,
    interval_ms: u64,
    pace: Option<Pace>,
    in_video: bool,
) -> bool {
    paced_hold(sweep, tile, now, pace, in_video)
        .unwrap_or_else(|| sweep.holds(tile, now, interval_ms))
}

#[cfg(test)]
mod tests;
