//! The browser extension (docs/browser-extension.md). Page text goes
//! through the detectors (`browser.scan`, stateless); each browser window's
//! active tab report (`browser.page`) becomes covers for what it found, the
//! window's address and private mode, and a vouch for the page's text so
//! OCR needn't read it the moment it changes (it still does within
//! `BROWSER_CHECK_MS`, as a safety net). Nothing here logs more than counts.

use std::collections::BTreeMap;

use veil_core::Category;
use veil_core::Rect;
use veil_core::config::Strictness;
use veil_core::detect::{DetectorSet, TextContext, TextOrigin};
use veil_core::games::{BROWSER_CHECK_MS, Pace, PacedArea};
use veil_core::private_link::private_link_confidence;
use veil_core::scene::{PrivateBrowsing, WindowId};
use veil_protocol::browser_limits::{
    MAX_BLOCK_UNITS, MAX_BLOCKS, MAX_CONTEXT_UNITS, MAX_HITS, MAX_MEDIA, MAX_PASSWORDS,
    MAX_SCAN_BYTES, STALE_MS,
};
use veil_protocol::{
    BrowserActive, BrowserAttach, BrowserAttachResult, BrowserHit, BrowserKind, BrowserPage,
    BrowserScan, BrowserScanResult, Check, Event,
};

use super::calls::json;
use super::{ApiError, ApiResult, ClientCtx, Engine, Inner};
use crate::platform::BrowserPageArea;
use crate::scene::{BrowserInfo, BrowserSet, css_to_desktop, subtract};

/// A report vouches for frames captured this long before the page was
/// measured (frames shown before a measure can still show what the page
/// held a moment earlier).
pub(super) const VOUCH_MARGIN_MS: u64 = 50;
/// Reports older than this when they arrive vouch for nothing (Unix ms by
/// both clocks: the content script's and the engine's).
const MAX_VOUCH_AGE_MS: f64 = 500.0;
/// How far the two clocks may disagree the other way.
const CLOCK_SKEW_MS: f64 = 50.0;
/// From a window appearing, going or moving to a captured frame showing it.
/// No vouch speaks for frames that recent after a window change.
const WINDOW_SETTLE_MS: u64 = 100;
/// The strip along the bottom of the page where the browser shows a link's
/// address while the pointer is on it (DIPs). The extension can't see it,
/// so it is never vouched for: OCR reads it as usual.
const STATUS_STRIP_DIP: f64 = 32.0;
/// Password fields, as UI Automation reports them.
const PASSWORD_CONFIDENCE: f32 = 0.95;
const REVEALED_CONFIDENCE: f32 = 0.90;
/// How often reports are checked for going stale.
const CHECK_MS: u64 = 250;
/// More rect pieces than this from subtracting what's above a page: give up
/// on that page (nothing vouched or paced, OCR reads it as usual).
const MAX_PIECES: usize = 64;

/// One browser extension connection.
#[derive(Debug)]
pub(super) struct BrowserConn {
    kind: BrowserKind,
    /// The browser process (its top-level windows are the candidates).
    pid: u32,
    last_seq: Option<u64>,
    /// By the browser's own window id.
    windows: BTreeMap<i64, BrowserWin>,
}

/// The last report for one browser window.
#[derive(Debug)]
struct BrowserWin {
    page: BrowserPage,
    /// Engine clock when it arrived.
    at_ms: u64,
    /// The page areas it was matched to: more than one when they can't be
    /// told apart (then it only adds covers, on all of them).
    areas: Vec<BrowserPageArea>,
}

impl BrowserWin {
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.at_ms) < STALE_MS
    }

    /// Speaks for exactly one window, recently.
    fn sure(&self, now: u64) -> bool {
        self.fresh(now) && self.areas.len() == 1
    }
}

