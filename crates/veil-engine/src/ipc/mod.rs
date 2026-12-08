//! The IPC server: newline-delimited JSON over a Windows named pipe.
//!
//! - [`framing`]: splitting a byte stream into lines, with the 1 MiB cap.
//! - [`conn`]: one connection's protocol logic (auth, requests vs
//!   notifications, error codes), independent of the transport.
//! - [`pipe`]: the named-pipe transport (Windows): security descriptor
//!   limited to the current user, remote clients rejected, overlapped I/O so
//!   each connection reads and writes concurrently.

pub mod conn;
#[cfg(all(test, windows))]
mod e2e_tests;
pub mod framing;
#[cfg(windows)]
pub mod pipe;

pub use conn::{Connection, Flow};
pub use framing::{FrameError, LineBuffer, MAX_LINE};

/// A fresh, unguessable pipe name: `\\.\pipe\veil-engine-<random>`.
pub fn random_pipe_name() -> String {
    format!(r"\\.\pipe\veil-engine-{}", crate::random_hex(16))
}

#[cfg(test)]
mod tests {
    #[test]
    fn pipe_names_are_random() {
        let a = super::random_pipe_name();
        assert!(a.starts_with(r"\\.\pipe\veil-engine-"));
        assert_ne!(a, super::random_pipe_name());
    }
}
