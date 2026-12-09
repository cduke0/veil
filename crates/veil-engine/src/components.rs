//! The engine's view of capture, sensing and policy, as small traits.
//!
//! The real implementations ([`RealComponents`]) host `veil_capture::Pipeline`
//! and `veil_sense::Sense` each on their own thread (an actor, see [`Host`]):
//! - they don't have to be `Send`/`Sync`;
//! - a call that hangs can't wedge the engine (queries time out and fall back
//!   to the last known value, which then looks like a stalled heartbeat);
//! - a panic inside a component is caught on its thread, the component is
//!   marked crashed, and the engine fails closed.
//!
//! Tests use fakes (see `testutil`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossbeam_channel::{Sender, bounded, unbounded};
use parking_lot::Mutex;
use veil_capture::motion::MotionSpan;
use veil_capture::{
    CaptureTarget, HeadsUp, PickKind, PipelineEvent, PipelineOptions, PipelineStats,
};
use veil_core::Rect;
use veil_core::config::Config;
use veil_core::detect::VaultMatcher;
use veil_core::frame::{AnalysisFrame, AnalysisGate};
use veil_core::games::PacedArea;
use veil_core::policy::PolicyInput;
use veil_core::scene::{FrameId, RegionSnapshot, ScreenLayer, WindowId, WindowInfo};
use veil_sense::SenseUpdate;

/// Everything the engine needs from veil-capture.
pub trait FramePipeline: Send + Sync {
    fn output_hwnd(&self) -> u64;
    fn output_source_id(&self) -> String;
    fn own_windows(&self) -> Vec<u64>;
    fn set_output_shareable(&self, shareable: bool);
    fn start_capture(&self, target: CaptureTarget) -> Result<(), String>;
    fn stop_capture(&self);
    fn scope(&self) -> Option<Rect>;
    fn latest_frame_id(&self) -> FrameId;
    /// Rigid motion of the captured content after `from` up to `to`.
    fn motion_span(&self, from: FrameId, to: FrameId) -> MotionSpan {
        let _ = (from, to);
        MotionSpan::default()
    }
    fn submit_regions(&self, snapshot: RegionSnapshot);
    /// While protection is off: when capture must stop trusting the
    /// snapshots that cover nothing (`Pipeline::set_uncovered_until`).
    fn set_uncovered_until(&self, until_ms: Option<u64>);
    /// What the user revealed, for capture to cover again on its own once
    /// new content shows up there (`Pipeline::set_reveals`). Sent before the
    /// snapshot that lifts their covers.
    fn set_reveals(&self, reveals: Vec<veil_capture::RevealWatch>);
    /// Ids of the revealed things capture covered again
    /// (`Pipeline::changed_reveals`); `None` when capture didn't answer.
    fn changed_reveals(&self) -> Option<Vec<u64>>;
    fn mark_verified(&self, frame: FrameId, rects: &[Rect]);
    /// The browser extension read `rects` (desktop) as of `at_ms`.
    fn vouch(&self, at_ms: u64, rects: &[Rect]);
    fn set_options(&self, options: PipelineOptions);
    fn set_panic(&self, on: bool);
    fn set_paused(&self, on: bool);
    fn set_preview_visible(&self, on: bool);
    fn set_highlights_visible(&self, on: bool);
    fn begin_pick(&self, kind: PickKind);
    /// Where a picked point lands on the viewer preview (`None`: capture
    /// didn't answer).
    fn preview_hit(&self, x: i32, y: i32) -> Option<veil_capture::coords::PreviewHit> {
        let _ = (x, y);
        Some(veil_capture::coords::PreviewHit::Outside)
    }
    /// Sensing's signal for when it would read more pixels (see
    /// [`AnalysisGate`]); without one, pixels are read back whenever
    /// something changed.
    fn set_analysis_gate(&self, gate: Option<Arc<AnalysisGate>>) {
        let _ = gate;
    }
    /// What counts as private changed: everything on screen needs a second
    /// look, not only what changes from here on.
    fn recheck_all(&self) {}
    /// Moving pictures read at a pace of their own (game mode, skip videos
    /// and gameplay); empty reads everything as usual.
    fn set_paced_areas(&self, areas: Vec<PacedArea>) {
        let _ = areas;
    }
    /// Veil's windows and the windows above them (sensing's stack): the
    /// highlight overlay keeps its boxes off them.
    fn set_veil_windows(&self, layers: Vec<ScreenLayer>) {
        let _ = layers;
    }
    /// A heads-up note on the user's own screen.
    fn show_heads_up(&self, note: HeadsUp) {
        let _ = note;
    }
    /// Read these desktop areas again, whole, from a newer frame (sensing
    /// saw part of a QR code there).
    fn read_again(&self, areas: Vec<Rect>) {
        let _ = areas;
    }
    fn stats(&self) -> PipelineStats;
    fn heartbeat_ms(&self) -> u64;
    /// The component panicked; it can't be trusted any more.
    fn crashed(&self) -> bool {
        false
    }
}

