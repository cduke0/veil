//! The engine watchdog: fail closed when sensing or the pipeline stops making
//! progress while a session runs.
//!
//! - **Sensing stall** (no `Sense::heartbeat_ms` progress for longer than the
//!   strictness limit: Relaxed 2 s, Balanced 1 s, Paranoid 300 ms): the engine
//!   submits snapshots whose pending area is the whole scope, so everything
//!   that changes stays covered until sensing catches up. Released as soon as
//!   the heartbeat is fresh again.
//! - **Pipeline stall** (no `Pipeline::heartbeat_ms` progress for 1.5 s): the
//!   engine engages panic (black when `stream.failClosed`, else freeze). The
//!   pipeline's own watchdog paints black independently of this.
//!
//! Heartbeats are compared against the time the watchdog was armed, so a
//! session gets a full limit's grace to produce its first heartbeat.

use veil_core::config::Strictness;

/// How long sensing may go without progress before the whole scope is pending.
pub fn sense_stall_limit_ms(strictness: Strictness) -> u64 {
    match strictness {
        Strictness::Relaxed => 2000,
        Strictness::Balanced => 1000,
        Strictness::Paranoid => 300,
    }
}

/// How long the pipeline may go without a heartbeat before panic is forced.
pub const PIPELINE_STALL_MS: u64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEvent {
    SenseStalled,
    SenseRecovered,
    PipelineStalled,
    PipelineRecovered,
}

/// Heartbeats at one instant. `None` = the component isn't running at all.
#[derive(Debug, Clone, Copy)]
pub struct Beats {
    pub now: u64,
    pub sense: Option<u64>,
    pub pipeline: Option<u64>,
    pub strictness: Strictness,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Watchdog {
    armed_at: Option<u64>,
    sense_stalled: bool,
    pipeline_stalled: bool,
}

impl Watchdog {
    /// Start watching (session start).
    pub fn arm(&mut self, now: u64) {
        self.armed_at = Some(now);
    }

    /// Stop watching (session end); releases anything engaged.
    pub fn disarm(&mut self) -> Vec<WatchEvent> {
        let mut out = Vec::new();
        if self.sense_stalled {
            out.push(WatchEvent::SenseRecovered);
        }
        if self.pipeline_stalled {
            out.push(WatchEvent::PipelineRecovered);
        }
        *self = Self::default();
        out
    }

    pub fn armed(&self) -> bool {
        self.armed_at.is_some()
    }

    pub fn sense_stalled(&self) -> bool {
        self.sense_stalled
    }

    pub fn pipeline_stalled(&self) -> bool {
        self.pipeline_stalled
    }

    pub fn check(&mut self, b: Beats) -> Vec<WatchEvent> {
        let Some(armed_at) = self.armed_at else {
            return Vec::new();
        };
        let stale = |beat: Option<u64>, limit: u64| match beat {
            None => true,
            Some(t) => b.now.saturating_sub(t.max(armed_at)) > limit,
        };
        let sense_bad = stale(b.sense, sense_stall_limit_ms(b.strictness));
        let pipeline_bad = stale(b.pipeline, PIPELINE_STALL_MS);
        let mut out = Vec::new();
        if sense_bad != self.sense_stalled {
            self.sense_stalled = sense_bad;
            out.push(if sense_bad {
                WatchEvent::SenseStalled
            } else {
                WatchEvent::SenseRecovered
            });
        }
        if pipeline_bad != self.pipeline_stalled {
            self.pipeline_stalled = pipeline_bad;
            out.push(if pipeline_bad {
                WatchEvent::PipelineStalled
            } else {
                WatchEvent::PipelineRecovered
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beats(now: u64, sense: u64, pipeline: u64, s: Strictness) -> Beats {
        Beats {
            now,
            sense: Some(sense),
            pipeline: Some(pipeline),
            strictness: s,
        }
    }

    #[test]
    fn limits_follow_strictness() {
        assert_eq!(sense_stall_limit_ms(Strictness::Relaxed), 2000);
        assert_eq!(sense_stall_limit_ms(Strictness::Balanced), 1000);
        assert_eq!(sense_stall_limit_ms(Strictness::Paranoid), 300);
    }

    #[test]
    fn unarmed_watchdog_never_fires() {
        let mut w = Watchdog::default();
        assert!(
            w.check(beats(100_000, 0, 0, Strictness::Paranoid))
                .is_empty()
        );
    }

    #[test]
    fn grace_period_after_arming() {
        let mut w = Watchdog::default();
        w.arm(10_000);
        // Heartbeats are from long before the session: measured from arm time.
        assert!(
            w.check(beats(10_900, 0, 0, Strictness::Balanced))
                .is_empty()
        );
        assert_eq!(
            w.check(beats(11_001, 0, 11_000, Strictness::Balanced)),
            vec![WatchEvent::SenseStalled]
        );
    }

    #[test]
    fn sense_stall_engages_and_releases_per_strictness() {
        let mut w = Watchdog::default();
        w.arm(0);
        assert!(
            w.check(beats(1_000, 900, 1_000, Strictness::Paranoid))
                .is_empty()
        );
        assert_eq!(
            w.check(beats(1_301, 1_000, 1_300, Strictness::Paranoid)),
            vec![WatchEvent::SenseStalled]
        );
        assert!(w.sense_stalled());
        // Still stalled: no repeat events.
        assert!(
            w.check(beats(1_500, 1_000, 1_500, Strictness::Paranoid))
                .is_empty()
        );
        assert_eq!(
            w.check(beats(1_600, 1_590, 1_600, Strictness::Paranoid)),
            vec![WatchEvent::SenseRecovered]
        );
        // The same 700 ms gap is fine for Balanced and Relaxed.
        assert!(
            w.check(beats(2_300, 1_600, 2_300, Strictness::Balanced))
                .is_empty()
        );
        assert!(
            w.check(beats(3_500, 1_600, 3_500, Strictness::Relaxed))
                .is_empty()
        );
        assert_eq!(
            w.check(beats(3_700, 1_600, 3_700, Strictness::Relaxed)),
            vec![WatchEvent::SenseStalled]
        );
    }

    #[test]
    fn missing_sensor_is_a_stall() {
        let mut w = Watchdog::default();
        w.arm(0);
        let b = Beats {
            now: 1,
            sense: None,
            pipeline: Some(1),
            strictness: Strictness::Balanced,
        };
        assert_eq!(w.check(b), vec![WatchEvent::SenseStalled]);
    }

    #[test]
    fn pipeline_stall_and_disarm() {
        let mut w = Watchdog::default();
        w.arm(0);
        assert_eq!(
            w.check(beats(2_000, 2_000, 400, Strictness::Balanced)),
            vec![WatchEvent::PipelineStalled]
        );
        assert!(w.pipeline_stalled());
        assert_eq!(w.disarm(), vec![WatchEvent::PipelineRecovered]);
        assert!(!w.armed());
        assert!(!w.pipeline_stalled());
    }
}
