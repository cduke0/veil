//! veil-sense: works out what is on screen and what might be private, for any
//! app, with no per-app setup.
//!
//! Sources (all on-device):
//! - window tracker: every top-level window, z-order, app identity, popups,
//!   notification toasts, browser autofill dropdowns, "new and not yet checked";
//! - UI Automation: password fields (also after "show password"), browser
//!   address bars (page URL for site rules), focused element bounds, and the
//!   text apps show (browser pages, Electron apps, text boxes), read exactly
//!   with its positions and run through the same detectors as OCR;
//! - OCR (Windows.Media.Ocr) on changed areas of captured frames, run through
//!   `veil_core::detect::DetectorSet`;
//! - QR codes found from the same pixels and read where possible (login and
//!   device-link codes, any other code), in the same pass as OCR.
//!
//! Output: `SenseUpdate`s for the engine, which feeds them to
//! `veil_core::policy::Policy`. Sensing never decides what the user's rules
//! are; it only reports what it sees.
//!
//! Threads (see docs/sensing.md): a window tracker with a WinEvent message
//! loop, a UI Automation worker (MTA) plus a small query thread for
//! click-to-hide, and an OCR dispatcher feeding a pool of OCR workers.
//! Nothing here logs or prints screen text, titles, URLs or pixels.

mod account_menu;
mod apptext;
mod bands;
mod classify;
mod explorer;
mod geom;
mod imageprep;
mod ocr_cache;
mod panes;
mod password;
mod private_window;
mod qr;
mod refine;
mod schedule;
mod shared;
mod textlayout;
mod tiling;
mod url;
mod veil_stack;
mod windows_state;

#[cfg(windows)]
mod win;

/// Synthetic test images (GDI-rendered fake data) for demos and tests.
#[cfg(windows)]
#[doc(hidden)]
pub mod synthetic {
    pub use crate::win::synthetic::*;
}

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crossbeam_channel::Sender;
use veil_core::Rect;
use veil_core::config::Config;
use veil_core::detect::{TextLayout, VaultMatcher};
use veil_core::frame::{AnalysisFrame, AnalysisGate, CpuImage};
use veil_core::scene::{
    Candidate, CandidateSource, FrameId, ScreenLayer, SeeThroughWindow, WindowId, WindowInfo,
};

pub use shared::{CHECK_OCR, CHECK_UIA, CHECK_UIA_TEXT, CHECK_WINDOWS};

