//! QR codes on screen, found from pixels and read where possible.
//!
//! Runs on the same analysis frames as OCR, over the same regions (what
//! changed, with its surroundings), in the OCR dispatcher's round (see
//! docs/sensing.md#qr-codes):
//!
//! 1. finder patterns (`finder.rs`): a gray copy of the region, a threshold
//!    per block, rows cut into runs, 1:1:3:1:1 checked across and down;
//! 2. codes (`locate.rs`): three finders in an L, the grid between them,
//!    confirmed by the timing patterns;
//! 3. contents (`decode.rs`, `rs.rs`, `tables.rs`): format, mask,
//!    codewords, error correction block by block, segments, tolerating
//!    damage;
//! 4. kind (`login.rs`): a login or device-link code, any other code, or a
//!    code that couldn't be read.
//!
//! Nothing a code holds leaves this module: the payload is classified and
//! dropped. Results carry a rect and a kind only.

mod decode;
mod finder;
mod locate;
mod login;
mod rs;
mod tables;

#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use veil_core::Rect;
use veil_core::category::Category;
use veil_core::config::Config;
use veil_core::frame::CpuImage;
use veil_core::scene::{Candidate, CandidateSource, WindowId, WindowInfo};

use crate::imageprep;

/// Confidence of a code read in full, and of one that was found but only
/// partly read (or not at all). Both clear every strictness: a QR code is
/// a QR code.
const SURE: f32 = 0.95;
const FOUND: f32 = 0.9;

/// What a code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QrKind {
    /// Signs someone in or links a device (see `login.rs`), even if only
    /// part of it could be read.
    Login,
    /// Read in full, and not a login.
    Other,
    /// Clearly a QR code (finders and timing patterns), but what it holds
    /// couldn't be read, or only partly and with no sign of a login. It may
    /// be a login (soft edges, a big logo, a format Veil doesn't know), so
    /// it's covered as one: see [`find_in`].
    Unreadable,
}

/// A code found in a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QrFind {
    /// Image pixels, the code and about a module around it.
    pub rect: Rect,
    pub kind: QrKind,
    /// Everything in it was read and passed error correction.
    pub complete: bool,
}

/// Is either QR category on? Otherwise nothing is scanned.
pub(crate) fn wanted(config: &Config) -> bool {
    config.category_enabled(Category::LoginQr) || config.category_enabled(Category::QrCode)
}

/// Modules from a finder's middle within which the rest of its code lies,
/// for codes up to version 20 (97 modules). Bigger codes found whole are
/// read whatever their size; this only bounds the search around a lone
/// finder.
const REACH_MODULES: f32 = 94.0;

/// A finder pattern that belongs to no code found: perhaps a code whose
/// other finders lie outside what was looked at (or a finder cut by the
/// edge of what was looked at).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Loose {
    /// The finder and a module around it (image pixels; may reach past the
    /// image when the finder is cut).
    pub finder: Rect,
    /// Where the rest of its code would be (image pixels; may reach past
    /// the image).
    pub reach: Rect,
}

/// What one scan found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub codes: Vec<QrFind>,
    pub loose: Vec<Loose>,
    /// Finders too many to try (see `locate::MAX_FINDERS`), and a module
    /// around each (image pixels).
    pub dropped: Vec<Rect>,
}

/// What a look at several regions of a frame found, in desktop pixels.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Codes, and "checking" covers over finders whose code couldn't be
    /// seen whole in this frame (see `read_again`).
    pub candidates: Vec<Candidate>,
    /// Areas to read again from a newer frame: the reach of finders whose
    /// code may lie partly outside the pixels this frame carried. Reading
    /// them whole settles what the code is.
    pub read_again: Vec<Rect>,
    pub scans: u64,
    pub pixels: u64,
}

