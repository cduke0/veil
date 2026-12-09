//! The adaptive stream delay (`stream.adaptiveDelay`): how long frames are
//! held back, moved up and down with how long checks actually take.
//!
//! Every check that lands says how long the content it settled waited for it:
//! from the capture of the frame its content first showed in to the moment
//! the check (and the covers it brought) arrived. A frame held back at least
//! that long goes out with its check done, so the delay aims at a high
//! percentile of those waits plus a small margin, between the user's shortest
//! (`stream.holdbackMs`) and longest (`stream.maxDelayMs`) delay.
//!
//! The delay never jumps: a jump up would freeze the stream and a jump down
//! would skip frames. It rises at most [`RISE_PER_S`] ms per second (the
//! stream plays a little slower for a moment) and falls at most
//! [`FALL_PER_S`] ms per second, and only once checks have been faster for
//! [`FALL_AFTER_MS`], so one quiet moment doesn't drop it just before the
//! next burst. Pure logic, unit-tested; the compose thread feeds it.

use std::collections::VecDeque;

/// How fast the delay rises, ms per second of wall time: the stream plays at
/// 80% speed while it catches up.
pub const RISE_PER_S: f32 = 250.0;
/// How fast it falls, ms per second: 10% faster playback, no skipped frames
/// at usual frame rates.
pub const FALL_PER_S: f32 = 100.0;
/// Checks must have been faster for this long before the delay falls.
pub const FALL_AFTER_MS: u64 = 3_000;
/// Waits older than this no longer count.
pub const WINDOW_MS: u64 = 10_000;
/// Waits remembered at most.
const MAX_SAMPLES: usize = 128;
/// Added to the measured wait: the frame must be composed after the check
/// landed, and the loop wakes for it within a millisecond or two.
pub const MARGIN_MS: f32 = 12.0;
/// Percentile of the remembered waits the delay aims at.
const PERCENTILE: f32 = 0.9;
/// Fewer waits than this say too little to move the delay up on their own,
/// unless one of them is long enough to matter (`outlier`).
const MIN_SAMPLES: usize = 3;

/// Coalescing reads: the round trip is padded by half of itself, at least
/// this much.
pub const COALESCE_PAD_MS: u64 = 10;
/// Coalescing reads: kept free before the oldest frame waiting is shown.
pub const COALESCE_MARGIN_MS: u64 = 15;
/// Coalescing reads: never waits longer than this after the change showed.
pub const MAX_COALESCE_MS: u64 = 100;

/// While a page scrolls, when the read of what it revealed must go out at
/// the latest so that its check still lands before the frame that first
/// showed it (`oldest_shown`, engine clock) reaches viewers: one delay after
/// it showed, minus a padded round trip, a frame and a margin, and never
/// more than [`MAX_COALESCE_MS`] after it showed. `None`: send now.
///
/// Waiting that long lets the reads of several frames become one: what a
/// scroll reveals stays on screen, and the covers found in a later frame
/// follow the content back to the earlier ones (temporal.rs).
pub fn coalesce_until(
    oldest_shown: u64,
    now: u64,
    delay_ms: u32,
    round_trip_ms: u64,
    frame_ms: f32,
) -> Option<u64> {
    let pad = (round_trip_ms / 2).max(COALESCE_PAD_MS);
    let spare = u64::from(delay_ms)
        .checked_sub(round_trip_ms + pad + frame_ms.max(0.0).ceil() as u64 + COALESCE_MARGIN_MS)?
        .min(MAX_COALESCE_MS);
    let until = oldest_shown.saturating_add(spare);
    (until > now).then_some(until)
}

#[derive(Debug, Clone)]
pub struct AdaptiveDelay {
    /// (when it landed, how long it waited), oldest first.
    samples: VecDeque<(u64, f32)>,
    current: f32,
    /// Since when the target has been below `current`.
    lower_since: Option<u64>,
    updated_at: Option<u64>,
}

/// The limits the delay moves between.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelayLimits {
    /// The user's shortest delay (`stream.holdbackMs`).
    pub min_ms: u32,
    /// The longest (`stream.maxDelayMs`); equal to `min_ms` when the
    /// delay is fixed.
    pub max_ms: u32,
}

impl DelayLimits {
    pub fn fixed(ms: u32) -> Self {
        Self {
            min_ms: ms,
            max_ms: ms,
        }
    }

    pub fn adaptive(self) -> bool {
        self.max_ms > self.min_ms
    }
}

impl AdaptiveDelay {
    pub fn new(start_ms: u32) -> Self {
        Self {
            samples: VecDeque::new(),
            current: start_ms as f32,
            lower_since: None,
            updated_at: None,
        }
    }

