//! Window-list state kept by the tracker, as pure logic:
//! - first-seen times;
//! - "verified": true once OCR has read the window's whole visible area (in
//!   the shared scope) after it appeared or changed size;
//! - foreground history for "hide this app".

use std::collections::{HashMap, VecDeque};

use veil_core::Rect;
use veil_core::apps;
use veil_core::scene::{AppIdentity, PrivateBrowsing, WindowId, WindowInfo, WindowKind};

use crate::geom;
use crate::private_window::{self, RootView, Signals, Subject};
use crate::url::{self, BrowserFamily, BrowserGuess};

/// A window as the tracker found it, before state is attached.
#[derive(Clone, PartialEq)]
pub struct RawWindow {
    pub id: WindowId,
    pub pid: u32,
    pub rect: Rect,
    pub app: AppIdentity,
    pub kind: WindowKind,
    /// Classification confidence (toasts, autofill popups).
    pub confidence: f32,
    /// Root owner window (menus, dropdowns and bubbles have one).
    pub owner: Option<WindowId>,
    /// A main window: unowned and shown on the taskbar.
    pub taskbar: bool,
    /// Known Gecko browsers while private windows are hidden: does the
    /// window's AppUserModelID say private browsing? `None` when none is
    /// set or it wasn't read.
    pub aumid_private: Option<bool>,
}

impl std::fmt::Debug for RawWindow {
    // Titles are private: only print structural fields.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawWindow")
            .field("id", &self.id)
            .field("pid", &self.pid)
            .field("rect", &self.rect)
            .field("kind", &self.kind)
            .finish()
    }
}

/// How windows become verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// Only an OCR pass over the visible area verifies a window.
    Ocr,
    /// OCR is switched off by the user: windows count as checked once they
    /// have been stable for the settle time.
    Settle,
}

/// With OCR switched off, windows count as checked once they have been
/// stable this long.
pub const SETTLE_MS: u64 = 100;
/// Remaining-area lists are capped; beyond this they are merged
/// (conservatively: merging only grows what still needs checking).
const MAX_FRAGMENTS: usize = 64;
const HISTORY_LEN: usize = 32;
/// Recent OCR results kept to apply to targets computed after they arrived.
const RECENT_ANALYSES: usize = 32;

#[derive(Debug, Clone)]
struct Entry {
    first_seen_ms: u64,
    rect: Rect,
    verified: bool,
    /// When the window appeared or last changed size. Only frames captured
    /// at or after this show its current content.
    changed_ms: u64,
    /// Visible parts not yet read since `changed_ms`.
    remaining: Vec<Rect>,
    /// `remaining` must be recomputed from the visible area.
    needs_target: bool,
}

#[derive(Debug, Default)]
pub struct TrackerState {
    entries: HashMap<WindowId, Entry>,
    history: VecDeque<WindowInfo>,
    last_foreground: Option<WindowId>,
    /// (captured_ms, rects) of recent OCR results in this scope.
    recent: VecDeque<(u64, Vec<Rect>)>,
}

/// The family of a known browser (not Electron apps that merely share a
/// browser's window class).
pub fn known_browser(app: &AppIdentity) -> Option<BrowserFamily> {
    match url::browser_guess(app, apps::classify_app(app)) {
        Some(BrowserGuess::Known(f)) => Some(f),
        _ => None,
    }
}

/// Private-browsing verdicts for `raw`, in order.
fn private_verdicts(
    raw: &[RawWindow],
    root_views: &HashMap<WindowId, RootView>,
) -> Vec<PrivateBrowsing> {
    let subjects: Vec<Subject> = raw
        .iter()
        .map(|r| {
            let family = known_browser(&r.app);
            let own = private_window::own_verdict(&Signals {
                family,
                title: &r.app.title,
                aumid_private: r.aumid_private,
                root_view: root_views.get(&r.id).copied(),
            });
            Subject {
                id: r.id,
                pid: r.pid,
                owner: r.owner,
                frame: r.taskbar,
                browser: family.is_some(),
                own,
            }
        })
        .collect();
    private_window::resolve(&subjects)
}

