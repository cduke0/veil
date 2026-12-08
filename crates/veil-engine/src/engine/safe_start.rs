//! The safe-start check (`safeStart.check`, `safeStart.hide`): right before
//! a stream starts, what private things are open, by kind; and "Hide it",
//! which minimizes the windows the check found.
//!
//! It's a warning, never the protection: whatever the user answers, the
//! session covers everything as usual. When the engine is idle, sensing
//! isn't looking at anything, so the check gives it the area about to be
//! shared for a moment (window list, page addresses, app text), waits up
//! to `safe_start_budget_ms` and puts sensing back to idle. While a
//! session or practice runs it answers at once from what sensing already
//! reported. The call blocks only its own connection, and never longer
//! than the budget.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use veil_capture::CaptureTarget;
use veil_core::safe_start::{self as check, CheckInput, Findings};
use veil_protocol::{SafeStartCheck, SafeStartHide, SafeStartHideResult};

use super::calls::json;
use super::{ApiError, ApiResult, Engine, Inner};
use crate::safe_start::{Refused, SafeStartRun, report};
use crate::session::Phase;

/// How often the wait looks at what sensing reported.
const POLL: Duration = Duration::from_millis(20);

impl Engine {
    pub(super) fn safe_start_check(&self, p: SafeStartCheck) -> ApiResult {
        let budget = Duration::from_millis(self.opts.safe_start_budget_ms);
        // One check at a time: they share sensing's scope.
        let Some(_one) = self.safe_start_io.try_lock_for(budget) else {
            return Err(ApiError::not_ready("another safe-start check is running"));
        };
        let started = Instant::now();
        let (scope, shared_window, looking, seq) = {
            let mut inner = self.inner.lock();
            let sense = self.ensure_sense(&mut inner)?;
            // A source the engine can't resolve (or none): every screen.
            let target = p
                .source_id
                .as_deref()
                .and_then(|id| self.resolve_target(id, p.display_bounds).ok());
            let scope = target
                .and_then(|t| self.target_rect(t))
                .unwrap_or_else(|| self.platform.virtual_desktop());
            let shared_window = match target {
                Some(CaptureTarget::Window { hwnd }) => Some(hwnd),
                _ => None,
            };
            let looking = inner.session.phase == Phase::Idle;
            if looking {
                // What idle sensing said last is out of date: look afresh.
                let frame = self.latest_frame(&inner);
                inner.scene.forget_sensing(frame);
                inner.safe_start_look = true;
                sense.set_scope(Some(scope), shared_window);
            }
            (scope, shared_window, looking, inner.windows_seq)
        };

        let mut complete = !looking;
        if looking {
            let settle = Duration::from_millis(self.opts.safe_start_settle_ms).min(budget);
            loop {
                let (fresh, urls, idle) = {
                    let inner = self.inner.lock();
                    (
                        inner.windows_seq != seq,
                        check::urls_known(
                            inner.store.config(),
                            scope,
                            shared_window,
                            inner.scene.windows(),
                        ),
                        inner.session.phase == Phase::Idle,
                    )
                };
                complete = fresh;
                let waited = started.elapsed();
                // A session that started meanwhile has sensing to itself.
                if !idle
                    || (fresh && urls && waited >= settle)
                    || waited >= budget
                    || self.is_shutting_down()
                {
                    break;
                }
                std::thread::sleep(POLL);
            }
        }

        let mut inner = self.inner.lock();
        let candidates = inner.scene.candidates();
        // A panic here must still put sensing back: report nothing found,
        // as an incomplete check (the client goes live, protected).
        let findings = catch_unwind(AssertUnwindSafe(|| {
            check::check(
                inner.store.config(),
                &CheckInput {
                    scope,
                    shared_window,
                    windows: inner.scene.windows(),
                    candidates: &candidates,
                },
            )
        }));
        let findings = match findings {
            Ok(f) => f,
            Err(_) => {
                tracing::error!("safe-start check panicked; reporting nothing");
                complete = false;
                Findings::default()
            }
        };
        if !looking && complete {
            complete = inner.scene.primed();
        }
        if looking {
            self.end_safe_start_look(&mut inner);
        }
        let mut run = SafeStartRun::new(self.clock.now_ms());
        let check_id = run.check_id().to_string();
        let own_pid = std::process::id();
        let result = report(&check_id, &findings, complete, |window| {
            // Only a window whose owner is known now can be checked again
            // before it's minimized; never one of Veil's own.
            let pid = self.platform.window_pid(window)?;
            (pid != own_pid).then(|| run.offer(window, pid))
        });
        inner.safe_start = Some(run);
        tracing::info!(
            windows = findings
                .windows
                .iter()
                .map(|w| w.windows.len())
                .sum::<usize>(),
            text = findings.text.len(),
            complete,
            waited_ms = started.elapsed().as_millis() as u64,
            "safe-start check"
        );
        json(result)
    }

    /// Sensing goes back to idle after a check's look, unless a session or
    /// practice took it over meanwhile. What it reported while looking is
    /// forgotten, so the next session starts as if from cold.
    fn end_safe_start_look(&self, inner: &mut Inner) {
        if !std::mem::take(&mut inner.safe_start_look) {
            return;
        }
        if inner.session.phase != Phase::Idle {
            return;
        }
        if let Some(s) = &inner.sense {
            s.set_scope(None, None);
        }
        let frame = self.latest_frame(inner);
        inner.scene.forget_sensing(frame);
    }

    /// "Hide it": minimize windows the latest check offered.
    pub(super) fn safe_start_hide(&self, p: SafeStartHide) -> ApiResult {
        let targets = {
            let mut inner = self.inner.lock();
            let now = self.clock.now_ms();
            let taken = match inner.safe_start.as_mut() {
                Some(run) => run.take(&p.check_id, p.ids.as_deref(), now),
                None => Err(Refused::UnknownCheck),
            };
            taken.map_err(|e| match e {
                Refused::UnknownCheck => {
                    ApiError::bad_request("that check is over; check again before hiding")
                }
                Refused::UnknownWindow => {
                    ApiError::bad_request("that check didn't find this window")
                }
            })?
        };
        // Win32 calls without the state lock. A window whose handle now
        // belongs to another process was closed (and the handle reused).
        let asked = targets.len();
        let hidden = targets
            .into_iter()
            .filter(|&(window, pid)| {
                self.platform.window_pid(window) == Some(pid)
                    && self.platform.minimize_window(window)
            })
            .count();
        tracing::info!(asked, hidden, "safe-start: windows minimized");
        json(SafeStartHideResult {
            hidden: u32::try_from(hidden).unwrap_or(u32::MAX),
        })
    }
}
