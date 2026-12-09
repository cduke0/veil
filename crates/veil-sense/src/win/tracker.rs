//! Window tracker: its own thread with a message loop for WinEvent hooks.
//!
//! - A foreground hook is always installed (foreground history works while
//!   idle). The other hooks (create/destroy/show/hide, move/size,
//!   minimize, cloak, title, menus) are installed only while a scope is set.
//! - Hook callbacks only set a flag; the loop coalesces bursts (debounce
//!   16 ms, at most one snapshot per 33 ms) and re-enumerates every second
//!   anyway to catch anything the hooks missed (z-order changes without
//!   events, for one).
//! - Snapshots never block: titles come from `InternalGetWindowText`
//!   (no WM_GETTEXT to possibly hung windows), bounds from DWM.
//! - Each snapshot also picks out Veil's own windows and the windows above
//!   them (`SenseUpdate::VeilWindows`), so the highlight overlay can keep its
//!   boxes off Veil's windows. They stay out of the window list itself.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use crossbeam_channel::{Receiver, bounded};
use veil_core::clock::now_ms;
use veil_core::scene::{
    AppIdentity, Candidate, CandidateSource, ScreenLayer, SeeThroughWindow, WindowId, WindowInfo,
    WindowKind,
};
use veil_core::{Category, Rect};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MENUPOPUPEND,
    EVENT_SYSTEM_MENUSTART, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EnumChildWindows, EnumWindows,
    FindWindowExW, GA_ROOT, GA_ROOTOWNER, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetForegroundWindow, GetLayeredWindowAttributes, GetSystemMetrics, GetWindow,
    GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, TranslateMessage, WDA_EXCLUDEFROMCAPTURE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT,
};
use windows::core::{BOOL, PCWSTR, w};

use super::games::GameFacts;
use super::util::{
    ComGuard, ProcessNames, class_name, per_monitor_dpi_for_thread, process_exe, rect_from,
    window_aumid, window_id, window_text,
};
use crate::classify::{self, Layered, WindowAttrs};
use crate::explorer::{self, ExplorerParts};
use crate::private_window;
use crate::shared::{CHECK_WINDOWS, Shared, TrackerMsg};
use crate::url::BrowserFamily;
use crate::veil_stack::veil_stack;
use crate::windows_state::{RawWindow, UpdateInput, VerifyMode, known_browser};

const DEBOUNCE_MS: u64 = 16;
const MIN_INTERVAL_MS: u64 = 33;
const RESYNC_MS: u64 = 1000;
const WAKE_MSG: u32 = WM_APP + 0x56;

/// Hooks installed only while a scope is set.
const ACTIVE_HOOKS: &[(u32, u32)] = &[
    (EVENT_SYSTEM_MENUSTART, EVENT_SYSTEM_MENUPOPUPEND),
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

#[derive(Clone, Copy, Default)]
struct PendingEvents {
    dirty: bool,
    first_ms: u64,
    foreground: bool,
}

thread_local! {
    static EVENTS: Cell<PendingEvents> = const {
        Cell::new(PendingEvents { dirty: false, first_ms: 0, foreground: false })
    };
    /// When windows appeared (create / show / uncloak / restore), by HWND.
    /// The hook runs moments after the event, so this is earlier than the
    /// debounced snapshot that first lists the window.
    static APPEARED: RefCell<HashMap<WindowId, u64>> = RefCell::new(HashMap::new());
}

/// How long an appearance time is kept for a window not yet listed.
const APPEARED_KEEP_MS: u64 = 2000;

/// When a top-level window last appeared, went, moved, was minimized or
/// restored, or came to the front (`veil_core::clock`). `u64::MAX` while
/// that isn't known: the hooks aren't all in place.
static LAST_CHANGE_MS: AtomicU64 = AtomicU64::new(u64::MAX);

/// See [`LAST_CHANGE_MS`].
pub(crate) fn last_window_change_ms() -> u64 {
    LAST_CHANGE_MS.load(Ordering::SeqCst)
}

fn note_window_change(now: u64) {
    // Only ever forward; "unknown" (MAX) stays unknown, since max(MAX, now)
    // is MAX.
    LAST_CHANGE_MS.fetch_max(now, Ordering::SeqCst);
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.0.is_null() {
        return;
    }
    let foreground = event == EVENT_SYSTEM_FOREGROUND;
    let menu = (EVENT_SYSTEM_MENUSTART..=EVENT_SYSTEM_MENUPOPUPEND).contains(&event);
    if !foreground && !menu {
        // Only top-level windows themselves, not carets, cursors or children.
        if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
            return;
        }
        if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
            return;
        }
    }
    let now = now_ms();
    // A new title changes nothing over other windows.
    if event != EVENT_OBJECT_NAMECHANGE {
        note_window_change(now);
    }
    if matches!(
        event,
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND
    ) {
        APPEARED.with(|a| {
            a.borrow_mut().entry(window_id(hwnd)).or_insert(now);
        });
    }
    EVENTS.with(|e| {
        let mut p = e.get();
        if !p.dirty {
            p.dirty = true;
            p.first_ms = now;
        }
        p.foreground |= foreground;
        e.set(p);
    });
}

