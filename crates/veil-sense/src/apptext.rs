//! Reading on-screen text straight from apps through UI Automation: the parts
//! with no OS calls. The Windows side is `win/uia_text.rs`.
//!
//! - [`Prepared`]: the provider's text cleaned up for the detectors, with the
//!   position of every character in the provider's own units (paragraph, then
//!   offset inside it), so a detection can be found again with a few cheap
//!   `MoveEndpointByUnit` calls instead of thousands of character moves.
//! - Rect clean-up: UIA's per-line rectangles to padded, clipped covers.
//! - Merging candidates from several text elements.
//! - Which windows are worth reading, in what order, how often, and when
//!   results can no longer be trusted.
//!
//! Nothing here keeps text past the call that produced it.

use std::ops::Range;

use veil_core::Rect;
use veil_core::apps::{self, AppClass, SiteClass};
use veil_core::category::Category;
use veil_core::config::{AppAction, Config};
use veil_core::detect::layout::word_padding;
use veil_core::links::LinkRules;
use veil_core::scene::{
    Candidate, CandidateSource, PrivateBrowsing, WindowId, WindowInfo, WindowKind,
};

// ---------------------------------------------------------------------------
// Limits

/// Most UTF-16 units read from one text element per read.
pub const MAX_TEXT_UNITS: i32 = 40_000;
/// Most detections mapped back to the screen per text element per read.
pub const MAX_DETECTIONS: usize = 64;
/// Most rectangles kept per detection (lines of a private key, ...).
pub const MAX_RECTS_PER_DETECTION: usize = 32;
/// Most text elements read per window.
pub const MAX_PROVIDERS: usize = 16;
/// Character moves longer than this are too slow in Chromium (about 15 us per
/// character, on the browser's UI thread): such a detection is located by
/// paragraph first, and never by characters alone from the start.
pub const MAX_CHAR_MOVE: usize = 2_000;

// ---------------------------------------------------------------------------
// Text preparation

/// Units a text provider may count characters in. Win32 edits count UTF-16
/// code units; Chromium moves by user-perceived character (roughly a grapheme
/// cluster); others count code points. The right one is the one whose result
/// reads back as the expected text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Units {
    Utf16,
    Scalars,
    Clusters,
}

/// A position in the provider's text: paragraph index (paragraphs end at
/// `\n`, `\r`, `\r\n` or U+2029) and offset inside that paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub para: u32,
    pub offset: u32,
}

/// Start and end of a detection in one unit system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: Pos,
    pub end: Pos,
}

#[derive(Debug, Clone, Copy)]
struct CharPos {
    /// Byte offset of this character in `Prepared::text`.
    byte: u32,
    para: u32,
    u16_at: u32,
    scalar_at: u32,
    cluster_at: u32,
    u16_len: u8,
    /// 0 for marks that join the previous character's cluster.
    cluster_len: u8,
    /// Offsets from the start of the text (not the paragraph).
    u16_flat: u32,
    scalar_flat: u32,
    cluster_flat: u32,
}

/// Text read from one element, ready for the detectors.
///
/// `text` is the provider's text with odd whitespace made plain (`\r\n` and
/// `\r` line ends, no-break and other spaces, U+2028/U+2029, object
/// replacement characters) and zero-width characters dropped, so detectors see
/// what a reader sees. Every character of `text` remembers where it was in the
/// provider's text.
pub struct Prepared {
    pub text: String,
    chars: Vec<CharPos>,
    /// The text has characters whose UTF-16, code point and cluster counts
    /// differ (astral characters, combining marks...).
    pub mixed_units: bool,
}