/// What the reports mean right now (see [`Engine::apply_browsers`]).
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct BrowserState {
    /// Windows UI Automation leaves alone.
    extension_windows: Vec<WindowId>,
    /// Page areas OCR waits on (`Pace::Extension`).
    pub(super) paced: Vec<PacedArea>,
    /// `browserActive` as last sent.
    active: Option<bool>,
    last_check_ms: u64,
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// UTF-16 offset of byte offset `at` in `s`.
fn utf16_at(s: &str, at: usize) -> u32 {
    let at = at.min(s.len());
    let prefix = s.get(..at).unwrap_or(s);
    u32::try_from(utf16_len(prefix)).unwrap_or(u32::MAX)
}

/// Run the detectors over page text. Stateless: nothing of the text is kept.
pub(super) fn scan_blocks(set: &DetectorSet, p: &BrowserScan) -> Result<Vec<BrowserHit>, ApiError> {
    if p.blocks.len() > MAX_BLOCKS {
        return Err(ApiError::bad_request("too many blocks"));
    }
    let mut bytes = 0usize;
    for b in &p.blocks {
        bytes += b.text.len();
        // Cheap bounds first: a UTF-16 unit is at most 3 bytes of UTF-8.
        let long = |s: &str, max: usize| s.len() > max && (s.len() > 3 * max || utf16_len(s) > max);
        if long(&b.text, MAX_BLOCK_UNITS)
            || long(&b.before, MAX_CONTEXT_UNITS)
            || long(&b.after, MAX_CONTEXT_UNITS)
        {
            return Err(ApiError::bad_request("a block is too long"));
        }
    }
    if bytes > MAX_SCAN_BYTES {
        return Err(ApiError::bad_request("too much text"));
    }
    let ctx = TextContext {
        origin: TextOrigin::Uia,
        ..TextContext::default()
    };
    let mut hits = Vec::new();
    'blocks: for b in &p.blocks {
        for d in set.scan_between(&b.before, &b.text, &b.after, &ctx) {
            if hits.len() >= MAX_HITS {
                break 'blocks;
            }
            hits.push(BrowserHit {
                block: b.id,
                start: utf16_at(&b.text, d.range.start),
                end: utf16_at(&b.text, d.range.end),
                category: d.category,
                confidence: d.confidence,
            });
        }
    }
    Ok(hits)
}

/// Keep a report within the limits; anything that can't be trusted makes
/// it incomplete (or not ready) rather than wrong.
fn sanitize(p: &mut BrowserPage) {
    let dpr_ok = p.dpr.is_finite() && p.dpr > 0.0 && p.dpr <= 16.0;
    let size_ok = [p.viewport.w, p.viewport.h]
        .iter()
        .all(|v| v.is_finite() && *v > 0.0 && *v < 100_000.0);
    if !dpr_ok || !size_ok {
        p.ready = false;
    }
    if !p.ready {
        p.complete = false;
        p.hits.clear();
        p.passwords.clear();
        p.media.clear();
    }
    p.hits.truncate(MAX_HITS);
    p.passwords.truncate(MAX_PASSWORDS);
    if p.media.len() > MAX_MEDIA {
        p.media.truncate(MAX_MEDIA);
        p.complete = false;
    }
}