fn install(ranges: &[(u32, u32)]) -> Vec<HWINEVENTHOOK> {
    ranges
        .iter()
        .filter_map(|(min, max)| {
            let h = unsafe {
                SetWinEventHook(
                    *min,
                    *max,
                    None,
                    Some(on_win_event),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            (!h.0.is_null()).then_some(h)
        })
        .collect()
}

fn uninstall(hooks: &mut Vec<HWINEVENTHOOK>) {
    for h in hooks.drain(..) {
        unsafe {
            let _ = UnhookWinEvent(h);
        }
    }
}

pub(crate) fn spawn(
    shared: Arc<Shared>,
    rx: Receiver<TrackerMsg>,
) -> Result<(JoinHandle<()>, u32), String> {
    let (init_tx, init_rx) = bounded::<Result<u32, String>>(1);
    let handle = std::thread::Builder::new()
        .name("veil-sense-windows".into())
        .spawn(move || run(shared, rx, init_tx))
        .map_err(|e| format!("could not start the window tracker: {e}"))?;
    match init_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(tid)) => Ok((handle, tid)),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("the window tracker did not start".into()),
    }
}

fn run(
    shared: Arc<Shared>,
    rx: Receiver<TrackerMsg>,
    init_tx: crossbeam_channel::Sender<Result<u32, String>>,
) {
    per_monitor_dpi_for_thread();
    // For window properties (AppUserModelID). Without it those reads fail
    // and Gecko windows stay "unknown", which hides them: fail closed.
    let _com = ComGuard::mta().ok();
    let tid = unsafe {
        // Create this thread's message queue before anyone posts to it.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    };
    let mut fg_hooks = install(&[(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND)]);
    if fg_hooks.is_empty() {
        shared.set_health(CHECK_WINDOWS, false, "Window events are unavailable");
        let _ = init_tx.send(Err("SetWinEventHook failed".into()));
        return;
    }
    let _ = shared.tracker_waker.set(Box::new(move || unsafe {
        let _ = PostThreadMessageW(tid, WAKE_MSG, WPARAM(0), LPARAM(0));
    }));
    shared.beats.tracker.set_active(true);
    shared.set_health(CHECK_WINDOWS, true, "Tracking windows");
    let _ = init_tx.send(Ok(tid));

    let mut tracker = Tracker::new(shared.clone());
    let mut hooks: Vec<HWINEVENTHOOK> = Vec::new();
    let mut msg = MSG::default();
    tracker.snapshot(now_ms());

    while !shared.stopping() {
        shared.beats.tracker.beat();
        let active = shared.scope().rect.is_some();
        if active && hooks.is_empty() {
            hooks = install(ACTIVE_HOOKS);
            if hooks.len() < ACTIVE_HOOKS.len() {
                LAST_CHANGE_MS.store(u64::MAX, Ordering::SeqCst);
                shared.set_health(
                    CHECK_WINDOWS,
                    false,
                    "Some window events are unavailable; polling instead",
                );
            } else {
                // Whatever happened before the hooks is unknown: count it as now.
                LAST_CHANGE_MS.store(now_ms(), Ordering::SeqCst);
            }
        } else if !active && !hooks.is_empty() {
            uninstall(&mut hooks);
            LAST_CHANGE_MS.store(u64::MAX, Ordering::SeqCst);
        }

        let timeout = tracker.wait_ms(now_ms(), active);
        unsafe {
            MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    shared.stop.store(true, Ordering::Release);
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // Scope first: OCR results for a new scope must never be applied to
        // state from the old one.
        tracker.check_scope();
        for m in rx.try_iter() {
            tracker.handle(m);
        }
        tracker.tick(now_ms());
    }
    uninstall(&mut hooks);
    uninstall(&mut fg_hooks);
    shared.beats.tracker.set_active(false);
}

struct Tracker {
    shared: Arc<Shared>,
    names: ProcessNames,
    games: GameFacts,
    /// The foreground window, when it is a game (as of the last snapshot),
    /// and what was last sent about it.
    game: Option<WindowId>,
    last_game: Option<Option<WindowId>>,
    /// AppUserModelIDs found on Gecko windows (true: private), by window.
    /// Only ids that were set are kept: a window may set its id after it
    /// shows, so a missing one is read again next time.
    aumids: HashMap<WindowId, bool>,
    last_raw: Vec<RawWindow>,
    /// File Explorer windows' content and Home/Gallery islands, from the
    /// last snapshot (only while a scope is set and `file_paths` is on).
    explorer: HashMap<WindowId, ExplorerParts>,
    last_emitted: Option<Vec<WindowInfo>>,
    last_live: Option<Vec<Candidate>>,
    /// Veil's windows and what's above them, from the last snapshot, and
    /// what was last sent.
    last_stack: Vec<ScreenLayer>,
    last_stack_emitted: Option<Vec<ScreenLayer>>,
    /// See-through windows from the last snapshot, and what was last sent.
    last_see_through: Vec<SeeThroughWindow>,
    last_see_through_emitted: Option<Vec<SeeThroughWindow>>,
    last_snapshot_ms: u64,
    scope_generation: u64,
    config_generation: u64,
    refresh: bool,
    rebuild: bool,
}

impl Tracker {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            names: ProcessNames::default(),
            games: GameFacts::default(),
            game: None,
            last_game: None,
            aumids: HashMap::new(),
            last_raw: Vec::new(),
            explorer: HashMap::new(),
            last_emitted: None,
            last_live: None,
            last_stack: Vec::new(),
            last_stack_emitted: None,
            last_see_through: Vec::new(),
            last_see_through_emitted: None,
            last_snapshot_ms: 0,
            scope_generation: 0,
            config_generation: 0,
            refresh: false,
            rebuild: false,
        }
    }

    fn handle(&mut self, msg: TrackerMsg) {
        match msg {
            TrackerMsg::Analyzed { captured_ms, rects } => {
                if self
                    .shared
                    .tracker_state
                    .lock()
                    .on_analyzed(captured_ms, &rects)
                {
                    self.rebuild = true;
                }
            }
            TrackerMsg::Refresh => self.refresh = true,
        }
    }

    /// How long the message loop may sleep.
    fn wait_ms(&self, now: u64, active: bool) -> u32 {
        let ev = EVENTS.with(Cell::get);
        if self.refresh || self.rebuild || ev.foreground {
            return 0;
        }
        if ev.dirty {
            let due = (ev.first_ms + DEBOUNCE_MS).max(self.last_snapshot_ms + MIN_INTERVAL_MS);
            return due.saturating_sub(now).min(100) as u32;
        }
        if active {
            if self.settling() {
                return 50;
            }
            let due = self.last_snapshot_ms + RESYNC_MS;
            due.saturating_sub(now).clamp(1, 100) as u32
        } else {
            250
        }
    }

    /// Settle-mode windows waiting to become verified need periodic rebuilds.
    fn settling(&self) -> bool {
        !self.shared.config().scanning.ocr
            && self
                .last_emitted
                .as_ref()
                .is_some_and(|l| l.iter().any(|w| !w.verified))
    }

    /// A new scope (or none): nothing is verified any more.
    fn check_scope(&mut self) {
        let scope = self.shared.scope();
        if scope.generation != self.scope_generation {
            self.scope_generation = scope.generation;
            self.shared.tracker_state.lock().reset_verification();
            self.refresh = true;
            if scope.rect.is_none() {
                self.go_idle();
            }
        }
    }

    fn tick(&mut self, now: u64) {
        let active = self.shared.scope().rect.is_some();
        let config_generation = self.shared.config_generation.load(Ordering::Acquire);
        if config_generation != self.config_generation {
            self.config_generation = config_generation;
            self.refresh = true;
        }

        let ev = EVENTS.with(Cell::get);
        let debounced = ev.dirty
            && now >= ev.first_ms + DEBOUNCE_MS
            && now >= self.last_snapshot_ms + MIN_INTERVAL_MS;
        let resync = active && now >= self.last_snapshot_ms + RESYNC_MS;
        if ev.foreground || debounced || resync || self.refresh {
            EVENTS.with(|e| e.set(PendingEvents::default()));
            self.refresh = false;
            self.rebuild = false;
            self.snapshot(now);
        } else if self.rebuild || (active && self.settling()) {
            self.rebuild = false;
            self.publish(now);
        }
    }

    fn go_idle(&mut self) {
        if self.last_live.as_ref().is_some_and(|l| !l.is_empty()) {
            self.shared.emit(crate::SenseUpdate::Live {
                source: CandidateSource::Window,
                candidates: Vec::new(),
            });
        }
        self.last_live = None;
        self.last_emitted = None;
        if self.last_game.take().is_some_and(|g| g.is_some()) {
            self.shared.emit(crate::SenseUpdate::Game(None));
        }
        self.last_stack_emitted = None;
        self.last_see_through_emitted = None;
    }

    /// Enumerate windows, classify them and publish the list.
    fn snapshot(&mut self, now: u64) {
        self.last_snapshot_ms = now;
        let own = self.shared.own_windows();
        let focus = *self.shared.focus.lock();
        let virt = virtual_screen();
        let mut monitors: HashMap<isize, (Rect, Rect)> = HashMap::new();
        let mut live_pids: HashSet<u32> = HashSet::new();
        let mut raw = Vec::new();
        let mut on_screen = Vec::new();
        // See-through windows, with how many listed windows are above them.
        let mut see_through: Vec<(Rect, usize)> = Vec::new();
        let fg = unsafe { GetForegroundWindow() };
        let mut game = None;
        let hide_private = self.shared.config().hide_private_windows;
        if !hide_private {
            self.aumids.clear();
        }
        let explorer_paths = self.shared.scope().rect.is_some()
            && self
                .shared
                .config()
                .category_enabled(veil_core::Category::FilePaths);
        let mut explorer_windows: HashMap<WindowId, ExplorerParts> = HashMap::new();

        for h in enum_windows() {
            let id = window_id(h);
            let Some(info) = inspect(h, &virt, &mut monitors) else {
                continue;
            };
            if info.see_through {
                // Not listed (they hide nothing under them), but what they
                // draw is on top of what's under them: Spotlight needs that.
                if !info.excluded && !own.contains(&id) {
                    see_through.push((info.rect, raw.len()));
                }
                continue;
            }
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(h, Some(&mut pid));
            }
            let mut exe = self.names.get(pid);
            live_pids.insert(pid);
            let own_window = own.contains(&id);
            on_screen.push(ScreenLayer {
                id,
                rect: info.rect,
                veil: own_window || veil_core::apps::is_veil_exe(&exe),
            });
            // Veil's own windows and anything else that isn't in a capture
            // stay out of the window list.
            if own_window || info.excluded {
                continue;
            }
            if exe == "applicationframehost.exe" {
                // UWP apps: the frame belongs to ApplicationFrameHost; the
                // app itself is the hosted CoreWindow's process.
                if let Some((child_pid, child_exe)) = uwp_app(h) {
                    pid = child_pid;
                    exe = child_exe;
                    live_pids.insert(child_pid);
                }
            }
            let class = class_name(h);
            let title = window_text(h);
            if explorer_paths && class == explorer::EXPLORER_CLASS && exe == "explorer.exe" {
                explorer_windows.insert(id, explorer_parts(h));
            }
            let attrs = WindowAttrs {
                pid,
                class: &class,
                exe: &exe,
                title: &title,
                style: info.style,
                ex_style: info.ex_style,
                owned: info.owned,
                rect: info.rect,
                work_area: info.work_area,
                dpi_scale: info.dpi_scale,
                foreground: h == fg,
            };
            let c = classify::classify_window(&attrs, focus.as_ref());
            if h == fg {
                let app = AppIdentity {
                    exe: exe.clone(),
                    title: String::new(),
                    class: class.clone(),
                };
                if self
                    .games
                    .is_game(pid, &app, c.kind, &info.rect, &info.monitor, now)
                {
                    game = Some(id);
                }
            }
            let taskbar = !info.owned
                && (info.ex_style & classify::WS_EX_TOOLWINDOW == 0
                    || info.ex_style & classify::WS_EX_APPWINDOW != 0);
            let app = AppIdentity { exe, title, class };
            let aumid_private = if hide_private && known_browser(&app) == Some(BrowserFamily::Gecko)
            {
                self.aumid_private(h, id)
            } else {
                None
            };
            raw.push(RawWindow {
                id,
                pid,
                rect: info.rect,
                app,
                kind: c.kind,
                confidence: c.confidence,
                owner: info.owner,
                taskbar,
                aumid_private,
            });
        }
        self.names.retain_pids(&live_pids);
        self.games.retain_pids(&live_pids);
        self.aumids.retain(|id, _| raw.iter().any(|r| r.id == *id));
        self.last_raw = raw;
        self.explorer = explorer_windows;
        self.game = game;
        self.last_stack = veil_stack(&on_screen);
        self.last_see_through = see_through
            .into_iter()
            .map(|(rect, above)| SeeThroughWindow {
                rect,
                below: raw_below(&self.last_raw, above),
            })
            .collect();
        // Before the window list it refers to.
        self.publish_see_through();
        self.publish(now);
        self.publish_stack();
    }

    /// Send the see-through windows when they changed (only while a scope is
    /// set: Spotlight only runs then).
    fn publish_see_through(&mut self) {
        if self.shared.scope().rect.is_none() {
            return;
        }
        if self.last_see_through_emitted.as_ref() == Some(&self.last_see_through) {
            return;
        }
        let ok = self.shared.emit(crate::SenseUpdate::SeeThrough(
            self.last_see_through.clone(),
        ));
        self.last_see_through_emitted = ok.then(|| self.last_see_through.clone());
    }

    /// Send Veil's window stack when it changed (only while a scope is set:
    /// the overlay only shows then).
    fn publish_stack(&mut self) {
        if self.shared.scope().rect.is_none() {
            return;
        }
        if self.last_stack_emitted.as_ref() == Some(&self.last_stack) {
            return;
        }
        let ok = self
            .shared
            .emit(crate::SenseUpdate::VeilWindows(self.last_stack.clone()));
        self.last_stack_emitted = ok.then(|| self.last_stack.clone());
    }

    /// Does this window's AppUserModelID say private browsing? `None` when
    /// it has none (yet).
    fn aumid_private(&mut self, h: HWND, id: WindowId) -> Option<bool> {
        if let Some(p) = self.aumids.get(&id) {
            return Some(*p);
        }
        let private = private_window::aumid_says_private(&window_aumid(h)?);
        self.aumids.insert(id, private);
        Some(private)
    }

    /// Rebuild the WindowInfo list from the last snapshot and send what changed.
    fn publish(&mut self, now: u64) {
        let scope = self.shared.scope();
        let config = self.shared.config();
        let urls = self.shared.urls.lock().clone();
        let root_views = config
            .hide_private_windows
            .then(|| self.shared.root_views.lock().clone());
        let fg = unsafe { GetForegroundWindow() };
        let fg_id = (!fg.0.is_null()).then(|| window_id(fg));
        let mode = if config.scanning.ocr {
            VerifyMode::Ocr
        } else {
            VerifyMode::Settle
        };
        let appeared = APPEARED.with(|a| {
            let mut a = a.borrow_mut();
            a.retain(|_, t| now.saturating_sub(*t) <= APPEARED_KEEP_MS);
            a.clone()
        });
        let list = self.shared.tracker_state.lock().update(&UpdateInput {
            raw: &self.last_raw,
            foreground: fg_id,
            urls: &urls,
            scope: scope.rect,
            shared_window: scope.shared_window,
            now_ms: now,
            mode,
            appeared: &appeared,
            private: root_views.as_ref(),
        });
        self.shared
            .stats
            .windows
            .store(list.len() as u64, Ordering::Relaxed);
        *self.shared.windows.write() = Arc::new(list.clone());

        if scope.rect.is_none() {
            return;
        }
        if self.last_emitted.as_ref() != Some(&list) {
            if self.shared.emit(crate::SenseUpdate::Windows(list.clone())) {
                self.shared
                    .stats
                    .window_updates
                    .fetch_add(1, Ordering::Relaxed);
                self.last_emitted = Some(list.clone());
            } else {
                self.last_emitted = None;
            }
        }
        if self.last_game != Some(self.game)
            && self.shared.emit(crate::SenseUpdate::Game(self.game))
        {
            self.last_game = Some(self.game);
        }
        let live = live_candidates(&self.last_raw, &list, &self.explorer);
        if self.last_live.as_ref() != Some(&live) {
            let ok = self.shared.emit(crate::SenseUpdate::Live {
                source: CandidateSource::Window,
                candidates: live.clone(),
            });
            self.last_live = ok.then_some(live);
        }
    }
}

