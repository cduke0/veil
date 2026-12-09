//! Time source for the engine. Production code uses `veil_core::clock`, the
//! one monotonic clock shared by capture, sensing and the engine (heartbeats
//! and frame timestamps are comparable). Tests use [`ManualClock`].

use std::sync::atomic::{AtomicU64, Ordering};

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
    /// Wall-clock time, Unix milliseconds: for dates people read (when a
    /// stream report started), and to age a browser report by its page's
    /// `Date.now()` (the only clock both sides share). It can jump when the
    /// system time is set, so it never paces or orders anything: a report
    /// whose age comes out odd is simply not trusted.
    fn unix_ms(&self) -> u64;
}

/// Where [`ManualClock`]'s wall clock starts: 2025-12-06 05:46:40 UTC.
pub const MANUAL_UNIX_BASE_MS: u64 = 1_765_000_000_000;

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        veil_core::clock::now_ms()
    }

    fn unix_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// A clock that only moves when told to.
#[derive(Debug, Default)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new(start_ms: u64) -> Self {
        Self(AtomicU64::new(start_ms))
    }

    pub fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    pub fn advance(&self, ms: u64) -> u64 {
        self.0.fetch_add(ms, Ordering::SeqCst) + ms
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    /// Moves with the engine clock, from [`MANUAL_UNIX_BASE_MS`].
    fn unix_ms(&self) -> u64 {
        MANUAL_UNIX_BASE_MS + self.now_ms()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_moves_only_when_told() {
        let c = ManualClock::new(10);
        assert_eq!(c.now_ms(), 10);
        assert_eq!(c.advance(5), 15);
        c.set(100);
        assert_eq!(c.now_ms(), 100);
        assert_eq!(c.unix_ms(), MANUAL_UNIX_BASE_MS + 100);
    }

    #[test]
    fn system_clock_is_monotonic() {
        let a = SystemClock.now_ms();
        let b = SystemClock.now_ms();
        assert!(b >= a);
        assert!(SystemClock.unix_ms() > MANUAL_UNIX_BASE_MS);
    }
}