/// The page areas of `areas` this report is about. Several when they can't
/// be told apart.
fn match_areas(
    p: &BrowserPage,
    areas: Vec<BrowserPageArea>,
    dpi_of: impl Fn(u64) -> u32,
    foreground: impl Fn(u64) -> bool,
) -> Vec<BrowserPageArea> {
    // The page widget is the viewport's size in physical pixels.
    let by_size: Vec<BrowserPageArea> = if p.ready {
        let w = (p.viewport.w * p.dpr).round() as i32;
        let h = (p.viewport.h * p.dpr).round() as i32;
        let tol = (p.dpr.ceil() as i32).max(2);
        areas
            .into_iter()
            .filter(|a| (a.rect.w - w).abs() <= tol && (a.rect.h - h).abs() <= tol)
            .collect()
    } else {
        areas
    };
    if by_size.len() <= 1 {
        return by_size;
    }
    // The window `chrome.windows` describes (DIPs, with the invisible
    // resize borders), on its monitor's scale.
    let by_rect: Vec<BrowserPageArea> = by_size
        .iter()
        .copied()
        .filter(|a| {
            let scale = f64::from(dpi_of(a.window).max(1)) / 96.0;
            let tol = (24.0 * scale).round() as i32;
            let near = |dip: f64, px: i32| ((dip * scale).round() as i32 - px).abs() <= tol;
            let r = a.window_rect;
            near(p.window.left, r.x)
                && near(p.window.top, r.y)
                && near(p.window.width, r.w)
                && near(p.window.height, r.h)
        })
        .collect();
    if by_rect.len() == 1 {
        return by_rect;
    }
    let pool = if by_rect.is_empty() { by_size } else { by_rect };
    if p.window.focused {
        let fg: Vec<BrowserPageArea> = pool
            .iter()
            .copied()
            .filter(|a| foreground(a.window))
            .collect();
        if fg.len() == 1 {
            return fg;
        }
    }
    pool
}

/// `rects` minus everything in `by`. `None` past [`MAX_PIECES`].
fn minus(rects: Vec<Rect>, by: &[Rect]) -> Option<Vec<Rect>> {
    let mut out = rects;
    for b in by.iter().filter(|b| !b.is_empty()) {
        out = out.iter().flat_map(|r| subtract(r, b)).collect();
        if out.len() > MAX_PIECES {
            return None;
        }
    }
    Some(out)
}

impl Engine {
    pub(super) fn browser_attach(&self, ctx: &ClientCtx, p: BrowserAttach) -> ApiResult {
        let now = self.clock.now_ms();
        let mut inner = self.inner.lock();
        let had = inner.browser.insert(
            ctx.conn,
            BrowserConn {
                kind: p.browser,
                pid: p.browser_pid,
                last_seq: None,
                windows: BTreeMap::new(),
            },
        );
        if had.is_some_and(|c| !c.windows.is_empty()) {
            self.apply_browsers(&mut inner, now, None);
        }
        tracing::info!(conn = ctx.conn, browser = ?p.browser, "browser extension attached");
        let active = inner.session.phase.capturing();
        json(BrowserAttachResult { active })
    }

    pub(super) fn browser_scan(&self, p: BrowserScan) -> ApiResult {
        let config = self.current_config();
        let set =
            DetectorSet::with_not_sure(&config).with_vault(self.vault_view.lock().matcher.clone());
        let hits = scan_blocks(&set, &p)?;
        tracing::debug!(
            blocks = p.blocks.len(),
            found = hits.len(),
            "page text scanned"
        );
        json(BrowserScanResult { hits })
    }

    pub(super) fn browser_page(&self, ctx: &ClientCtx, mut p: BrowserPage) {
        let now = self.clock.now_ms();
        let mut inner = self.inner.lock();
        let Some(conn) = inner.browser.get_mut(&ctx.conn) else {
            tracing::debug!(
                conn = ctx.conn,
                "browser page before browser.attach; ignored"
            );
            return;
        };
        if conn.last_seq.is_some_and(|last| p.seq <= last) {
            return;
        }
        conn.last_seq = Some(p.seq);
        let pid = conn.pid;
        sanitize(&mut p);
        let areas = if pid == 0 {
            Vec::new()
        } else {
            let scene = &inner.scene;
            match_areas(
                &p,
                self.platform.browser_pages(pid),
                |w| self.platform.window_dpi(w).unwrap_or(96),
                |w| scene.window(w).is_some_and(|i| i.foreground),
            )
        };
        let id = p.window.id;
        if let Some(conn) = inner.browser.get_mut(&ctx.conn) {
            conn.windows.insert(
                id,
                BrowserWin {
                    page: p,
                    at_ms: now,
                    areas,
                },
            );
        }
        self.apply_browsers(&mut inner, now, Some((ctx.conn, id)));
    }