/// The listed window right under a see-through one that had `above` listed
/// windows above it (list z = index in `raw`).
fn raw_below(raw: &[RawWindow], above: usize) -> Option<WindowId> {
    raw.get(above).map(|r| r.id)
}

/// Toasts and autofill popups as whole-window candidates, and File
/// Explorer's path band and recent files (`explorer::explorer_covers`).
fn live_candidates(
    raw: &[RawWindow],
    list: &[WindowInfo],
    explorer: &HashMap<WindowId, ExplorerParts>,
) -> Vec<Candidate> {
    let paths = list.iter().flat_map(|w| {
        let covers = explorer
            .get(&w.id)
            .map(|parts| explorer::explorer_covers(w.rect, &w.app.title, parts))
            .unwrap_or_default();
        covers.into_iter().map(move |rect| Candidate {
            rect,
            category: Category::FilePaths,
            confidence: 1.0,
            source: CandidateSource::Window,
            window: Some(w.id),
        })
    });
    list.iter()
        .filter_map(|w| {
            let category = match w.kind {
                WindowKind::Toast => Category::SystemNotification,
                WindowKind::AutofillPopup => Category::AutofillPopup,
                _ => return None,
            };
            let confidence = raw
                .iter()
                .find(|r| r.id == w.id)
                .map(|r| r.confidence)
                .unwrap_or(1.0);
            Some(Candidate {
                rect: w.rect,
                category,
                confidence,
                source: CandidateSource::Window,
                window: Some(w.id),
            })
        })
        .chain(paths)
        .collect()
}