/// Look for codes in `regions` (desktop pixels) of a frame whose image
/// starts at `origin`; `scope` is what's being shared (desktop). Each code
/// is reported once, as the window under its middle (window shares: the
/// shared window).
///
/// A finder that belongs to no code may have its code cut by the region's
/// edge: its reach is looked at again inside the frame's image (which
/// holds some context around what changed). Where the reach goes past the
/// image but is still on screen, the pixels aren't here: the area is asked
/// to be read again, and the finder is covered as "checking" meanwhile (a
/// code missing a finder can't be scanned). Finders too many to try are
/// covered as they are.
pub(crate) fn find_in(
    image: &CpuImage,
    origin: (i32, i32),
    regions: &[Rect],
    scope: Rect,
    windows: &[WindowInfo],
    shared_window: Option<WindowId>,
) -> Found {
    let mut found = Found::default();
    let image_rect = Rect::new(0, 0, image.width as i32, image.height as i32);
    let mut codes: Vec<QrFind> = Vec::new();
    let mut loose: Vec<Loose> = Vec::new();
    let mut dropped: Vec<Rect> = Vec::new();
    let mut looked: Vec<Rect> = Vec::new();
    let mut look =
        |area: Rect, codes: &mut Vec<QrFind>, loose: &mut Vec<Loose>, found: &mut Found| {
            let area = area.intersect(&image_rect);
            found.scans += 1;
            found.pixels += area.area().max(0) as u64;
            let s = scan(image, area);
            for f in s.codes {
                // Overlapping areas can see the same code: keep the most
                // telling reading, over both boxes. Codes side by side, whose
                // boxes only overlap at the edges, each keep their own.
                match codes.iter_mut().find(|c| same_code(&c.rect, &f.rect)) {
                    Some(c) => {
                        let rect = c.rect.union(&f.rect);
                        if rank(f) > rank(*c) {
                            *c = f;
                        }
                        c.rect = rect;
                    }
                    None => codes.push(f),
                }
            }
            loose.extend(s.loose);
            dropped.extend(s.dropped);
            area
        };
    for r in regions {
        let area = look(
            r.offset(-origin.0, -origin.1),
            &mut codes,
            &mut loose,
            &mut found,
        );
        looked.push(area);
    }
    // Second look, inside the image, around finders whose code may reach
    // past the area that was scanned.
    let outside = |l: &Loose, codes: &[QrFind]| {
        let (cx, cy) = (l.finder.x + l.finder.w / 2, l.finder.y + l.finder.h / 2);
        !codes.iter().any(|c| c.rect.contains_point(cx, cy))
    };
    let mut wider: Vec<Rect> = Vec::new();
    for l in loose.iter().filter(|l| outside(l, &codes)) {
        let reach = l.reach.intersect(&image_rect);
        if looked.iter().any(|a| a.contains(&reach)) {
            continue;
        }
        match wider.iter_mut().find(|w| w.intersects(&reach)) {
            Some(w) => *w = w.union(&reach),
            None => wider.push(reach),
        }
    }
    let first = loose.len();
    for w in wider {
        look(w, &mut codes, &mut loose, &mut found);
    }
    // Still on their own: is the rest of their reach on screen but not in
    // this frame's pixels?
    let scope_local = scope.offset(-origin.0, -origin.1);
    let mut asked: Vec<Rect> = Vec::new();
    let mut checking: Vec<Rect> = Vec::new();
    for l in loose[..first].iter().filter(|l| outside(l, &codes)) {
        let visible = l.reach.intersect(&scope_local);
        if visible.is_empty() || image_rect.contains(&visible) {
            continue;
        }
        // The whole finder, on screen, even where it reaches past the
        // image (a finder the image's edge cuts).
        let finder = l.finder.intersect(&scope_local);
        if !checking.contains(&finder) {
            checking.push(finder);
        }
        match asked.iter_mut().find(|a| a.intersects(&visible)) {
            Some(a) => *a = a.union(&visible),
            None => asked.push(visible),
        }
    }
    let mut unchecked: Vec<Rect> = Vec::new();
    for d in dropped {
        let (cx, cy) = (d.x + d.w / 2, d.y + d.h / 2);
        let d = d.intersect(&scope_local);
        if !d.is_empty()
            && !codes.iter().any(|c| c.rect.contains_point(cx, cy))
            && !unchecked.contains(&d)
        {
            unchecked.push(d);
        }
    }
    let window_of = |rect: &Rect| {
        shared_window.or_else(|| {
            let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
            windows
                .iter()
                .find(|w| w.rect.contains_point(cx, cy))
                .map(|w| w.id)
        })
    };
    found.candidates = codes
        .into_iter()
        .map(|f| {
            let rect = f.rect.offset(origin.0, origin.1);
            let (category, confidence) = match (f.kind, f.complete) {
                (QrKind::Login, true) => (Category::LoginQr, SURE),
                (QrKind::Login, false) => (Category::LoginQr, FOUND),
                (QrKind::Other, _) => (Category::QrCode, SURE),
                // Fail closed: a code that couldn't be read may be a login.
                (QrKind::Unreadable, _) => (Category::LoginQr, FOUND),
            };
            Candidate {
                rect,
                category,
                confidence,
                source: CandidateSource::Ocr,
                window: window_of(&rect),
            }
        })
        .chain(checking.into_iter().map(|f| {
            let rect = f.offset(origin.0, origin.1);
            Candidate {
                rect,
                category: Category::Unverified,
                confidence: 1.0,
                source: CandidateSource::Ocr,
                window: window_of(&rect),
            }
        }))
        .chain(unchecked.into_iter().map(|f| {
            // Not tried, so not known not to be a login: covered as one.
            let rect = f.offset(origin.0, origin.1);
            Candidate {
                rect,
                category: Category::LoginQr,
                confidence: FOUND,
                source: CandidateSource::Ocr,
                window: window_of(&rect),
            }
        }))
        .collect();
    found.read_again = asked
        .into_iter()
        .map(|a| a.offset(origin.0, origin.1))
        .collect();
    found
}

