//! veil-capture: the frame pipeline.
//!
//! ```text
//! real source (monitor/window) --WGC--> holdback ring --compositor--> output window
//!                                   \--> tile change map --> AnalysisFrame --> (engine -> veil-sense OCR)
//! ```
//!
//! Discord never captures the real source. It captures Veil's **output
//! window** (`Pipeline::output_source_id`), which only ever shows composited,
//! protected frames, a black standby card, the pause card or the panic frame.
//! If anything stalls, the output window keeps showing the last safe frame or
//! goes black (fail closed). See docs/architecture.md and docs/capture.md.
//!
//! The public API below is consumed by veil-engine: keep signatures stable
//! (add, don't rename/remove; report any change).
//!
//! Pure logic (tile math, temporal model, holdback scheduling, coordinate
//! mapping, source-id parsing, watchdog, analysis batching) lives in the
//! platform-independent modules below and is unit-tested. The Windows
//! implementation is in the private `win` module.

pub mod analysis;
pub mod coords;
pub mod delay;
pub mod heads_up;
pub mod highlight_style;
pub mod holdback;
pub mod motion;
pub mod overlay_clip;
pub mod pace;
pub mod pause_image;
pub mod pick;
pub mod pointer;
pub mod reveal_watch;
pub mod source;
pub mod stats;
pub mod still;
pub mod style;
pub mod sweep;
pub mod temporal;
pub mod tiles;
pub mod watchdog;

#[cfg(windows)]
mod win;

/// Frame grabbing for manual integration tests in other crates. Not part of
/// the product API.
#[cfg(windows)]
#[doc(hidden)]
pub mod testkit {
    pub use crate::win::testkit::*;
}

pub use heads_up::HeadsUp;
pub use reveal_watch::RevealWatch;
pub use source::{CaptureTarget, resolve_source_id};

use crossbeam_channel::Sender;
use std::sync::Arc;
use veil_core::Rect;
use veil_core::config::{ColorScheme, OverlayConfig, PanicMode, StyleConfig};

use veil_core::frame::{AnalysisFrame, AnalysisGate};
use veil_core::scene::{FrameId, RegionSnapshot, ScreenLayer};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("source not found: {0}")]
    SourceNotFound(String),
    #[error("capture is not supported on this system: {0}")]
    Unsupported(String),
    #[error("graphics device error: {0}")]
    Device(String),
    #[error("{0}")]
    Other(String),
}

/// Everything the pipeline needs from the user's config. Updated live.
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineOptions {
    pub style: StyleConfig,
    /// The theme labels and solid blocks follow when `style.match_theme` is
    /// on. The engine resolves it (Discord's during a protected Go Live,
    /// else the app's or Windows'); nothing else reads it.
    pub scheme: ColorScheme,
    /// Frames are held this long before output so checks can catch up.
    /// With an adaptive delay, the shortest delay.
    pub holdback_ms: u32,
    /// The longest the delay may grow to while checks are slow
    /// (`stream.maxDelayMs`); equal to `holdback_ms` for a fixed delay.
    pub max_delay_ms: u32,
    pub panic_mode: PanicMode,
    /// If the pipeline or sensing stalls, freeze/black (true) or keep streaming (false).
    pub fail_closed: bool,
    pub pause_text: String,
    /// A smaller line under `pause_text` (`stream.pauseDetail`).
    pub pause_detail: String,
    /// The user's own pause picture, when they chose one and it's switched
    /// on (`stream.pauseImage`).
    pub pause_image: Option<pause_image::PauseImage>,
    pub show_preview: bool,
    pub show_highlights: bool,
    /// How the private highlight overlay looks (`viewer.overlay`). Only the
    /// user's own screen; never the stream. Its `show` field is the engine's
    /// business (it decides `show_highlights`).
    pub overlay: OverlayConfig,
    /// The app's reduce-motion setting (`app.reduceMotion`); `None` follows
    /// Windows' "Animation effects".
    pub reduce_motion: Option<bool>,
    /// Shortest time between two captured frames taken in, microseconds
    /// (`performance.maxFps`); 0 takes every frame the display produces.
    pub frame_interval_us: u64,
    /// How often constantly moving content is sent for reading again while
    /// it keeps moving, ms (`performance.motionCheckMs`); 0 = every change.
    pub motion_check_ms: u32,
}

