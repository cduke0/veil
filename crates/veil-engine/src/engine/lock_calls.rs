//! The PIN lock's methods (`lock.*`) and settings files (`config.export`,
//! `config.importPreview`, `config.import`). See `crate::lock` and
//! `crate::settings_file`; docs/engine.md#pin-lock.
//!
//! PINs are hashed with only `lock_turn` held, never the state lock, and
//! never appear in a log, an error or a result.

use veil_protocol::{
    ClientKind, ErrorCode, Event, LockAttempt, LockEvent, PinClear, PinSet, PinUnlock, SettingsText,
};

use super::{ApiError, ApiResult, ClientCtx, Engine};
use crate::lock::{self, KdfCost, NewPin, Refused, Verifier};
use crate::settings_file;

/// What a lock file that can't be read means, and the way out.
const DAMAGED: &str = "Veil's lock file is damaged, so Veil stays locked. To reset the PIN, delete lock.json in %LOCALAPPDATA%\\Veil.";
const BAD_PIN: &str = "A PIN is 4 to 12 digits.";

fn json<T: serde::Serialize>(value: T) -> ApiResult {
    serde_json::to_value(value).map_err(|_| ApiError::internal("couldn't encode the result"))
}

/// How a try that couldn't be made is answered.
fn refused(r: Refused) -> ApiResult {
    match r {
        Refused::Wait(ms) => json(LockAttempt {
            ok: false,
            retry_ms: Some(ms),
        }),
        Refused::NoPin => Err(ApiError::bad_request("No PIN is set.")),
        Refused::Damaged => Err(ApiError::new(ErrorCode::Unsupported, DAMAGED)),
    }
}

impl Engine {
    /// Guarded calls go through only for an unlocked connection, which then
    /// stays unlocked a while longer.
    pub(super) fn require_unlocked(&self, ctx: &ClientCtx) -> Result<(), ApiError> {
        let now = self.clock.now_ms();
        let mut lock = self.pin_lock.lock();
        if lock.allows(ctx.conn, now) {
            lock.touch(ctx.conn, now);
            Ok(())
        } else {
            Err(ApiError::locked())
        }
    }

    fn lock_event(&self) {
        let set = self.pin_lock.lock().is_set();
        self.hub.broadcast(&Event::Lock(LockEvent { set }));
    }

    pub(super) fn lock_status(&self, ctx: &ClientCtx) -> ApiResult {
        let info = self.pin_lock.lock().info(ctx.conn, self.clock.now_ms());
        json(info)
    }

    /// Check a PIN against the stored hash, counting wrong ones. The caller
    /// holds `lock_turn`. `Err` when no try could be made.
    fn check_pin(&self, pin: &str) -> Result<LockAttempt, Refused> {
        let verifier: Verifier = self.pin_lock.lock().verifier(self.clock.now_ms())?;
        // Slow on purpose; no state lock held.
        let ok = lock::valid_pin(pin) && verifier.matches(pin);
        let retry_ms = self
            .pin_lock
            .lock()
            .record(ok, self.clock.now_ms(), lock::wall_ms());
        Ok(LockAttempt { ok, retry_ms })
    }

    pub(super) fn lock_unlock(&self, ctx: &ClientCtx, p: &PinUnlock) -> ApiResult {
        if !lock::valid_pin(&p.pin) {
            return Err(ApiError::bad_request(BAD_PIN));
        }
        let _turn = self.lock_turn.lock();
        let attempt = match self.check_pin(&p.pin) {
            Ok(a) => a,
            Err(r) => return refused(r),
        };
        if !attempt.ok {
            return json(attempt);
        }
        let discord: Vec<u64> = if p.discord {
            self.inner
                .lock()
                .clients
                .values()
                .filter(|c| c.kind == Some(ClientKind::DiscordMod))
                .map(|c| c.conn)
                .collect()
        } else {
            Vec::new()
        };
        {
            let now = self.clock.now_ms();
            let mut lock = self.pin_lock.lock();
            lock.unlock(ctx.conn, now);
            for conn in &discord {
                lock.unlock(*conn, now);
            }
        }
        tracing::info!(conn = ctx.conn, discord = discord.len(), "unlocked");
        if !discord.is_empty() {
            self.lock_event();
        }
        json(attempt)
    }