/// Is at least three quarters of `a` inside `b`?
pub(crate) fn mostly_inside(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).area().max(0) * 4 >= a.area().max(0) * 3
}

/// Areas to read again ([`Found::read_again`]), each asked for at most
/// once a `gap`. A code scrolling by asks for a slightly different area
/// every round: one mostly inside an area asked for lately is held back
/// (the newest per area) and asked for once the gap is over, even if no new
/// frame comes. Its finders stay covered as "checking" meanwhile.
#[derive(Debug)]
pub(crate) struct ReadAgainGate {
    gap: Duration,
    asked: Vec<(Rect, Instant)>,
    held: Vec<Rect>,
}

impl ReadAgainGate {
    pub(crate) fn new(gap: Duration) -> Self {
        Self {
            gap,
            asked: Vec::new(),
            held: Vec::new(),
        }
    }

    /// What to ask for now: of `areas` just wanted and those held back.
    pub(crate) fn ask(&mut self, areas: Vec<Rect>, now: Instant) -> Vec<Rect> {
        let gap = self.gap;
        self.asked
            .retain(|(_, at)| now.saturating_duration_since(*at) < gap);
        let mut out = Vec::new();
        let held = std::mem::take(&mut self.held);
        for a in held.into_iter().chain(areas) {
            if a.is_empty() {
                continue;
            }
            if self.asked.iter().any(|(r, _)| mostly_inside(&a, r)) {
                match self
                    .held
                    .iter_mut()
                    .find(|h| mostly_inside(&a, h) || mostly_inside(h, &a))
                {
                    Some(h) => *h = a,
                    None => self.held.push(a),
                }
                continue;
            }
            self.asked.push((a, now));
            out.push(a);
        }
        out
    }

    pub(crate) fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.asked.clear();
        self.held.clear();
    }
}

/// Two sightings of one code: each box holds the other's middle.
fn same_code(a: &Rect, b: &Rect) -> bool {
    let mid = |r: &Rect| (r.x + r.w / 2, r.y + r.h / 2);
    let (am, bm) = (mid(a), mid(b));
    a.contains_point(bm.0, bm.1) && b.contains_point(am.0, am.1)
}

fn rank(f: QrFind) -> (u8, bool) {
    let kind = match f.kind {
        QrKind::Login => 2,
        QrKind::Other => 1,
        QrKind::Unreadable => 0,
    };
    (kind, f.complete)
}

