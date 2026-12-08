//! Paced moving pictures, against synthetic tiles and clocks only.

use super::*;
use crate::sweep::{HEAT_ON, PICTURE_DENSITY, REST_MIN_MS};
use veil_core::Rect;
use veil_core::games::GAME_CHECK_MS;

const TILE_PX: u32 = 64 * 64;

fn grid() -> TileGrid {
    TileGrid::new(640, 384, 64) // 10 x 6
}

fn mapping() -> SourceMapping {
    SourceMapping::new(Rect::new(1000, 0, 640, 384), 640, 384)
}

/// Run `tiles` as a 60 fps moving picture for `frames` frames from `start`,
/// each change touching `share` per mille of the tile. Returns the time of
/// the last change.
fn play(s: &mut Sweep, tiles: &[usize], share: u32, start: u64, frames: u64) -> u64 {
    let mut now = start;
    for _ in 0..frames {
        s.changed(tiles.iter().copied(), now);
        s.unexplained(tiles.iter().copied(), now);
        s.densities(tiles.iter().map(|&i| (i, TILE_PX * share / 1000)));
        now += 16;
    }
    now - 16
}

#[test]
fn only_tiles_wholly_inside_an_area_get_its_pace() {
    let g = grid();
    // Desktop x 1000.. is local 0..; an area from local 32 to 288 covers
    // tile columns 1-3 whole and half of columns 0 and 4.
    let area = PacedArea {
        rect: Rect::new(1032, 0, 256, 128),
        pace: Pace::AtRest,
    };
    let m = PaceMap::new(&g, &mapping(), &[area]);
    assert!(!m.is_empty());
    let paced: Vec<usize> = (0..g.len()).filter(|&i| m.get(i).is_some()).collect();
    assert_eq!(paced, vec![1, 2, 3, 11, 12, 13]);
    assert!(!m.has_video());
    // Overlapping areas: the one that reads more wins.
    let every = PacedArea {
        rect: Rect::new(1000, 0, 640, 64),
        pace: Pace::Every(GAME_CHECK_MS),
    };
    let video = PacedArea {
        rect: Rect::new(1000, 64, 640, 64),
        pace: Pace::VideoAtRest,
    };
    let m = PaceMap::new(&g, &mapping(), &[area, every, video]);
    assert_eq!(m.get(2), Some(Pace::Every(GAME_CHECK_MS)));
    assert_eq!(m.get(12), Some(Pace::VideoAtRest));
    assert!(m.has_video());
    // Areas off the captured source map to nothing.
    let off = PacedArea {
        rect: Rect::new(0, 0, 900, 900),
        pace: Pace::AtRest,
    };
    assert!(PaceMap::new(&g, &mapping(), &[off]).is_empty());
}

#[test]
fn a_moving_picture_is_dense_and_animated() {
    let mut s = Sweep::new();
    s.reset(grid(), 0);
    // A video: nearly every pixel changes every frame.
    let end = play(&mut s, &[4], 990, 1_000, 30);
    assert!(s.is_animated(4, end) && s.is_picture(4, end));
    // Text changing fast on a still background is animated, never a picture.
    let end = play(&mut s, &[5], 300, 1_000, 30);
    assert!(s.is_animated(5, end) && !s.is_picture(5, end));
    // A notification that settles over a moving picture keeps part of the
    // tile still: from its first still frame on, the tile is no picture.
    let end = play(&mut s, &[4], 800, end + 16, 1);
    assert!(s.is_animated(4, end));
    assert!(!s.is_picture(4, end), "density {}", PICTURE_DENSITY);
    // Dense but too few changes in a row (a slide show, a page swap).
    let mut s = Sweep::new();
    s.reset(grid(), 0);
    let end = play(&mut s, &[7], 1000, 1_000, (HEAT_ON - 2) as u64);
    assert!(!s.is_picture(7, end));
}