    pub(super) fn browser_gone(&self, ctx: &ClientCtx, window: i64) {
        let now = self.clock.now_ms();
        let mut inner = self.inner.lock();
        let removed = inner
            .browser
            .get_mut(&ctx.conn)
            .and_then(|c| c.windows.remove(&window))
            .is_some();
        if removed {
            self.apply_browsers(&mut inner, now, None);
        }
    }

    /// One health line per browser with the extension connected (the app's
    /// Integrations page shows it).
    pub(super) fn browser_checks(inner: &Inner) -> Vec<Check> {
        let mut kinds: Vec<BrowserKind> = inner.browser.values().map(|c| c.kind).collect();
        kinds.sort_by_key(|k| browser_id(*k));
        kinds.dedup();
        kinds
            .into_iter()
            .map(|k| {
                crate::health::check(
                    format!("browser.{}", browser_id(k)),
                    true,
                    false,
                    format!(
                        "{}: Veil reads pages through its extension",
                        browser_label(k)
                    ),
                )
            })
            .collect()
    }

    /// A connection went away: everything it reported goes with it.
    pub(super) fn browser_disconnected(&self, inner: &mut Inner, conn: u64) {
        if inner.browser.remove(&conn).is_some() {
            tracing::info!(conn, "browser extension disconnected");
            let now = self.clock.now_ms();
            self.apply_browsers(inner, now, None);
        }
    }

    /// Reports go stale, and `browserActive` follows protecting.
    pub(super) fn browser_tick(&self, inner: &mut Inner, now: u64) {
        let active = inner.session.phase.capturing();
        if inner.browser_state.active != Some(active) {
            inner.browser_state.active = Some(active);
            self.hub
                .broadcast(&Event::BrowserActive(BrowserActive { active }));
        }
        if inner.browser.values().all(|c| c.windows.is_empty())
            || now.saturating_sub(inner.browser_state.last_check_ms) < CHECK_MS
        {
            return;
        }
        let last = std::mem::replace(&mut inner.browser_state.last_check_ms, now);
        // Only when something crossed a line since the last check: fresh to
        // stale, or gone.
        let crossed = inner
            .browser
            .values()
            .flat_map(|c| c.windows.values())
            .any(|w| {
                let age = now.saturating_sub(w.at_ms);
                let then = last.saturating_sub(w.at_ms);
                (age >= STALE_MS && then < STALE_MS) || age >= 2 * STALE_MS
            });
        if crossed {
            self.apply_browsers(inner, now, None);
        }
    }

    /// Bring the scene, sensing, pacing and capture in line with the
    /// reports, now. `vouch_for`: the report that just arrived, whose page
    /// text is vouched for once its covers are out.
    pub(super) fn apply_browsers(
        &self,
        inner: &mut Inner,
        now: u64,
        vouch_for: Option<(u64, i64)>,
    ) {
        let vouch = self.refresh_browsers(inner, now, vouch_for);
        // Regions first (with what the report found), then the vouch.
        self.evaluate_locked(inner, true);
        if let Some(plan) = vouch {
            self.vouch_page(inner, now, plan);
        }
    }

    /// Windows moved, stacked differently or came and went: where pages
    /// are, what's above them and what is paced follow at the next
    /// evaluation.
    pub(super) fn browser_windows_changed(&self, inner: &mut Inner) {
        if inner.browser.values().any(|c| !c.windows.is_empty()) {
            let now = self.clock.now_ms();
            self.refresh_browsers(inner, now, None);
        }
    }

