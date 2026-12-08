//! The pipeline's internal watchdog, as a pure state machine.
//!
//! The supervisor thread feeds it the compose loop's heartbeat. If the loop
//! stops beating for longer than [`STALL_BLACK_MS`] (or its thread died), the
//! output goes black (fail closed) and a `FailSafe { engaged: true }` event is
//! emitted. When the loop beats again *and* has presented a fresh frame, the
//! black is lifted and `FailSafe { engaged: false }` follows.

/// Heartbeat silence after which the output goes black.
pub const STALL_BLACK_MS: u64 = 1000;

/// The compose loop wakes at least this often, even with nothing to do.
pub const IDLE_TICK_MS: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Stalled,
    Crashed,
}

impl Why {
    pub fn reason(self) -> &'static str {
        match self {
            Why::Stalled => "capture pipeline stalled",
            Why::Crashed => "capture pipeline stopped unexpectedly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Engage(Why),
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub now_ms: u64,
    pub heartbeat_ms: u64,
    /// Engine clock of the last present to the output window.
    pub last_present_ms: u64,
    /// The compose thread is running (not crashed, not being restarted).
    pub alive: bool,
    /// `PipelineOptions::fail_closed`. A crash always goes black; a stall only
    /// goes black when this is set (otherwise the last composited frame stays).
    pub fail_closed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StallDetector {
    engaged: Option<Why>,
    engaged_at_ms: u64,
    /// The stall was noticed but fail_closed was off: reported once, not blacked out.
    warned: bool,
}

impl StallDetector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn engaged(&self) -> Option<Why> {
        self.engaged
    }

    /// Feed one observation; returns a transition when the state changes.
    pub fn observe(&mut self, o: Observation) -> Option<Transition> {
        let silent = o.now_ms.saturating_sub(o.heartbeat_ms);
        match self.engaged {
            None => {
                if !o.alive {
                    self.engage(Why::Crashed, o.now_ms)
                } else if silent > STALL_BLACK_MS {
                    if o.fail_closed {
                        self.engage(Why::Stalled, o.now_ms)
                    } else {
                        self.warned = true;
                        None
                    }
                } else {
                    self.warned = false;
                    None
                }
            }
            Some(_) => {
                // Recovered: beating again and a frame (or card) has been
                // presented after the black went up.
                let fresh = silent <= STALL_BLACK_MS / 2;
                let presented = o.last_present_ms > self.engaged_at_ms;
                if o.alive && fresh && presented {
                    self.engaged = None;
                    Some(Transition::Release)
                } else {
                    None
                }
            }
        }
    }

    /// The stall noticed while `fail_closed` was off (so no black), if any.
    pub fn warned(&self) -> bool {
        self.warned
    }

    fn engage(&mut self, why: Why, now: u64) -> Option<Transition> {
        self.engaged = Some(why);
        self.engaged_at_ms = now;
        self.warned = false;
        Some(Transition::Engage(why))
    }
}

/// Exponential backoff for restarting a crashed compose thread.
pub fn restart_delay_ms(consecutive_failures: u32) -> u64 {
    let n = consecutive_failures.min(6);
    (250u64 << n).min(10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(now: u64, beat: u64, present: u64) -> Observation {
        Observation {
            now_ms: now,
            heartbeat_ms: beat,
            last_present_ms: present,
            alive: true,
            fail_closed: true,
        }
    }

    #[test]
    fn stall_engages_then_releases_after_fresh_present() {
        let mut w = StallDetector::new();
        assert_eq!(w.observe(obs(1000, 990, 980)), None);
        assert_eq!(w.observe(obs(1990, 990, 980)), None); // exactly at the threshold
        assert_eq!(
            w.observe(obs(1991, 990, 980)),
            Some(Transition::Engage(Why::Stalled))
        );
        // Still silent.
        assert_eq!(w.observe(obs(3000, 990, 980)), None);
        // Beating again but nothing presented yet: keep black.
        assert_eq!(w.observe(obs(3100, 3090, 980)), None);
        assert_eq!(w.observe(obs(3200, 3190, 3150)), Some(Transition::Release));
        assert_eq!(w.engaged(), None);
    }

    #[test]
    fn crash_engages_even_when_fail_open() {
        let mut w = StallDetector::new();
        let mut o = obs(100, 100, 100);
        o.alive = false;
        o.fail_closed = false;
        assert_eq!(w.observe(o), Some(Transition::Engage(Why::Crashed)));
        o.alive = true;
        o.now_ms = 200;
        o.heartbeat_ms = 190;
        o.last_present_ms = 195;
        assert_eq!(w.observe(o), Some(Transition::Release));
    }

    #[test]
    fn fail_open_stall_only_warns() {
        let mut w = StallDetector::new();
        let mut o = obs(5000, 100, 100);
        o.fail_closed = false;
        assert_eq!(w.observe(o), None);
        assert!(w.warned());
        assert_eq!(w.engaged(), None);
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(restart_delay_ms(0), 250);
        assert_eq!(restart_delay_ms(1), 500);
        assert_eq!(restart_delay_ms(20), 10_000);
    }
}
