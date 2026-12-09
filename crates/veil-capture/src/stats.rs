//! Rolling output statistics (pure).

use std::collections::VecDeque;

use crate::{PipelineStats, TimePercentiles, WorkCounters};

/// How many recent timings the percentiles are taken over.
const TIMING_SAMPLES: usize = 128;

/// Recent timings in a fixed ring (no allocation per frame).
#[derive(Debug, Clone)]
struct Timings {
    us: [u32; TIMING_SAMPLES],
    len: usize,
    next: usize,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            us: [0; TIMING_SAMPLES],
            len: 0,
            next: 0,
        }
    }
}

impl Timings {
    fn push(&mut self, us: u64) {
        self.us[self.next] = us.min(u64::from(u32::MAX)) as u32;
        self.next = (self.next + 1) % TIMING_SAMPLES;
        self.len = (self.len + 1).min(TIMING_SAMPLES);
    }

    fn percentiles(&self) -> TimePercentiles {
        if self.len == 0 {
            return TimePercentiles::default();
        }
        let mut sorted = self.us;
        let sorted = &mut sorted[..self.len];
        sorted.sort_unstable();
        // Nearest rank.
        let at = |q: usize| sorted[(self.len * q).div_ceil(100).saturating_sub(1)];
        TimePercentiles {
            p50_us: at(50),
            p95_us: at(95),
        }
    }
}

/// Presented-frame rate over the last second plus smoothed capture-to-present
/// latency, recent capture and compose timings, and how long the output
/// showed a "checking" cover.
#[derive(Debug, Clone, Default)]
pub struct StatsTracker {
    presents: VecDeque<u64>,
    latency_ms: Option<f32>,
    dropped: u64,
    last_present_ms: u64,
    capture: Timings,
    compose: Timings,
    /// Since when the frame on the output has had a "checking" cover.
    checking_since: Option<u64>,
    checking_ms: u64,
    /// Work counters, bumped directly by the compose thread.
    pub work: WorkCounters,
    /// The stream delay in use, set by the compose thread.
    pub delay_ms: u32,
}

const WINDOW_MS: u64 = 1000;
const LATENCY_SMOOTHING: f32 = 0.1;

impl StatsTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A captured frame was presented at `now_ms`.
    pub fn frame_presented(&mut self, now_ms: u64, captured_ms: u64) {
        self.presents.push_back(now_ms);
        self.trim(now_ms);
        let lat = now_ms.saturating_sub(captured_ms) as f32;
        self.latency_ms = Some(match self.latency_ms {
            Some(prev) => prev + (lat - prev) * LATENCY_SMOOTHING,
            None => lat,
        });
        self.last_present_ms = now_ms;
    }

    /// A card (standby, pause, panic, black) was presented.
    pub fn card_presented(&mut self, now_ms: u64) {
        self.last_present_ms = now_ms;
        self.shown(now_ms, false);
    }

    /// What the output shows from `now_ms` on has a "checking" cover or not.
    pub fn shown(&mut self, now_ms: u64, checking: bool) {
        match (self.checking_since, checking) {
            (None, true) => self.checking_since = Some(now_ms),
            (Some(since), false) => {
                self.checking_ms = self
                    .checking_ms
                    .saturating_add(now_ms.saturating_sub(since));
                self.checking_since = None;
            }
            _ => {}
        }
    }

    /// Taking a captured frame in took this long.
    pub fn capture_time(&mut self, us: u64) {
        self.capture.push(us);
    }

    /// Composing and presenting a frame took this long.
    pub fn compose_time(&mut self, us: u64) {
        self.compose.push(us);
    }

    pub fn dropped(&mut self, n: u64) {
        self.dropped += n;
    }

    fn trim(&mut self, now_ms: u64) {
        while self
            .presents
            .front()
            .is_some_and(|&t| now_ms.saturating_sub(t) >= WINDOW_MS)
        {
            self.presents.pop_front();
        }
    }

    pub fn snapshot(&mut self, now_ms: u64) -> PipelineStats {
        self.trim(now_ms);
        let fps = match (self.presents.front(), self.presents.back()) {
            (Some(&first), Some(&last)) if self.presents.len() >= 2 && last > first => {
                (self.presents.len() - 1) as f32 * 1000.0 / (last - first) as f32
            }
            _ => self.presents.len() as f32,
        };
        PipelineStats {
            fps,
            latency_ms: self.latency_ms.unwrap_or(0.0),
            dropped_frames: self.dropped,
            last_present_ms: self.last_present_ms,
            work: self.work,
            capture_us: self.capture.percentiles(),
            compose_us: self.compose.percentiles(),
            checking_ms: self.checking_ms.saturating_add(
                self.checking_since
                    .map_or(0, |since| now_ms.saturating_sub(since)),
            ),
            delay_ms: self.delay_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_and_latency() {
        let mut s = StatsTracker::new();
        for i in 0..60u64 {
            let t = 1000 + i * 1000 / 60;
            s.frame_presented(t, t - 100);
        }
        let st = s.snapshot(1000 + 59 * 1000 / 60);
        assert!((st.fps - 60.0).abs() < 1.5, "{}", st.fps);
        assert!((st.latency_ms - 100.0).abs() < 0.01);
        s.dropped(3);
        assert_eq!(s.snapshot(2000).dropped_frames, 3);
        // Long idle: fps decays to 0.
        assert_eq!(s.snapshot(10_000).fps, 0.0);
    }

    #[test]
    fn timing_percentiles_over_recent_frames() {
        let mut s = StatsTracker::new();
        assert_eq!(s.snapshot(0).compose_us, TimePercentiles::default());
        for us in 1..=100u64 {
            s.compose_time(us * 10);
            s.capture_time(500);
        }
        let st = s.snapshot(0);
        assert_eq!(st.compose_us.p50_us, 500);
        assert_eq!(st.compose_us.p95_us, 950);
        assert_eq!(
            st.capture_us,
            TimePercentiles {
                p50_us: 500,
                p95_us: 500
            }
        );
        // Only the last frames count: older ones roll out.
        for _ in 0..TIMING_SAMPLES {
            s.compose_time(2_000);
        }
        assert_eq!(s.snapshot(0).compose_us.p50_us, 2_000);
        assert_eq!(s.snapshot(0).compose_us.p95_us, 2_000);
    }

    #[test]
    fn checking_time_adds_up_while_a_checking_cover_shows() {
        let mut s = StatsTracker::new();
        s.shown(1_000, true);
        s.shown(1_100, true); // still showing
        assert_eq!(
            s.snapshot(1_200).checking_ms,
            200,
            "counts the open stretch"
        );
        s.shown(1_500, false);
        assert_eq!(s.snapshot(2_000).checking_ms, 500);
        s.shown(3_000, true);
        s.card_presented(3_250); // panic or pause: no cover on the output
        assert_eq!(s.snapshot(9_000).checking_ms, 750);
    }
}