    /// A check landed at `now` for content that showed at `since` (capture
    /// time of the first frame it was in).
    pub fn waited(&mut self, now: u64, since: u64) {
        let ms = now.saturating_sub(since) as f32;
        self.samples.push_back((now, ms));
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
    }

    /// Forget every wait (a new source: its first read isn't a check of a
    /// change).
    pub fn forget(&mut self) {
        self.samples.clear();
        self.lower_since = None;
    }

    /// The delay the measured waits call for, before the limits.
    pub fn target(&self, now: u64) -> Option<f32> {
        let mut recent: Vec<f32> = self
            .samples
            .iter()
            .filter(|(at, _)| now.saturating_sub(*at) <= WINDOW_MS)
            .map(|(_, ms)| *ms)
            .collect();
        if recent.is_empty() {
            return None;
        }
        recent.sort_by(f32::total_cmp);
        let n = recent.len();
        let idx = ((n as f32 * PERCENTILE).ceil() as usize).clamp(1, n) - 1;
        let p = recent[idx];
        if n < MIN_SAMPLES {
            // A single slow read says little about the next one, but two in a
            // row that took long are enough to start rising.
            let second = recent[n.saturating_sub(2)];
            return Some(second + MARGIN_MS);
        }
        Some(p + MARGIN_MS)
    }

    /// Move the delay towards what the waits call for, within `limits` and
    /// never past `cap_ms` (what the frame ring can hold). Returns the delay
    /// to use now, in whole ms.
    pub fn update(&mut self, now: u64, limits: DelayLimits, cap_ms: Option<u32>) -> u32 {
        let min = limits.min_ms as f32;
        let mut max = (limits.max_ms.max(limits.min_ms)) as f32;
        if let Some(cap) = cap_ms {
            max = max.min((cap as f32).max(min));
        }
        if !limits.adaptive() {
            self.current = min;
            self.updated_at = Some(now);
            self.lower_since = None;
            return limits.min_ms;
        }
        let dt = self
            .updated_at
            .map_or(0.0, |t| now.saturating_sub(t) as f32 / 1000.0)
            .min(0.1);
        self.updated_at = Some(now);
        let target = self
            .target(now)
            .map_or(self.current, |t| t.clamp(min, max))
            .clamp(min, max);
        if target > self.current {
            self.lower_since = None;
            self.current = (self.current + RISE_PER_S * dt).min(target);
        } else if target < self.current {
            let since = *self.lower_since.get_or_insert(now);
            if now.saturating_sub(since) >= FALL_AFTER_MS {
                self.current = (self.current - FALL_PER_S * dt).max(target);
            }
        } else {
            self.lower_since = None;
        }
        self.current = self.current.clamp(min, max);
        self.current.round() as u32
    }