impl Prepared {
    pub fn new(raw: &str) -> Self {
        let mut text = String::with_capacity(raw.len());
        let mut chars = Vec::with_capacity(raw.len());
        let mut mixed = false;
        let (mut para, mut u16_at, mut scalar_at, mut cluster_at) = (0u32, 0u32, 0u32, 0u32);
        let (mut u16_flat, mut scalar_flat, mut cluster_flat) = (0u32, 0u32, 0u32);
        let mut after_zwj = false;
        let mut prev_regional = false;
        let mut it = raw.chars().peekable();
        while let Some(c) = it.next() {
            let u16_len = c.len_utf16() as u8;
            let joins = after_zwj || is_cluster_extender(c) || (prev_regional && is_regional(c));
            let cluster_len: u8 = if joins { 0 } else { 1 };
            if u16_len != 1 || cluster_len != 1 {
                mixed = true;
            }
            prev_regional = is_regional(c) && !(prev_regional && cluster_len == 0);
            after_zwj = c == '\u{200D}';
            let pos = CharPos {
                byte: text.len() as u32,
                para,
                u16_at,
                scalar_at,
                cluster_at,
                u16_len,
                cluster_len,
                u16_flat,
                scalar_flat,
                cluster_flat,
            };
            let crlf = c == '\r' && it.peek() == Some(&'\n');
            let shown = match c {
                '\r' if crlf => Some(' '),
                '\r' | '\n' | '\u{2028}' | '\u{2029}' => Some('\n'),
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{AD}' => None,
                '\u{FFFC}' | '\t' => Some(' '),
                c if c.is_whitespace() => Some(' '),
                c => Some(c),
            };
            if let Some(s) = shown {
                text.push(s);
                chars.push(pos);
            }
            u16_at += u16_len as u32;
            scalar_at += 1;
            cluster_at += cluster_len as u32;
            u16_flat += u16_len as u32;
            scalar_flat += 1;
            cluster_flat += cluster_len as u32;
            let breaks = matches!(c, '\n' | '\u{2029}') || (c == '\r' && !crlf);
            if breaks {
                para += 1;
                u16_at = 0;
                scalar_at = 0;
                cluster_at = 0;
            }
        }
        Self {
            text,
            chars,
            mixed_units: mixed,
        }
    }

    /// Where the detection at `bytes` (a range of `self.text`) is in the
    /// provider's text, counted in `units`.
    pub fn span(&self, bytes: Range<usize>, units: Units) -> Option<Span> {
        if bytes.start >= bytes.end {
            return None;
        }
        let first = self
            .chars
            .partition_point(|c| (c.byte as usize) < bytes.start);
        let last_excl = self
            .chars
            .partition_point(|c| (c.byte as usize) < bytes.end);
        if first >= last_excl || first >= self.chars.len() {
            return None;
        }
        let a = &self.chars[first];
        let b = &self.chars[last_excl - 1];
        let start = Pos {
            para: a.para,
            offset: a.at(units),
        };
        // The end is just after the last character. A mark joining a cluster
        // already sits at the end of that cluster (its offset counts it).
        let end_len = match units {
            Units::Utf16 => b.u16_len as u32,
            Units::Scalars => 1,
            Units::Clusters => b.cluster_len as u32,
        };
        let end = Pos {
            para: b.para,
            offset: b.at(units) + end_len,
        };
        Some(Span { start, end })
    }

    /// Like [`Prepared::span`], counted from the start of the text: for
    /// providers whose paragraphs don't line up with the text's line breaks.
    pub fn flat(&self, bytes: Range<usize>, units: Units) -> Option<(u32, u32)> {
        if bytes.start >= bytes.end {
            return None;
        }
        let first = self
            .chars
            .partition_point(|c| (c.byte as usize) < bytes.start);
        let last_excl = self
            .chars
            .partition_point(|c| (c.byte as usize) < bytes.end);
        if first >= last_excl || first >= self.chars.len() {
            return None;
        }
        let (a, b) = (&self.chars[first], &self.chars[last_excl - 1]);
        let (start, end) = match units {
            Units::Utf16 => (a.u16_flat, b.u16_flat + b.u16_len as u32),
            Units::Scalars => (a.scalar_flat, b.scalar_flat + 1),
            Units::Clusters => (a.cluster_flat, b.cluster_flat + b.cluster_len as u32),
        };
        Some((start, end))
    }

    /// Length of the detection's text in UTF-16 units (for reading it back).
    pub fn utf16_len(&self, bytes: Range<usize>) -> u32 {
        self.flat(bytes, Units::Utf16).map_or(0, |(s, e)| e - s)
    }

    /// The detection's text as the detectors saw it (for checking what the
    /// provider gives back). Never log it.
    pub fn slice(&self, bytes: Range<usize>) -> &str {
        self.text.get(bytes).unwrap_or("")
    }

    /// Paragraphs in the text.
    #[cfg(test)]
    pub fn paragraph_count(&self) -> u32 {
        self.chars.last().map_or(0, |c| c.para + 1)
    }
}

impl CharPos {
    fn at(&self, units: Units) -> u32 {
        match units {
            Units::Utf16 => self.u16_at,
            Units::Scalars => self.scalar_at,
            Units::Clusters => self.cluster_at,
        }
    }
}