/// The visible content child (active tab) and Home/Gallery island of a File
/// Explorer window. Win32 only: class names, visibility and rects, none of
/// which wait on Explorer.
fn explorer_parts(h: HWND) -> ExplorerParts {
    unsafe extern "system" fn push(h: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        if list.len() >= 1024 {
            return BOOL(0);
        }
        list.push(h);
        BOOL(1)
    }
    let mut children: Vec<HWND> = Vec::with_capacity(64);
    unsafe {
        let _ = EnumChildWindows(
            Some(h),
            Some(push),
            LPARAM(&mut children as *mut Vec<HWND> as isize),
        );
    }
    let mut parts = ExplorerParts::default();
    let bigger = |old: Option<Rect>, new: Rect| match old {
        Some(o) if o.area() >= new.area() => Some(o),
        _ => Some(new),
    };
    for c in children {
        if !unsafe { IsWindowVisible(c) }.as_bool() {
            continue;
        }
        let class = class_name(c);
        if class != explorer::CONTENT_CLASS && class != explorer::ISLAND_CLASS {
            continue;
        }
        let mut r = RECT::default();
        if unsafe { GetWindowRect(c, &mut r) }.is_err() {
            continue;
        }
        let rect = rect_from(r);
        if rect.is_empty() {
            continue;
        }
        if class == explorer::CONTENT_CLASS {
            parts.content = bigger(parts.content, rect);
        } else {
            parts.island = bigger(parts.island, rect);
        }
    }
    parts
}

