//! One monotonic clock for the whole engine process, in milliseconds since the
//! first call. Capture timestamps, window first-seen times, heartbeats and the
//! watchdog all use it so they can be compared directly.

#[cfg(not(target_arch = "wasm32"))]
pub fn now_ms() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}