fn is_regional(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Characters that belong to the previous character's cluster: combining
/// marks, variation selectors, emoji modifiers, tags, ZWJ.
fn is_cluster_extender(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{0483}'..='\u{0489}'
        | '\u{0591}'..='\u{05BD}'
        | '\u{0610}'..='\u{061A}'
        | '\u{064B}'..='\u{065F}'
        | '\u{0900}'..='\u{0903}'
        | '\u{093A}'..='\u{094F}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{200D}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{FE20}'..='\u{FE2F}'
        | '\u{1F3FB}'..='\u{1F3FF}'
        | '\u{E0020}'..='\u{E007F}'
        | '\u{E0100}'..='\u{E01EF}')
}

/// Do two texts read the same, ignoring whitespace and invisible characters?
/// Used to check that a located range holds the detection.
pub fn same_text(expected: &str, got: &str) -> bool {
    let keep = |c: &char| {
        !c.is_whitespace()
            && !matches!(
                c,
                '\u{200B}'
                    | '\u{200C}'
                    | '\u{200D}'
                    | '\u{2060}'
                    | '\u{FEFF}'
                    | '\u{AD}'
                    | '\u{FFFC}'
            )
    };
    let a = expected.chars().filter(keep);
    let b = got.chars().filter(keep);
    !expected.trim().is_empty() && a.eq(b)
}

/// Cheap fingerprint of a text, to skip detection when nothing changed.
/// Kept in memory only, never logged.
pub fn fingerprint(text: &str) -> u64 {
    // FNV-1a.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^ text.len() as u64
}

// ---------------------------------------------------------------------------
// Rectangles

/// `GetBoundingRectangles` output (x, y, width, height quadruples of
/// doubles) to rects, rounded outwards. Degenerate pieces (zero-width carets
/// at line breaks, sub-pixel slivers) and absurd values are dropped.
pub fn rects_from_doubles(values: &[f64]) -> Vec<Rect> {
    const LIMIT: f64 = 1.0e6;
    let (quads, _) = values.as_chunks::<4>();
    quads
        .iter()
        .filter_map(|&[x, y, w, h]| {
            if [x, y, w, h]
                .iter()
                .any(|v| !v.is_finite() || v.abs() > LIMIT)
            {
                return None;
            }
            if w < 1.5 || h < 3.0 {
                return None;
            }
            Some(Rect::from_ltrb(
                x.floor() as i32,
                y.floor() as i32,
                (x + w).ceil() as i32,
                (y + h).ceil() as i32,
            ))
        })
        .collect()
}

/// Merge pieces that sit on the same line (vertical overlap of at least half
/// the smaller height) into one rect per line, top to bottom.
pub fn merge_lines(mut rects: Vec<Rect>) -> Vec<Rect> {
    rects.retain(|r| !r.is_empty());
    rects.sort_by_key(|r| (r.y, r.x));
    let mut out: Vec<Rect> = Vec::with_capacity(rects.len());
    for r in rects {
        if let Some(line) = out.iter_mut().rev().find(|l| same_line(l, &r)) {
            *line = line.union(&r);
        } else {
            out.push(r);
        }
    }
    out.sort_by_key(|r| (r.y, r.x));
    out
}

fn same_line(a: &Rect, b: &Rect) -> bool {
    let overlap = a.bottom().min(b.bottom()) - a.y.max(b.y);
    overlap * 2 >= a.h.min(b.h)
}