/// Windows that are shell chrome rather than "an app" for history purposes.
const SHELL_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "XamlExplorerHostIslandWindow",
];
const SHELL_EXES: &[&str] = &[
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "textinputhost.exe",
    "lockapp.exe",
];

fn is_app_window(w: &WindowInfo) -> bool {
    w.kind == WindowKind::Normal
        && !SHELL_CLASSES.contains(&w.app.class.as_str())
        && !SHELL_EXES.contains(&w.app.exe.as_str())
}

pub struct UpdateInput<'a> {
    /// Z-ordered, topmost first.
    pub raw: &'a [RawWindow],
    pub foreground: Option<WindowId>,
    pub urls: &'a HashMap<WindowId, String>,
    pub scope: Option<Rect>,
    pub shared_window: Option<WindowId>,
    pub now_ms: u64,
    pub mode: VerifyMode,
    /// When the hooks saw windows appear (create/show/uncloak/restore),
    /// which can be a little earlier than this snapshot.
    pub appeared: &'a HashMap<WindowId, u64>,
    /// While private windows are hidden: what UI Automation read from
    /// Chromium root views so far. `None` when the option is off (every
    /// window is then `PrivateBrowsing::No`).
    pub private: Option<&'a HashMap<WindowId, RootView>>,
}

impl TrackerState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build the window list and update per-window state.
    pub fn update(&mut self, input: &UpdateInput<'_>) -> Vec<WindowInfo> {
        let now = input.now_ms;
        self.entries
            .retain(|id, _| input.raw.iter().any(|r| r.id == *id));

        let mut out = Vec::with_capacity(input.raw.len());
        for (z, raw) in input.raw.iter().enumerate() {
            let visible = visible_area(input, z);
            let entry = self.entries.entry(raw.id).or_insert_with(|| {
                let seen = input.appeared.get(&raw.id).map_or(now, |t| (*t).min(now));
                Entry {
                    first_seen_ms: seen,
                    rect: raw.rect,
                    verified: false,
                    changed_ms: seen,
                    remaining: Vec::new(),
                    needs_target: true,
                }
            });
            if entry.rect.w != raw.rect.w || entry.rect.h != raw.rect.h {
                // Resized: content reflowed, read it again.
                entry.verified = false;
                entry.changed_ms = now;
                entry.needs_target = true;
            } else if entry.rect != raw.rect {
                let (dx, dy) = (raw.rect.x - entry.rect.x, raw.rect.y - entry.rect.y);
                for r in &mut entry.remaining {
                    *r = r.offset(dx, dy);
                }
            }
            entry.rect = raw.rect;

            if input.scope.is_some() && !entry.verified {
                if entry.needs_target {
                    entry.remaining = visible.clone();
                    entry.needs_target = false;
                    // Results that arrived before the target existed.
                    for (captured, rects) in &self.recent {
                        if *captured >= entry.changed_ms {
                            for r in rects {
                                entry.remaining = geom::subtract_from_all(&entry.remaining, r);
                            }
                        }
                    }
                } else {
                    entry.remaining = intersect_regions(&entry.remaining, &visible);
                }
                let settled = now >= entry.changed_ms + SETTLE_MS;
                entry.verified = match input.mode {
                    VerifyMode::Ocr => entry.remaining.is_empty(),
                    VerifyMode::Settle => settled,
                };
            }

            out.push(WindowInfo {
                id: raw.id,
                pid: raw.pid,
                rect: raw.rect,
                z: z as u32,
                app: raw.app.clone(),
                kind: raw.kind,
                url: input.urls.get(&raw.id).cloned(),
                private_browsing: PrivateBrowsing::No,
                foreground: input.foreground == Some(raw.id),
                verified: entry.verified,
                first_seen_ms: entry.first_seen_ms,
            });
        }

        if let Some(root_views) = input.private {
            let verdicts = private_verdicts(input.raw, root_views);
            for (w, v) in out.iter_mut().zip(verdicts) {
                w.private_browsing = v;
            }
        }
        self.update_history(&out, input.foreground);
        out
    }

    fn update_history(&mut self, list: &[WindowInfo], foreground: Option<WindowId>) {
        // Keep stored copies fresh.
        for h in self.history.iter_mut() {
            if let Some(cur) = list.iter().find(|w| w.id == h.id) {
                *h = cur.clone();
            }
        }
        if foreground == self.last_foreground {
            return;
        }
        let Some(fg) = foreground.and_then(|id| list.iter().find(|w| w.id == id)) else {
            // Foreground not in the list (own window, cloaked...): remember
            // nothing, but let the next real change register.
            self.last_foreground = foreground;
            return;
        };
        self.last_foreground = foreground;
        if !is_app_window(fg) {
            return;
        }
        self.history.retain(|h| h.id != fg.id);
        self.history.push_back(fg.clone());
        while self.history.len() > HISTORY_LEN {
            self.history.pop_front();
        }
    }

    /// OCR finished reading `rects` of a frame captured at `captured_ms`.
    /// Returns true when any window became verified.
    pub fn on_analyzed(&mut self, captured_ms: u64, rects: &[Rect]) -> bool {
        self.recent.push_back((captured_ms, rects.to_vec()));
        while self.recent.len() > RECENT_ANALYSES {
            self.recent.pop_front();
        }
        let mut flipped = false;
        for e in self.entries.values_mut() {
            // A frame captured before the window's current content existed
            // proves nothing about it.
            if e.verified || e.needs_target || captured_ms < e.changed_ms {
                continue;
            }
            for r in rects {
                e.remaining = geom::subtract_from_all(&e.remaining, r);
                if e.remaining.is_empty() {
                    break;
                }
            }
            if e.remaining.is_empty() {
                e.verified = true;
                flipped = true;
            }
        }
        flipped
    }

    /// The shared area changed (or a session started): nothing is verified
    /// until read again. Content times are kept: any frame of the new scope
    /// shows the windows' current content.
    pub fn reset_verification(&mut self) {
        self.recent.clear();
        for e in self.entries.values_mut() {
            e.verified = false;
            e.remaining.clear();
            e.needs_target = true;
        }
    }

    /// Most recent foreground app window not owned by `exclude_pids`.
    pub fn last_foreground(
        &self,
        exclude_pids: &[u32],
        current: &[WindowInfo],
        alive: impl Fn(WindowId) -> bool,
    ) -> Option<WindowInfo> {
        self.history
            .iter()
            .rev()
            .filter(|h| !exclude_pids.contains(&h.pid))
            .find_map(|h| match current.iter().find(|w| w.id == h.id) {
                Some(cur) => Some(cur.clone()),
                None if alive(h.id) => Some(h.clone()),
                None => None,
            })
    }
}

