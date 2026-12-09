//! What the sensing layer reports about the screen, and what the policy turns
//! it into. Shared by veil-sense (producer), veil-core::policy (consumer) and
//! veil-capture (draws `Region`s).
//!
//! Privacy invariant: none of these types carry the matched text. Detectors see
//! text; everything downstream only sees rectangles and categories.

use serde::{Deserialize, Serialize};

use crate::category::Category;
use crate::geometry::Rect;

/// Monotonic id of a captured frame (assigned by veil-capture, starts at 1).
pub type FrameId = u64;

/// A native window handle as an integer (HWND on Windows).
pub type WindowId = u64;

/// Who an on-screen window belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppIdentity {
    /// Lowercase executable file name, e.g. "chrome.exe".
    pub exe: String,
    /// Window title. May itself be sensitive: never log it.
    pub title: String,
    /// Win32 window class, e.g. "Chrome_WidgetWin_1".
    pub class: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    #[default]
    Normal,
    /// Owned popups, dropdowns, context menus, tooltips.
    Popup,
    /// A Windows notification toast (from any app).
    Toast,
    /// A browser autofill / saved-credential dropdown.
    AutofillPopup,
    /// One of Veil's own windows (output, preview, overlay). Never captured or scanned.
    VeilOwn,
}

/// One top-level window visible on the desktop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: WindowId,
    pub pid: u32,
    /// Visible bounds (DWM extended frame bounds), desktop physical pixels.
    pub rect: Rect,
    /// 0 = topmost. Lower z draws over higher z.
    pub z: u32,
    pub app: AppIdentity,
    pub kind: WindowKind,
    /// Current page URL for browser windows, when UI Automation can read it.
    pub url: Option<String>,
    /// Private browsing (Incognito, InPrivate...) for browser windows. Only
    /// worked out while `hidePrivateWindows` is on; `No` otherwise.
    #[serde(default)]
    pub private_browsing: PrivateBrowsing,
    /// Is this the foreground window?
    pub foreground: bool,
    /// Sensing has completed at least one full scan of this window's current
    /// content. `false` for windows that just appeared: "when in doubt, hide".
    pub verified: bool,
    /// Milliseconds (engine clock) when the window was first seen.
    pub first_seen_ms: u64,
}

/// One window in the stack around Veil's own windows, for the private
/// highlight overlay: Veil's windows (app, preview, heads-up notes) and the
/// ordinary windows above them that hide part of them. Lists are topmost
/// first. Geometry only: never captured, scanned or logged beyond counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenLayer {
    pub id: WindowId,
    /// Visible bounds (DWM extended frame bounds), desktop physical pixels.
    pub rect: Rect,
    /// One of Veil's own windows (any Veil process).
    pub veil: bool,
}

/// A window the tracker leaves out of the window list because it doesn't
/// hide what's under it (click-through or mostly transparent overlays), but
/// that still draws on top of whatever is below it. Only Spotlight uses
/// these: it shows one window and nothing drawn over it. Geometry only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeeThroughWindow {
    /// Visible bounds, desktop physical pixels.
    pub rect: Rect,
    /// The listed window right under it in z-order (`None`: no listed
    /// window is under it). It's above that window and everything below.
    pub below: Option<WindowId>,
}

/// Is a browser window a private one (Incognito, InPrivate, private
/// window)? See docs/sensing.md for how each browser is told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivateBrowsing {
    /// Not a browser window, a normal one, or not worked out (option off).
    #[default]
    No,
    /// A browser window whose mode isn't known yet, or can't be read.
    /// Covered while `hidePrivateWindows` is on (fail closed).
    Unknown,
    /// A private window.
    Yes,
}

/// Where a candidate came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSource {
    /// Text recognition on captured pixels.
    Ocr,
    /// Windows UI Automation (password fields, etc.).
    Uia,
    /// Text read straight from apps through UI Automation (text and value
    /// patterns), run through the detectors. Adds to OCR, never replaces it.
    UiaText,
    /// Whole-window classification (toast, autofill popup).
    Window,
    /// Reported by the Discord mod from Discord's own DOM.
    DiscordDom,
    /// Reported by the browser extension from the page (text run through
    /// the engine's detectors, password fields).
    Browser,
    /// Click-to-hide or drag-a-box.
    Manual,
}

/// Something sensing thinks should be hidden, before user rules are applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub rect: Rect,
    pub category: Category,
    /// 0.0..=1.0. Compared against `Strictness::min_confidence`.
    pub confidence: f32,
    pub source: CandidateSource,
    /// The window this sits in, when known. Used for per-app rules and to make
    /// regions follow window moves.
    pub window: Option<WindowId>,
}

/// A manual hide the user added during this stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ManualHide {
    /// Hide a whole window for the rest of the stream (follows it around).
    Window { window: WindowId },
    /// Hide a fixed desktop rectangle (drag-a-box).
    Rect { rect: Rect },
    /// Hide an element inside a window; `offset` is relative to the window's top-left
    /// so it follows the window when it moves.
    Element { window: WindowId, offset: Rect },
}

/// A final area to cover in the outgoing stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    /// Desktop physical pixels.
    pub rect: Rect,
    pub category: Category,
    pub source: CandidateSource,
    pub window: Option<WindowId>,
}

/// Output of one policy evaluation, handed to the compositor.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionSnapshot {
    /// The newest frame whose content this snapshot was computed from.
    /// Live sources (UIA, DOM, window list) are stamped with the latest
    /// captured frame id when they arrive.
    pub frame: FrameId,
    pub regions: Vec<Region>,
    /// Areas where content that changed and hasn't been checked yet must be
    /// covered ("when in doubt, hide"). The compositor intersects these with its
    /// own unverified-tile map; see docs/architecture.md, "Temporal model".
    pub pending_areas: Vec<Rect>,
}