#[test]
fn game_mode_reads_the_game_picture_on_its_own_slower_clock() {
    let mut s = Sweep::new();
    s.reset(grid(), 0);
    let every = Some(Pace::Every(GAME_CHECK_MS));
    let mut sends = Vec::new();
    let mut now = 10_000;
    while now < 16_000 {
        for t in [1usize, 2] {
            // 1: the game picture. 2: game picture with a chat box that
            // keeps part of it still.
            let share = if t == 1 { 980 } else { 700 };
            s.changed([t], now);
            s.unexplained([t], now);
            s.densities([(t, TILE_PX * share / 1000)]);
            if !holds(&s, t, now, 500, every, false) {
                sends.push((t, now));
                s.requested([t], 1, now);
            }
        }
        now += 16;
    }
    let late = |t: usize| -> Vec<u64> {
        sends
            .iter()
            .filter(|(x, at)| *x == t && *at >= 12_000)
            .map(|(_, at)| *at)
            .collect()
    };
    // The picture: once per game interval. The chat box: as before.
    assert_eq!(late(1).len(), 2, "{:?}", late(1));
    assert!(late(1).iter().all(|at| at % GAME_CHECK_MS as u64 <= 16));
    assert_eq!(late(2).len(), 8, "{:?}", late(2));
    // It holds still: read at once.
    let last = now - 16;
    assert!(holds(&s, 1, last + 1, 500, every, false));
    assert!(!holds(&s, 1, last + REST_MIN_MS, 500, every, false));
}

#[test]
fn skipped_pictures_wait_until_they_hold_still() {
    let mut s = Sweep::new();
    s.reset(grid(), 0);
    // Never sent since it started moving: the ordinary rule would read it
    // now (its interval is long over).
    let end = play(&mut s, &[3], 1000, 1_000, 200);
    assert!(!holds(&s, 3, end + 1, 500, None, false));
    for pace in [Some(Pace::AtRest), Some(Pace::VideoAtRest)] {
        // Left alone while it keeps moving, whatever the interval...
        assert!(holds(&s, 3, end + 1, 500, pace, true));
        assert!(holds(&s, 3, end + 1, 0, pace, true));
        // ...read the moment it holds still.
        assert!(!holds(&s, 3, end + REST_MIN_MS, 500, pace, true));
    }
    // In a video area but not part of a video block: the ordinary rule.
    assert!(!holds(&s, 3, end + 1, 500, Some(Pace::VideoAtRest), false));
    // Not a picture (text changing fast): no area changes anything.
    let end = play(&mut s, &[8], 400, 1_000, 200);
    assert!(!holds(&s, 8, end + 1, 500, Some(Pace::AtRest), true));
}

#[test]
fn video_blocks_need_the_shape_of_a_video() {
    let g = TileGrid::new(1280, 704, 64); // 20 x 11
    let set = |cells: &[(u32, u32)]| {
        let mut t = TileSet::new(g.len());
        for &(c, r) in cells {
            t.insert(g.index(c, r));
        }
        t
    };
    let rect = |c0: u32, r0: u32, w: u32, h: u32| -> Vec<(u32, u32)> {
        (r0..r0 + h)
            .flat_map(|r| (c0..c0 + w).map(move |c| (c, r)))
            .collect()
    };
    // A 6 x 4 player plus a lone animated avatar and a thin strip.
    let mut cells = rect(2, 2, 6, 4);
    cells.push((15, 1));
    cells.extend(rect(10, 9, 8, 1));
    let cand = set(&cells);
    let blocks = video_blocks(&g, |i| cand.contains(i));
    assert_eq!(blocks.count(), 24);
    assert!(blocks.contains(g.index(2, 2)) && blocks.contains(g.index(7, 5)));
    assert!(!blocks.contains(g.index(15, 1)), "too small");
    assert!(!blocks.contains(g.index(12, 9)), "one row is no video");
    // The smallest block counts; a sparse scatter in a big box doesn't.
    let small = set(&rect(0, 0, VIDEO_MIN_COLS, VIDEO_MIN_ROWS));
    assert_eq!(video_blocks(&g, |i| small.contains(i)).count(), 6);
    let diagonal: Vec<(u32, u32)> = (0..6).map(|k| (k, k)).collect();
    let d = set(&diagonal);
    assert_eq!(video_blocks(&g, |i| d.contains(i)).count(), 0);
    let mut l_shape = rect(0, 0, 1, 6);
    l_shape.extend(rect(1, 5, 5, 1));
    let l = set(&l_shape);
    assert_eq!(
        video_blocks(&g, |i| l.contains(i)).count(),
        0,
        "an L isn't a frame"
    );
}