impl PipelineOptions {
    /// The options a user config implies.
    pub fn from_config(config: &veil_core::Config) -> Self {
        Self {
            style: config.style.clone(),
            scheme: config.app.theme.scheme(None),
            holdback_ms: config.stream.delay_range_ms().0,
            max_delay_ms: config.stream.delay_range_ms().1,
            panic_mode: config.stream.panic_mode,
            fail_closed: config.stream.fail_closed,
            pause_text: config.stream.pause_text.clone(),
            pause_detail: config.stream.pause_detail.clone(),
            // Pictures are loaded by the engine, never from config alone.
            pause_image: None,
            show_preview: config.viewer.preview,
            show_highlights: config.viewer.highlights,
            overlay: config.viewer.overlay.clone(),
            reduce_motion: config.app.reduce_motion,
            frame_interval_us: config.performance.frame_interval_us(),
            motion_check_ms: config.performance.motion_check_ms,
        }
    }
}

impl Default for PipelineOptions {
    fn default() -> Self {
        Self::from_config(&veil_core::Config::default())
    }
}

#[derive(Debug, Clone)]
pub enum PipelineEvent {
    /// The captured source moved or resized (desktop rect).
    SourceMoved(Rect),
    /// The captured window closed or the monitor went away.
    SourceLost,
    /// Fail-closed engaged / released (watchdog inside the pipeline).
    FailSafe {
        engaged: bool,
        reason: String,
    },
    /// Result of `begin_pick`.
    Pick(PickOutcome),
    /// New content showed up under these revealed things (ids from
    /// [`RevealWatch`]): capture covers them again from now on. Sent once
    /// per watch.
    RevealsChanged(Vec<u64>),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    Click,
    Box,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickOutcome {
    /// User clicked at this desktop point (engine resolves window/element via veil-sense).
    Point {
        x: i32,
        y: i32,
    },
    /// User dragged this desktop rect.
    Rect(Rect),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PipelineStats {
    pub fps: f32,
    pub latency_ms: f32,
    pub dropped_frames: u64,
    /// Engine clock (ms) of the last frame presented to the output window.
    pub last_present_ms: u64,
    /// Work done since the pipeline started (diagnostics).
    pub work: WorkCounters,
    /// How long taking a captured frame in took, over the last frames.
    pub capture_us: TimePercentiles,
    /// How long composing a frame and presenting it took, over the last
    /// frames.
    pub compose_us: TimePercentiles,
    /// Time the output showed at least one "checking" cover (`Unverified`),
    /// summed since the pipeline started, in ms.
    pub checking_ms: u64,
    /// The stream delay in use now, ms: `holdback_ms`, or what the adaptive
    /// delay has moved to.
    pub delay_ms: u32,
}

/// The median and 95th percentile of recent timings, in microseconds
/// (0 before there are any).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimePercentiles {
    pub p50_us: u32,
    pub p95_us: u32,
}

/// How much the compose thread has done since it started. Counts only, for
/// performance diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WorkCounters {
    /// Loop iterations (wake-ups).
    pub loops: u64,
    /// Captured frames taken into the ring.
    pub frames: u64,
    /// Captured frames skipped by the frame-rate limit.
    pub frames_skipped: u64,
    /// Frames composed (covers drawn).
    pub composed: u64,
    /// Presents to the output window.
    pub presents: u64,
    /// Highlight overlay drawings.
    pub overlay_draws: u64,
    /// Analysis frames read back for OCR, by kind: changed, recheck, refresh.
    pub analysis_frames: [u64; 3],
    /// Pixels in those frames.
    pub analysis_pixels: [u64; 3],
    /// Frame-to-frame comparisons that came back, and how many of them
    /// showed a scroll or other rigid move.
    pub diffs: u64,
    pub diffs_moved: u64,
    /// Tiles that changed, summed over those comparisons; the ones that were
    /// only the mouse pointer; the ones that needed reading; and of those,
    /// the ones in constantly moving content (read at a steadier pace).
    pub tiles_changed: u64,
    pub tiles_pointer: u64,
    pub tiles_to_read: u64,
    pub tiles_animated: u64,
    /// Of `tiles_to_read`, the ones whose pixels prove a moving picture
    /// (nearly all of the tile changes): what game mode and skipping videos
    /// and gameplay may read less often.
    pub tiles_picture: u64,
    /// Moving pictures where something new came to rest
    /// ([`crate::still`]): read at once instead of at their pace.
    pub tiles_fresh: u64,
    /// Tiles sent for reading: ordinary changes, moving pictures at the end
    /// of an interval, moving pictures that came to rest.
    pub tiles_sent: [u64; 3],
}

