//! The reader's supervisor: replaces a worker stuck in a call that outlived
//! UIA's own timeouts, and stops reading if apps keep doing that.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use veil_core::clock::now_ms;
use veil_core::scene::{CandidateSource, WindowId};

use super::{HANG_MS, HUNG_SKIP_MS, MAX_RESTARTS, RESTART_WINDOW_MS, run_worker};
use crate::SenseUpdate;
use crate::shared::{CHECK_UIA_TEXT, Shared};

/// Shared between the supervisor and the current worker.
pub(super) struct Ctl {
    /// The worker generation allowed to emit. Bumped when a worker is
    /// abandoned.
    pub(super) generation: AtomicU64,
    /// When the current group of UIA calls started (0 = none running).
    pub(super) busy_since: AtomicU64,
    pub(super) busy_window: AtomicU64,
    /// Serializes emits with generation changes.
    pub(super) emit_gate: Mutex<()>,
    /// Windows to skip (a call into them hung), until the given time.
    pub(super) hung: Mutex<HashMap<WindowId, u64>>,
    pub(super) worker: Mutex<Option<JoinHandle<()>>>,
}

impl Ctl {
    pub(super) fn begin(&self, window: WindowId) {
        self.busy_window.store(window, Ordering::Release);
        self.busy_since.store(now_ms().max(1), Ordering::Release);
    }

    pub(super) fn end(&self) {
        self.busy_since.store(0, Ordering::Release);
    }

    pub(super) fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation
    }

    /// Emit only if `generation` is still the current worker.
    pub(super) fn emit(&self, generation: u64, shared: &Shared, update: SenseUpdate) -> bool {
        let _gate = self.emit_gate.lock();
        self.current(generation) && shared.emit(update)
    }
}

pub(crate) struct TextReader {
    supervisor: JoinHandle<()>,
    ctl: Arc<Ctl>,
}

impl TextReader {
    pub fn spawn(shared: Arc<Shared>) -> Result<Self, String> {
        let ctl = Arc::new(Ctl {
            generation: AtomicU64::new(1),
            busy_since: AtomicU64::new(0),
            busy_window: AtomicU64::new(0),
            emit_gate: Mutex::new(()),
            hung: Mutex::new(HashMap::new()),
            worker: Mutex::new(None),
        });
        *ctl.worker.lock() = Some(spawn_worker(shared.clone(), ctl.clone(), 1)?);
        let c = ctl.clone();
        let supervisor = std::thread::Builder::new()
            .name("veil-sense-uia-text-watch".into())
            .spawn(move || supervise(shared, c))
            .map_err(|e| format!("could not start the app text reader: {e}"))?;
        Ok(Self { supervisor, ctl })
    }

    pub fn join_until(self, deadline: Instant) {
        let worker = self.ctl.worker.lock().take();
        for h in std::iter::once(self.supervisor).chain(worker) {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

fn spawn_worker(
    shared: Arc<Shared>,
    ctl: Arc<Ctl>,
    generation: u64,
) -> Result<JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name(format!("veil-sense-uia-text-{generation}"))
        .spawn(move || run_worker(shared, ctl, generation))
        .map_err(|e| format!("could not start the app text reader: {e}"))
}

/// Watches the worker. A call group running past `HANG_MS` means an app hung
/// a call beyond UIA's timeouts: that window is skipped for a while, the
/// worker is abandoned (it exits if the call ever returns) and a new one
/// starts. Too many in a row and reading stops (OCR still runs).
fn supervise(shared: Arc<Shared>, ctl: Arc<Ctl>) {
    let mut restarts: VecDeque<u64> = VecDeque::new();
    let mut stopped = false;
    while !shared.stopping() {
        std::thread::sleep(Duration::from_millis(100));
        let busy = ctl.busy_since.load(Ordering::Acquire);
        let now = now_ms();
        if stopped || busy == 0 || now.saturating_sub(busy) < HANG_MS {
            continue;
        }
        let window = ctl.busy_window.load(Ordering::Acquire);
        ctl.hung.lock().insert(window, now + HUNG_SKIP_MS);
        let generation = {
            let _gate = ctl.emit_gate.lock();
            ctl.generation.fetch_add(1, Ordering::AcqRel) + 1
        };
        ctl.busy_since.store(0, Ordering::Release);
        shared.stats.uia_text_hangs.fetch_add(1, Ordering::Relaxed);
        tracing::warn!("an app stopped answering UI Automation; app text reader replaced");
        while restarts
            .front()
            .is_some_and(|t| now.saturating_sub(*t) > RESTART_WINDOW_MS)
        {
            restarts.pop_front();
        }
        // The abandoned worker's handle is dropped: it exits on its own if
        // its call returns.
        let _abandoned = ctl.worker.lock().take();
        if restarts.len() >= MAX_RESTARTS {
            stopped = true;
            // Nothing left that can vouch for the old results.
            {
                let _gate = ctl.emit_gate.lock();
                shared.emit(SenseUpdate::Live {
                    source: CandidateSource::UiaText,
                    candidates: Vec::new(),
                });
            }
            shared.stats.uia_text_candidates.store(0, Ordering::Relaxed);
            shared.set_health(
                CHECK_UIA_TEXT,
                false,
                "Reading text from apps stopped: apps keep not answering. Text recognition still runs.",
            );
            continue;
        }
        restarts.push_back(now);
        match spawn_worker(shared.clone(), ctl.clone(), generation) {
            Ok(h) => *ctl.worker.lock() = Some(h),
            Err(e) => {
                stopped = true;
                shared.set_health(CHECK_UIA_TEXT, false, e);
            }
        }
    }
}