/// Line rects to covers: padded like OCR covers (so glyph edges don't peek
/// out) and clipped to what can be visible (the element's viewport within its
/// window, plus the padding).
pub fn cover_rects(lines: &[Rect], visible: Rect) -> Vec<Rect> {
    lines
        .iter()
        .take(MAX_RECTS_PER_DETECTION)
        .filter_map(|r| {
            let pad = word_padding(r.h);
            let c = r.inflate(pad).intersect(&visible.inflate(pad));
            (!c.is_empty()).then_some(c)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Results

/// One thing found in an app's text, in desktop pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub category: Category,
    pub confidence: f32,
    pub rects: Vec<Rect>,
}

/// Candidates for the engine from what was found in each window. Exact
/// duplicates (the same text read through nested elements) and covers lying
/// inside a cover of the same category are dropped; the most confident wins.
pub fn candidates(found: &[(WindowId, &Found)]) -> Vec<Candidate> {
    let mut all: Vec<Candidate> = found
        .iter()
        .flat_map(|(window, f)| {
            f.rects.iter().map(|r| Candidate {
                rect: *r,
                category: f.category,
                confidence: f.confidence,
                source: CandidateSource::UiaText,
                window: Some(*window),
            })
        })
        .filter(|c| !c.rect.is_empty())
        .collect();
    // Bigger first, then more confident, so containers are kept.
    all.sort_by(|a, b| {
        b.rect
            .area()
            .cmp(&a.rect.area())
            .then(b.confidence.total_cmp(&a.confidence))
    });
    let mut out: Vec<Candidate> = Vec::with_capacity(all.len());
    for c in all {
        let covered = out
            .iter_mut()
            .find(|o| o.window == c.window && o.category == c.category && o.rect.contains(&c.rect));
        match covered {
            Some(o) => o.confidence = o.confidence.max(c.confidence),
            None => out.push(c),
        }
    }
    out.sort_by_key(|c| (c.window, c.rect.y, c.rect.x, c.rect.w, c.rect.h));
    out
}

/// How a window's results relate to where the window is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    Same,
    /// Same size, moved by (dx, dy): content moves with it.
    Moved(i32, i32),
    /// Size changed: text reflows, results can't be shifted.
    Resized,
}

pub fn follow(read_at: Rect, now: Rect) -> Follow {
    if read_at == now {
        Follow::Same
    } else if read_at.w == now.w && read_at.h == now.h {
        Follow::Moved(now.x - read_at.x, now.y - read_at.y)
    } else {
        Follow::Resized
    }
}

/// Shift results with a window that moved.
pub fn shift(found: &mut [Found], dx: i32, dy: i32) {
    for f in found {
        for r in &mut f.rects {
            *r = r.offset(dx, dy);
        }
    }
}

/// Results that haven't been confirmed by a successful read for this long are
/// dropped: something keeps failing, so we can't vouch for them any more.
pub const MAX_UNCONFIRMED_MS: u64 = 10_000;

pub fn still_trusted(confirmed_ms: u64, now: u64) -> bool {
    now.saturating_sub(confirmed_ms) <= MAX_UNCONFIRMED_MS
}

// ---------------------------------------------------------------------------
// Which windows, in what order

/// Is this window worth reading? Not for windows that are covered whole
/// anyway (password managers, authenticators, blocked apps, sites and links,
/// banking and password pages, private browser windows, toasts), windows the
/// user said never to touch, or Veil's own.
pub fn should_read(w: &WindowInfo, config: &Config) -> bool {
    if !matches!(w.kind, WindowKind::Normal | WindowKind::Popup) || w.rect.is_empty() {
        return false;
    }
    let exe = w
        .app
        .exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&w.app.exe)
        .to_ascii_lowercase();
    if let Some(AppAction::AlwaysHide | AppAction::NeverTouch | AppAction::NotificationsOnly) =
        config.app_rule(&exe)
    {
        return false;
    }
    match apps::classify_app(&w.app) {
        AppClass::Veil => return false,
        AppClass::PasswordManager if config.category_enabled(Category::PasswordManager) => {
            return false;
        }
        AppClass::Authenticator if config.category_enabled(Category::TwoFactorCode) => {
            return false;
        }
        AppClass::CodeEditor | AppClass::Terminal
            if config.category_enabled(Category::CredentialFile)
                && apps::title_shows_credential_file(&w.app.title) =>
        {
            return false;
        }
        AppClass::Chat if config.category_enabled(Category::ChatMessages) => return false,
        AppClass::Email if config.category_enabled(Category::EmailInbox) => return false,
        AppClass::PhoneMirror if config.category_enabled(Category::PhoneMirror) => return false,
        AppClass::GameLauncher
            if config.category_enabled(Category::GameAccount)
                && apps::game_login_title(&w.app.title) =>
        {
            return false;
        }
        _ => {}
    }
    if config.hide_private_windows && w.private_browsing != PrivateBrowsing::No {
        return false;
    }
    if let Some(url) = w.url.as_deref().filter(|u| !u.trim().is_empty()) {
        let blocked: Vec<String> = config
            .blocked_sites
            .iter()
            .map(|s| veil_core::config::normalize_domain(s))
            .collect();
        if config.category_enabled(Category::BlockedSite)
            && (apps::url_matches_domains(url, &blocked)
                || LinkRules::new(&config.blocked_links).matches_url(url))
        {
            return false;
        }
        let covered = match apps::classify_url(url) {
            SiteClass::Banking => Some(Category::BankingSite),
            SiteClass::PasswordPage => Some(Category::PasswordManager),
            SiteClass::Chat => Some(Category::ChatMessages),
            SiteClass::Email => Some(Category::EmailInbox),
            SiteClass::GameAccount => Some(Category::GameAccount),
            SiteClass::BrowserAccount => Some(Category::BrowserAccount),
            SiteClass::Other => None,
        };
        if covered.is_some_and(|c| config.category_enabled(c))
            || (config.category_enabled(Category::CheckoutPage) && apps::is_checkout_url(url))
        {
            return false;
        }
    }
    true
}

