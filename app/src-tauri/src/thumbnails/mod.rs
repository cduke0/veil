//! Live pictures of screens and windows for the source picker
//! (`source_thumbnails`), so people can tell what they're about to share
//! from the picture instead of a title.
//!
//! The pictures live in memory only: made on request, handed to the main
//! window (which is excluded from capture) and dropped. They're never
//! written to disk, logged, or sent over the engine pipe. Logs carry counts.
//!
//! Each picture is a small JPEG as a `data:` URL. JPEG because a 384 px
//! screen grab is around 10-20 KB that way, against 80-150 KB as PNG, and a
//! data URL because the WebView shows it as is (the CSP allows `data:`
//! images) with nothing to free afterwards. Windows' own encoder (WIC) does
//! the work, so there's no codec to ship and it runs at native speed in debug
//! builds too.
//!
//! The cost is capped: only the ids asked for (the frontend asks for the
//! cards on screen), at most [`MAX_IDS`] per call, one call at a time, and a
//! call stops starting new pictures after [`BUDGET`]. Hidden, minimized and
//! capture-protected windows are skipped before any pixels are touched.

#[cfg(windows)]
mod win;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;

use crate::error::CallError;

/// The most ids one call looks at; the rest are ignored.
pub const MAX_IDS: usize = 48;
/// Longest id worth parsing ("window:<u64>:<k>" is well under this).
const MAX_ID_LEN: usize = 64;
/// Thumbnail width bounds, in pixels.
pub const MIN_WIDTH: u32 = 96;
pub const MAX_WIDTH: u32 = 480;
/// A call stops starting new pictures after this long.
pub const BUDGET: Duration = Duration::from_millis(1200);
/// WIC's JPEG quality (0..1). Plenty for a picture this small.
pub const JPEG_QUALITY: f32 = 0.72;
/// Windows bigger than this (about 8K) aren't drawn: the full-size copy
/// PrintWindow needs would be too much memory for a thumbnail.
pub const MAX_SOURCE_PIXELS: i64 = 7680 * 4400;

/// What an id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// "screen:<n>:<k>": the n-th monitor in EnumDisplayMonitors order, the
    /// same order the engine lists them in.
    Screen(usize),
    /// "window:<hwnd>:<k>".
    Window(u64),
}

/// Parse a picker id. Anything else (including Discord's `screen-handle:`
/// ids, which the picker never shows) is `None`.
pub fn parse_id(id: &str) -> Option<Source> {
    if id.len() > MAX_ID_LEN {
        return None;
    }
    let mut parts = id.split(':');
    let kind = parts.next()?;
    let n = parts.next()?.parse::<u64>().ok()?;
    if let Some(k) = parts.next()
        && k.parse::<i64>().is_err()
    {
        return None;
    }
    if parts.next().is_some() {
        return None;
    }
    match kind {
        "screen" => usize::try_from(n).ok().map(Source::Screen),
        "window" if n != 0 => Some(Source::Window(n)),
        _ => None,
    }
}

/// The box a thumbnail fits in: the asked width (clamped) by 16:9, the
/// shape of the picker's cards.
pub fn thumb_box(max_width: u32) -> (u32, u32) {
    let w = max_width.clamp(MIN_WIDTH, MAX_WIDTH);
    (w, (w * 9 / 16).max(1))
}

/// `width` x `height` shrunk (never grown) to fit `max_w` x `max_h`,
/// keeping its shape. Never zero.
pub fn fit_within(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (width.max(1), height.max(1));
    let (mw, mh) = (max_w.max(1), max_h.max(1));
    if w <= mw && h <= mh {
        return (w, h);
    }
    let scale = (f64::from(mw) / f64::from(w)).min(f64::from(mh) / f64::from(h));
    let fw = ((f64::from(w) * scale).round() as u32).clamp(1, mw);
    let fh = ((f64::from(h) * scale).round() as u32).clamp(1, mh);
    (fw, fh)
}

/// Where the visible window sits inside what PrintWindow draws.
///
/// PrintWindow draws the whole window rect, which on Windows 10 and 11
/// includes invisible resize borders; DWM's frame bounds are the part people
/// see. Both are desktop pixels; the result is relative to `window` and
/// inside it. `None` when they don't overlap.
pub fn visible_part(window: veil_core::Rect, frame: veil_core::Rect) -> Option<veil_core::Rect> {
    let part = window.intersect(&frame);
    if part.is_empty() {
        return None;
    }
    Some(part.offset(-window.x, -window.y))
}

/// A picture of one colour says nothing: PrintWindow's failures come out
/// black, and so do apps that refuse to be drawn. `bgrx` is 4 bytes a pixel;
/// the 4th is ignored.
pub fn looks_blank(bgrx: &[u8]) -> bool {
    let (px, _) = bgrx.as_chunks::<4>();
    let Some((first, rest)) = px.split_first() else {
        return true;
    };
    rest.iter().all(|p| p[..3] == first[..3])
}

/// The JPEG as something an `<img>` can show.
pub fn data_url(jpeg: &[u8]) -> String {
    let mut out = String::with_capacity(23 + jpeg.len().div_ceil(3) * 4);
    out.push_str("data:image/jpeg;base64,");
    base64::engine::general_purpose::STANDARD.encode_string(jpeg, &mut out);
    out
}

