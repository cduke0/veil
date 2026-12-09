//! State shared by the sensing threads and the `Sense` handle.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use crossbeam_channel::{SendTimeoutError, Sender, TrySendError};
use parking_lot::{Condvar, Mutex, RwLock};
use veil_core::Rect;
use veil_core::clock::now_ms;
use veil_core::config::Config;
use veil_core::detect::{DetectorSet, VaultMatcher};
use veil_core::frame::{AnalysisFrame, AnalysisGate, AnalysisKind};
use veil_core::scene::{WindowId, WindowInfo};

use crate::classify::FocusedField;
use crate::private_window::RootView;
use crate::schedule::{PendingFrame, PendingQueue};
use crate::windows_state::TrackerState;
use crate::{SenseCheck, SenseStats, SenseUpdate};

/// Health check ids.
pub const CHECK_WINDOWS: &str = "window_tracker";
pub const CHECK_UIA: &str = "uia";
pub const CHECK_OCR: &str = "ocr";
pub const CHECK_UIA_TEXT: &str = "uia_text";

/// Liveness of one sensing thread.
///
/// `last` is the last time the thread made progress. While the thread is
/// inside a call that may legitimately take a while (an OCR tile, a
/// cross-process UIA call), it marks itself busy; for up to `grace_ms` it
/// still counts as alive. A call that hangs past that stops the heartbeat
/// and the engine's watchdog fails closed.
pub struct Beat {
    last: AtomicU64,
    busy_since: AtomicU64,
    busy_grace: AtomicU64,
    active: AtomicBool,
    grace_ms: u64,
}

impl Beat {
    pub fn new(grace_ms: u64) -> Self {
        Self {
            last: AtomicU64::new(now_ms()),
            busy_since: AtomicU64::new(0),
            busy_grace: AtomicU64::new(grace_ms),
            active: AtomicBool::new(false),
            grace_ms,
        }
    }

    pub fn beat(&self) {
        self.last.store(now_ms(), Ordering::Release);
    }

    /// Does this source count towards the heartbeat right now?
    pub fn set_active(&self, on: bool) {
        if on && !self.active.load(Ordering::Acquire) {
            self.beat();
        }
        self.active.store(on, Ordering::Release);
    }

    /// Mark the thread busy until the guard drops (then it beats).
    pub fn busy(&self) -> BusyGuard<'_> {
        self.busy_for(self.grace_ms)
    }

    /// Like [`Beat::busy`] with a different grace period (for calls known to
    /// be slow, such as a full UI Automation tree search).
    pub fn busy_for(&self, grace_ms: u64) -> BusyGuard<'_> {
        self.busy_grace.store(grace_ms, Ordering::Release);
        self.busy_since.store(now_ms().max(1), Ordering::Release);
        BusyGuard(self)
    }

    /// Effective heartbeat at `now`, or `None` when inactive.
    pub fn effective(&self, now: u64) -> Option<u64> {
        if !self.active.load(Ordering::Acquire) {
            return None;
        }
        let busy = self.busy_since.load(Ordering::Acquire);
        let grace = self.busy_grace.load(Ordering::Acquire);
        if busy != 0 && now.saturating_sub(busy) <= grace {
            return Some(now);
        }
        Some(self.last.load(Ordering::Acquire))
    }
}

pub struct BusyGuard<'a>(&'a Beat);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.busy_since.store(0, Ordering::Release);
        self.0.beat();
    }
}

pub struct Beats {
    pub tracker: Beat,
    pub ocr: Beat,
    pub uia: Beat,
}

/// Frames waiting for OCR (see [`PendingQueue`]: newer pixels win where
/// areas overlap, no dirty area is ever dropped). `submit` never blocks for
/// long: it only rearranges dirty rects under a short lock.
///
/// The slot also keeps the [`AnalysisGate`] current: capture reads it to
/// decide whether pixels read back now would be looked at now.
#[derive(Default)]
pub struct FrameSlot {
    pending: Mutex<SlotState>,
    ready: Condvar,
    gate: Arc<AnalysisGate>,
}