/// Everything the engine needs from veil-sense.
pub trait Sensor: Send + Sync {
    fn set_config(&self, config: Config);
    /// The secrets vault's values to look for (`None`: nothing saved).
    fn set_vault(&self, vault: Option<Arc<VaultMatcher>>);
    fn set_scope(&self, scope: Option<Rect>, shared_window: Option<WindowId>);
    fn set_own_windows(&self, windows: Vec<WindowId>);
    /// Browser windows the extension reports on: UI Automation leaves them
    /// alone.
    fn set_extension_windows(&self, windows: Vec<WindowId>);
    /// When a top-level window last appeared, went, moved or came to the
    /// front (engine clock); `u64::MAX` when that isn't known.
    fn last_window_change_ms(&self) -> u64;
    /// False while a previously submitted frame hasn't been taken yet; the
    /// engine then leaves new frames in capture's queue (capture accumulates
    /// dirty areas, so nothing is lost).
    fn ready_for_frame(&self) -> bool {
        true
    }
    fn submit_frame(&self, frame: AnalysisFrame);
    /// Says when sensing would read more pixels; hand it to the pipeline.
    fn analysis_gate(&self) -> Option<Arc<AnalysisGate>> {
        None
    }
    fn window_at(&self, x: i32, y: i32) -> Option<WindowInfo>;
    fn element_rect_at(&self, x: i32, y: i32) -> Option<Rect>;
    fn last_foreground(&self, exclude_pids: &[u32]) -> Option<WindowInfo>;
    fn heartbeat_ms(&self) -> u64;
    /// Counters for diagnostics (no content).
    fn stats(&self) -> Option<veil_sense::SenseStats> {
        None
    }
    fn crashed(&self) -> bool {
        false
    }
    fn stop(&self);
}

/// The policy (veil-core in production, a pass-through in tests).
pub trait PolicyEngine: Send + Sync {
    fn set_config(&mut self, config: Config);
    fn evaluate(&self, input: &PolicyInput<'_>) -> RegionSnapshot;
}

impl PolicyEngine for veil_core::policy::Policy {
    fn set_config(&mut self, config: Config) {
        veil_core::policy::Policy::set_config(self, config);
    }

    fn evaluate(&self, input: &PolicyInput<'_>) -> RegionSnapshot {
        veil_core::policy::Policy::evaluate(self, input)
    }
}

/// Creates the heavy components on demand.
pub trait ComponentFactory: Send + Sync {
    fn create_pipeline(
        &self,
        options: PipelineOptions,
        events: Sender<PipelineEvent>,
        analysis: Sender<AnalysisFrame>,
    ) -> Result<Arc<dyn FramePipeline>, String>;