/// The ids worth looking at, in the order asked: no blanks, no repeats, at
/// most [`MAX_IDS`].
pub fn normalize_ids(ids: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || out.iter().any(|o| o == id) {
            continue;
        }
        out.push(id.to_string());
        if out.len() == MAX_IDS {
            break;
        }
    }
    out
}

/// One source's picture. `image` is null when there isn't one (minimized,
/// hidden, protected, gone or failed); the picker then shows an icon.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Thumbnail {
    pub id: String,
    /// A `data:image/jpeg;base64,` URL. Pixels: never logged.
    pub image: Option<String>,
}

impl fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Thumbnail")
            .field("image_len", &self.image.as_ref().map(String::len))
            .finish_non_exhaustive()
    }
}

/// Why a source has no picture. Categories only, for the counts in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miss {
    /// Not an id this command knows.
    Unknown,
    /// No such monitor or window (any more).
    Gone,
    Minimized,
    /// Invisible or cloaked (another virtual desktop, a suspended app).
    Hidden,
    /// The app asked not to be captured (display affinity), or it's Veil's own.
    Protected,
    /// The app isn't answering; PrintWindow would wait on it.
    Hung,
    TooLarge,
    /// One flat colour: the app didn't draw.
    Blank,
    /// GDI or WIC said no.
    Failed,
}

/// Makes the pictures. The Windows one draws with GDI and encodes with WIC;
/// tests use a fake.
pub trait Grabber {
    /// A JPEG of `source` that fits `max` (width, height), or why not.
    fn grab(&mut self, source: Source, max: (u32, u32)) -> Result<Vec<u8>, Miss>;
}

/// What one call did, for the log. Counts only.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stats {
    pub made: u32,
    pub missed: u32,
    /// Not reached before the budget ran out; left out of the answer.
    pub skipped: u32,
    pub minimized: u32,
    pub hidden: u32,
    pub protected: u32,
    pub failed: u32,
}

impl Stats {
    fn count(&mut self, miss: Miss) {
        self.missed += 1;
        match miss {
            Miss::Minimized => self.minimized += 1,
            Miss::Hidden => self.hidden += 1,
            Miss::Protected => self.protected += 1,
            Miss::Failed | Miss::Blank | Miss::Hung => self.failed += 1,
            Miss::Unknown | Miss::Gone | Miss::TooLarge => {}
        }
    }
}

/// Picture each id in order until `out_of_time` says stop. Ids not reached
/// are left out of the answer, so the picker keeps their last picture; the
/// frontend asks for the stalest first next time.
pub fn run(
    ids: &[String],
    max_width: u32,
    grabber: &mut impl Grabber,
    mut out_of_time: impl FnMut() -> bool,
) -> (Vec<Thumbnail>, Stats) {
    let max = thumb_box(max_width);
    let mut stats = Stats::default();
    let mut out = Vec::with_capacity(ids.len());
    for (i, id) in ids.iter().enumerate() {
        if out_of_time() {
            stats.skipped = (ids.len() - i) as u32;
            break;
        }
        let image = match parse_id(id) {
            Some(source) => grabber.grab(source, max),
            None => Err(Miss::Unknown),
        };
        let image = match image {
            Ok(jpeg) => {
                stats.made += 1;
                Some(data_url(&jpeg))
            }
            Err(miss) => {
                stats.count(miss);
                None
            }
        };
        out.push(Thumbnail {
            id: id.clone(),
            image,
        });
    }
    (out, stats)
}

/// One call at a time: a second one while the first still runs gets `busy`
/// (the picker keeps its pictures and asks again on its next tick).
static BUSY: AtomicBool = AtomicBool::new(false);

struct BusyGuard;

impl BusyGuard {
    fn take() -> Option<Self> {
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| BusyGuard)
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

/// `source_thumbnails`: pictures of these sources, at most `max_width`
/// wide. Blocking; call it off the UI thread.
pub fn capture(ids: Vec<String>, max_width: u32) -> Result<Vec<Thumbnail>, CallError> {
    let ids = normalize_ids(ids);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(_busy) = BusyGuard::take() else {
        return Err(CallError::new("busy", "Still making the last previews."));
    };
    #[cfg(windows)]
    {
        let started = std::time::Instant::now();
        let mut grabber = win::WinGrabber::new();
        let (thumbs, stats) = run(&ids, max_width, &mut grabber, || {
            started.elapsed() >= BUDGET
        });
        tracing::debug!(
            asked = ids.len(),
            made = stats.made,
            missed = stats.missed,
            skipped = stats.skipped,
            minimized = stats.minimized,
            hidden = stats.hidden,
            protected = stats.protected,
            failed = stats.failed,
            ms = started.elapsed().as_millis() as u64,
            "source thumbnails"
        );
        Ok(thumbs)
    }
    #[cfg(not(windows))]
    {
        let _ = max_width;
        Err(CallError::new("unsupported", "Previews need Windows."))
    }
}

#[cfg(test)]
mod tests;
