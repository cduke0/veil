//! veil-engine: the per-user process that protects streams.
//!
//! The binary (`main.rs`) is a thin shell around this library so every piece
//! can be tested without a desktop session:
//!
//! - [`engine`]: the [`Engine`](engine::Engine): session state machine,
//!   IPC method handlers, orchestration of capture + sensing + policy,
//!   watchdog and status.
//! - [`ipc`]: newline-delimited JSON framing, per-connection auth and the
//!   Windows named-pipe server.
//! - [`components`]: small traits (`FramePipeline`, `Sensor`, `PolicyEngine`)
//!   with adapters for veil-capture / veil-sense / veil-core, so the engine
//!   runs against fakes in tests and keeps running when a real component fails.
//! - [`config_store`], [`hotkeys`], [`watchdog`], [`repair`], [`health`],
//!   [`platform`], [`scene`], [`session`], [`heads_up`], [`not_sure`],
//!   [`safe_start`], [`vault`], [`report`], [`perf`], [`lock`] (the PIN
//!   lock), [`settings_file`] (export and import): the parts the engine is
//!   made of.
//!
//! See docs/engine.md for threads, states and how to run and debug it.

pub mod clock;
pub mod components;
pub mod config_store;
pub mod engine;
pub mod events;
pub mod heads_up;
pub mod health;
pub mod hotkeys;
pub mod ipc;
pub mod lock;
pub mod logging;
pub mod not_sure;
pub mod paths;
pub mod pause_picture;
pub mod perf;
pub mod platform;
pub mod repair;
pub mod report;
pub mod safe_start;
pub mod scene;
pub mod session;
pub mod settings_file;
pub mod vault;
pub mod watchdog;
#[cfg(windows)]
pub mod winmsg;
#[cfg(windows)]
pub mod winutil;

#[cfg(test)]
mod testutil;

/// Small, fast, stable hash (FNV-1a 64). Used for change detection and kernel
/// object names, never for anything security-relevant.
pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Random lowercase hex string with `bytes` bytes of entropy (OS-seeded CSPRNG).
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::fill(&mut buf[..]);
    let mut out = String::with_capacity(bytes * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn random_hex_shape() {
        let a = random_hex(16);
        let b = random_hex(16);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