#[derive(Default)]
struct SlotState {
    queue: PendingQueue,
    /// The kind of frame the dispatcher is reading right now.
    reading: Option<AnalysisKind>,
}

impl FrameSlot {
    pub fn gate(&self) -> Arc<AnalysisGate> {
        self.gate.clone()
    }

    fn publish(&self, s: &SlotState) {
        let urgent_kind = |k: AnalysisKind| k.priority() > AnalysisKind::Refresh.priority();
        let urgent = s.queue.has_urgent() || s.reading.is_some_and(urgent_kind);
        let busy = !s.queue.is_empty() || s.reading.is_some();
        self.gate.set_state(urgent, busy);
    }

    pub fn submit(&self, frame: AnalysisFrame) {
        let mut s = self.pending.lock();
        s.queue.submit(frame);
        self.gate.note_received();
        self.publish(&s);
        drop(s);
        self.ready.notify_one();
    }

    /// Wait up to `timeout` for a frame. The slot counts as reading it until
    /// [`FrameSlot::done`].
    pub fn take(&self, timeout: Duration) -> Option<PendingFrame> {
        let mut s = self.pending.lock();
        if s.queue.is_empty() {
            self.ready.wait_for(&mut s, timeout);
        }
        let taken = s.queue.take();
        if let Some(p) = &taken {
            s.reading = Some(p.frame.kind);
            self.publish(&s);
        }
        taken
    }

    /// The frame handed out by `take` has been dealt with.
    pub fn done(&self) {
        let mut s = self.pending.lock();
        s.reading = None;
        self.publish(&s);
    }

    /// Put rects that weren't read back in line (newer frames take the parts
    /// inside their areas).
    pub fn requeue(&self, current: &AnalysisFrame, rects: Vec<Rect>) {
        let mut s = self.pending.lock();
        s.queue.requeue(current, rects);
        self.publish(&s);
        drop(s);
        self.ready.notify_one();
    }

    /// Changed content (not just a refresh) is waiting.
    pub fn has_urgent(&self) -> bool {
        self.pending.lock().queue.has_urgent()
    }