    /// The scene, sensing and the paced areas from the reports (see
    /// [`Self::apply_browsers`]); what `vouch_for` may vouch for.
    ///
    /// A report that is stale (no word for `STALE_MS`) keeps its covers but
    /// nothing else: the window is read from the outside again at once.
    /// After twice that its covers go too; OCR has read it by then.
    fn refresh_browsers(
        &self,
        inner: &mut Inner,
        now: u64,
        vouch_for: Option<(u64, i64)>,
    ) -> Option<VouchPlan> {
        let frame = self.latest_frame(inner);
        let (trusting, hide_private) = {
            let cfg = inner.store.config();
            (
                cfg.strictness != Strictness::Paranoid,
                cfg.hide_private_windows,
            )
        };
        for c in inner.browser.values_mut() {
            c.windows
                .retain(|_, w| now.saturating_sub(w.at_ms) < 2 * STALE_MS);
        }
        let mut sets: BTreeMap<(u64, i64), BrowserSet> = BTreeMap::new();
        let mut info: BTreeMap<WindowId, BrowserInfo> = BTreeMap::new();
        let mut extension_windows = Vec::new();
        let mut paced = Vec::new();
        let mut vouch: Option<VouchPlan> = None;
        for (&conn, c) in &inner.browser {
            for (&id, w) in &c.windows {
                let mut set = BrowserSet {
                    dpr: w.page.dpr,
                    ..BrowserSet::default()
                };
                let link = w.page.url.as_deref().and_then(private_link_confidence);
                for a in &w.areas {
                    // Where the page is now (the window may have moved).
                    let Some(page) = self
                        .platform
                        .client_rect(a.widget)
                        .filter(|r| !r.is_empty())
                    else {
                        continue;
                    };
                    set.placements.push((a.window, page));
                    if let (Some(confidence), Some(win)) =
                        (link, self.platform.window_rect(a.window))
                    {
                        // A link that carries a token: the toolbar above the
                        // page shows it.
                        let band = Rect::from_ltrb(win.x, win.y, win.right(), page.y);
                        if !band.is_empty() {
                            set.fixed
                                .push((a.window, band, Category::PrivateLink, confidence));
                        }
                    }
                }
                set.hits = w
                    .page
                    .hits
                    .iter()
                    .map(|h| (h.rect, h.category, h.confidence))
                    .chain(w.page.passwords.iter().map(|f| {
                        let c = if f.revealed {
                            REVEALED_CONFIDENCE
                        } else {
                            PASSWORD_CONFIDENCE
                        };
                        (f.rect, Category::Password, c)
                    }))
                    .collect();
                let sure = w.sure(now) && set.placements.len() == 1;
                if sure {
                    let (window, page) = set.placements[0];
                    info.insert(
                        window,
                        BrowserInfo {
                            url: w.page.url.clone(),
                            private_browsing: match (hide_private, w.page.window.incognito) {
                                (false, _) => PrivateBrowsing::No,
                                (true, true) => PrivateBrowsing::Yes,
                                (true, false) => PrivateBrowsing::No,
                            },
                        },
                    );
                    if trusting && w.page.ready {
                        extension_windows.push(window);
                        if w.page.complete
                            && let Some(text) = self.page_text_area(inner, window, page, &w.page)
                        {
                            paced.extend(text.iter().map(|&rect| PacedArea {
                                rect,
                                pace: Pace::Extension(BROWSER_CHECK_MS),
                            }));
                            if vouch_for == Some((conn, id)) {
                                vouch = Some(VouchPlan {
                                    window,
                                    pid: c.pid,
                                    page,
                                    text,
                                    measured_at: w.page.measured_at,
                                });
                            }
                        }
                    }
                }
                sets.insert((conn, id), set);
            }
        }
        for key in inner.scene.browser_keys() {
            if !sets.contains_key(&key) {
                inner.scene.clear_browser(key, frame);
            }
        }
        for (key, set) in sets {
            inner.scene.set_browser(key, set, frame);
        }
        inner.scene.set_browser_info(info, frame);
        extension_windows.sort_unstable();
        extension_windows.dedup();
        if extension_windows != inner.browser_state.extension_windows {
            tracing::debug!(
                windows = extension_windows.len(),
                "browser windows the extension reports"
            );
            if let Some(s) = &inner.sense {
                s.set_extension_windows(extension_windows.clone());
            }
            inner.browser_state.extension_windows = extension_windows;
        }
        inner.browser_state.paced = paced;
        vouch
    }

