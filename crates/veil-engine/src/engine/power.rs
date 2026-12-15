//! Turning Veil off (`engine.shutdown`): the clean way out for a user who
//! wants nothing of Veil running, for a game with anti-cheat or just to free
//! the PC.
//!
//! The engine writes `off.json` first, so neither the Discord mod nor the
//! app starts it again when its pipe closes, ends any session the fail-closed
//! way (the output window goes black, then is destroyed with the preview and
//! overlays), replies, and asks the process to exit. While `off.json` exists
//! a started engine exits at once ([`is_turned_off`]); opening the Veil app
//! removes it.

use std::sync::Arc;
use std::time::Duration;

use veil_protocol::paths::OffMarker;
use veil_protocol::{ClientKind, ErrorCode};

use super::{ApiError, ApiResult, ClientCtx, Engine};
use crate::config_store::write_atomic;
use crate::paths::EnginePaths;

/// Asks the process to exit cleanly (main.rs: the same path as the named
/// shutdown event).
pub type ExitHook = Arc<dyn Fn() + Send + Sync>;

/// How long the exit waits after `engine.shutdown` so its reply reaches the
/// client before the pipe closes.
pub const EXIT_DELAY_MS: u64 = 150;

/// Has the user turned Veil off? Then the engine doesn't start.
pub fn is_turned_off(paths: &EnginePaths) -> bool {
    paths.off_marker.exists()
}

impl Engine {
    /// How `engine.shutdown` ends the process (main.rs sets it). Without one
    /// (tests) the engine shuts down but the process stays.
    pub fn set_exit_hook(&self, hook: ExitHook) {
        *self.exit_hook.lock() = Some(hook);
    }

    /// `engine.shutdown`: only the Veil app, the CLI and tests turn Veil
    /// off. The Discord mod's renderer shares its page with Discord's own
    /// code and other mods.
    pub(super) fn engine_shutdown(&self, ctx: &ClientCtx) -> ApiResult {
        match ctx.kind {
            Some(ClientKind::App | ClientKind::Cli | ClientKind::Test) => {}
            _ => {
                return Err(ApiError::new(
                    ErrorCode::Unsupported,
                    "Veil is turned off from the Veil app",
                ));
            }
        }
        // The marker before anything stops: a client that sees the pipe
        // close must find it, or it would start the engine again.
        let marker = OffMarker {
            since: crate::lock::wall_ms(),
        };
        let bytes = serde_json::to_vec(&marker).map_err(|e| ApiError::internal(e.to_string()))?;
        if let Err(e) = write_atomic(&self.opts.paths.off_marker, &bytes) {
            tracing::warn!(kind = ?e.kind(), "couldn't save that Veil is off");
            return Err(ApiError::internal(
                "couldn't save that Veil is off, so it stays on",
            ));
        }
        tracing::info!("turning Veil off");
        self.shutdown();
        self.request_exit();
        Ok(serde_json::json!({}))
    }

    /// Ask the process to exit a moment from now (after the reply is out).
    fn request_exit(&self) {
        let Some(exit) = self.exit_hook.lock().clone() else {
            tracing::info!("no exit hook: the engine stays up, shut down");
            return;
        };
        let delayed = exit.clone();
        let spawned = std::thread::Builder::new()
            .name("veil-exit".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(EXIT_DELAY_MS));
                delayed();
            });
        if spawned.is_err() {
            exit();
        }
    }
}