struct Inspected {
    rect: Rect,
    /// Doesn't hide what's under it (see `classify::is_see_through`): left
    /// out of the window list.
    see_through: bool,
    /// Excluded from capture (`WDA_EXCLUDEFROMCAPTURE`): on screen, but in
    /// no capture.
    excluded: bool,
    style: u32,
    ex_style: u32,
    owned: bool,
    monitor: Rect,
    /// Root owner, for owned windows.
    owner: Option<WindowId>,
    work_area: Rect,
    dpi_scale: f32,
}

/// Visible-window checks and geometry. `None` for windows that aren't on
/// screen: hidden, minimized, cloaked, off-screen. See-through overlays are
/// marked (`see_through`), and windows excluded from capture are on screen
/// but in no capture (`excluded`).
fn inspect(h: HWND, virt: &Rect, monitors: &mut HashMap<isize, (Rect, Rect)>) -> Option<Inspected> {
    unsafe {
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
            return None;
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return None;
        }
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if style & classify::WS_CHILD != 0 {
            return None;
        }
        let rect = frame_bounds(h)?;
        if rect.is_empty() || !rect.intersects(virt) {
            return None;
        }
        let mut affinity: u32 = 0;
        let excluded = GetWindowDisplayAffinity(h, &mut affinity).is_ok()
            && affinity == WDA_EXCLUDEFROMCAPTURE.0;
        let (monitor, work_area) = monitor_rects(&rect, monitors);
        let see_through = ex_style & classify::WS_EX_LAYERED != 0
            && classify::is_see_through(ex_style, layered_state(h), &rect, &monitor);
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.0.is_null());
        let owner = owned
            .then(|| GetAncestor(h, GA_ROOTOWNER))
            .filter(|o| !o.0.is_null() && *o != h)
            .map(window_id);
        let dpi = GetDpiForWindow(h);
        Some(Inspected {
            rect,
            see_through,
            excluded,
            style,
            ex_style,
            owned,
            monitor,
            owner,
            work_area,
            dpi_scale: if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 },
        })
    }
}