/// Windows in the shared area worth looking at: app surfaces intersecting the
/// scope; for a window share, the shared window and its process's popups.
pub fn in_scope(
    windows: &[WindowInfo],
    scope: Rect,
    shared_window: Option<WindowId>,
) -> Vec<WindowInfo> {
    let shared_pid =
        shared_window.and_then(|id| windows.iter().find(|w| w.id == id).map(|w| w.pid));
    windows
        .iter()
        .filter(|w| matches!(w.kind, WindowKind::Normal | WindowKind::Popup))
        .filter(|w| w.rect.intersects(&scope))
        .filter(|w| match shared_window {
            Some(id) => w.id == id || Some(w.pid) == shared_pid,
            None => true,
        })
        .cloned()
        .collect()
}

/// The order to try character units in, most likely first. Chromium and
/// Firefox move by user-perceived character; Win32, WPF and WinUI text
/// controls by UTF-16 unit.
pub fn units_order(framework: &str) -> [Units; 3] {
    if framework.eq_ignore_ascii_case("chrome") || framework.eq_ignore_ascii_case("gecko") {
        [Units::Clusters, Units::Scalars, Units::Utf16]
    } else {
        [Units::Utf16, Units::Clusters, Units::Scalars]
    }
}

/// Reading order: the foreground window first, then the others by size
/// (biggest first: they show the most text).
pub fn order_targets(mut windows: Vec<WindowInfo>) -> Vec<WindowInfo> {
    windows.sort_by(|a, b| {
        b.foreground
            .cmp(&a.foreground)
            .then(b.rect.area().cmp(&a.rect.area()))
            .then(a.z.cmp(&b.z))
    });
    windows
}

// ---------------------------------------------------------------------------
// When to read

/// Foreground window: periodic re-read (safety net under the events).
pub const FOREGROUND_READ_MS: u64 = 1_000;
/// Other windows in the shared area.
pub const BACKGROUND_READ_MS: u64 = 3_000;
pub const FOREGROUND_DISCOVER_MS: u64 = 5_000;
pub const BACKGROUND_DISCOVER_MS: u64 = 15_000;
/// A slow window is read at most once per this many times its read cost.
pub const SLOW_FACTOR: u64 = 8;
pub const MAX_READ_INTERVAL_MS: u64 = 30_000;
/// Events are coalesced: read once things are quiet for this long...
pub const EVENT_QUIET_MS: u64 = 120;
/// ...but never later than this after the first event.
pub const EVENT_MAX_DELAY_MS: u64 = 400;
/// Structure changes trigger a new search for text elements at most this often.
pub const STRUCTURE_REDISCOVER_MS: u64 = 1_500;

/// Kinds of change reported by UIA events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Text,
    Structure,
    Scroll,
    Focus,
}

/// Coalesces a burst of events into one read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Debounce {
    first: u64,
    last: u64,
}

impl Debounce {
    pub fn new(now: u64) -> Self {
        Self {
            first: now,
            last: now,
        }
    }

    pub fn note(&mut self, now: u64) {
        self.last = now;
    }

    pub fn due_at(&self) -> u64 {
        (self.last + EVENT_QUIET_MS).min(self.first + EVENT_MAX_DELAY_MS)
    }
}

/// Per-window timing: periodic reads, event-driven reads, discovery, and
/// back-off for windows that are slow to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    pub next_read: u64,
    pub next_discover: u64,
    pub pending: Option<Debounce>,
    pub rediscover_pending: Option<Debounce>,
    pub last_discover: u64,
    /// Cost of the last read (ms), for back-off.
    pub last_cost: u64,
    /// Don't touch the window before this (it stopped answering).
    pub cooldown_until: u64,
}