    /// The delay in use, in whole ms.
    pub fn current_ms(&self) -> u32 {
        self.current.round() as u32
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn reads_wait_only_while_the_check_still_lands_in_time() {
        // 100 ms delay, 20 ms round trip (padded to 30), 17 ms frame, 15 ms
        // margin: 38 ms to spare.
        assert_eq!(coalesce_until(1_000, 1_000, 100, 20, 16.7), Some(1_038));
        assert_eq!(coalesce_until(1_000, 1_037, 100, 20, 16.7), Some(1_038));
        assert_eq!(coalesce_until(1_000, 1_038, 100, 20, 16.7), None);
        // A slow round trip leaves nothing to spare.
        assert_eq!(coalesce_until(1_000, 1_000, 100, 60, 16.7), None);
        // A short delay too.
        assert_eq!(coalesce_until(1_000, 1_000, 50, 20, 16.7), None);
        // A long delay is still capped.
        assert_eq!(coalesce_until(1_000, 1_000, 1_000, 20, 16.7), Some(1_100));
        // The change showed long ago: send now.
        assert_eq!(coalesce_until(1_000, 5_000, 400, 20, 16.7), None);
    }
    use super::*;

    const LIMITS: DelayLimits = DelayLimits {
        min_ms: 100,
        max_ms: 400,
    };

    /// Run the delay for `ms` at one update per 16 ms.
    fn run(d: &mut AdaptiveDelay, from: u64, ms: u64) -> u32 {
        run_with(d, from, ms, None)
    }

    /// The same, with a check that waited `wait` ms landing every 96 ms.
    fn run_with(d: &mut AdaptiveDelay, from: u64, ms: u64, wait: Option<u64>) -> u32 {
        let mut last = d.current_ms();
        let mut t = from;
        while t <= from + ms {
            if let Some(w) = wait
                && (t - from).is_multiple_of(96)
            {
                d.waited(t, t.saturating_sub(w));
            }
            last = d.update(t, LIMITS, None);
            t += 16;
        }
        last
    }

    #[test]
    fn fixed_limits_keep_the_delay_where_it_is() {
        let mut d = AdaptiveDelay::new(100);
        for t in 0..10 {
            d.waited(t * 100, t * 100 - 300.min(t * 100));
        }
        assert_eq!(d.update(2_000, DelayLimits::fixed(150), None), 150);
        assert_eq!(d.update(5_000, DelayLimits::fixed(150), None), 150);
    }

    #[test]
    fn slow_checks_raise_the_delay_smoothly() {
        let mut d = AdaptiveDelay::new(100);
        // Checks that take as long as the delay: nothing to change.
        assert_eq!(run_with(&mut d, 0, 1_000, Some(80)), 100);
        // They start taking 250 ms.
        for i in 0..10 {
            d.waited(1_020 + i * 2, 1_020 + i * 2 - 250);
        }
        // 144 ms after the last update (992) it can't have risen more than
        // 250 ms/s allows.
        let after = run(&mut d, 1_040, 100);
        assert!(after <= 136, "{after}");
        assert!(after > 100, "{after}");
        // Given time, it reaches the measured wait plus the margin.
        let settled = run_with(&mut d, 1_156, 2_000, Some(250));
        assert_eq!(settled, (250.0 + MARGIN_MS).round() as u32);
    }

    #[test]
    fn it_never_leaves_the_limits() {
        let mut d = AdaptiveDelay::new(100);
        for i in 0..20 {
            d.waited(i * 10, 0);
        }
        d.waited(500, 0);
        for i in 0..5 {
            d.waited(600 + i, 600 + i - 2_000.min(600 + i));
        }
        assert_eq!(run(&mut d, 600, 5_000), 400);
        // Fast checks never push it under the shortest delay.
        let mut f = AdaptiveDelay::new(100);
        for i in 0..20 {
            f.waited(1_000 + i * 50, 1_000 + i * 50 - 5);
        }
        assert_eq!(run(&mut f, 1_000, 5_000), 100);
    }

    #[test]
    fn the_ring_caps_the_delay() {
        let mut d = AdaptiveDelay::new(100);
        for i in 0..10 {
            d.waited(1_000 + i, 1_000 + i - 350);
        }
        let mut last = 0;
        for t in (1_000..4_000).step_by(16) {
            last = d.update(t, LIMITS, Some(180));
        }
        assert_eq!(last, 180);
    }

    #[test]
    fn it_falls_only_after_checks_stayed_fast() {
        let mut d = AdaptiveDelay::new(100);
        for i in 0..10 {
            d.waited(1_000 + i, 1_000 + i - 300);
        }
        let high = run(&mut d, 1_000, 3_000);
        assert!(high >= 300, "{high}");
        // Checks get fast again. The slow ones are still in the window, so
        // it stays up a while.
        let still = run_with(&mut d, 4_016, 6_000, Some(20));
        assert!(still >= 300, "{still}");
        // Once they're out of the window, it holds for three seconds...
        let later = run_with(&mut d, 10_032, 3_000, Some(20));
        assert!(later >= 300, "{later}: not before {FALL_AFTER_MS} ms");
        // ...then falls, slowly, to the shortest delay.
        let falling = run_with(&mut d, 13_048, 2_000, Some(20));
        assert!((200..300).contains(&falling), "{falling}");
        let low = run_with(&mut d, 15_064, 3_000, Some(20));
        assert_eq!(low, 100);
    }

    #[test]
    fn one_slow_read_alone_does_not_raise_it() {
        let mut d = AdaptiveDelay::new(100);
        d.waited(1_000, 400);
        // One wait of 600 ms: target is that sample (n < MIN_SAMPLES uses
        // the second-slowest, which is the same single sample).
        // Many fast checks around it keep the 90th percentile low.
        for i in 0..30 {
            d.waited(1_000 + i * 30, 1_000 + i * 30 - 30);
        }
        let t = d.target(2_000).unwrap();
        assert!(t < 100.0, "{t}");
        assert_eq!(run(&mut d, 1_000, 3_000), 100);
    }

    #[test]
    fn forgetting_drops_the_waits() {
        let mut d = AdaptiveDelay::new(100);
        d.waited(1_000, 0);
        d.forget();
        assert!(d.target(1_000).is_none());
    }

    #[test]
    fn with_no_checks_the_delay_holds() {
        let mut d = AdaptiveDelay::new(100);
        for i in 0..10 {
            d.waited(1_000 + i, 1_000 + i - 300);
        }
        let up = run(&mut d, 1_000, 3_000);
        // Nothing changes on screen for a minute: no new waits, and the old
        // ones leave the window. The delay stays ready for the next burst.
        let later = run(&mut d, 20_000, 1_000);
        assert_eq!(later, up);
    }
}