    fn start_sense(
        &self,
        config: Config,
        updates: Sender<SenseUpdate>,
    ) -> Result<Arc<dyn Sensor>, String>;
}

// ---------------------------------------------------------------------------
// Actor host

type Job<T> = Box<dyn FnOnce(&mut T) + Send>;

/// Runs a value of type `T` on its own thread; callers send it closures.
pub struct Host<T> {
    name: &'static str,
    tx: Mutex<Option<Sender<Job<T>>>>,
    crashed: Arc<AtomicBool>,
}

impl<T: 'static> Host<T> {
    /// Create the value on a new thread with `create`. Fails if creation
    /// fails, panics, or takes longer than `timeout`.
    pub fn spawn<F>(name: &'static str, create: F, timeout: Duration) -> Result<Self, String>
    where
        F: FnOnce() -> Result<T, String> + Send + 'static,
    {
        let (tx, rx) = unbounded::<Job<T>>();
        let (ready_tx, ready_rx) = bounded::<Result<(), String>>(1);
        let crashed = Arc::new(AtomicBool::new(false));
        let flag = crashed.clone();
        std::thread::Builder::new()
            .name(format!("veil-{name}"))
            .spawn(move || {
                let mut value = match catch_unwind(AssertUnwindSafe(create)) {
                    Ok(Ok(v)) => {
                        let _ = ready_tx.send(Ok(()));
                        v
                    }
                    Ok(Err(e)) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                    Err(_) => {
                        flag.store(true, Ordering::SeqCst);
                        let _ = ready_tx.send(Err(format!("{name} crashed while starting")));
                        return;
                    }
                };
                while let Ok(job) = rx.recv() {
                    if catch_unwind(AssertUnwindSafe(|| job(&mut value))).is_err()
                        && !flag.swap(true, Ordering::SeqCst)
                    {
                        tracing::error!(component = name, "component panicked; failing closed");
                    }
                }
                // All senders gone: drop the component on its own thread.
                if catch_unwind(AssertUnwindSafe(move || drop(value))).is_err() {
                    tracing::error!(component = name, "component panicked while shutting down");
                }
            })
            .map_err(|e| format!("couldn't start the {name} thread: {e}"))?;
        match ready_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(Self {
                name,
                tx: Mutex::new(Some(tx)),
                crashed,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(format!("{name} took too long to start")),
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Fire and forget.
    pub fn exec(&self, job: impl FnOnce(&mut T) + Send + 'static) {
        if let Some(tx) = self.tx.lock().as_ref() {
            let _ = tx.send(Box::new(job));
        }
    }

    /// Run `f` on the component's thread and wait up to `timeout` for the result.
    pub fn query<R: Send + 'static>(
        &self,
        timeout: Duration,
        f: impl FnOnce(&mut T) -> R + Send + 'static,
    ) -> Option<R> {
        let (rtx, rrx) = bounded(1);
        self.exec(move |v| {
            let _ = rtx.send(f(v));
        });
        rrx.recv_timeout(timeout).ok()
    }

    pub fn crashed(&self) -> bool {
        self.crashed.load(Ordering::SeqCst)
    }

    /// Stop accepting jobs; the thread drops the component once queued jobs ran.
    pub fn close(&self) {
        self.tx.lock().take();
    }
}

const QUERY_TIMEOUT: Duration = Duration::from_millis(250);
const PICK_QUERY_TIMEOUT: Duration = Duration::from_millis(1500);
const START_CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
const CREATE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct PipelineCache {
    frame: FrameId,
    scope: Option<Rect>,
    stats: PipelineStats,
    heartbeat: u64,
}

/// `veil_capture::Pipeline` on its own thread.
pub struct HostedPipeline {
    host: Host<veil_capture::Pipeline>,
    hwnd: u64,
    source_id: String,
    own: Vec<u64>,
    cache: Mutex<PipelineCache>,
}

impl FramePipeline for HostedPipeline {
    fn output_hwnd(&self) -> u64 {
        self.hwnd
    }

    fn output_source_id(&self) -> String {
        self.source_id.clone()
    }

    fn own_windows(&self) -> Vec<u64> {
        self.own.clone()
    }

    fn set_output_shareable(&self, shareable: bool) {
        self.host.exec(move |p| p.set_output_shareable(shareable));
    }

    fn start_capture(&self, target: CaptureTarget) -> Result<(), String> {
        self.host
            .query(START_CAPTURE_TIMEOUT, move |p| {
                p.start_capture(target).map_err(|e| e.to_string())
            })
            .unwrap_or_else(|| Err("capture didn't respond in time".into()))
    }

    fn stop_capture(&self) {
        self.host.exec(|p| p.stop_capture());
    }

    fn scope(&self) -> Option<Rect> {
        match self.host.query(QUERY_TIMEOUT, |p| p.scope()) {
            Some(v) => {
                self.cache.lock().scope = v;
                v
            }
            None => self.cache.lock().scope,
        }
    }

    fn latest_frame_id(&self) -> FrameId {
        match self.host.query(QUERY_TIMEOUT, |p| p.latest_frame_id()) {
            Some(v) => {
                self.cache.lock().frame = v;
                v
            }
            None => self.cache.lock().frame,
        }
    }

    fn motion_span(&self, from: FrameId, to: FrameId) -> MotionSpan {
        self.host
            .query(QUERY_TIMEOUT, move |p| p.motion_span(from, to))
            .unwrap_or_default()
    }

    fn submit_regions(&self, snapshot: RegionSnapshot) {
        self.host.exec(move |p| p.submit_regions(snapshot));
    }

    fn set_reveals(&self, reveals: Vec<veil_capture::RevealWatch>) {
        self.host.exec(move |p| p.set_reveals(reveals));
    }

    fn set_uncovered_until(&self, until_ms: Option<u64>) {
        self.host.exec(move |p| p.set_uncovered_until(until_ms));
    }

    fn changed_reveals(&self) -> Option<Vec<u64>> {
        self.host.query(QUERY_TIMEOUT, |p| p.changed_reveals())
    }

    fn vouch(&self, at_ms: u64, rects: &[Rect]) {
        let rects = rects.to_vec();
        self.host.exec(move |p| p.vouch(at_ms, &rects));
    }
    fn mark_verified(&self, frame: FrameId, rects: &[Rect]) {
        let rects = rects.to_vec();
        self.host.exec(move |p| p.mark_verified(frame, &rects));
    }

    fn set_options(&self, options: PipelineOptions) {
        self.host.exec(move |p| p.set_options(options));
    }

    fn set_panic(&self, on: bool) {
        self.host.exec(move |p| p.set_panic(on));
    }

    fn set_paused(&self, on: bool) {
        self.host.exec(move |p| p.set_paused(on));
    }

    fn set_preview_visible(&self, on: bool) {
        self.host.exec(move |p| p.set_preview_visible(on));
    }

    fn set_highlights_visible(&self, on: bool) {
        self.host.exec(move |p| p.set_highlights_visible(on));
    }

    fn begin_pick(&self, kind: PickKind) {
        self.host.exec(move |p| p.begin_pick(kind));
    }

    fn preview_hit(&self, x: i32, y: i32) -> Option<veil_capture::coords::PreviewHit> {
        self.host
            .query(PICK_QUERY_TIMEOUT, move |p| p.preview_hit(x, y))
    }

    fn set_analysis_gate(&self, gate: Option<Arc<AnalysisGate>>) {
        self.host.exec(move |p| p.set_analysis_gate(gate));
    }

    fn recheck_all(&self) {
        self.host.exec(|p| p.recheck_all());
    }

    fn set_paced_areas(&self, areas: Vec<PacedArea>) {
        self.host.exec(move |p| p.set_paced_areas(areas));
    }

    fn set_veil_windows(&self, layers: Vec<ScreenLayer>) {
        self.host.exec(move |p| p.set_veil_windows(layers));
    }

    fn show_heads_up(&self, note: HeadsUp) {
        self.host.exec(move |p| p.show_heads_up(note));
    }

    fn read_again(&self, areas: Vec<Rect>) {
        self.host.exec(move |p| p.read_again(areas));
    }

    fn stats(&self) -> PipelineStats {
        match self.host.query(QUERY_TIMEOUT, |p| p.stats()) {
            Some(v) => {
                self.cache.lock().stats = v;
                v
            }
            None => self.cache.lock().stats,
        }
    }

    fn heartbeat_ms(&self) -> u64 {
        if self.host.crashed() {
            return self.cache.lock().heartbeat;
        }
        match self.host.query(QUERY_TIMEOUT, |p| p.heartbeat_ms()) {
            Some(v) => {
                self.cache.lock().heartbeat = v;
                v
            }
            None => self.cache.lock().heartbeat,
        }
    }

    fn crashed(&self) -> bool {
        self.host.crashed()
    }
}

impl Drop for HostedPipeline {
    fn drop(&mut self) {
        self.host.close();
    }
}

/// `veil_sense::Sense` on its own thread.
pub struct HostedSense {
    host: Host<Option<veil_sense::Sense>>,
    frame_in_flight: Arc<AtomicBool>,
    heartbeat: Mutex<u64>,
    gate: Option<Arc<AnalysisGate>>,
}

impl Sensor for HostedSense {
    fn set_config(&self, config: Config) {
        self.host.exec(move |s| {
            if let Some(s) = s {
                s.set_config(config)
            }
        });
    }

    fn set_vault(&self, vault: Option<Arc<VaultMatcher>>) {
        self.host.exec(move |s| {
            if let Some(s) = s {
                s.set_vault(vault)
            }
        });
    }

    fn set_scope(&self, scope: Option<Rect>, shared_window: Option<WindowId>) {
        self.host.exec(move |s| {
            if let Some(s) = s {
                s.set_scope(scope, shared_window)
            }
        });
    }

    fn set_own_windows(&self, windows: Vec<WindowId>) {
        self.host.exec(move |s| {
            if let Some(s) = s {
                s.set_own_windows(windows)
            }
        });
    }

    fn set_extension_windows(&self, windows: Vec<WindowId>) {
        self.host.exec(move |s| {
            if let Some(s) = s {
                s.set_extension_windows(windows)
            }
        });
    }

    fn last_window_change_ms(&self) -> u64 {
        if self.host.crashed() {
            return u64::MAX;
        }
        veil_sense::last_window_change_ms()
    }

    fn ready_for_frame(&self) -> bool {
        !self.frame_in_flight.load(Ordering::SeqCst) && !self.host.crashed()
    }

    fn submit_frame(&self, frame: AnalysisFrame) {
        self.frame_in_flight.store(true, Ordering::SeqCst);
        let flag = self.frame_in_flight.clone();
        self.host.exec(move |s| {
            // Clear the flag even if submit_frame panics.
            struct Clear(Arc<AtomicBool>);
            impl Drop for Clear {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _clear = Clear(flag);
            if let Some(s) = s {
                s.submit_frame(frame)
            }
        });
    }

    fn analysis_gate(&self) -> Option<Arc<AnalysisGate>> {
        self.gate.clone()
    }

    fn window_at(&self, x: i32, y: i32) -> Option<WindowInfo> {
        self.host
            .query(PICK_QUERY_TIMEOUT, move |s| {
                s.as_ref().and_then(|s| s.window_at(x, y))
            })
            .flatten()
    }

    fn element_rect_at(&self, x: i32, y: i32) -> Option<Rect> {
        self.host
            .query(PICK_QUERY_TIMEOUT, move |s| {
                s.as_ref().and_then(|s| s.element_rect_at(x, y))
            })
            .flatten()
    }

    fn last_foreground(&self, exclude_pids: &[u32]) -> Option<WindowInfo> {
        let pids = exclude_pids.to_vec();
        self.host
            .query(PICK_QUERY_TIMEOUT, move |s| {
                s.as_ref().and_then(|s| s.last_foreground(&pids))
            })
            .flatten()
    }

    fn heartbeat_ms(&self) -> u64 {
        if self.host.crashed() {
            return *self.heartbeat.lock();
        }
        match self
            .host
            .query(QUERY_TIMEOUT, |s| s.as_ref().map(|s| s.heartbeat_ms()))
        {
            Some(Some(v)) => {
                *self.heartbeat.lock() = v;
                v
            }
            _ => *self.heartbeat.lock(),
        }
    }

    fn stats(&self) -> Option<veil_sense::SenseStats> {
        self.host
            .query(QUERY_TIMEOUT, |s| s.as_ref().map(|s| s.stats()))
            .flatten()
    }

    fn crashed(&self) -> bool {
        self.host.crashed()
    }

    fn stop(&self) {
        self.host.exec(|s| {
            if let Some(s) = s.take() {
                s.stop();
            }
        });
        self.host.close();
    }
}

impl Drop for HostedSense {
    fn drop(&mut self) {
        self.host.close();
    }
}

/// veil-capture and veil-sense, each hosted on its own thread.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealComponents;

impl ComponentFactory for RealComponents {
    fn create_pipeline(
        &self,
        options: PipelineOptions,
        events: Sender<PipelineEvent>,
        analysis: Sender<AnalysisFrame>,
    ) -> Result<Arc<dyn FramePipeline>, String> {
        let host = Host::spawn(
            "capture",
            move || {
                veil_capture::Pipeline::new(options, events, analysis).map_err(|e| e.to_string())
            },
            CREATE_TIMEOUT,
        )?;
        let (hwnd, source_id, own) = host
            .query(CREATE_TIMEOUT, |p| {
                (p.output_hwnd(), p.output_source_id(), p.own_windows())
            })
            .ok_or_else(|| "capture didn't respond".to_string())?;
        Ok(Arc::new(HostedPipeline {
            host,
            hwnd,
            source_id,
            own,
            cache: Mutex::new(PipelineCache::default()),
        }))
    }

    fn start_sense(
        &self,
        config: Config,
        updates: Sender<SenseUpdate>,
    ) -> Result<Arc<dyn Sensor>, String> {
        let host = Host::spawn(
            "sense",
            move || {
                veil_sense::Sense::start(config, updates)
                    .map(Some)
                    .map_err(|e| e.to_string())
            },
            CREATE_TIMEOUT,
        )?;
        // Without the gate capture reads back on every change, as before.
        let gate = host
            .query(CREATE_TIMEOUT, |s| s.as_ref().map(|s| s.analysis_gate()))
            .flatten();
        Ok(Arc::new(HostedSense {
            host,
            frame_in_flight: Arc::new(AtomicBool::new(false)),
            heartbeat: Mutex::new(0),
            gate,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_runs_jobs_in_order_and_answers_queries() {
        let host = Host::spawn("test", || Ok(Vec::<u32>::new()), Duration::from_secs(5)).unwrap();
        host.exec(|v| v.push(1));
        host.exec(|v| v.push(2));
        let got = host.query(Duration::from_secs(5), |v| v.clone()).unwrap();
        assert_eq!(got, vec![1, 2]);
        assert!(!host.crashed());
        assert_eq!(host.name(), "test");
    }

    #[test]
    fn host_reports_creation_failure_and_panics() {
        let err = Host::<u32>::spawn("nope", || Err("no device".into()), Duration::from_secs(5))
            .err()
            .unwrap();
        assert_eq!(err, "no device");
        let err = Host::<u32>::spawn("boom", || panic!("synthetic"), Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(err.contains("crashed"));
    }

    #[test]
    fn host_survives_a_panicking_job_but_is_marked_crashed() {
        let host = Host::spawn("test", || Ok(0u32), Duration::from_secs(5)).unwrap();
        host.exec(|_| panic!("synthetic test panic"));
        // Later jobs still run (so shutdown works), but the flag is set.
        assert_eq!(host.query(Duration::from_secs(5), |v| *v + 1), Some(1));
        assert!(host.crashed());
    }

    #[test]
    fn slow_queries_time_out() {
        let host = Host::spawn("slow", || Ok(()), Duration::from_secs(5)).unwrap();
        host.exec(|_| std::thread::sleep(Duration::from_millis(300)));
        assert_eq!(host.query(Duration::from_millis(20), |_| 1), None);
        host.close();
        assert_eq!(host.query(Duration::from_millis(20), |_| 1), None);
    }
}