    /// Lock every connection now, and hide again anything Discord shows on
    /// stream (showing it needed the PIN).
    pub(super) fn lock_lock(&self) -> ApiResult {
        let set = {
            let mut lock = self.pin_lock.lock();
            lock.lock_all();
            lock.is_set()
        };
        if set {
            tracing::info!("locked");
            let shown = self
                .inner
                .lock()
                .discord
                .values()
                .any(|d| d.gate.is_some_and(|g| g.shown));
            if shown {
                self.discord_hide_shown()?;
            }
            self.lock_event();
        }
        Ok(serde_json::json!({}))
    }

    /// Set a PIN, or change it (with the current one).
    pub(super) fn lock_set(&self, ctx: &ClientCtx, p: &PinSet) -> ApiResult {
        if !lock::valid_pin(&p.pin) {
            return Err(ApiError::bad_request(BAD_PIN));
        }
        let _turn = self.lock_turn.lock();
        let (set, damaged) = {
            let lock = self.pin_lock.lock();
            (lock.is_set(), lock.damaged())
        };
        if damaged {
            return Err(ApiError::new(ErrorCode::Unsupported, DAMAGED));
        }
        if set {
            let Some(old) = p.old_pin.as_deref() else {
                return Err(ApiError::bad_request(
                    "Enter your current PIN to change it.",
                ));
            };
            match self.check_pin(old) {
                Ok(a) if a.ok => {}
                Ok(a) => return json(a),
                Err(r) => return refused(r),
            }
        }
        // Slow on purpose; no state lock held.
        let new = NewPin::hash(&p.pin, KdfCost::DEFAULT)
            .ok_or_else(|| ApiError::internal("couldn't secure the PIN"))?;
        self.pin_lock
            .lock()
            .set(new, ctx.conn, self.clock.now_ms())
            .map_err(|e| {
                tracing::warn!(kind = ?e.kind(), "couldn't save the PIN lock");
                ApiError::internal(format!("couldn't save the PIN ({:?})", e.kind()))
            })?;
        tracing::info!(changed = set, "PIN set");
        self.lock_event();
        json(LockAttempt {
            ok: true,
            retry_ms: None,
        })
    }

    /// Remove the PIN (with it).
    pub(super) fn lock_clear(&self, p: &PinClear) -> ApiResult {
        if !lock::valid_pin(&p.pin) {
            return Err(ApiError::bad_request(BAD_PIN));
        }
        let _turn = self.lock_turn.lock();
        let attempt = match self.check_pin(&p.pin) {
            Ok(a) => a,
            Err(r) => return refused(r),
        };
        if !attempt.ok {
            return json(attempt);
        }
        self.pin_lock.lock().clear().map_err(|e| {
            tracing::warn!(kind = ?e.kind(), "couldn't remove the PIN lock");
            ApiError::internal(format!("couldn't remove the PIN ({:?})", e.kind()))
        })?;
        tracing::info!("PIN removed");
        self.lock_event();
        json(attempt)
    }

    // -- settings files ---------------------------------------------------------

    pub(super) fn config_export(&self) -> ApiResult {
        let config = self.current_config();
        let text = settings_file::export(&config)
            .map_err(|_| ApiError::internal("couldn't write the settings file"))?;
        tracing::info!("settings exported");
        json(SettingsText { text })
    }

    pub(super) fn config_import_preview(&self, text: &str) -> ApiResult {
        let current = self.current_config();
        let imported = settings_file::import(text, &current)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        json(settings_file::preview(&current, &imported))
    }

    pub(super) fn config_import(&self, text: &str) -> ApiResult {
        let current = self.current_config();
        let imported = settings_file::import(text, &current)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let changes = settings_file::preview(&current, &imported).changes.len();
        let mut inner = self.inner.lock();
        let saved = inner
            .store
            .save(imported.config)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        tracing::info!(
            changes,
            skipped = imported.skipped.len(),
            format = imported.format_version,
            "settings imported"
        );
        self.apply_config(&mut inner);
        self.publish_health_if_changed(&mut inner);
        json(saved)
    }
}
