//! State shared between the public `Pipeline` handle, the compose thread,
//! the window (UI) thread and the supervisor.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;
use veil_core::Rect;
use veil_core::frame::AnalysisGate;
use veil_core::scene::{FrameId, RegionSnapshot, ScreenLayer};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::util::{Event, hwnd};
use crate::heads_up::HeadsUp;
use crate::motion::MotionLog;
use crate::{CaptureError, CaptureTarget, PickKind, PipelineOptions, PipelineStats};

pub const WM_VEIL_SYNC: u32 = WM_APP + 1;
pub const WM_VEIL_QUIT: u32 = WM_APP + 2;
pub const WM_VEIL_PICK_ESC: u32 = WM_APP + 3;
pub const WM_VEIL_DISPLAY: u32 = WM_APP + 4;

/// The next frame id, shared by every pipeline in the process (see
/// [`Shared::next_frame_id`]).
static NEXT_FRAME_ID: AtomicU64 = AtomicU64::new(1);

/// Handles of the windows the UI thread created (as integers).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiWindows {
    /// Message-only window that receives commands for the UI thread.
    pub controller: u64,
    pub output: u64,
    /// Child of `output` carrying the swapchain.
    pub output_surface: u64,
    /// Child of `output` shown on top of the surface to black it out.
    pub output_blackout: u64,
    pub preview: u64,
    pub preview_surface: u64,
    pub preview_blackout: u64,
    /// The heads-up note window (0 when it couldn't be excluded from
    /// capture: then notes are never shown).
    pub heads_up: u64,
}

/// One highlight outline, desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Highlight {
    pub rect: Rect,
    /// Covered because it changed and isn't checked yet.
    pub unverified: bool,
    pub category: veil_core::Category,
}

/// What the UI thread should make true. Written by anyone, applied by the
/// UI thread on `WM_VEIL_SYNC`.
#[derive(Debug, Clone, Default)]
pub struct UiDesired {
    pub preview_visible: bool,
    pub highlights_visible: bool,
    pub shareable: bool,
    /// Output window client size (the source size).
    pub output_size: (u32, u32),
    /// Watchdog black-out of the output (and preview).
    pub blackout: bool,
    /// The overlay's look (`viewer.overlay`) and the app's reduce-motion
    /// preference (`None` follows Windows), bumped by `overlay_rev` (also
    /// when Windows' animation setting changes).
    pub overlay: veil_core::config::OverlayConfig,
    pub overlay_reduce_motion: Option<bool>,
    pub overlay_rev: u64,
    /// Latest pick request: (sequence number, kind).
    pub pick: Option<(u64, PickKind)>,
    /// Latest heads-up note: (sequence number, note).
    pub heads_up: Option<(u64, HeadsUp)>,
}

pub enum Command {
    Start(
        CaptureTarget,
        Option<crossbeam_channel::Sender<Result<(), CaptureError>>>,
    ),
    Stop,
    Regions(RegionSnapshot),
    Verified(FrameId, Vec<Rect>),
    /// The browser extension read these desktop rects as of this engine
    /// time (see `Pipeline::vouch`).
    Vouched(u64, Vec<Rect>),
    Options(PipelineOptions),
    /// Read everything again soon (the rules changed).
    RecheckAll,
    /// Moving pictures read at a pace of their own (desktop areas).
    Paced(Vec<crate::pace::PacedArea>),
    /// Read these desktop areas again, whole (a QR code seen in part).
    ReadAgain(Vec<Rect>),
    /// What the user revealed (see `reveal_watch`).
    Reveals(Vec<crate::RevealWatch>),
    /// Protection is off until then (engine clock, ms); `None`: it isn't.
    UncoveredUntil(Option<u64>),
    /// Test only: block the compose loop for this many ms (simulated stall).
    #[cfg(test)]
    Stall(u64),
    /// Test only: panic inside the compose thread.
    #[cfg(test)]
    Crash,
}