fn frame_bounds(h: HWND) -> Option<Rect> {
    unsafe {
        let mut r = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let rect = rect_from(r);
            if !rect.is_empty() {
                return Some(rect);
            }
        }
        GetWindowRect(h, &mut r).ok()?;
        Some(rect_from(r))
    }
}

fn layered_state(h: HWND) -> Layered {
    let mut key = COLORREF(0);
    let mut alpha = 0u8;
    let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
    match unsafe {
        GetLayeredWindowAttributes(h, Some(&mut key), Some(&mut alpha), Some(&mut flags))
    } {
        Ok(()) => Layered::Attributes {
            alpha: (flags.0 & LWA_ALPHA.0 != 0).then_some(alpha),
            color_key: flags.0 & LWA_COLORKEY.0 != 0,
        },
        Err(_) => Layered::PerPixel,
    }
}

fn monitor_rects(rect: &Rect, cache: &mut HashMap<isize, (Rect, Rect)>) -> (Rect, Rect) {
    unsafe {
        let r = RECT {
            left: rect.x,
            top: rect.y,
            right: rect.right(),
            bottom: rect.bottom(),
        };
        let hmon = MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST);
        *cache.entry(hmon.0 as isize).or_insert_with(|| {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                (rect_from(mi.rcMonitor), rect_from(mi.rcWork))
            } else {
                (*rect, *rect)
            }
        })
    }
}

fn virtual_screen() -> Rect {
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// The process of the CoreWindow hosted in a UWP ApplicationFrameWindow.
fn uwp_app(frame: HWND) -> Option<(u32, String)> {
    unsafe {
        let child = FindWindowExW(
            Some(frame),
            None,
            w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
        .ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(child, Some(&mut pid));
        let exe = process_exe(pid)?;
        Some((pid, exe))
    }
}

/// All top-level windows in z-order, topmost first.
fn enum_windows() -> Vec<HWND> {
    unsafe extern "system" fn push(h: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        list.push(h);
        BOOL(1)
    }
    let mut list: Vec<HWND> = Vec::with_capacity(512);
    unsafe {
        let _ = EnumWindows(Some(push), LPARAM(&mut list as *mut Vec<HWND> as isize));
    }
    list
}
