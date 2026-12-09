//! Windows implementation of the pipeline.
//!
//! Threads:
//! - **UI** (`veil-capture-ui`): owns every Veil window and pumps messages.
//! - **compose** (`veil-capture-compose`): owns the D3D11 device; capture,
//!   change detection, temporal model, compositor, presents, analysis.
//! - **supervisor** (`veil-capture-watchdog`): watches the compose heartbeat,
//!   blacks out the output on a stall or crash, restarts a crashed compose
//!   thread.
//! - WGC's own worker threads only signal an event per frame.

pub mod capture;
mod cover;
pub mod device;
mod diff;
mod gfx;
mod heads_up;
mod highlight_paint;
pub mod image;
pub mod monitors;
mod overlay;
mod pipeline;
mod readback;
mod shaders;
mod shared;
mod swap;
pub mod testkit;
mod text;
mod ui;
pub mod util;

#[cfg(test)]
mod spike_tests;
#[cfg(test)]
mod tests;

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded, unbounded};
use parking_lot::Mutex;
use veil_core::Rect;
use veil_core::clock::now_ms;
use veil_core::frame::AnalysisFrame;
use veil_core::scene::{FrameId, RegionSnapshot};

use self::capture::Source;
use self::pipeline::Ctx;
use self::shared::{Command, Shared};
use crate::watchdog::{Observation, StallDetector, Transition, restart_delay_ms};
use crate::{CaptureError, CaptureTarget, PickKind, PipelineEvent, PipelineOptions, PipelineStats};

const SUPERVISOR_TICK: Duration = Duration::from_millis(50);
const START_TIMEOUT: Duration = Duration::from_secs(15);

type ComposeHandle = JoinHandle<Result<(), String>>;

fn spawn_compose(
    ctx: Ctx,
    ready: Option<Sender<Result<(), CaptureError>>>,
) -> Result<ComposeHandle, CaptureError> {
    std::thread::Builder::new()
        .name("veil-capture-compose".into())
        .spawn(move || {
            match std::panic::catch_unwind(AssertUnwindSafe(|| pipeline::run(ctx, ready))) {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(e.to_string()),
                // Never echo the panic payload: keep logs free of anything
                // that could have come from the screen.
                Err(_) => Err("compose thread panicked".into()),
            }
        })
        .map_err(|e| CaptureError::Other(format!("spawn compose thread: {e}")))
}