    pub fn clear(&self) {
        let mut s = self.pending.lock();
        s.queue.clear();
        self.publish(&s);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScopeState {
    pub rect: Option<Rect>,
    pub shared_window: Option<WindowId>,
    /// Bumped on every `set_scope`.
    pub generation: u64,
}

#[derive(Default)]
pub struct Counters {
    pub ocr_rounds: AtomicU64,
    pub ocr_tiles: AtomicU64,
    pub ocr_tile_failures: AtomicU64,
    pub ocr_words: AtomicU64,
    pub ocr_pixels: AtomicU64,
    /// Engine calls made, answers taken from the result cache instead, and
    /// time the engine spent recognizing (microseconds, summed over workers).
    pub ocr_calls: AtomicU64,
    pub ocr_cache_hits: AtomicU64,
    /// Regions not read because the app's rule discards what's found there.
    pub ocr_skipped: AtomicU64,
    pub ocr_engine_us: AtomicU64,
    /// Of the engine calls: second, closer reads of small crops (words the
    /// first read left in doubt), and the pixels in them.
    pub ocr_refine_calls: AtomicU64,
    pub ocr_refine_pixels: AtomicU64,
    /// Second reads answered from memory instead (see `ocr_cache.rs`).
    pub ocr_refine_cached: AtomicU64,
    /// Rounds by kind: changed, recheck, refresh.
    pub ocr_rounds_by_kind: [AtomicU64; 3],
    pub ocr_round_ms_total: AtomicU64,
    pub ocr_last_round_ms: AtomicU64,
    pub ocr_candidates: AtomicU64,
    pub uia_scans: AtomicU64,
    pub uia_scan_ms_total: AtomicU64,
    pub uia_scan_ms_max: AtomicU64,
    pub uia_password_fields: AtomicU64,
    pub uia_urls: AtomicU64,
    pub uia_text_reads: AtomicU64,
    pub uia_text_read_ms_total: AtomicU64,
    pub uia_text_read_ms_max: AtomicU64,
    pub uia_text_last_read_ms: AtomicU64,
    pub uia_text_windows: AtomicU64,
    pub uia_text_elements: AtomicU64,
    pub uia_text_candidates: AtomicU64,
    pub uia_text_units: AtomicU64,
    pub uia_text_events: AtomicU64,
    pub uia_text_map_failures: AtomicU64,
    pub uia_text_timeouts: AtomicU64,
    pub uia_text_hangs: AtomicU64,
    pub window_updates: AtomicU64,
    pub windows: AtomicU64,
    /// QR code scans (regions looked at), their pixels and time
    /// (microseconds), and the codes they found.
    pub qr_scans: AtomicU64,
    pub qr_pixels: AtomicU64,
    pub qr_us: AtomicU64,
    pub qr_codes: AtomicU64,
}

pub struct Shared {
    updates: Sender<SenseUpdate>,
    pub stop: AtomicBool,
    pub config: RwLock<Arc<Config>>,
    /// Bumped by every config or vault change: detector sets are rebuilt.
    pub config_generation: AtomicU64,
    /// The secrets vault's matcher (`Sense::set_vault`). Holds the user's
    /// saved values: never logged.
    pub vault: RwLock<Option<Arc<VaultMatcher>>>,
    pub scope: RwLock<ScopeState>,
    pub own: RwLock<Arc<HashSet<WindowId>>>,
    /// Browser windows the Veil extension reports on right now: UI
    /// Automation leaves them alone (see `Sense::set_extension_windows`).
    pub extension: RwLock<Arc<HashSet<WindowId>>>,
    /// Latest window list (z-ordered, topmost first, own windows excluded).
    pub windows: RwLock<Arc<Vec<WindowInfo>>>,
    pub tracker_state: Mutex<TrackerState>,
    /// Page URLs read by UIA, per browser window.
    pub urls: Mutex<HashMap<WindowId, String>>,
    /// What UIA read from Chromium root views while private windows are
    /// hidden (verdicts only, never the names).
    pub root_views: Mutex<HashMap<WindowId, RootView>>,
    /// The focused text field (from UIA), for autofill classification.
    pub focus: Mutex<Option<FocusedField>>,
    pub frames: FrameSlot,
    pub beats: Beats,
    pub stats: Counters,
    health: Mutex<Vec<SenseCheck>>,
    /// Wakes the window tracker's message loop (set by the platform layer).
    pub tracker_waker: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Messages for the window tracker.
    pub tracker_tx: Sender<TrackerMsg>,
}

/// Messages to the window tracker thread.
#[derive(Debug, Clone)]
pub enum TrackerMsg {
    /// OCR read `rects` of a frame captured at `captured_ms`.
    Analyzed { captured_ms: u64, rects: Vec<Rect> },
    /// Something the window list depends on changed (URL, focus, scope,
    /// own windows): rebuild it.
    Refresh,
}

impl Shared {
    pub fn new(
        config: Config,
        updates: Sender<SenseUpdate>,
        tracker_tx: Sender<TrackerMsg>,
    ) -> Self {
        Self {
            updates,
            stop: AtomicBool::new(false),
            config: RwLock::new(Arc::new(config)),
            config_generation: AtomicU64::new(1),
            vault: RwLock::new(None),
            scope: RwLock::new(ScopeState::default()),
            own: RwLock::new(Arc::new(HashSet::new())),
            extension: RwLock::new(Arc::new(HashSet::new())),
            windows: RwLock::new(Arc::new(Vec::new())),
            tracker_state: Mutex::new(TrackerState::new()),
            urls: Mutex::new(HashMap::new()),
            root_views: Mutex::new(HashMap::new()),
            focus: Mutex::new(None),
            frames: FrameSlot::default(),
            beats: Beats {
                tracker: Beat::new(500),
                ocr: Beat::new(OCR_BUSY_GRACE_MS),
                uia: Beat::new(UIA_BUSY_GRACE_MS),
            },
            stats: Counters::default(),
            health: Mutex::new(Vec::new()),
            tracker_waker: OnceLock::new(),
            tracker_tx,
        }
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub fn config(&self) -> Arc<Config> {
        self.config.read().clone()
    }

    pub fn vault(&self) -> Option<Arc<VaultMatcher>> {
        self.vault.read().clone()
    }

    /// The detectors for the current config and vault, with the "not sure"
    /// band (the screen covers those finds and may ask about them).
    pub fn detector_set(&self, config: &Config) -> DetectorSet {
        DetectorSet::with_not_sure(config).with_vault(self.vault())
    }

    pub fn scope(&self) -> ScopeState {
        *self.scope.read()
    }

    pub fn windows(&self) -> Arc<Vec<WindowInfo>> {
        self.windows.read().clone()
    }

    pub fn own_windows(&self) -> Arc<HashSet<WindowId>> {
        self.own.read().clone()
    }

    pub fn extension_windows(&self) -> Arc<HashSet<WindowId>> {
        self.extension.read().clone()
    }

    pub fn notify_tracker(&self, msg: TrackerMsg) {
        let _ = self.tracker_tx.try_send(msg);
        if let Some(wake) = self.tracker_waker.get() {
            wake();
        }
    }

    /// Send an update to the engine. Returns false if it couldn't be
    /// delivered (the caller re-sends full-replacement updates later).
    pub fn emit(&self, update: SenseUpdate) -> bool {
        match self.updates.try_send(update) {
            Ok(()) => true,
            Err(TrySendError::Disconnected(_)) => false,
            Err(TrySendError::Full(update)) => {
                match self
                    .updates
                    .send_timeout(update, Duration::from_millis(200))
                {
                    Ok(()) => true,
                    Err(SendTimeoutError::Timeout(_)) => {
                        tracing::warn!("sense update channel full; update deferred");
                        false
                    }
                    Err(SendTimeoutError::Disconnected(_)) => false,
                }
            }
        }
    }

    /// Record one health check; emits the full list when anything changed.
    pub fn set_health(&self, id: &str, ok: bool, message: impl Into<String>) {
        let message = message.into();
        let snapshot = {
            let mut checks = self.health.lock();
            match checks.iter_mut().find(|c| c.id == id) {
                Some(c) if c.ok == ok && c.message == message => return,
                Some(c) => {
                    c.ok = ok;
                    c.message = message;
                }
                None => checks.push(SenseCheck {
                    id: id.to_string(),
                    ok,
                    message,
                }),
            }
            checks.clone()
        };
        if ok {
            tracing::info!(check = id, "sense health ok");
        } else {
            tracing::warn!(check = id, "sense health check failing");
        }
        self.emit(SenseUpdate::Health(snapshot));
    }

    pub fn health(&self) -> Vec<SenseCheck> {
        self.health.lock().clone()
    }

    /// Heartbeat: the oldest progress time among active sensing threads.
    pub fn heartbeat_ms(&self) -> u64 {
        let now = now_ms();
        [&self.beats.tracker, &self.beats.ocr, &self.beats.uia]
            .iter()
            .filter_map(|b| b.effective(now))
            .min()
            .unwrap_or(now)
    }

    pub fn stats_snapshot(&self) -> SenseStats {
        let s = &self.stats;
        let ld = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let rounds = ld(&s.ocr_rounds);
        let scans = ld(&s.uia_scans);
        let reads = ld(&s.uia_text_reads);
        SenseStats {
            windows: ld(&s.windows) as u32,
            window_updates: ld(&s.window_updates),
            ocr_rounds: rounds,
            ocr_tiles: ld(&s.ocr_tiles),
            ocr_tile_failures: ld(&s.ocr_tile_failures),
            ocr_words: ld(&s.ocr_words),
            ocr_megapixels: ld(&s.ocr_pixels) as f64 / 1_000_000.0,
            ocr_calls: ld(&s.ocr_calls),
            ocr_cache_hits: ld(&s.ocr_cache_hits),
            ocr_skipped: ld(&s.ocr_skipped),
            ocr_refine_calls: ld(&s.ocr_refine_calls),
            ocr_refine_cached: ld(&s.ocr_refine_cached),
            ocr_refine_megapixels: ld(&s.ocr_refine_pixels) as f64 / 1e6,
            ocr_engine_ms: ld(&s.ocr_engine_us) / 1000,
            ocr_rounds_by_kind: [
                ld(&s.ocr_rounds_by_kind[0]),
                ld(&s.ocr_rounds_by_kind[1]),
                ld(&s.ocr_rounds_by_kind[2]),
            ],
            ocr_last_round_ms: ld(&s.ocr_last_round_ms) as u32,
            ocr_avg_round_ms: if rounds == 0 {
                0.0
            } else {
                ld(&s.ocr_round_ms_total) as f32 / rounds as f32
            },
            ocr_candidates: ld(&s.ocr_candidates),
            uia_scans: scans,
            uia_avg_scan_ms: if scans == 0 {
                0.0
            } else {
                ld(&s.uia_scan_ms_total) as f32 / scans as f32
            },
            uia_max_scan_ms: ld(&s.uia_scan_ms_max) as u32,
            uia_password_fields: ld(&s.uia_password_fields) as u32,
            uia_urls: ld(&s.uia_urls) as u32,
            uia_text_reads: reads,
            uia_text_avg_read_ms: if reads == 0 {
                0.0
            } else {
                ld(&s.uia_text_read_ms_total) as f32 / reads as f32
            },
            uia_text_max_read_ms: ld(&s.uia_text_read_ms_max) as u32,
            uia_text_last_read_ms: ld(&s.uia_text_last_read_ms) as u32,
            uia_text_windows: ld(&s.uia_text_windows) as u32,
            uia_text_elements: ld(&s.uia_text_elements) as u32,
            uia_text_candidates: ld(&s.uia_text_candidates) as u32,
            uia_text_units: ld(&s.uia_text_units),
            uia_text_events: ld(&s.uia_text_events),
            uia_text_map_failures: ld(&s.uia_text_map_failures),
            uia_text_timeouts: ld(&s.uia_text_timeouts),
            uia_text_hangs: ld(&s.uia_text_hangs),
            qr_scans: ld(&s.qr_scans),
            qr_megapixels: ld(&s.qr_pixels) as f64 / 1e6,
            qr_ms: ld(&s.qr_us) / 1000,
            qr_codes: ld(&s.qr_codes),
        }
    }
}

/// How long one OCR tile may run before the heartbeat stops vouching for it.
pub const OCR_BUSY_GRACE_MS: u64 = 2500;
/// How long one UIA call may run before the heartbeat stops vouching for it
/// (a little over the UIA transaction timeout we set).
pub const UIA_BUSY_GRACE_MS: u64 = 3000;

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::{bounded, unbounded};
    use veil_core::frame::CpuImage;

    fn frame(id: u64, dirty: Vec<Rect>) -> AnalysisFrame {
        AnalysisFrame {
            frame: id,
            captured_ms: 0,
            area: Rect::new(0, 0, 100, 100),
            dirty,
            paced: Vec::new(),
            image: Arc::new(CpuImage::new(100, 100)),
            kind: veil_core::frame::AnalysisKind::Changed,
        }
    }

    #[test]
    fn frame_slot_latest_wins_with_merged_dirty() {
        let slot = FrameSlot::default();
        slot.submit(frame(1, vec![Rect::new(0, 0, 10, 10)]));
        slot.submit(frame(2, vec![Rect::new(50, 50, 10, 10)]));
        let p = slot.take(Duration::from_millis(1)).unwrap();
        assert_eq!(p.frame.frame, 2);
        assert_eq!(p.frame.dirty.len(), 2);
        assert!(slot.take(Duration::from_millis(1)).is_none());
    }

    #[test]
    fn frame_slot_keeps_the_gate_current() {
        use veil_core::frame::AnalysisKind;
        let slot = FrameSlot::default();
        let gate = slot.gate();
        assert!(gate.accepts(AnalysisKind::Changed) && gate.accepts(AnalysisKind::Refresh));
        // Queued changed content: nothing more is wanted.
        slot.submit(frame(1, vec![Rect::new(0, 0, 10, 10)]));
        assert_eq!(gate.received(), 1);
        assert!(!gate.accepts(AnalysisKind::Changed));
        // Still so while it is being read.
        let p = slot.take(Duration::from_millis(1)).unwrap();
        assert!(!gate.accepts(AnalysisKind::Changed));
        // Regions put back keep it busy after the round.
        slot.requeue(&p.frame, vec![Rect::new(0, 0, 5, 5)]);
        slot.done();
        assert!(!gate.accepts(AnalysisKind::Changed));
        let _ = slot.take(Duration::from_millis(1)).unwrap();
        slot.done();
        assert!(gate.accepts(AnalysisKind::Changed) && gate.accepts(AnalysisKind::Refresh));
        // A refresh being read doesn't hold changed content back.
        let mut refresh = frame(2, vec![Rect::new(0, 0, 10, 10)]);
        refresh.kind = AnalysisKind::Refresh;
        slot.submit(refresh);
        assert!(gate.accepts(AnalysisKind::Changed));
        assert!(!gate.accepts(AnalysisKind::Refresh));
        slot.clear();
        assert!(gate.accepts(AnalysisKind::Refresh));
    }

    #[test]
    fn frame_slot_wakes_waiter() {
        let slot = Arc::new(FrameSlot::default());
        let s2 = slot.clone();
        let t = std::thread::spawn(move || s2.take(Duration::from_secs(5)).map(|p| p.frame.frame));
        std::thread::sleep(Duration::from_millis(20));
        slot.submit(frame(7, vec![]));
        assert_eq!(t.join().unwrap(), Some(7));
    }

    #[test]
    fn beat_grace_and_inactive() {
        let b = Beat::new(1000);
        assert_eq!(b.effective(now_ms()), None);
        b.set_active(true);
        let t = now_ms();
        assert!(b.effective(t).unwrap() <= t);
        {
            let _g = b.busy();
            // While busy within the grace period, the beat is "now".
            assert_eq!(b.effective(t + 500), Some(t + 500));
            // Past the grace period it falls back to the last progress.
            assert!(b.effective(t + 100_000).unwrap() <= t + 10);
        }
    }

    #[test]
    fn health_emits_only_on_change() {
        let (tx, rx) = unbounded();
        let (ttx, _trx) = unbounded();
        let s = Shared::new(Config::default(), tx, ttx);
        s.set_health(CHECK_OCR, true, "ready");
        s.set_health(CHECK_OCR, true, "ready");
        s.set_health(CHECK_UIA, false, "unavailable");
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got.len(), 2);
        match &got[1] {
            SenseUpdate::Health(checks) => assert_eq!(checks.len(), 2),
            _ => panic!("expected health"),
        }
    }

    #[test]
    fn emit_reports_full_channel() {
        let (tx, _rx) = bounded(1);
        let (ttx, _trx) = unbounded();
        let s = Shared::new(Config::default(), tx, ttx);
        assert!(s.emit(SenseUpdate::Windows(Vec::new())));
        assert!(!s.emit(SenseUpdate::Windows(Vec::new())));
    }

    #[test]
    fn heartbeat_is_oldest_active_beat() {
        let (tx, _rx) = unbounded();
        let (ttx, _trx) = unbounded();
        let s = Shared::new(Config::default(), tx, ttx);
        s.beats.tracker.set_active(true);
        let hb = s.heartbeat_ms();
        assert!(hb <= now_ms());
        // Inactive sources don't hold the heartbeat back.
        s.beats.ocr.last.store(0, Ordering::Release);
        assert!(s.heartbeat_ms() >= hb);
        s.beats.ocr.set_active(true);
        s.beats.ocr.last.store(0, Ordering::Release);
        assert_eq!(s.heartbeat_ms(), 0);
    }
}