#[derive(Debug, thiserror::Error)]
pub enum SenseError {
    #[error("not supported on this system: {0}")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone)]
pub enum SenseUpdate {
    /// Full window list (z-ordered, topmost first) whenever it changes.
    Windows(Vec<WindowInfo>),
    /// Full replacement of the live candidates from one non-OCR source
    /// (Uia or Window).
    Live {
        source: CandidateSource,
        candidates: Vec<Candidate>,
    },
    /// OCR finished for `analyzed` (desktop rects) of `frame`. Candidates
    /// replace earlier OCR candidates inside those rects.
    Ocr {
        frame: FrameId,
        analyzed: Vec<Rect>,
        candidates: Vec<Candidate>,
    },
    /// Health of each sensing source (for the self-test screen).
    Health(Vec<SenseCheck>),
    /// The focused window is a game (`Some`), or isn't any more (`None`).
    /// Sent when it changes while a scope is set, and `None` when sensing
    /// goes idle. See `veil_core::games::is_game`.
    Game(Option<WindowId>),
    /// Veil's own windows on screen and the windows above them that hide
    /// parts of them (topmost first), whenever that changes while a scope is
    /// set. For the highlight overlay, which keeps its boxes off Veil's
    /// windows (`veil_capture::Pipeline::set_veil_windows`). Geometry only.
    VeilWindows(Vec<ScreenLayer>),
    /// Areas (desktop pixels) to read again from a newer frame, whole: a QR
    /// code may lie there of which the frame just read carried only part
    /// (a finder near the edge of what was read back). Sent right after the
    /// `Ocr` update that covered its finders as "checking". Rate-limited;
    /// the engine passes it to capture (`Pipeline::read_again`).
    ReadAgain(Vec<Rect>),
    /// Windows left out of `Windows` because they don't hide what's under
    /// them (click-through and mostly transparent overlays), each with the
    /// listed window right under it, whenever that changes while a scope is
    /// set. Sent before the `Windows` of the same look at the screen. For
    /// Spotlight, which shows nothing drawn over the spotlit window.
    /// Geometry only.
    SeeThrough(Vec<SeeThroughWindow>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenseCheck {
    pub id: String,
    pub ok: bool,
    pub message: String,
}

/// Counters for the stats screen and diagnostics. Counts and timings only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SenseStats {
    /// Windows in the latest list.
    pub windows: u32,
    /// `SenseUpdate::Windows` sent so far.
    pub window_updates: u64,
    pub ocr_rounds: u64,
    pub ocr_tiles: u64,
    pub ocr_tile_failures: u64,
    pub ocr_words: u64,
    /// Megapixels handed to the engine (after scaling), cache hits excluded.
    pub ocr_megapixels: f64,
    /// Engine calls made.
    pub ocr_calls: u64,
    /// Reads answered from the result cache (same pixels as an earlier read).
    pub ocr_cache_hits: u64,
    /// Regions counted as checked without reading: the app's rule discards
    /// whatever would be found there.
    pub ocr_skipped: u64,
    /// Of `ocr_calls`: second reads of small crops, and their megapixels.
    pub ocr_refine_calls: u64,
    pub ocr_refine_megapixels: f64,
    /// Second reads answered from memory instead of the engine.
    pub ocr_refine_cached: u64,
    /// Time the engine spent recognizing, summed over workers.
    pub ocr_engine_ms: u64,
    /// Rounds by kind: changed, recheck, refresh.
    pub ocr_rounds_by_kind: [u64; 3],
    pub ocr_last_round_ms: u32,
    pub ocr_avg_round_ms: f32,
    pub ocr_candidates: u64,
    pub uia_scans: u64,
    pub uia_avg_scan_ms: f32,
    pub uia_max_scan_ms: u32,
    /// Password fields currently reported.
    pub uia_password_fields: u32,
    /// Browser windows with a known page URL.
    pub uia_urls: u32,
    /// Window reads of on-screen app text (UIA text and value patterns).
    pub uia_text_reads: u64,
    pub uia_text_avg_read_ms: f32,
    pub uia_text_max_read_ms: u32,
    pub uia_text_last_read_ms: u32,
    /// Windows whose text is being read right now.
    pub uia_text_windows: u32,
    /// Text elements (documents, edits) known in those windows.
    pub uia_text_elements: u32,
    /// Candidates currently reported from app text.
    pub uia_text_candidates: u32,
    /// UTF-16 units of text read so far (a size, never the text).
    pub uia_text_units: u64,
    /// Change events received from apps (text, structure, scroll, focus).
    pub uia_text_events: u64,
    /// Detections that couldn't be placed on screen (left to OCR).
    pub uia_text_map_failures: u64,
    /// Reads abandoned because an app didn't answer in time.
    pub uia_text_timeouts: u64,
    /// Times the reader was replaced because a call hung.
    pub uia_text_hangs: u64,
    /// Regions looked at for QR codes, their megapixels and the time it
    /// took (summed), and the codes found (each time one was seen).
    pub qr_scans: u64,
    pub qr_megapixels: f64,
    pub qr_ms: u64,
    pub qr_codes: u64,
}

pub struct Sense {
    shared: Arc<shared::Shared>,
    #[cfg(windows)]
    threads: Option<win::Threads>,
}

impl Sense {
    /// Start background threads. Sensing idles (no scanning) until `set_scope`.
    pub fn start(config: Config, updates: Sender<SenseUpdate>) -> Result<Self, SenseError> {
        #[cfg(windows)]
        {
            let (tracker_tx, tracker_rx) = crossbeam_channel::unbounded();
            let shared = Arc::new(shared::Shared::new(config, updates, tracker_tx));
            let threads = win::start(shared.clone(), tracker_rx)?;
            Ok(Self {
                shared,
                threads: Some(threads),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (config, updates);
            Err(SenseError::Unsupported(
                "veil-sense needs Windows 10 or 11".into(),
            ))
        }
    }

    pub fn set_config(&self, config: Config) {
        *self.shared.config.write() = Arc::new(config);
        self.shared.config_generation.fetch_add(1, Ordering::AcqRel);
        self.shared.notify_tracker(shared::TrackerMsg::Refresh);
    }

    /// The secrets vault's values to look for in screen and app text
    /// (`vault_secret`), or `None`. Detectors pick it up like a config
    /// change: text already read is checked again at the next refresh.
    pub fn set_vault(&self, vault: Option<Arc<VaultMatcher>>) {
        *self.shared.vault.write() = vault;
        self.shared.config_generation.fetch_add(1, Ordering::AcqRel);
        self.shared.notify_tracker(shared::TrackerMsg::Refresh);
    }

    /// What's being shared. `None` = idle. For window shares, `shared_window`
    /// is that window and `scope` its bounds.
    pub fn set_scope(&self, scope: Option<Rect>, shared_window: Option<WindowId>) {
        {
            let mut s = self.shared.scope.write();
            if s.rect == scope && s.shared_window == shared_window {
                return;
            }
            s.rect = scope;
            s.shared_window = shared_window;
            s.generation += 1;
        }
        if scope.is_none() {
            self.shared.frames.clear();
        }
        self.shared.notify_tracker(shared::TrackerMsg::Refresh);
    }

    /// Veil's own windows: never report or scan them.
    pub fn set_own_windows(&self, windows: Vec<WindowId>) {
        *self.shared.own.write() = Arc::new(windows.into_iter().collect());
        self.shared.notify_tracker(shared::TrackerMsg::Refresh);
    }

    /// Browser windows the Veil browser extension reports on right now. UI
    /// Automation leaves them alone (no address-bar reads, password-field
    /// scans or app-text reads): the engine takes their address, private
    /// mode, password fields and page text from the extension instead, so
    /// the browser can keep its accessibility tree off. OCR still reads
    /// them. Send an empty list when the extension stops reporting.
    pub fn set_extension_windows(&self, windows: Vec<WindowId>) {
        let next: std::collections::HashSet<WindowId> = windows.into_iter().collect();
        if **self.shared.extension.read() == next {
            return;
        }
        *self.shared.extension.write() = Arc::new(next);
    }

    /// Pixels to OCR. Latest wins if OCR is busy (the capture side accumulates
    /// dirty areas, so nothing is skipped).
    pub fn submit_frame(&self, frame: AnalysisFrame) {
        if self.shared.scope().rect.is_none() {
            return;
        }
        self.shared.frames.submit(frame);
    }

    /// Tells capture whether pixels handed over now would be read now (see
    /// [`AnalysisGate`]). Give it to the pipeline so it reads pixels back
    /// only when OCR is ready for them.
    pub fn analysis_gate(&self) -> Arc<AnalysisGate> {
        self.shared.frames.gate()
    }

    /// Top-level window at a desktop point (for click-to-hide).
    pub fn window_at(&self, x: i32, y: i32) -> Option<WindowInfo> {
        self.shared
            .windows()
            .iter()
            .find(|w| w.rect.contains_point(x, y))
            .cloned()
    }

    /// Bounds of the UI element at a desktop point (for click-to-hide).
    pub fn element_rect_at(&self, x: i32, y: i32) -> Option<Rect> {
        #[cfg(windows)]
        {
            let window = self.window_at(x, y)?;
            self.threads.as_ref()?.element_rect_at(x, y, &window)
        }
        #[cfg(not(windows))]
        {
            let _ = (x, y);
            None
        }
    }

    /// The most recent foreground window not belonging to `exclude_pids`
    /// (Discord, Veil). Used by "hide this app or site".
    pub fn last_foreground(&self, exclude_pids: &[u32]) -> Option<WindowInfo> {
        let current = self.shared.windows();
        let own = self.shared.own_windows();
        let state = self.shared.tracker_state.lock();
        state
            .last_foreground(exclude_pids, &current, |id| {
                !own.contains(&id) && window_alive(id)
            })
            .filter(|w| !own.contains(&w.id))
    }

    /// `veil_core::clock::now_ms()` of the last time the sensing threads made
    /// progress (even with nothing new to report). The engine watchdog fails
    /// closed if this stops advancing while a session is live.
    pub fn heartbeat_ms(&self) -> u64 {
        self.shared.heartbeat_ms()
    }

    /// Latest health checks (the same list `SenseUpdate::Health` carries).
    pub fn health(&self) -> Vec<SenseCheck> {
        self.shared.health()
    }

    /// Counters and timings for diagnostics. No content.
    pub fn stats(&self) -> SenseStats {
        self.shared.stats_snapshot()
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        #[cfg(windows)]
        if let Some(threads) = self.threads.take() {
            threads.stop(&self.shared);
        }
    }
}

impl Drop for Sense {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// When a top-level window last appeared, went, moved, was minimized or
/// restored, or came to the front (`veil_core::clock`; a title change
/// doesn't count), as the running [`Sense`]'s window tracker saw it.
/// `u64::MAX` when that isn't known (no scope set, or Windows refused some of
/// the event hooks): assume it was just now.
pub fn last_window_change_ms() -> u64 {
    #[cfg(windows)]
    {
        win::last_window_change_ms()
    }
    #[cfg(not(windows))]
    {
        u64::MAX
    }
}

#[cfg(windows)]
fn window_alive(id: WindowId) -> bool {
    win::util::window_alive(id)
}

#[cfg(not(windows))]
fn window_alive(_id: WindowId) -> bool {
    false
}

/// Read the text in an image with the Windows OCR engine, once, on the
/// calling thread. `origin` is the desktop position of the image's top-left;
/// word rects in the result are desktop pixels. Uses the same preparation,
/// tiling and line building as live sensing. For diagnostics, practice mode
/// and tests; the result contains screen text, so never log it.
///
/// Returns `SenseError::Unsupported` when no OCR language is installed.
pub fn ocr_image(image: &CpuImage, origin: (i32, i32)) -> Result<TextLayout, SenseError> {
    #[cfg(windows)]
    {
        win::ocr::recognize_image_once(image, origin)
    }
    #[cfg(not(windows))]
    {
        let _ = (image, origin);
        Err(SenseError::Unsupported("Windows OCR needs Windows".into()))
    }
}