    /// Tell capture the page's text was read, as of a little before the
    /// report was measured, unless something else can have been on it then:
    /// a window that came, went or moved since shortly before, anything
    /// above the browser now, the browser's own popups over the page, or
    /// content that stays covered until it is checked.
    fn vouch_page(&self, inner: &Inner, now: u64, plan: VouchPlan) {
        let Some(p) = &inner.pipeline else { return };
        if !inner.session.phase.capturing() || inner.watchdog.sense_stalled() {
            return;
        }
        let Some(at_ms) = self.vouch_time(inner, now, plan.measured_at) else {
            tracing::trace!("browser page not vouched for: too old, or windows changed");
            return;
        };
        // What's above the window right now, not as sensing last listed it.
        let Some(above) = self.platform.windows_above(plan.window) else {
            return;
        };
        // The browser's own popups (autofill, a list, a bubble) can change
        // what the page shows without the page knowing.
        if above
            .iter()
            .any(|&(r, pid)| pid == plan.pid && r.intersects(&plan.page))
        {
            return;
        }
        let cut: Vec<Rect> = above
            .iter()
            .map(|&(r, _)| r)
            .chain(inner.last_pending.iter().copied())
            .collect();
        let Some(rects) = minus(plan.text, &cut) else {
            return;
        };
        let rects: Vec<Rect> = rects.into_iter().filter(|r| !r.is_empty()).collect();
        if !rects.is_empty() {
            p.vouch(at_ms, &rects);
        }
    }

    /// The newest capture time a report measured at `measured_at` (Unix ms)
    /// can speak for, on the engine clock: `None` when the report is too
    /// old or a window changed too recently for any.
    fn vouch_time(&self, inner: &Inner, now: u64, measured_at: f64) -> Option<u64> {
        // NaN and infinities too.
        if !measured_at.is_finite() || measured_at <= 0.0 {
            return None;
        }
        let age = self.clock.unix_ms() as f64 - measured_at;
        if !(-CLOCK_SKEW_MS..=MAX_VOUCH_AGE_MS).contains(&age) {
            return None;
        }
        let at = now.checked_sub(age.max(0.0).round() as u64 + VOUCH_MARGIN_MS)?;
        let changed = inner.sense.as_ref()?.last_window_change_ms();
        (changed.saturating_add(WINDOW_SETTLE_MS) <= at).then_some(at)
    }

    /// The part of a page the extension reads whole: the page area minus
    /// its pictures, the status strip along its bottom and anything above
    /// the window. `None` when that can't be worked out.
    fn page_text_area(
        &self,
        inner: &Inner,
        window: WindowId,
        page: Rect,
        report: &BrowserPage,
    ) -> Option<Vec<Rect>> {
        let scene = &inner.scene;
        let me = scene.window(window)?;
        let (z, pid) = (me.z, me.pid);
        let above = || scene.windows().iter().filter(move |o| o.z < z);
        // The browser's own popups over the page: what it shows may not be
        // the page's (an autofill preview in a field, say). OCR reads it.
        if above().any(|o| o.pid == pid && o.rect.intersects(&page)) {
            return None;
        }
        let dpr = report.dpr;
        let origin = (page.x, page.y);
        let mut cut: Vec<Rect> = report
            .media
            .iter()
            .filter_map(|m| css_to_desktop(origin, dpr, m))
            .collect();
        // The status strip is browser UI: device pixels by the monitor's scale.
        let scale = f64::from(self.platform.window_dpi(window).unwrap_or(96).max(96)) / 96.0;
        let strip = (STATUS_STRIP_DIP * scale).ceil() as i32;
        cut.push(Rect::from_ltrb(
            page.x,
            page.bottom() - strip,
            page.right(),
            page.bottom(),
        ));
        cut.extend(above().map(|o| o.rect));
        // Windows that let what's under them show through still draw over it.
        cut.extend(scene.see_through().iter().map(|s| s.rect));
        let left = minus(vec![page], &cut)?;
        let left: Vec<Rect> = left.into_iter().filter(|r| !r.is_empty()).collect();
        (!left.is_empty()).then_some(left)
    }
}