pub struct Shared {
    pub options: Mutex<PipelineOptions>,
    pub panic: AtomicBool,
    pub paused: AtomicBool,
    pub heartbeat_ms: AtomicU64,
    pub last_present_ms: AtomicU64,
    /// Newest frame whose change detection (and motion) is done. Live inputs
    /// are stamped with it, so the motion log always reaches their stamp.
    pub latest_frame: AtomicU64,
    /// Recent motion, desktop pixels.
    pub motion: Mutex<MotionLog>,
    pub scope: Mutex<Option<Rect>>,
    pub stats: Mutex<PipelineStats>,
    /// The capture the user asked for (re-applied after a compose restart).
    pub target: Mutex<Option<CaptureTarget>>,
    pub shutdown: AtomicBool,
    /// A window procedure panicked: the UI thread can't be trusted any more.
    pub ui_poisoned: AtomicBool,
    pub windows: Mutex<UiWindows>,
    pub overlays: Mutex<Vec<u64>>,
    /// Highlight overlay windows (hwnd, desktop rect, DPI scale), drawn by
    /// the compose thread.
    pub highlight_windows: Mutex<Vec<(u64, Rect, f32)>>,
    /// Highlight overlay redraws so far.
    pub overlay_frames: AtomicU64,
    /// Veil's windows and what's above them, from sensing (topmost first),
    /// bumped by `veil_rev`. Kept here so a restarted compose thread has it.
    pub veil_layers: Mutex<Vec<ScreenLayer>>,
    pub veil_rev: AtomicU64,
    /// What the user revealed, kept here so a restarted compose thread
    /// watches it too, and the ids capture covered again.
    pub reveals: Mutex<Vec<crate::RevealWatch>>,
    pub reveals_tripped: Mutex<Vec<u64>>,
    /// The UI thread moved, showed or hid one of its own Veil windows: the
    /// overlay's clip is looked at again at once.
    pub veil_poke: AtomicBool,
    /// Every overlay drawing worked out, for tests that measure it.
    #[cfg(test)]
    pub overlay_trace: Mutex<Vec<OverlayTrace>>,
    pub ui: Mutex<UiDesired>,
    /// Sensing's analysis gate, when the engine handed one over.
    pub gate: Mutex<Option<Arc<AnalysisGate>>>,
    /// Wakes the compose loop (commands, flag changes).
    pub wake: Event,
    /// Signalled by WGC when a frame arrives.
    pub frame_event: Arc<Event>,
}

/// One overlay drawing (desktop pixels), for tests.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct OverlayTrace {
    /// Where Veil's own windows were kept clear (desktop pixels).
    pub clip: Vec<Rect>,
    /// The time it aimed for (engine ms): when it would be on screen, and
    /// what it actually aimed for (earlier once the source went quiet).
    pub target: u64,
    pub aimed: u64,
    /// Capture times of the frame it was worked out from and the newest.
    pub frame_ms: Option<u64>,
    pub newest_ms: Option<u64>,
    /// What was drawn.
    pub drawn: Vec<Rect>,
    /// The same without carrying moving content ahead.
    pub unpredicted: Vec<Rect>,
}

impl Shared {
    pub fn new(options: PipelineOptions) -> Result<Self, CaptureError> {
        let ui = UiDesired {
            preview_visible: options.show_preview,
            highlights_visible: options.show_highlights,
            overlay: options.overlay.clone(),
            overlay_reduce_motion: options.reduce_motion,
            overlay_rev: 1,
            ..Default::default()
        };
        Ok(Self {
            options: Mutex::new(options),
            panic: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            heartbeat_ms: AtomicU64::new(veil_core::clock::now_ms()),
            last_present_ms: AtomicU64::new(0),
            latest_frame: AtomicU64::new(0),
            motion: Mutex::new(MotionLog::default()),
            scope: Mutex::new(None),
            stats: Mutex::new(PipelineStats::default()),
            target: Mutex::new(None),
            shutdown: AtomicBool::new(false),
            ui_poisoned: AtomicBool::new(false),
            windows: Mutex::new(UiWindows::default()),
            overlays: Mutex::new(Vec::new()),
            highlight_windows: Mutex::new(Vec::new()),
            overlay_frames: AtomicU64::new(0),
            veil_layers: Mutex::new(Vec::new()),
            veil_rev: AtomicU64::new(0),
            reveals: Mutex::new(Vec::new()),
            reveals_tripped: Mutex::new(Vec::new()),
            veil_poke: AtomicBool::new(false),
            #[cfg(test)]
            overlay_trace: Mutex::new(Vec::new()),
            ui: Mutex::new(ui),
            gate: Mutex::new(None),
            wake: Event::new()?,
            frame_event: Arc::new(Event::new()?),
        })
    }

    /// Frame ids stay monotonic for the process's lifetime: across capture
    /// switches, compose-thread restarts and pipelines. The engine releases
    /// capture while idle and builds a new pipeline later; a late check of an
    /// old pipeline's frame must never land on a new pipeline's frame of the
    /// same number, and snapshot stamps must keep growing.
    pub fn next_frame_id(&self) -> FrameId {
        NEXT_FRAME_ID.fetch_add(1, Ordering::SeqCst)
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    /// Ask the UI thread to apply `ui`.
    pub fn post_ui(&self) {
        self.post_ui_msg(WM_VEIL_SYNC);
    }

    pub fn post_ui_msg(&self, msg: u32) {
        let c = self.windows.lock().controller;
        if c != 0 {
            unsafe {
                let _ = PostMessageW(Some(hwnd(c)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn update_ui(&self, f: impl FnOnce(&mut UiDesired)) {
        f(&mut self.ui.lock());
        self.post_ui();
    }

    /// One of Veil's own windows moved, showed or hid (UI thread).
    pub fn poke_veil_windows(&self) {
        self.veil_poke.store(true, Ordering::SeqCst);
        self.wake.set();
    }
}