/// Wait for a thread for at most `limit`; detach it if it doesn't finish.
fn join_within<T>(h: JoinHandle<T>, limit: Duration) -> Option<T> {
    let end = Instant::now() + limit;
    while !h.is_finished() {
        if Instant::now() >= end {
            tracing::warn!("thread did not stop in time; detaching");
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    h.join().ok()
}

fn supervise(shared: Arc<Shared>, ctx: Ctx, first: ComposeHandle) {
    let events = ctx.events.clone();
    let mut detector = StallDetector::new();
    let mut compose = Some(first);
    let mut failures: u32 = 0;
    let mut restart_at: Option<u64> = None;
    let mut warned = false;
    let mut stable_since: Option<u64> = None;
    while !shared.is_shutdown() {
        let now = now_ms();
        let finished = compose.as_ref().is_none_or(|h| h.is_finished());
        if finished {
            if let Some(h) = compose.take() {
                let why = match h.join() {
                    Ok(Ok(())) => "compose thread exited".to_string(),
                    Ok(Err(e)) => e,
                    Err(_) => "compose thread panicked".to_string(),
                };
                if shared.is_shutdown() {
                    break;
                }
                tracing::error!(reason = %why, failures, "compose thread stopped; output blacked out");
                let _ = events.send(PipelineEvent::Error(format!(
                    "capture pipeline stopped: {why}"
                )));
                restart_at = Some(now + restart_delay_ms(failures));
                failures = failures.saturating_add(1);
                stable_since = None;
            }
            if restart_at.is_some_and(|t| now >= t) && !shared.ui_poisoned.load(Ordering::SeqCst) {
                restart_at = None;
                match spawn_compose(ctx.clone(), None) {
                    Ok(h) => compose = Some(h),
                    Err(e) => {
                        tracing::error!(error = %e, "compose restart failed");
                        restart_at = Some(now + restart_delay_ms(failures));
                    }
                }
            }
        }
        let alive = compose.as_ref().is_some_and(|h| !h.is_finished())
            && !shared.ui_poisoned.load(Ordering::SeqCst);
        let fail_closed = shared.options.lock().fail_closed;
        let obs = Observation {
            now_ms: now,
            heartbeat_ms: shared.heartbeat_ms.load(Ordering::SeqCst),
            last_present_ms: shared.last_present_ms.load(Ordering::SeqCst),
            alive,
            fail_closed,
        };
        match detector.observe(obs) {
            Some(Transition::Engage(why)) => {
                shared.update_ui(|u| u.blackout = true);
                tracing::warn!(reason = why.reason(), "fail-safe engaged: output black");
                let _ = events.send(PipelineEvent::FailSafe {
                    engaged: true,
                    reason: why.reason().into(),
                });
            }
            Some(Transition::Release) => {
                shared.update_ui(|u| u.blackout = false);
                tracing::info!("fail-safe released");
                let _ = events.send(PipelineEvent::FailSafe {
                    engaged: false,
                    reason: "capture pipeline recovered".into(),
                });
                stable_since = Some(now);
            }
            None => {}
        }
        if stable_since.is_some_and(|t| now.saturating_sub(t) > 60_000) {
            failures = 0;
            stable_since = None;
        }
        if detector.warned() && !warned {
            warned = true;
            let _ = events.send(PipelineEvent::Error(
                "capture pipeline stalled; holding the last protected frame".into(),
            ));
        } else if !detector.warned() {
            warned = false;
        }
        std::thread::sleep(SUPERVISOR_TICK);
    }
    if let Some(h) = compose.take() {
        shared.wake.set();
        let _ = join_within(h, Duration::from_secs(3));
    }
}

pub struct WinPipeline {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    supervisor: Mutex<Option<JoinHandle<()>>>,
    ui: Mutex<Option<JoinHandle<()>>>,
    pick_seq: AtomicU64,
    note_seq: AtomicU64,
}

impl WinPipeline {
    pub fn new(
        options: PipelineOptions,
        events: Sender<PipelineEvent>,
        analysis: Sender<AnalysisFrame>,
    ) -> Result<Self, CaptureError> {
        let shared = Arc::new(Shared::new(options)?);
        let (ui_handle, _windows) = ui::spawn(shared.clone(), events.clone())?;
        let (tx, rx) = unbounded();
        let ctx = Ctx {
            shared: shared.clone(),
            commands: rx,
            events,
            analysis,
        };
        let stop_ui = |shared: &Shared, h: JoinHandle<()>| {
            shared.shutdown.store(true, Ordering::SeqCst);
            ui::post_quit(shared);
            let _ = join_within(h, Duration::from_secs(3));
        };
        let (ready_tx, ready_rx) = bounded(1);
        let compose = match spawn_compose(ctx.clone(), Some(ready_tx)) {
            Ok(h) => h,
            Err(e) => {
                stop_ui(&shared, ui_handle);
                return Err(e);
            }
        };
        match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                shared.wake.set();
                let _ = join_within(compose, Duration::from_secs(3));
                stop_ui(&shared, ui_handle);
                return Err(e);
            }
            Err(_) => {
                shared.shutdown.store(true, Ordering::SeqCst);
                shared.wake.set();
                let _ = join_within(compose, Duration::from_secs(3));
                stop_ui(&shared, ui_handle);
                return Err(CaptureError::Device(
                    "graphics device did not initialize".into(),
                ));
            }
        }
        let sup_shared = shared.clone();
        let supervisor = std::thread::Builder::new()
            .name("veil-capture-watchdog".into())
            .spawn(move || supervise(sup_shared, ctx, compose))
            .map_err(|e| CaptureError::Other(format!("spawn watchdog: {e}")))?;
        Ok(Self {
            shared,
            commands: tx,
            supervisor: Mutex::new(Some(supervisor)),
            ui: Mutex::new(Some(ui_handle)),
            pick_seq: AtomicU64::new(0),
            note_seq: AtomicU64::new(0),
        })
    }

    #[cfg(test)]
    pub(crate) fn shared_for_tests(&self) -> &Shared {
        &self.shared
    }

    #[cfg(test)]
    pub(crate) fn send_for_tests(&self, cmd: Command) {
        self.send(cmd);
    }

    fn send(&self, cmd: Command) {
        let _ = self.commands.send(cmd);
        self.shared.wake.set();
    }

    pub fn output_hwnd(&self) -> u64 {
        self.shared.windows.lock().output
    }

    pub fn own_windows(&self) -> Vec<u64> {
        let w = *self.shared.windows.lock();
        let mut v: Vec<u64> = [
            w.output,
            w.output_surface,
            w.output_blackout,
            w.preview,
            w.preview_surface,
            w.preview_blackout,
            w.heads_up,
        ]
        .into_iter()
        .filter(|h| *h != 0)
        .collect();
        v.extend(self.shared.overlays.lock().iter().copied());
        v
    }

    pub fn set_output_shareable(&self, shareable: bool) {
        self.shared.update_ui(|u| u.shareable = shareable);
    }

    pub fn start_capture(&self, target: CaptureTarget) -> Result<(), CaptureError> {
        if let CaptureTarget::Window { hwnd } = target
            && self.own_windows().contains(&hwnd)
        {
            return Err(CaptureError::Other(
                "can't capture Veil's own window".into(),
            ));
        }
        // Fail fast on the caller's thread for sources that don't exist.
        Source::resolve(&target)?;
        let (tx, rx) = bounded(1);
        self.send(Command::Start(target, Some(tx)));
        rx.recv_timeout(START_TIMEOUT)
            .unwrap_or_else(|_| Err(CaptureError::Other("capture start timed out".into())))
    }

    pub fn stop_capture(&self) {
        self.send(Command::Stop);
    }

    pub fn scope(&self) -> Option<Rect> {
        *self.shared.scope.lock()
    }

    pub fn latest_frame_id(&self) -> FrameId {
        self.shared.latest_frame.load(Ordering::SeqCst)
    }

    pub fn motion_span(&self, from: FrameId, to: FrameId) -> crate::motion::MotionSpan {
        self.shared.motion.lock().span(from, to)
    }

    pub fn submit_regions(&self, snapshot: RegionSnapshot) {
        self.send(Command::Regions(snapshot));
    }

    pub fn mark_verified(&self, frame: FrameId, rects: &[Rect]) {
        self.send(Command::Verified(frame, rects.to_vec()));
    }

    pub fn vouch(&self, at_ms: u64, rects: &[Rect]) {
        self.send(Command::Vouched(at_ms, rects.to_vec()));
    }

    pub fn set_options(&self, options: PipelineOptions) {
        let previous = std::mem::replace(&mut *self.shared.options.lock(), options.clone());
        let look_changed =
            previous.overlay != options.overlay || previous.reduce_motion != options.reduce_motion;
        if previous.show_preview != options.show_preview
            || previous.show_highlights != options.show_highlights
            || look_changed
        {
            self.shared.update_ui(|u| {
                if previous.show_preview != options.show_preview {
                    u.preview_visible = options.show_preview;
                }
                if previous.show_highlights != options.show_highlights {
                    u.highlights_visible = options.show_highlights;
                }
                if look_changed {
                    u.overlay = options.overlay.clone();
                    u.overlay_reduce_motion = options.reduce_motion;
                    u.overlay_rev += 1;
                }
            });
        }
        self.send(Command::Options(options));
    }

    pub fn set_panic(&self, on: bool) {
        self.shared.panic.store(on, Ordering::SeqCst);
        self.shared.wake.set();
    }

    pub fn set_paused(&self, on: bool) {
        self.shared.paused.store(on, Ordering::SeqCst);
        self.shared.wake.set();
    }

    pub fn preview_hit(&self, x: i32, y: i32) -> crate::coords::PreviewHit {
        use crate::coords::PreviewHit;
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, IsWindowVisible,
        };
        let wins = *self.shared.windows.lock();
        let (frame, surface) = (util::hwnd(wins.preview), util::hwnd(wins.preview_surface));
        if !self.shared.ui.lock().preview_visible || !unsafe { IsWindowVisible(frame) }.as_bool() {
            return PreviewHit::Outside;
        }
        let mut w = RECT::default();
        if unsafe { GetWindowRect(frame, &mut w) }.is_err() {
            // On screen, but where can't be told: a point anywhere might be
            // on it.
            return PreviewHit::Blank;
        }
        let window = Rect::new(w.left, w.top, w.right - w.left, w.bottom - w.top);
        let mut r = RECT::default();
        let mut origin = POINT::default();
        let client = unsafe {
            if IsWindowVisible(surface).as_bool()
                && GetClientRect(surface, &mut r).is_ok()
                && ClientToScreen(surface, &mut origin).as_bool()
            {
                Rect::new(origin.x, origin.y, r.right - r.left, r.bottom - r.top)
            } else {
                Rect::new(0, 0, 0, 0)
            }
        };
        let source = *self.shared.scope.lock();
        crate::coords::preview_hit(window, client, source, x, y)
    }

    pub fn set_preview_visible(&self, on: bool) {
        self.shared.update_ui(|u| u.preview_visible = on);
        self.shared.wake.set();
    }

    pub fn set_highlights_visible(&self, on: bool) {
        self.shared.update_ui(|u| u.highlights_visible = on);
        self.shared.wake.set();
    }

    pub fn begin_pick(&self, kind: PickKind) {
        let seq = self.pick_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.update_ui(|u| u.pick = Some((seq, kind)));
    }

    pub fn set_uncovered_until(&self, until_ms: Option<u64>) {
        // Through the command queue: a clear lands after the snapshot sent
        // before it.
        self.send(Command::UncoveredUntil(until_ms));
    }

    pub fn set_reveals(&self, reveals: Vec<crate::RevealWatch>) {
        self.shared
            .reveals_tripped
            .lock()
            .retain(|id| reveals.iter().any(|w| w.id == *id));
        *self.shared.reveals.lock() = reveals.clone();
        self.send(Command::Reveals(reveals));
    }

    pub fn changed_reveals(&self) -> Vec<u64> {
        self.shared.reveals_tripped.lock().clone()
    }

    pub fn set_veil_windows(&self, layers: Vec<veil_core::scene::ScreenLayer>) {
        let mut cur = self.shared.veil_layers.lock();
        if *cur == layers {
            return;
        }
        *cur = layers;
        drop(cur);
        self.shared.veil_rev.fetch_add(1, Ordering::SeqCst);
        self.shared.wake.set();
    }

    pub fn show_heads_up(&self, note: crate::heads_up::HeadsUp) {
        let seq = self.note_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.update_ui(|u| u.heads_up = Some((seq, note)));
    }

    pub fn set_analysis_gate(&self, gate: Option<Arc<veil_core::frame::AnalysisGate>>) {
        if let Some(g) = &gate {
            // Sensing wakes the compose loop when it runs out of work.
            let wake = self.shared.frame_event.clone();
            g.set_waker(Some(Box::new(move || wake.set())));
        }
        let old = std::mem::replace(&mut *self.shared.gate.lock(), gate.clone());
        if let Some(old) = old
            && !gate.as_ref().is_some_and(|g| Arc::ptr_eq(g, &old))
        {
            old.set_waker(None);
        }
        self.shared.wake.set();
    }

    pub fn recheck_all(&self) {
        self.send(Command::RecheckAll);
    }

    pub fn set_paced_areas(&self, areas: Vec<crate::pace::PacedArea>) {
        self.send(Command::Paced(areas));
    }

    pub fn read_again(&self, areas: Vec<veil_core::Rect>) {
        if !areas.is_empty() {
            self.send(Command::ReadAgain(areas));
        }
    }

    pub fn stats(&self) -> PipelineStats {
        *self.shared.stats.lock()
    }

    pub fn heartbeat_ms(&self) -> u64 {
        self.shared.heartbeat_ms.load(Ordering::SeqCst)
    }
}

impl Drop for WinPipeline {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::SeqCst);
        self.shared.wake.set();
        if let Some(h) = self.supervisor.lock().take() {
            let _ = join_within(h, Duration::from_secs(5));
        }
        if let Some(h) = self.ui.lock().take() {
            ui::post_quit(&self.shared);
            let _ = join_within(h, Duration::from_secs(3));
        }
    }
}