/// What a report that just arrived may vouch for (see
/// [`Engine::vouch_page`]).
#[derive(Debug)]
struct VouchPlan {
    window: WindowId,
    /// The browser process.
    pid: u32,
    page: Rect,
    /// The page minus what the extension can't read and what's above it, as
    /// sensing last listed the windows.
    text: Vec<Rect>,
    measured_at: f64,
}

/// The id in health checks (`browser.<id>`), as on the wire.
pub(super) fn browser_id(k: BrowserKind) -> &'static str {
    match k {
        BrowserKind::Chrome => "chrome",
        BrowserKind::Edge => "edge",
        BrowserKind::Brave => "brave",
        BrowserKind::Opera => "opera",
        BrowserKind::Vivaldi => "vivaldi",
        BrowserKind::Chromium => "chromium",
        BrowserKind::Other => "other",
    }
}

fn browser_label(k: BrowserKind) -> &'static str {
    match k {
        BrowserKind::Chrome => "Chrome",
        BrowserKind::Edge => "Edge",
        BrowserKind::Brave => "Brave",
        BrowserKind::Opera => "Opera",
        BrowserKind::Vivaldi => "Vivaldi",
        BrowserKind::Chromium => "Chromium",
        BrowserKind::Other => "Your browser",
    }
}

#[cfg(test)]
impl BrowserState {
    pub(super) fn extension_windows(&self) -> &[WindowId] {
        &self.extension_windows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_protocol::{BrowserBlock, BrowserPageHit, BrowserWindow, CssRect, CssSize};

    fn area(window: u64, rect: Rect, window_rect: Rect) -> BrowserPageArea {
        BrowserPageArea {
            window,
            widget: window + 1,
            rect,
            window_rect,
        }
    }

    fn page(dpr: f64, w: f64, h: f64) -> BrowserPage {
        BrowserPage {
            seq: 1,
            window: BrowserWindow {
                id: 7,
                left: 0.0,
                top: 0.0,
                width: 1000.0,
                height: 700.0,
                focused: true,
                state: "normal".into(),
                incognito: false,
            },
            ready: true,
            complete: true,
            dpr,
            viewport: CssSize { w, h },
            ..BrowserPage::default()
        }
    }

    #[test]
    fn utf16_offsets() {
        let s = "héllo 😀 a@b.co";
        let at = s.find('a').unwrap_or(0);
        // "h é l l o ␠ 😀(2 units) ␠" = 9 units before "a".
        assert_eq!(utf16_at(s, at), 9);
        assert_eq!(utf16_at(s, s.len()), utf16_len(s) as u32);
        // Never panics past the end or inside a character.
        assert_eq!(utf16_at(s, 10_000), utf16_len(s) as u32);
    }

    #[test]
    fn scans_page_text_and_answers_in_utf16() {
        let set = DetectorSet::new(&veil_core::Config::default());
        let p = BrowserScan {
            blocks: vec![
                BrowserBlock {
                    id: 3,
                    text: "Café 😀 write to visitor1@example.com".into(),
                    ..BrowserBlock::default()
                },
                BrowserBlock {
                    id: 4,
                    text: "nothing here".into(),
                    before: "visitor2@example.com".into(),
                    ..BrowserBlock::default()
                },
            ],
        };
        let hits = scan_blocks(&set, &p).expect("scan");
        assert_eq!(hits.len(), 1, "{hits:?}");
        let h = &hits[0];
        assert_eq!(h.block, 3);
        assert_eq!(h.category, Category::Email);
        let units: Vec<u16> = p.blocks[0].text.encode_utf16().collect();
        let found = String::from_utf16_lossy(&units[h.start as usize..h.end as usize]);
        assert_eq!(found, "visitor1@example.com");
    }

    #[test]
    fn scan_limits() {
        let set = DetectorSet::new(&veil_core::Config::default());
        let many = BrowserScan {
            blocks: vec![BrowserBlock::default(); MAX_BLOCKS + 1],
        };
        assert!(scan_blocks(&set, &many).is_err());
        let long = BrowserScan {
            blocks: vec![BrowserBlock {
                text: "a".repeat(MAX_BLOCK_UNITS + 1),
                ..BrowserBlock::default()
            }],
        };
        assert!(scan_blocks(&set, &long).is_err());
        let context = BrowserScan {
            blocks: vec![BrowserBlock {
                before: "é".repeat(MAX_CONTEXT_UNITS + 1),
                ..BrowserBlock::default()
            }],
        };
        assert!(scan_blocks(&set, &context).is_err());
        let total = BrowserScan {
            blocks: (0..20)
                .map(|id| BrowserBlock {
                    id,
                    text: "a".repeat(MAX_BLOCK_UNITS),
                    ..BrowserBlock::default()
                })
                .collect(),
        };
        assert!(scan_blocks(&set, &total).is_err());
    }

    #[test]
    fn untrustworthy_reports_are_cut_back() {
        let mut p = page(f64::NAN, 800.0, 600.0);
        p.hits.push(BrowserPageHit {
            rect: CssRect {
                x: 1.0,
                y: 1.0,
                w: 10.0,
                h: 10.0,
            },
            category: Category::Email,
            confidence: 0.9,
        });
        sanitize(&mut p);
        assert!(!p.ready && !p.complete && p.hits.is_empty());
        let mut p = page(1.0, 800.0, 600.0);
        p.media = vec![
            CssRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            };
            MAX_MEDIA + 1
        ];
        sanitize(&mut p);
        assert!(p.ready && !p.complete);
        assert_eq!(p.media.len(), MAX_MEDIA);
    }

