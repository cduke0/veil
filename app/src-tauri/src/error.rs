//! The error shape every Tauri command rejects with: `{code, message}`.
//! Codes mirror the engine's `ErrorCode` where they overlap; app-only codes
//! (integrations) are listed in docs/app.md. Messages are plain English and
//! never contain screen text, titles or config entries.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
pub struct CallError {
    pub code: String,
    pub message: String,
}

impl CallError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn not_connected() -> Self {
        Self::new("not_ready", "The Veil engine isn't connected yet.")
    }

    pub fn lost_connection() -> Self {
        Self::new("not_ready", "Lost connection to the Veil engine.")
    }

    pub fn timeout() -> Self {
        Self::new("internal", "The Veil engine didn't answer in time.")
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("bad_request", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new("internal", message)
    }
}