pub struct Pipeline {
    #[cfg(windows)]
    inner: win::WinPipeline,
    #[cfg(not(windows))]
    _private: (),
}

impl Pipeline {
    /// Create the device, the (standby) output window, the preview window and
    /// the highlight overlay. The output window shows a black "Starting
    /// protected stream" card until `start_capture` delivers safe frames.
    ///
    /// - `events`: pipeline events for the engine.
    /// - `analysis`: CPU pixels of changed areas for OCR. The pipeline uses
    ///   `try_send` (bounded channel, capacity 1 recommended) and accumulates
    ///   dirty areas until a send succeeds, so OCR always sees everything that changed.
    ///
    /// The output only shows captured frames after the first
    /// `submit_regions` that follows `start_capture`: until the policy has
    /// spoken there is nothing safe to show.
    pub fn new(
        options: PipelineOptions,
        events: Sender<PipelineEvent>,
        analysis: Sender<AnalysisFrame>,
    ) -> Result<Self, CaptureError> {
        #[cfg(windows)]
        {
            Ok(Self {
                inner: win::WinPipeline::new(options, events, analysis)?,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (options, events, analysis);
            Err(CaptureError::Unsupported(
                "veil-capture needs Windows".into(),
            ))
        }
    }

    /// HWND of the output window, as an integer.
    pub fn output_hwnd(&self) -> u64 {
        #[cfg(windows)]
        {
            self.inner.output_hwnd()
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    /// The id Discord should capture: "window:<hwnd>:0".
    pub fn output_source_id(&self) -> String {
        format!("window:{}:0", self.output_hwnd())
    }

    /// HWNDs of all Veil-owned windows (output, preview, overlays, heads-up
    /// note) so sensing and policy can ignore them.
    pub fn own_windows(&self) -> Vec<u64> {
        #[cfg(windows)]
        {
            self.inner.own_windows()
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }

    /// `true` for standalone sessions started from the Veil app: the output
    /// window becomes a normal, shareable top-level window (taskbar button,
    /// app icon, listed by Zoom/Teams/OBS window pickers) while staying off the
    /// shared area. `false` (Discord sessions): hidden tool window.
    pub fn set_output_shareable(&self, shareable: bool) {
        #[cfg(windows)]
        self.inner.set_output_shareable(shareable);
        #[cfg(not(windows))]
        let _ = shareable;
    }

    /// Start (or switch) capturing the real source.
    pub fn start_capture(&self, target: CaptureTarget) -> Result<(), CaptureError> {
        #[cfg(windows)]
        {
            self.inner.start_capture(target)
        }
        #[cfg(not(windows))]
        {
            let _ = target;
            Err(CaptureError::Unsupported(
                "veil-capture needs Windows".into(),
            ))
        }
    }

    /// Stop capturing; the output window returns to the black standby card.
    pub fn stop_capture(&self) {
        #[cfg(windows)]
        self.inner.stop_capture();
    }

    /// Desktop rect of the source being captured right now.
    pub fn scope(&self) -> Option<Rect> {
        #[cfg(windows)]
        {
            self.inner.scope()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Newest captured frame whose change detection is done (0 before the
    /// first frame). Stamp live inputs with it.
    pub fn latest_frame_id(&self) -> FrameId {
        #[cfg(windows)]
        {
            self.inner.latest_frame_id()
        }
        #[cfg(not(windows))]
        {
            0
        }
    }

    /// Rigid moves (scrolling) of the captured content after frame `from` up
    /// to `to`, desktop pixels. Use it to keep content read from an older
    /// frame on the content (see "Motion" in docs/architecture.md).
    pub fn motion_span(&self, from: FrameId, to: FrameId) -> motion::MotionSpan {
        #[cfg(windows)]
        {
            self.inner.motion_span(from, to)
        }
        #[cfg(not(windows))]
        {
            let _ = (from, to);
            motion::MotionSpan::default()
        }
    }

    /// New regions from the policy. See "Temporal model" in docs/architecture.md
    /// for how snapshots apply to held-back frames.
    pub fn submit_regions(&self, snapshot: RegionSnapshot) {
        #[cfg(windows)]
        self.inner.submit_regions(snapshot);
        #[cfg(not(windows))]
        let _ = snapshot;
    }

    /// OCR finished for `rects` as of `frame`: those tiles count as checked
    /// for every frame up to and including `frame`.
    pub fn mark_verified(&self, frame: FrameId, rects: &[Rect]) {
        #[cfg(windows)]
        self.inner.mark_verified(frame, rects);
        #[cfg(not(windows))]
        let _ = (frame, rects);
    }

    /// The browser extension read these areas (desktop pixels) as they were
    /// at `at_ms` (engine clock): their tiles count as checked for every
    /// frame captured by then, and nothing waits to be read in them. Send
    /// it after the regions that cover what the extension found.
    pub fn vouch(&self, at_ms: u64, rects: &[Rect]) {
        #[cfg(windows)]
        self.inner.vouch(at_ms, rects);
        #[cfg(not(windows))]
        let _ = (at_ms, rects);
    }

    /// What the user revealed (click to reveal), each with the frame its
    /// pixels were read at. Capture covers one again on its own as soon as
    /// new content shows up under it (see `reveal_watch`). Send it before
    /// the snapshot that lifts their covers.
    pub fn set_reveals(&self, reveals: Vec<RevealWatch>) {
        #[cfg(windows)]
        self.inner.set_reveals(reveals);
        #[cfg(not(windows))]
        let _ = reveals;
    }

    /// Ids of the revealed things capture covered again (new content under
    /// them), among the current [`Self::set_reveals`] list. Up to date with
    /// every frame read back for analysis so far.
    pub fn changed_reveals(&self) -> Vec<u64> {
        #[cfg(windows)]
        {
            self.inner.changed_reveals()
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    }

    pub fn set_options(&self, options: PipelineOptions) {
        #[cfg(windows)]
        self.inner.set_options(options);
        #[cfg(not(windows))]
        let _ = options;
    }

    /// Veil's own windows on screen and the ordinary windows above them,
    /// topmost first (sensing's `SenseUpdate::VeilWindows`). The highlight
    /// overlay leaves its boxes off wherever a Veil window is what the user
    /// sees (it follows their live positions, see `overlay_clip`). Only the
    /// user's overlay changes; what viewers get is untouched.
    pub fn set_veil_windows(&self, layers: Vec<ScreenLayer>) {
        #[cfg(windows)]
        self.inner.set_veil_windows(layers);
        #[cfg(not(windows))]
        let _ = layers;
    }

    /// Show a heads-up note on the user's own screen: excluded from capture
    /// (never shown if that fails), click-through, never activated. A note
    /// while one is up replaces it. Notes are skipped while an exclusive
    /// full-screen game or presentation mode runs. Rate limiting is the
    /// caller's job.
    pub fn show_heads_up(&self, note: HeadsUp) {
        #[cfg(windows)]
        self.inner.show_heads_up(note);
        #[cfg(not(windows))]
        let _ = note;
    }

    /// Sensing's gate (`veil_sense::Sense::analysis_gate`): with it, pixels
    /// are read back for OCR only when OCR is ready to read them, instead of
    /// as fast as the analysis channel takes them. `None` goes back to that.
    pub fn set_analysis_gate(&self, gate: Option<Arc<AnalysisGate>>) {
        #[cfg(windows)]
        self.inner.set_analysis_gate(gate);
        #[cfg(not(windows))]
        let _ = gate;
    }

    /// What decides which text is private changed (rules, word lists,
    /// categories): have everything on screen read again soon. Cheap where
    /// nothing changed on screen: sensing remembers what it read.
    pub fn recheck_all(&self) {
        #[cfg(windows)]
        self.inner.recheck_all();
    }

    /// Areas (desktop pixels) whose moving pictures are read at a pace of
    /// their own: game mode and skip videos and gameplay (see [`pace`] and
    /// `veil_core::games::paced_areas`). Replaces the previous set; empty
    /// reads everything as usual. An area only applies to tiles wholly
    /// inside it whose pixels prove a moving picture, never inside a pending
    /// area.
    pub fn set_paced_areas(&self, areas: Vec<pace::PacedArea>) {
        #[cfg(windows)]
        self.inner.set_paced_areas(areas);
        #[cfg(not(windows))]
        let _ = areas;
    }

    /// Read these areas (desktop pixels) again, whole, from a newer frame:
    /// sensing saw part of a QR code there (`SenseUpdate::ReadAgain`). They
    /// are read after changed content and before a refresh band, one per
    /// readback, checked already or not. Nothing on screen changes: it is
    /// one more look.
    pub fn read_again(&self, areas: Vec<Rect>) {
        #[cfg(windows)]
        self.inner.read_again(areas);
        #[cfg(not(windows))]
        let _ = areas;
    }

    pub fn set_panic(&self, on: bool) {
        #[cfg(windows)]
        self.inner.set_panic(on);
        #[cfg(not(windows))]
        let _ = on;
    }

    pub fn set_paused(&self, on: bool) {
        #[cfg(windows)]
        self.inner.set_paused(on);
        #[cfg(not(windows))]
        let _ = on;
    }

    /// While protection is off (the engine submits snapshots that cover
    /// nothing): the time (engine clock, ms) past which capture must not
    /// trust them any more. Past it the output is black until this is
    /// cleared (`None`), which the engine does with the first snapshot after
    /// protection is back on. A stuck engine can't keep a stream uncovered.
    pub fn set_uncovered_until(&self, until_ms: Option<u64>) {
        #[cfg(windows)]
        self.inner.set_uncovered_until(until_ms);
        #[cfg(not(windows))]
        let _ = until_ms;
    }

    pub fn set_preview_visible(&self, on: bool) {
        #[cfg(windows)]
        self.inner.set_preview_visible(on);
        #[cfg(not(windows))]
        let _ = on;
    }

    /// A desktop point the user picked on the viewer preview (it shows the
    /// stream letterboxed) to the desktop point it shows, so picking in the
    /// preview works like picking on the screen. `None` when the point isn't
    /// on the preview's picture, or the preview is hidden.
    pub fn preview_hit(&self, x: i32, y: i32) -> coords::PreviewHit {
        #[cfg(windows)]
        {
            self.inner.preview_hit(x, y)
        }
        #[cfg(not(windows))]
        {
            let _ = (x, y);
            coords::PreviewHit::Outside
        }
    }

    pub fn set_highlights_visible(&self, on: bool) {
        #[cfg(windows)]
        self.inner.set_highlights_visible(on);
        #[cfg(not(windows))]
        let _ = on;
    }

    /// Enter click-to-hide / drag-a-box mode on the user's screen (never shown
    /// on the stream). The outcome arrives as `PipelineEvent::Pick`.
    pub fn begin_pick(&self, kind: PickKind) {
        #[cfg(windows)]
        self.inner.begin_pick(kind);
        #[cfg(not(windows))]
        let _ = kind;
    }

    pub fn stats(&self) -> PipelineStats {
        #[cfg(windows)]
        {
            self.inner.stats()
        }
        #[cfg(not(windows))]
        {
            PipelineStats::default()
        }
    }

    /// Engine clock (ms) of the last pipeline heartbeat, for the engine watchdog.
    pub fn heartbeat_ms(&self) -> u64 {
        #[cfg(windows)]
        {
            self.inner.heartbeat_ms()
        }
        #[cfg(not(windows))]
        {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Pipeline>();
    }

    #[test]
    fn options_follow_config() {
        let mut cfg = veil_core::Config::default();
        cfg.stream.holdback_ms = 250;
        cfg.viewer.preview = false;
        let o = PipelineOptions::from_config(&cfg);
        assert_eq!(o.holdback_ms, 250);
        assert!(!o.show_preview);
        assert!(o.fail_closed);
        assert_eq!(PipelineOptions::default().holdback_ms, 100);
        cfg.viewer.overlay.style = veil_core::config::OverlayStyle::Corners;
        cfg.app.reduce_motion = Some(true);
        let o = PipelineOptions::from_config(&cfg);
        assert_eq!(o.overlay.style, veil_core::config::OverlayStyle::Corners);
        assert_eq!(o.reduce_motion, Some(true));
    }
}