    #[test]
    fn a_report_is_matched_by_its_page_size_then_its_window() {
        let a = area(10, Rect::new(0, 80, 1000, 600), Rect::new(0, 0, 1000, 700));
        let b = area(
            20,
            Rect::new(1000, 80, 1250, 750),
            Rect::new(1000, 0, 1250, 850),
        );
        let c = area(
            30,
            Rect::new(0, 880, 1000, 600),
            Rect::new(0, 800, 1000, 700),
        );
        let dpi = |_| 96;
        let none = |_| false;
        // At 125%: 800 x 600 CSS px is 1000 x 750 physical.
        let p = page(1.25, 1000.0, 600.0);
        assert_eq!(match_areas(&p, vec![a, b, c], dpi, none), vec![b]);
        // Two windows with the same page size: the window rect decides.
        let p = page(1.0, 1000.0, 600.0);
        assert_eq!(match_areas(&p, vec![a, b, c], dpi, none), vec![a]);
        // Neither rect fits: the focused one, else all of them.
        let mut p = page(1.0, 1000.0, 600.0);
        p.window.left = 5000.0;
        assert_eq!(match_areas(&p, vec![a, c], dpi, |w| w == 30), vec![c]);
        assert_eq!(match_areas(&p, vec![a, c], dpi, none), vec![a, c]);
        // Nothing that size: no match.
        let p = page(1.0, 640.0, 480.0);
        assert!(match_areas(&p, vec![a, b, c], dpi, none).is_empty());
    }

    #[test]
    fn subtracting_gives_up_rather_than_explode() {
        let page = Rect::new(0, 0, 1000, 1000);
        assert_eq!(minus(vec![page], &[]), Some(vec![page]));
        let holes: Vec<Rect> = (0..40)
            .flat_map(|i| (0..40).map(move |j| Rect::new(i * 25 + 5, j * 25 + 5, 10, 10)))
            .collect();
        assert_eq!(minus(vec![page], &holes), None);
    }
}