#[test]
fn a_tile_that_stops_qualifying_waits_for_the_next_interval() {
    // A solid box drifts over a skipped picture: the tiles it covers stop
    // being pictures for a while. They must not each go out on their own
    // the moment that happens, but with every other moving picture at the
    // next interval.
    let mut s = Sweep::new();
    s.reset(grid(), 0);
    let end = play(&mut s, &[3], 1000, 1_000, 100);
    let pace = Some(Pace::AtRest);
    assert_eq!(paced_hold(&s, 3, end, pace, false), Some(true));
    // The pipeline marks it deferred while it is held.
    s.defer([3], end);
    // The box arrives: two thirds of the tile stand still.
    let end = play(&mut s, &[3], 330, end + 16, 1);
    assert_eq!(paced_hold(&s, 3, end, pace, false), None, "no picture now");
    let boundary = Sweep::next_release(end, 500);
    assert!(holds(&s, 3, end + 1, 500, pace, false), "waits");
    assert!(
        !holds(&s, 3, boundary, 500, pace, false),
        "goes at the interval"
    );
    // Without the deferral it would have gone at once (its first unsent
    // change is long past).
    s.requested([3], 9, boundary);
    let mut t = Sweep::new();
    t.reset(grid(), 0);
    let end = play(&mut t, &[3], 1000, 1_000, 100);
    let end = play(&mut t, &[3], 330, end + 16, 1);
    assert!(!holds(&t, 3, end + 1, 500, pace, false));
    // Game mode's own clock ignores the deferral: it still reads the
    // picture at its own interval.
    let mut g = Sweep::new();
    g.reset(grid(), 0);
    let every = Some(Pace::Every(GAME_CHECK_MS));
    let mut now = 4_000;
    let mut sent = Vec::new();
    while now < 8_100 {
        g.changed([1], now);
        g.unexplained([1], now);
        g.densities([(1, TILE_PX)]);
        match paced_hold(&g, 1, now, every, false) {
            Some(true) => g.defer([1], now),
            _ => {
                sent.push(now);
                g.requested([1], 1, now);
            }
        }
        now += 16;
    }
    let late: Vec<u64> = sent.into_iter().filter(|&t| t >= 5_000).collect();
    assert_eq!(late.len(), 2, "{late:?}");
}

#[test]
fn held_tiles_go_to_sensing_as_a_few_rects() {
    let g = grid();
    assert!(held_rects(&g, &TileSet::new(g.len())).is_empty());
    // A 3 x 2 block of held picture.
    let mut held = TileSet::new(g.len());
    for row in 1..3 {
        for col in 2..5 {
            held.insert(g.index(col, row));
        }
    }
    assert_eq!(held_rects(&g, &held), vec![Rect::new(128, 64, 192, 128)]);
    // A checkerboard over a whole screen is too many rects to be worth it:
    // no hint at all, so sensing reads context as usual.
    let big = TileGrid::new(1920, 1088, 64);
    let mut scattered = TileSet::new(big.len());
    for row in 0..big.rows {
        for col in 0..big.cols {
            if (col + row) % 2 == 0 {
                scattered.insert(big.index(col, row));
            }
        }
    }
    assert!(merge_tiles(&big, &scattered).len() > MAX_HELD_RECTS);
    assert!(held_rects(&big, &scattered).is_empty());
}