/// Visible part of window `z` inside the scope: its rect clipped to the
/// scope, minus every window above it. In a window share only the shared
/// window is in the picture, and nothing covers it.
fn visible_area(input: &UpdateInput<'_>, z: usize) -> Vec<Rect> {
    let Some(scope) = input.scope else {
        return Vec::new();
    };
    let raw = &input.raw[z];
    if let Some(shared) = input.shared_window {
        if raw.id != shared {
            return Vec::new();
        }
        let r = raw.rect.intersect(&scope);
        return if r.is_empty() { Vec::new() } else { vec![r] };
    }
    let base = raw.rect.intersect(&scope);
    if base.is_empty() {
        return Vec::new();
    }
    let mut region = vec![base];
    for above in &input.raw[..z] {
        if !above.rect.intersects(&base) {
            continue;
        }
        region = geom::subtract_from_all(&region, &above.rect);
        if region.is_empty() {
            break;
        }
        if region.len() > MAX_FRAGMENTS {
            // Stop subtracting: keeping more area to check is the safe side.
            break;
        }
    }
    region
}

/// Intersection of two rect sets (both lists of disjoint-ish rects).
fn intersect_regions(a: &[Rect], b: &[Rect]) -> Vec<Rect> {
    let mut out = Vec::new();
    for x in a {
        for y in b {
            let i = x.intersect(y);
            if !i.is_empty() {
                out.push(i);
            }
        }
    }
    if out.len() > MAX_FRAGMENTS {
        out = geom::merge_close(&out, 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: Rect = Rect::new(0, 0, 1920, 1080);

    fn raw(id: WindowId, rect: Rect) -> RawWindow {
        RawWindow {
            id,
            pid: id as u32 + 1000,
            rect,
            app: AppIdentity {
                exe: format!("app{id}.exe"),
                title: String::new(),
                class: "AppWindow".into(),
            },
            kind: WindowKind::Normal,
            confidence: 1.0,
            owner: None,
            taskbar: true,
            aumid_private: None,
        }
    }

    fn update(
        s: &mut TrackerState,
        raws: &[RawWindow],
        fg: Option<WindowId>,
        now: u64,
        scope: Option<Rect>,
    ) -> Vec<WindowInfo> {
        let urls = HashMap::new();
        let appeared = HashMap::new();
        s.update(&UpdateInput {
            raw: raws,
            foreground: fg,
            urls: &urls,
            scope,
            shared_window: None,
            now_ms: now,
            mode: VerifyMode::Ocr,
            appeared: &appeared,
            private: None,
        })
    }

    #[test]
    fn new_window_unverified_until_read() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(100, 100, 400, 300))];
        let list = update(&mut s, &raws, None, 1000, Some(SCOPE));
        assert!(!list[0].verified);
        assert_eq!(list[0].first_seen_ms, 1000);
        // A frame captured before the window appeared doesn't count.
        assert!(!s.on_analyzed(950, &[SCOPE]));
        // Half the window read: still unverified.
        assert!(!s.on_analyzed(1200, &[Rect::new(100, 100, 200, 300)]));
        // The other half.
        assert!(s.on_analyzed(1300, &[Rect::new(300, 100, 200, 300)]));
        let list = update(&mut s, &raws, None, 1400, Some(SCOPE));
        assert!(list[0].verified);
        assert_eq!(list[0].first_seen_ms, 1000);
    }

    #[test]
    fn occluded_parts_dont_need_reading() {
        let mut s = TrackerState::new();
        let raws = [
            raw(1, Rect::new(0, 0, 500, 1080)),  // on top
            raw(2, Rect::new(0, 0, 1000, 1080)), // half hidden under 1
        ];
        update(&mut s, &raws, None, 0, Some(SCOPE));
        // Reading only the visible half of window 2 verifies it.
        s.on_analyzed(500, &[Rect::new(500, 0, 500, 1080)]);
        let list = update(&mut s, &raws, None, 600, Some(SCOPE));
        assert!(!list[0].verified);
        assert!(list[1].verified);
    }

    #[test]
    fn outside_scope_is_trivially_verified_and_idle_is_not() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(3000, 0, 400, 300))];
        let list = update(&mut s, &raws, None, 0, None);
        assert!(!list[0].verified);
        let list = update(&mut s, &raws, None, 10, Some(SCOPE));
        assert!(list[0].verified);
    }

    #[test]
    fn resize_resets_and_move_keeps() {
        let mut s = TrackerState::new();
        let mut raws = [raw(1, Rect::new(100, 100, 400, 300))];
        update(&mut s, &raws, None, 0, Some(SCOPE));
        s.on_analyzed(500, &[SCOPE]);
        assert!(update(&mut s, &raws, None, 600, Some(SCOPE))[0].verified);

        raws[0].rect = Rect::new(150, 120, 400, 300); // moved
        assert!(update(&mut s, &raws, None, 700, Some(SCOPE))[0].verified);

        raws[0].rect = Rect::new(150, 120, 600, 300); // resized
        let list = update(&mut s, &raws, None, 800, Some(SCOPE));
        assert!(!list[0].verified);
        s.on_analyzed(950, &[SCOPE]);
        assert!(update(&mut s, &raws, None, 960, Some(SCOPE))[0].verified);
    }

    #[test]
    fn moved_window_keeps_pending_parts_aligned() {
        let mut s = TrackerState::new();
        let mut raws = [raw(1, Rect::new(100, 100, 400, 300))];
        update(&mut s, &raws, None, 0, Some(SCOPE));
        raws[0].rect = Rect::new(600, 100, 400, 300);
        update(&mut s, &raws, None, 50, Some(SCOPE));
        // Reading the old position doesn't verify it.
        s.on_analyzed(500, &[Rect::new(100, 100, 400, 300)]);
        assert!(!update(&mut s, &raws, None, 510, Some(SCOPE))[0].verified);
        s.on_analyzed(520, &[Rect::new(600, 100, 400, 300)]);
        assert!(update(&mut s, &raws, None, 530, Some(SCOPE))[0].verified);
    }

    #[test]
    fn reset_verification_on_new_scope() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(100, 100, 400, 300))];
        update(&mut s, &raws, None, 0, Some(SCOPE));
        s.on_analyzed(500, &[SCOPE]);
        assert!(update(&mut s, &raws, None, 600, Some(SCOPE))[0].verified);
        s.reset_verification();
        assert!(!update(&mut s, &raws, None, 710, Some(SCOPE))[0].verified);
        // The first frame of the new scope verifies it even though the
        // window itself didn't change (static screens send no more frames).
        assert!(s.on_analyzed(720, &[SCOPE]));
        assert!(update(&mut s, &raws, None, 730, Some(SCOPE))[0].verified);
    }

    #[test]
    fn results_before_target_still_count() {
        // OCR result handled after a scope reset but before the next
        // snapshot computed the window's target.
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(100, 100, 400, 300))];
        update(&mut s, &raws, None, 0, None);
        s.reset_verification();
        assert!(!s.on_analyzed(100, &[SCOPE]));
        assert!(update(&mut s, &raws, None, 110, Some(SCOPE))[0].verified);
    }

    #[test]
    fn appearance_time_from_hooks() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(100, 100, 400, 300))];
        let urls = HashMap::new();
        let appeared = HashMap::from([(1, 940u64)]);
        let input = UpdateInput {
            raw: &raws,
            foreground: None,
            urls: &urls,
            scope: Some(SCOPE),
            shared_window: None,
            now_ms: 1000,
            mode: VerifyMode::Ocr,
            appeared: &appeared,
            private: None,
        };
        assert_eq!(s.update(&input)[0].first_seen_ms, 940);
        // A frame captured between appearing and the snapshot counts.
        assert!(s.on_analyzed(960, &[SCOPE]));
    }

    #[test]
    fn settle_mode_verifies_without_ocr() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(100, 100, 400, 300))];
        let urls = HashMap::new();
        let appeared = HashMap::new();
        let mut input = UpdateInput {
            raw: &raws,
            foreground: None,
            urls: &urls,
            scope: Some(SCOPE),
            shared_window: None,
            now_ms: 0,
            mode: VerifyMode::Settle,
            appeared: &appeared,
            private: None,
        };
        assert!(!s.update(&input)[0].verified);
        input.now_ms = SETTLE_MS;
        assert!(s.update(&input)[0].verified);
    }

    #[test]
    fn window_share_only_needs_the_shared_window() {
        let mut s = TrackerState::new();
        let raws = [
            raw(1, Rect::new(0, 0, 800, 600)), // on top of the shared window
            raw(2, Rect::new(0, 0, 1000, 700)),
        ];
        let urls = HashMap::new();
        let appeared = HashMap::new();
        let input = UpdateInput {
            raw: &raws,
            foreground: None,
            urls: &urls,
            scope: Some(Rect::new(0, 0, 1000, 700)),
            shared_window: Some(2),
            now_ms: 0,
            mode: VerifyMode::Ocr,
            appeared: &appeared,
            private: None,
        };
        s.update(&input);
        // Window 1 doesn't occlude a window capture: all of 2 must be read.
        s.on_analyzed(200, &[Rect::new(800, 0, 200, 700)]);
        assert!(!s.update(&input)[1].verified);
        s.on_analyzed(300, &[Rect::new(0, 0, 1000, 700)]);
        assert!(s.update(&input)[1].verified);
    }

    #[test]
    fn foreground_history_skips_excluded_and_shell() {
        let mut s = TrackerState::new();
        let mut taskbar = raw(3, Rect::new(0, 1040, 1920, 40));
        taskbar.app.class = "Shell_TrayWnd".into();
        let raws = [
            raw(1, Rect::new(0, 0, 500, 500)),
            raw(2, Rect::new(500, 0, 500, 500)),
            taskbar,
        ];
        update(&mut s, &raws, Some(1), 0, Some(SCOPE));
        update(&mut s, &raws, Some(2), 10, Some(SCOPE));
        update(&mut s, &raws, Some(3), 20, Some(SCOPE));
        let current = update(&mut s, &raws, Some(3), 30, Some(SCOPE));

        let last = s.last_foreground(&[], &current, |_| true).unwrap();
        assert_eq!(last.id, 2);
        let pid2 = raws[1].pid;
        let last = s.last_foreground(&[pid2], &current, |_| true).unwrap();
        assert_eq!(last.id, 1);
        // Closed windows are skipped.
        let without_one = &current[1..];
        assert!(
            s.last_foreground(&[pid2], without_one, |id| id != 1)
                .is_none()
        );
        // A window missing from the list but still alive (e.g. minimized)
        // is returned from history.
        let last = s.last_foreground(&[pid2], without_one, |_| true);
        assert_eq!(last.map(|w| w.id), Some(1));
    }

    #[test]
    fn closed_windows_dropped_and_reappear_as_new() {
        let mut s = TrackerState::new();
        let raws = [raw(1, Rect::new(0, 0, 100, 100))];
        update(&mut s, &raws, None, 0, Some(SCOPE));
        update(&mut s, &[], None, 10, Some(SCOPE));
        let list = update(&mut s, &raws, None, 20, Some(SCOPE));
        assert_eq!(list[0].first_seen_ms, 20);
    }
    #[test]
    fn private_browsing_verdicts() {
        let browser = |id: WindowId, exe: &str, title: &str| {
            let mut r = raw(id, Rect::new(0, 0, 800, 600));
            r.pid = 50;
            r.app.exe = exe.into();
            r.app.title = title.into();
            r
        };
        let mut menu = browser(4, "chrome.exe", "");
        menu.kind = WindowKind::Popup;
        menu.taskbar = false;
        menu.owner = Some(1);
        let mut ff = browser(5, "firefox.exe", "Mozilla Firefox Private Browsing");
        ff.pid = 60;
        ff.aumid_private = Some(true);
        let mut ff_normal = browser(6, "firefox.exe", "Notes — Mozilla Firefox");
        ff_normal.pid = 60;
        ff_normal.aumid_private = Some(false);
        let raws = [
            browser(1, "chrome.exe", "Plan - Google Chrome"),
            browser(2, "chrome.exe", "Plan - Google Chrome"),
            browser(
                3,
                "msedge.exe",
                "Plan - [InPrivate] - Microsoft\u{200b} Edge",
            ),
            menu,
            ff,
            ff_normal,
            raw(7, Rect::new(0, 0, 10, 10)),
        ];
        let urls = HashMap::new();
        let appeared = HashMap::new();
        let mut roots = HashMap::new();
        roots.insert(1, RootView::Private);
        let mut s = TrackerState::new();
        let mut input = UpdateInput {
            raw: &raws,
            foreground: None,
            urls: &urls,
            scope: Some(SCOPE),
            shared_window: None,
            now_ms: 0,
            mode: VerifyMode::Ocr,
            appeared: &appeared,
            private: Some(&roots),
        };
        let got: Vec<PrivateBrowsing> = s
            .update(&input)
            .iter()
            .map(|w| w.private_browsing)
            .collect();
        use PrivateBrowsing::{No, Unknown, Yes};
        assert_eq!(got, vec![Yes, Unknown, Yes, Yes, Yes, No, No]);
        // Option off: nothing is worked out.
        input.private = None;
        assert!(s.update(&input).iter().all(|w| w.private_browsing == No));
    }
}