/// Find and read the QR codes inside `area` (image pixels) of `image`, and
/// the square finder patterns that belong to none of them.
pub(crate) fn scan(image: &CpuImage, area: Rect) -> Scan {
    let image_rect = Rect::new(0, 0, image.width as i32, image.height as i32);
    let area = area.intersect(&image_rect);
    if area.w < 21 || area.h < 21 {
        return Scan::default();
    }
    let gray = imageprep::extract_gray(image, area, 1.0, Rect::new(0, 0, area.w, area.h));
    let picture = finder::Picture::new(area.w as usize, area.h as usize, gray.data);
    let finders = finder::find(&picture);
    if finders.whole.is_empty() && finders.cut.is_empty() {
        return Scan::default();
    }
    let located = locate::locate(&picture, &finders.whole, &finders.cut);
    let codes = located
        .symbols
        .into_iter()
        .map(|symbol| {
            let (kind, complete) = read(&picture, &symbol);
            let (x0, y0, x1, y1) = symbol.bounds(1.0);
            let rect = Rect::new(
                x0.floor() as i32 - 1,
                y0.floor() as i32 - 1,
                (x1 - x0).ceil() as i32 + 3,
                (y1 - y0).ceil() as i32 + 3,
            )
            .offset(area.x, area.y)
            .intersect(&image_rect);
            QrFind {
                rect,
                kind,
                complete,
            }
        })
        .collect();
    // A square of `d` pixels each side of a finder's middle.
    let around = |f: &finder::Finder, d: f32| {
        Rect::new(
            (f.x - d).floor() as i32 + area.x,
            (f.y - d).floor() as i32 + area.y,
            (2.0 * d).ceil() as i32 + 1,
            (2.0 * d).ceil() as i32 + 1,
        )
    };
    let loose = located
        .loose
        .iter()
        .map(|f| Loose {
            finder: around(f, 4.5 * f.module + 1.0),
            reach: around(f, REACH_MODULES * f.module),
        })
        .collect();
    let dropped = located
        .dropped
        .iter()
        .map(|f| around(f, 4.5 * f.module + 1.0))
        .collect();
    Scan {
        codes,
        loose,
        dropped,
    }
}

/// What a code is. A reading that doesn't come out complete is tried again
/// with the grid nudged by a third of a module each way: at fractional
/// scales a module's middle can sit on a soft edge.
fn read(picture: &finder::Picture, symbol: &locate::Symbol) -> (QrKind, bool) {
    let classify = |grid: &decode::Grid| match decode::decode(grid) {
        Some(p) if p.complete && login::is_login(&p.bytes) => Some((QrKind::Login, true)),
        Some(p) if p.complete => Some((QrKind::Other, true)),
        Some(p) if login::is_login(&p.bytes) => Some((QrKind::Login, false)),
        _ => None,
    };
    const NUDGE: f32 = 1.0 / 3.0;
    let nudged = [
        (NUDGE, 0.0),
        (-NUDGE, 0.0),
        (0.0, NUDGE),
        (0.0, -NUDGE),
        (NUDGE, NUDGE),
        (-NUDGE, -NUDGE),
        (NUDGE, -NUDGE),
        (-NUDGE, NUDGE),
    ]
    .into_iter()
    .map(|(dx, dy)| locate::resample(picture, symbol, dx, dy).and_then(|s| classify(&s.grid)));
    best_reading(classify(&symbol.grid), nudged)
}

/// The best of a first reading and the nudged ones (tried lazily, until one
/// comes out complete): complete, else a login seen in part, else
/// unreadable.
fn best_reading(
    first: Option<(QrKind, bool)>,
    nudged: impl Iterator<Item = Option<(QrKind, bool)>>,
) -> (QrKind, bool) {
    let mut best = first;
    if best.is_some_and(|k| k.1) {
        return best.unwrap_or((QrKind::Unreadable, false));
    }
    for k in nudged.flatten() {
        if k.1 {
            return k;
        }
        // A part that says login is worth keeping (classify gives no
        // other partial reading).
        best = best.or(Some(k));
    }
    best.unwrap_or((QrKind::Unreadable, false))
}