impl Clock {
    /// A window seen for the first time: discover and read now.
    pub fn new(now: u64) -> Self {
        Self {
            next_read: now,
            next_discover: now,
            pending: None,
            rediscover_pending: None,
            last_discover: 0,
            last_cost: 0,
            cooldown_until: 0,
        }
    }

    pub fn on_change(&mut self, change: Change, now: u64) {
        match &mut self.pending {
            Some(d) => d.note(now),
            None => self.pending = Some(Debounce::new(now)),
        }
        if matches!(change, Change::Structure | Change::Focus) {
            match &mut self.rediscover_pending {
                Some(d) => d.note(now),
                None => self.rediscover_pending = Some(Debounce::new(now)),
            }
        }
    }

    /// Ask for a read as soon as possible (window resized, element gone).
    pub fn read_soon(&mut self, now: u64) {
        self.next_read = self.next_read.min(now);
    }

    pub fn discover_soon(&mut self, now: u64) {
        self.next_discover = self.next_discover.min(now);
    }

    fn interval(&self, foreground: bool) -> u64 {
        let base = if foreground {
            FOREGROUND_READ_MS
        } else {
            BACKGROUND_READ_MS
        };
        base.max(self.last_cost * SLOW_FACTOR)
            .min(MAX_READ_INTERVAL_MS)
    }

    pub fn discover_due(&self, now: u64) -> bool {
        if now < self.cooldown_until {
            return false;
        }
        if now >= self.next_discover {
            return true;
        }
        self.rediscover_pending.is_some_and(|d| {
            now >= d.due_at() && now >= self.last_discover + STRUCTURE_REDISCOVER_MS
        })
    }

    pub fn read_due(&self, now: u64) -> bool {
        if now < self.cooldown_until {
            return false;
        }
        now >= self.next_read || self.pending.is_some_and(|d| now >= d.due_at())
    }

    /// When this window next needs attention (for the worker's sleep).
    pub fn next_due(&self) -> u64 {
        let mut t = self.next_read.min(self.next_discover);
        if let Some(d) = self.pending {
            t = t.min(d.due_at());
        }
        if let Some(d) = self.rediscover_pending {
            t = t.min(d.due_at().max(self.last_discover + STRUCTURE_REDISCOVER_MS));
        }
        t.max(self.cooldown_until)
    }

    pub fn discovered(&mut self, now: u64, foreground: bool) {
        self.last_discover = now;
        self.rediscover_pending = None;
        self.next_discover = now
            + if foreground {
                FOREGROUND_DISCOVER_MS
            } else {
                BACKGROUND_DISCOVER_MS
            };
    }

    pub fn read_done(&mut self, now: u64, cost_ms: u64, foreground: bool) {
        self.last_cost = cost_ms;
        self.pending = None;
        self.next_read = now + self.interval(foreground);
    }

    /// The window stopped answering: leave it alone for a while.
    pub fn cool_down(&mut self, now: u64, ms: u64) {
        self.cooldown_until = now + ms;
        self.pending = None;
        self.rediscover_pending = None;
        self.next_read = self.cooldown_until;
        self.next_discover = self.cooldown_until;
    }
}

/// A time budget for one round of work.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    end: u64,
}

impl Budget {
    pub fn new(now: u64, ms: u64) -> Self {
        Self { end: now + ms }
    }

    pub fn exhausted(&self, now: u64) -> bool {
        now >= self.end
    }
}

/// Points to ask "which text is here?" inside an element's visible area: the
/// corners and the middles of the top and bottom edges, top-left first and
/// bottom-right last. The earliest and latest positions found bound the
/// visible text. (Each is a hit test in the app: about 2 ms in Chromium.)
pub fn sample_points(visible: Rect) -> Vec<(i32, i32)> {
    if visible.w < 8 || visible.h < 8 {
        return Vec::new();
    }
    let inset = 4.min(visible.w / 4).min(visible.h / 4);
    let xs = [
        visible.x + inset,
        visible.x + visible.w / 2,
        visible.right() - 1 - inset,
    ];
    let ys = [visible.y + inset, visible.bottom() - 1 - inset];
    ys.iter()
        .flat_map(|&y| xs.iter().map(move |&x| (x, y)))
        .collect()
}

#[cfg(test)]
mod tests;
