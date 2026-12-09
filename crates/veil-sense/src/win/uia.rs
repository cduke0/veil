//! UI Automation: password fields (also after "show password"), browser page
//! URLs, the focused text field (for autofill popups) and element-at-point.
//!
//! Runs on its own MTA thread so cross-process calls never block other
//! sensing. Every call is bounded by UIA's connection / transaction
//! timeouts, each scan by a time budget, and slow windows are rescanned
//! less often. A second small thread answers `element_rect_at` so a busy
//! scan never delays click-to-hide.
//!
//! Chromium builds its accessibility tree for web content when a UIA client
//! reads it. To limit that cost: nothing is registered while idle; address
//! bars are found by walking only the browser's toolbar band (never into the
//! page document); full password scans of browser windows run often only
//! for the foreground window.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use veil_core::apps::{AppClass, classify_app};
use veil_core::clock::now_ms;
use veil_core::private_link::private_link_confidence;
use veil_core::scene::{Candidate, CandidateSource, WindowId, WindowInfo, WindowKind};
use veil_core::{Category, Rect};
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, SAFEARRAY};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_ARRAY, VT_BSTR, VT_I4};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationCondition, IUIAutomationElement, IUIAutomationFocusChangedEventHandler,
    IUIAutomationFocusChangedEventHandler_Impl, TreeScope_Children, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_DataItemControlTypeId, UIA_DocumentControlTypeId,
    UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId,
    UIA_RuntimeIdPropertyId, UIA_ValueValuePropertyId,
};
use windows::core::{BSTR, Interface, Ref, implement};

use super::util::{ComGuard, hwnd, per_monitor_dpi_for_thread, rect_from};
use crate::account_menu::{self, AccountMarker};
use crate::classify::FocusedField;
use crate::password::{FieldObservation, PasswordMemory};
use crate::private_window::{self, RootView};
use crate::shared::{CHECK_UIA, Shared, TrackerMsg};
use crate::url::{self, BrowserFamily, BrowserGuess};
use crate::windows_state::known_browser;

/// Connection / transaction timeouts for cross-process UIA calls.
const CONNECTION_TIMEOUT_MS: u32 = 1000;
const TRANSACTION_TIMEOUT_MS: u32 = 1500;
/// Heartbeat grace for a full-tree search (one call, many round trips).
const SCAN_GRACE_MS: u64 = 10_000;

const FAST_REFRESH_MS: u64 = 250;
const URL_REFRESH_MS: u64 = 1000;
/// The foreground browser's address bar is read this often, so a link that
/// carries a token is covered soon after it shows (and site rules apply
/// sooner after a navigation).
const FOREGROUND_URL_REFRESH_MS: u64 = 250;
/// Browser popups walked for a profile menu per tick, and the walk's limits.
const MENU_CHECKS_PER_TICK: usize = 4;
const MENU_MAX_NODES: usize = 120;
const MENU_MAX_DEPTH: usize = 10;
const MENU_SEARCH_TIME: Duration = Duration::from_millis(150);
/// A popup that showed no profile menu is walked again this soon, at most
/// `MENU_MAX_CHECKS` times (its views may still be being built).
const MENU_RECHECK_MS: u64 = 300;
const MENU_MAX_CHECKS: u8 = 3;
const PRUNE_MS: u64 = 30_000;
/// Time budget for starting new full scans in one tick.
const SCAN_BUDGET_MS: u64 = 250;
const FOREGROUND_SCAN_MS: u64 = 1500;
const BACKGROUND_SCAN_MS: u64 = 5000;
const BACKGROUND_BROWSER_SCAN_MS: u64 = 15_000;
const MAX_SCAN_INTERVAL_MS: u64 = 60_000;
const MAX_ELEMENTS_PER_SCAN: i32 = 500;
const MAX_TRACKED_REFRESH: usize = 32;
/// Address-bar search limits.
const BAR_MAX_NODES: usize = 400;
const BAR_MAX_DEPTH: usize = 12;
const BAR_SEARCH_TIME: Duration = Duration::from_millis(300);
const BAR_RETRY_MS: u64 = 30_000;
/// Chromium root views that didn't say private or normal are read again
/// this often (the window stays covered meanwhile).
const PRIVATE_RETRY_MS: u64 = 1000;
/// Most root-view reads per tick.
const PRIVATE_READS_PER_TICK: usize = 8;
const NOT_A_BROWSER_MS: u64 = 10 * 60 * 1000;

/// A UIA element moved between MTA threads. UIA client objects created in
/// the multithreaded apartment are free-threaded.
struct SendElement(IUIAutomationElement);
unsafe impl Send for SendElement {}

/// Cached properties of one element. Name and AutomationId are only
/// compared, never stored past the scan or logged.
#[derive(Default)]
struct Props {
    runtime_id: Vec<i32>,
    rect: Rect,
    offscreen: bool,
    is_password: bool,
    control_type: i32,
    name: String,
    automation_id: String,
    class: String,
    pid: u32,
}

fn cached_props(e: &IUIAutomationElement) -> Props {
    unsafe {
        Props {
            runtime_id: e
                .GetCachedPropertyValue(UIA_RuntimeIdPropertyId)
                .map(|v| variant_i32s(&v))
                .unwrap_or_default(),
            rect: e
                .CachedBoundingRectangle()
                .map(rect_from)
                .unwrap_or_default(),
            offscreen: e.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false),
            is_password: e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(false),
            control_type: e.CachedControlType().map(|c| c.0).unwrap_or(0),
            name: e.CachedName().map(|s| bstr(&s)).unwrap_or_default(),
            automation_id: e.CachedAutomationId().map(|s| bstr(&s)).unwrap_or_default(),
            class: e.CachedClassName().map(|s| bstr(&s)).unwrap_or_default(),
            pid: e.CachedProcessId().map(|p| p as u32).unwrap_or(0),
        }
    }
}

pub(super) fn variant_i32s(v: &VARIANT) -> Vec<i32> {
    unsafe {
        if v.vt() != VARENUM(VT_ARRAY.0 | VT_I4.0) {
            return Vec::new();
        }
        let psa: *mut SAFEARRAY = v.Anonymous.Anonymous.Anonymous.parray;
        if psa.is_null() {
            return Vec::new();
        }
        let (Ok(lb), Ok(ub)) = (SafeArrayGetLBound(psa, 1), SafeArrayGetUBound(psa, 1)) else {
            return Vec::new();
        };
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        if SafeArrayAccessData(psa, &mut data).is_err() || data.is_null() {
            return Vec::new();
        }
        let n = (ub - lb + 1).clamp(0, 64) as usize;
        let out = std::slice::from_raw_parts(data as *const i32, n).to_vec();
        let _ = SafeArrayUnaccessData(psa);
        out
    }
}

fn variant_string(v: &VARIANT) -> String {
    unsafe {
        if v.vt() != VT_BSTR {
            return String::new();
        }
        let b: &BSTR = &v.Anonymous.Anonymous.Anonymous.bstrVal;
        bstr(b)
    }
}

pub(super) fn bstr(s: &BSTR) -> String {
    String::from_utf16_lossy(s)
}

/// UIA client setup is serialized process-wide: creating two automation
/// objects at the same moment on different threads intermittently failed
/// with E_FAIL on the first call.
pub(super) static UIA_INIT: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Create the automation object. Callers hold `UIA_INIT` until their setup
/// calls are done.
pub(super) fn create_automation() -> Result<IUIAutomation, String> {
    let automation: IUIAutomation = unsafe {
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
    }
    .map_err(|e| format!("UI Automation is unavailable ({:#010x})", e.code().0 as u32))?;
    if let Ok(a2) = automation.cast::<IUIAutomation2>() {
        unsafe {
            let _ = a2.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
            let _ = a2.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
        }
    }
    Ok(automation)
}

pub(super) fn cache_request(
    automation: &IUIAutomation,
    props: &[UIA_PROPERTY_ID],
) -> windows::core::Result<IUIAutomationCacheRequest> {
    unsafe {
        let c = automation.CreateCacheRequest()?;
        for p in props {
            c.AddProperty(*p)?;
        }
        Ok(c)
    }
}

struct FocusEvent {
    element: SendElement,
    props: Props,
}

#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusHandler {
    tx: Sender<FocusEvent>,
}

impl IUIAutomationFocusChangedEventHandler_Impl for FocusHandler_Impl {
    fn HandleFocusChangedEvent(
        &self,
        sender: Ref<IUIAutomationElement>,
    ) -> windows::core::Result<()> {
        // Called on a UIA thread: only cached (local) reads here.
        if let Some(e) = sender.as_ref() {
            let props = cached_props(e);
            let _ = self.tx.try_send(FocusEvent {
                element: SendElement(e.clone()),
                props,
            });
        }
        Ok(())
    }
}

pub(crate) struct UiaThreads {
    main: JoinHandle<()>,
    query: Sender<Query>,
    query_handle: JoinHandle<()>,
}

impl UiaThreads {
    pub fn spawn(shared: Arc<Shared>) -> Result<Self, String> {
        let s = shared.clone();
        let main = std::thread::Builder::new()
            .name("veil-sense-uia".into())
            .spawn(move || run(s))
            .map_err(|e| format!("could not start UI Automation: {e}"))?;
        let (query, rx) = unbounded::<Query>();
        let s = shared.clone();
        let query_handle = std::thread::Builder::new()
            .name("veil-sense-uia-query".into())
            .spawn(move || query_thread(s, rx))
            .map_err(|e| format!("could not start UI Automation: {e}"))?;
        Ok(Self {
            main,
            query,
            query_handle,
        })
    }

    /// Bounds of the element at a point, inside `window`.
    pub fn element_rect_at(&self, x: i32, y: i32, window: &WindowInfo) -> Option<Rect> {
        let (reply, rx) = bounded(1);
        self.query
            .send(Query {
                x,
                y,
                window: window.clone(),
                reply,
            })
            .ok()?;
        rx.recv_timeout(Duration::from_millis(700)).ok().flatten()
    }

    pub fn join_until(self, deadline: Instant) {
        drop(self.query);
        for h in [self.main, self.query_handle] {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

/// How long to wait before retrying a failed UIA setup.
const SETUP_RETRY: Duration = Duration::from_secs(2);

fn run(shared: Arc<Shared>) {
    per_monitor_dpi_for_thread();
    let com = match ComGuard::mta() {
        Ok(c) => c,
        Err(msg) => {
            shared.set_health(CHECK_UIA, false, msg);
            return;
        }
    };
    // UIA setup can fail transiently (seen: E_FAIL right after start while
    // other COM servers spin up); keep retrying, reporting unhealthy.
    let mut worker = loop {
        if shared.stopping() {
            return;
        }
        match Worker::new(shared.clone()) {
            Ok(w) => {
                shared.set_health(CHECK_UIA, true, "UI Automation ready");
                break w;
            }
            Err(msg) => {
                shared.set_health(CHECK_UIA, false, msg);
                let until = Instant::now() + SETUP_RETRY;
                while Instant::now() < until && !shared.stopping() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    };
    while !shared.stopping() {
        worker.step();
    }
    worker.deactivate();
    shared.beats.uia.set_active(false);
    drop(worker);
    drop(com);
}

struct Tracked {
    element: SendElement,
    window: WindowId,
    rect: Rect,
    offscreen: bool,
    confidence: f32,
}

#[derive(Default)]
struct AddressBar {
    element: Option<SendElement>,
    retry_at: u64,
    rect: Rect,
    /// The bar's rect relative to its window's top-left when last read, so
    /// its cover follows the window between reads.
    offset: Rect,
    /// The shown link carries a token, code, key or reset path
    /// (`private_link_confidence`). Only the verdict is kept, never the
    /// link. Kept while the user types in the bar.
    private: Option<f32>,
}

/// What a browser popup showed about the signed-in account.
#[derive(Default)]
struct MenuCheck {
    /// A profile menu: cover the whole popup.
    whole: bool,
    /// Elements that show the account, relative to the popup's top-left.
    parts: Vec<Rect>,
    checks: u8,
    next_ms: u64,
}

struct ScanState {
    next_ms: u64,
    last_ms: u64,
}

struct Worker {
    shared: Arc<Shared>,
    automation: IUIAutomation,
    field_cache: IUIAutomationCacheRequest,
    rect_cache: IUIAutomationCacheRequest,
    nav_cache: IUIAutomationCacheRequest,
    value_cache: IUIAutomationCacheRequest,
    scan_condition: IUIAutomationCondition,
    view_condition: IUIAutomationCondition,
    focus_tx: Sender<FocusEvent>,
    focus_rx: Receiver<FocusEvent>,
    handler: Option<IUIAutomationFocusChangedEventHandler>,
    memory: PasswordMemory,
    tracked: HashMap<(WindowId, Vec<i32>), Tracked>,
    scans: HashMap<WindowId, ScanState>,
    bars: HashMap<WindowId, AddressBar>,
    /// Browser popups checked for a profile menu.
    menus: HashMap<WindowId, MenuCheck>,
    not_browsers: HashMap<String, u64>,
    /// Chromium windows whose root view was read without a clear answer:
    /// when to read it again.
    private_retry: HashMap<WindowId, u64>,
    last_live: Option<Vec<Candidate>>,
    next_fast_ms: u64,
    next_url_ms: u64,
    next_fg_url_ms: u64,
    next_prune_ms: u64,
    active: bool,
}

impl Worker {
    fn new(shared: Arc<Shared>) -> Result<Self, String> {
        let _init = UIA_INIT.lock();
        let automation = create_automation()?;
        let fail = |what: &str, e: windows::core::Error| {
            format!(
                "UI Automation setup failed: {what} ({:#010x})",
                e.code().0 as u32
            )
        };
        let field_cache = cache_request(
            &automation,
            &[
                UIA_RuntimeIdPropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_ControlTypePropertyId,
                UIA_NamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_ClassNamePropertyId,
                UIA_ProcessIdPropertyId,
            ],
        )
        .map_err(|e| fail("field cache", e))?;
        let rect_cache = cache_request(
            &automation,
            &[
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
            ],
        )
        .map_err(|e| fail("rect cache", e))?;
        let nav_cache = cache_request(
            &automation,
            &[
                UIA_ControlTypePropertyId,
                UIA_ClassNamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
            ],
        )
        .map_err(|e| fail("navigation cache", e))?;
        let value_cache = cache_request(
            &automation,
            &[
                UIA_ValueValuePropertyId,
                UIA_HasKeyboardFocusPropertyId,
                UIA_BoundingRectanglePropertyId,
            ],
        )
        .map_err(|e| fail("value cache", e))?;
        let (scan_condition, view_condition) = unsafe {
            let password = automation
                .CreatePropertyCondition(UIA_IsPasswordPropertyId, &VARIANT::from(true))
                .map_err(|e| fail("password condition", e))?;
            let edit = automation
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_EditControlTypeId.0),
                )
                .map_err(|e| fail("edit condition", e))?;
            (
                automation
                    .CreateOrCondition(&password, &edit)
                    .map_err(|e| fail("scan condition", e))?,
                automation
                    .ControlViewCondition()
                    .map_err(|e| fail("view condition", e))?,
            )
        };
        let (focus_tx, focus_rx) = bounded(256);
        Ok(Self {
            shared,
            automation,
            field_cache,
            rect_cache,
            nav_cache,
            value_cache,
            scan_condition,
            view_condition,
            focus_tx,
            focus_rx,
            handler: None,
            memory: PasswordMemory::new(),
            tracked: HashMap::new(),
            scans: HashMap::new(),
            bars: HashMap::new(),
            menus: HashMap::new(),
            not_browsers: HashMap::new(),
            private_retry: HashMap::new(),
            last_live: None,
            next_fast_ms: 0,
            next_url_ms: 0,
            next_fg_url_ms: 0,
            next_prune_ms: 0,
            active: false,
        })
    }

    fn step(&mut self) {
        let config = self.shared.config();
        let scope = self.shared.scope();
        let active = scope.rect.is_some() && config.scanning.uia;
        self.shared.beats.uia.set_active(active);
        self.shared.beats.uia.beat();
        if !active {
            if self.active {
                self.deactivate();
            }
            std::thread::sleep(Duration::from_millis(100));
            return;
        }
        if !self.active {
            self.activate();
        }

        match self.focus_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                self.on_focus(ev);
                while let Ok(ev) = self.focus_rx.try_recv() {
                    self.on_focus(ev);
                }
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
        }
        self.tick(scope.rect, scope.shared_window);
    }

    fn activate(&mut self) {
        self.active = true;
        let handler: IUIAutomationFocusChangedEventHandler = FocusHandler {
            tx: self.focus_tx.clone(),
        }
        .into();
        let registered = {
            let _busy = self.shared.beats.uia.busy();
            unsafe {
                self.automation
                    .AddFocusChangedEventHandler(&self.field_cache, &handler)
            }
        };
        match registered {
            Ok(()) => self.handler = Some(handler),
            Err(_) => tracing::warn!("UIA focus events unavailable; scanning only"),
        }
    }

    fn deactivate(&mut self) {
        self.active = false;
        if let Some(handler) = self.handler.take() {
            let _busy = self.shared.beats.uia.busy();
            unsafe {
                let _ = self.automation.RemoveFocusChangedEventHandler(&handler);
            }
        }
        while self.focus_rx.try_recv().is_ok() {}
        self.memory.clear();
        self.tracked.clear();
        self.scans.clear();
        self.bars.clear();
        self.menus.clear();
        let had_urls = {
            let mut urls = self.shared.urls.lock();
            let had = !urls.is_empty();
            urls.clear();
            had
        };
        let had_focus = self.shared.focus.lock().take().is_some();
        self.private_retry.clear();
        let had_roots = {
            let mut roots = self.shared.root_views.lock();
            let had = !roots.is_empty();
            roots.clear();
            had
        };
        if had_urls || had_focus || had_roots {
            self.shared.notify_tracker(TrackerMsg::Refresh);
        }
        if self.last_live.as_ref().is_some_and(|l| !l.is_empty()) {
            self.shared.emit(crate::SenseUpdate::Live {
                source: CandidateSource::Uia,
                candidates: Vec::new(),
            });
        }
        self.last_live = None;
        self.shared
            .stats
            .uia_password_fields
            .store(0, Ordering::Relaxed);
        self.shared.stats.uia_urls.store(0, Ordering::Relaxed);
    }

    /// Windows worth scanning: in the shared area (for a window share, the
    /// shared window and its process's popups), app surfaces only.
    fn in_scope(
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

    fn on_focus(&mut self, ev: FocusEvent) {
        let now = now_ms();
        let p = &ev.props;
        let windows = self.shared.windows();
        let window = top_window_for(&windows, p.pid, &p.rect);
        let is_edit = p.control_type == UIA_EditControlTypeId.0;

        // Focused text field, for autofill popup classification.
        let new_focus = if is_edit && !p.rect.is_empty() {
            let is_bar = p.class == url::CHROMIUM_OMNIBOX_CLASS
                || p.automation_id == url::GECKO_URLBAR_ID
                || window
                    .and_then(|w| self.bars.get(&w.id))
                    .is_some_and(|b| close(&b.rect, &p.rect, 4));
            Some(FocusedField {
                pid: p.pid,
                rect: p.rect,
                is_address_bar: is_bar,
            })
        } else {
            let current = *self.shared.focus.lock();
            let inside_list = [
                UIA_ListItemControlTypeId.0,
                UIA_ListControlTypeId.0,
                UIA_MenuItemControlTypeId.0,
                UIA_DataItemControlTypeId.0,
            ]
            .contains(&p.control_type);
            current.filter(|f| inside_list && f.pid == p.pid)
        };
        let changed = {
            let mut focus = self.shared.focus.lock();
            let changed = *focus != new_focus;
            *focus = new_focus;
            changed
        };
        if changed {
            self.shared.notify_tracker(TrackerMsg::Refresh);
        }

        let Some(window) = window else {
            return;
        };
        let obs = FieldObservation {
            window: window.id,
            runtime_id: &p.runtime_id,
            rect: p.rect,
            is_password: p.is_password,
            is_edit,
            name: &p.name,
            automation_id: &p.automation_id,
        };
        if let Some(confidence) = self.memory.observe(&obs, now) {
            self.tracked.insert(
                (window.id, p.runtime_id.clone()),
                Tracked {
                    element: ev.element,
                    window: window.id,
                    rect: p.rect,
                    offscreen: p.offscreen,
                    confidence,
                },
            );
            self.emit_live(&windows);
        }
        if is_edit {
            // A field got focus: the page may have changed; rescan soon.
            if let Some(s) = self.scans.get_mut(&window.id) {
                s.next_ms = s.next_ms.min((s.last_ms + 500).max(now));
            }
        }
    }

    fn tick(&mut self, scope: Option<Rect>, shared_window: Option<WindowId>) {
        let Some(scope) = scope else {
            return;
        };
        let now = now_ms();
        let windows = self.shared.windows();
        self.forget_closed(&windows);
        // The browser extension reports these: nothing to read here, and
        // what was found before is the extension's to say now.
        let extension = self.shared.extension_windows();
        if !extension.is_empty() {
            for id in extension.iter() {
                self.scans.remove(id);
                self.bars.remove(id);
            }
            self.tracked.retain(|_, t| !extension.contains(&t.window));
        }
        let targets: Vec<WindowInfo> = Self::in_scope(&windows, scope, shared_window)
            .into_iter()
            .filter(|w| !extension.contains(&w.id))
            .collect();

        if now >= self.next_fast_ms {
            self.next_fast_ms = now + FAST_REFRESH_MS;
            self.refresh_tracked(&targets);
        }

        // Full scans, foreground first, within the budget.
        let mut order: Vec<&WindowInfo> = targets.iter().collect();
        order.sort_by_key(|w| !w.foreground);
        let budget_end = now + SCAN_BUDGET_MS;
        for w in order {
            if now_ms() > budget_end || self.shared.stopping() {
                break;
            }
            let due = self.scans.get(&w.id).is_none_or(|s| now >= s.next_ms);
            if due {
                self.scan_window(w);
            }
        }

        let all_urls = now >= self.next_url_ms;
        if all_urls || now >= self.next_fg_url_ms {
            if all_urls {
                self.next_url_ms = now + URL_REFRESH_MS;
            }
            self.next_fg_url_ms = now + FOREGROUND_URL_REFRESH_MS;
            for w in targets.iter().filter(|w| all_urls || w.foreground) {
                if self.shared.stopping() {
                    break;
                }
                self.refresh_url(w);
            }
            let urls = self.shared.urls.lock().len();
            self.shared
                .stats
                .uia_urls
                .store(urls as u64, Ordering::Relaxed);
        }
        self.refresh_private(&targets);
        self.refresh_menus(&targets);

        if now >= self.next_prune_ms {
            self.next_prune_ms = now + PRUNE_MS;
            self.memory.prune(now);
            self.not_browsers.retain(|_, until| *until > now);
        }
        self.emit_live(&windows);
    }

    fn forget_closed(&mut self, windows: &[WindowInfo]) {
        let alive = |id: &WindowId| windows.iter().any(|w| w.id == *id);
        let gone: Vec<WindowId> = self
            .scans
            .keys()
            .chain(self.bars.keys())
            .chain(self.menus.keys())
            .filter(|id| !alive(id))
            .copied()
            .collect();
        if gone.is_empty() && self.tracked.values().all(|t| alive(&t.window)) {
            return;
        }
        for id in &gone {
            self.memory.forget_window(*id);
            self.scans.remove(id);
            self.bars.remove(id);
            self.menus.remove(id);
        }
        self.tracked.retain(|_, t| alive(&t.window));
        self.private_retry.retain(|id, _| alive(id));
        let roots_gone = {
            let mut roots = self.shared.root_views.lock();
            let before = roots.len();
            roots.retain(|id, _| alive(id));
            roots.len() != before
        };
        let mut urls = self.shared.urls.lock();
        let before = urls.len();
        urls.retain(|id, _| alive(id));
        if urls.len() != before || roots_gone {
            drop(urls);
            self.shared.notify_tracker(TrackerMsg::Refresh);
        }
    }

    /// While private windows are hidden: read the root view of Chromium
    /// windows not known yet (see `private_window`). Only the verdict is
    /// kept. Until then the window counts as unknown and stays covered.
    fn refresh_private(&mut self, targets: &[WindowInfo]) {
        if !self.shared.config().hide_private_windows {
            self.private_retry.clear();
            let had = {
                let mut roots = self.shared.root_views.lock();
                let had = !roots.is_empty();
                roots.clear();
                had
            };
            if had {
                self.shared.notify_tracker(TrackerMsg::Refresh);
            }
            return;
        }
        let now = now_ms();
        let mut reads = 0usize;
        let mut changed = false;
        let mut order: Vec<&WindowInfo> = targets
            .iter()
            .filter(|w| {
                w.kind == WindowKind::Normal
                    && known_browser(&w.app) == Some(BrowserFamily::Chromium)
            })
            .collect();
        order.sort_by_key(|w| !w.foreground);
        for w in order {
            if reads >= PRIVATE_READS_PER_TICK || self.shared.stopping() {
                break;
            }
            let known = self.shared.root_views.lock().get(&w.id).copied();
            if matches!(known, Some(RootView::Private | RootView::Normal))
                || self.private_retry.get(&w.id).is_some_and(|t| now < *t)
            {
                continue;
            }
            reads += 1;
            let verdict = self.read_root_view(w);
            if verdict == RootView::Unclear {
                self.private_retry.insert(w.id, now + PRIVATE_RETRY_MS);
            } else {
                self.private_retry.remove(&w.id);
            }
            if known != Some(verdict) {
                self.shared.root_views.lock().insert(w.id, verdict);
                changed = true;
            }
        }
        if changed {
            self.shared.notify_tracker(TrackerMsg::Refresh);
        }
    }

    /// Walk new browser popups for a profile menu (see `account_menu`).
    /// Popups are small, so the walk is cheap; one that showed nothing is
    /// walked again a couple of times while its views are being built.
    fn refresh_menus(&mut self, targets: &[WindowInfo]) {
        if !self
            .shared
            .config()
            .category_enabled(Category::BrowserAccount)
        {
            self.menus.clear();
            return;
        }
        let now = now_ms();
        let mut checks = 0usize;
        for w in targets {
            if checks >= MENU_CHECKS_PER_TICK || self.shared.stopping() {
                break;
            }
            if w.kind != WindowKind::Popup || known_browser(&w.app).is_none() {
                continue;
            }
            let due = self.menus.get(&w.id).is_none_or(|m| {
                !m.whole && m.parts.is_empty() && m.checks < MENU_MAX_CHECKS && now >= m.next_ms
            });
            if !due {
                continue;
            }
            checks += 1;
            let (whole, parts) = self.walk_menu(w);
            let m = self.menus.entry(w.id).or_default();
            m.whole = whole;
            m.parts = parts;
            m.checks = m.checks.saturating_add(1);
            m.next_ms = now + MENU_RECHECK_MS;
        }
    }

    /// Breadth-first walk of one popup's control view: is it a profile
    /// menu, or which elements show the account? Only class names and
    /// AutomationIds are compared; nothing is kept but rects.
    fn walk_menu(&self, w: &WindowInfo) -> (bool, Vec<Rect>) {
        let started = Instant::now();
        let _busy = self.shared.beats.uia.busy();
        let Ok(root) = (unsafe {
            self.automation
                .ElementFromHandleBuildCache(hwnd(w.id), &self.nav_cache)
        }) else {
            return (false, Vec::new());
        };
        let mut parts = Vec::new();
        let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
        queue.push_back((root, 0));
        let mut visited = 0usize;
        while let Some((el, depth)) = queue.pop_front() {
            if visited >= MENU_MAX_NODES || started.elapsed() > MENU_SEARCH_TIME {
                break;
            }
            let Ok(children) = (unsafe {
                el.FindAllBuildCache(TreeScope_Children, &self.view_condition, &self.nav_cache)
            }) else {
                continue;
            };
            let n = unsafe { children.Length() }.unwrap_or(0);
            for i in 0..n {
                visited += 1;
                let Ok(c) = (unsafe { children.GetElement(i) }) else {
                    continue;
                };
                let p = cached_props(&c);
                match account_menu::account_marker(&p.class, &p.automation_id) {
                    Some(AccountMarker::WholePopup) => return (true, Vec::new()),
                    Some(AccountMarker::Element) if !p.rect.is_empty() => {
                        parts.push(p.rect.offset(-w.rect.x, -w.rect.y));
                        continue;
                    }
                    _ => {}
                }
                if depth < MENU_MAX_DEPTH {
                    queue.push_back((c, depth + 1));
                }
            }
        }
        (false, parts)
    }

    /// Find the window's `BrowserRootView` child and read its name against
    /// the window title. The name is private: compared, never kept.
    fn read_root_view(&self, w: &WindowInfo) -> RootView {
        let _busy = self.shared.beats.uia.busy();
        let Ok(root) = (unsafe {
            self.automation
                .ElementFromHandleBuildCache(hwnd(w.id), &self.nav_cache)
        }) else {
            return RootView::Unclear;
        };
        let Ok(children) = (unsafe {
            root.FindAllBuildCache(TreeScope_Children, &self.view_condition, &self.field_cache)
        }) else {
            return RootView::Unclear;
        };
        let n = unsafe { children.Length() }.unwrap_or(0).min(16);
        for i in 0..n {
            let Ok(c) = (unsafe { children.GetElement(i) }) else {
                continue;
            };
            let p = cached_props(&c);
            if p.class == private_window::CHROMIUM_ROOT_VIEW_CLASS {
                return private_window::chromium_root_view(&w.app.title, &p.name);
            }
        }
        RootView::Unclear
    }

    /// Re-read rects of known password fields (they move when pages scroll).
    fn refresh_tracked(&mut self, targets: &[WindowInfo]) {
        let keys: Vec<(WindowId, Vec<i32>)> = self
            .tracked
            .iter()
            .filter(|(_, t)| targets.iter().any(|w| w.id == t.window))
            .map(|(k, _)| k.clone())
            .take(MAX_TRACKED_REFRESH)
            .collect();
        for key in keys {
            let Some(t) = self.tracked.get(&key) else {
                continue;
            };
            let fresh = {
                let _busy = self.shared.beats.uia.busy();
                unsafe { t.element.0.BuildUpdatedCache(&self.rect_cache) }
            };
            match fresh {
                Ok(e) => {
                    let rect = unsafe { e.CachedBoundingRectangle() }
                        .map(rect_from)
                        .unwrap_or_default();
                    let offscreen = unsafe { e.CachedIsOffscreen() }
                        .map(|b| b.as_bool())
                        .unwrap_or(false);
                    if let Some(t) = self.tracked.get_mut(&key) {
                        t.rect = rect;
                        t.offscreen = offscreen || rect.is_empty();
                    }
                }
                Err(_) => {
                    // Element gone (page navigated, field removed).
                    self.tracked.remove(&key);
                }
            }
        }
    }

    fn scan_window(&mut self, w: &WindowInfo) {
        let now = now_ms();
        let started = Instant::now();
        let found = {
            let _busy = self.shared.beats.uia.busy_for(SCAN_GRACE_MS);
            unsafe {
                self.automation
                    .ElementFromHandle(hwnd(w.id))
                    .and_then(|root| {
                        root.FindAllBuildCache(
                            TreeScope_Descendants,
                            &self.scan_condition,
                            &self.field_cache,
                        )
                    })
            }
        };
        let mut seen: Vec<Vec<i32>> = Vec::new();
        if let Ok(found) = &found {
            let n = unsafe { found.Length() }
                .unwrap_or(0)
                .min(MAX_ELEMENTS_PER_SCAN);
            for i in 0..n {
                let Ok(e) = (unsafe { found.GetElement(i) }) else {
                    continue;
                };
                let p = cached_props(&e);
                let obs = FieldObservation {
                    window: w.id,
                    runtime_id: &p.runtime_id,
                    rect: p.rect,
                    is_password: p.is_password,
                    is_edit: p.control_type == UIA_EditControlTypeId.0,
                    name: &p.name,
                    automation_id: &p.automation_id,
                };
                if let Some(confidence) = self.memory.observe(&obs, now) {
                    seen.push(p.runtime_id.clone());
                    self.tracked.insert(
                        (w.id, p.runtime_id.clone()),
                        Tracked {
                            element: SendElement(e),
                            window: w.id,
                            rect: p.rect,
                            offscreen: p.offscreen,
                            confidence,
                        },
                    );
                }
            }
            // Fields of this window that are gone from the tree.
            self.tracked
                .retain(|(win, id), _| *win != w.id || seen.contains(id));
        }

        let ms = started.elapsed().as_millis() as u64;
        let stats = &self.shared.stats;
        stats.uia_scans.fetch_add(1, Ordering::Relaxed);
        stats.uia_scan_ms_total.fetch_add(ms, Ordering::Relaxed);
        stats.uia_scan_ms_max.fetch_max(ms, Ordering::Relaxed);
        if ms > 200 {
            tracing::debug!(ms, "slow UIA scan; backing off");
        }

        let browserish =
            w.app.class.starts_with("Chrome_WidgetWin_") || w.app.class == "MozillaWindowClass";
        let base = if w.foreground {
            FOREGROUND_SCAN_MS
        } else if browserish {
            BACKGROUND_BROWSER_SCAN_MS
        } else {
            BACKGROUND_SCAN_MS
        };
        let interval = base.max(ms * 10).min(MAX_SCAN_INTERVAL_MS);
        let interval = if found.is_err() {
            interval.max(BACKGROUND_SCAN_MS)
        } else {
            interval
        };
        let done = now_ms();
        self.scans.insert(
            w.id,
            ScanState {
                next_ms: done + interval,
                last_ms: done,
            },
        );
    }

    fn refresh_url(&mut self, w: &WindowInfo) {
        let now = now_ms();
        let Some(guess) = url::browser_guess(&w.app, classify_app(&w.app)) else {
            return;
        };
        if matches!(guess, BrowserGuess::Maybe(_))
            && self
                .not_browsers
                .get(&w.app.exe)
                .is_some_and(|until| *until > now)
        {
            return;
        }
        let needs_search = self.bars.get(&w.id).is_none_or(|b| b.element.is_none());
        if needs_search {
            if self.bars.get(&w.id).is_some_and(|b| now < b.retry_at) {
                return;
            }
            match self.find_address_bar(w, guess) {
                Some(e) => {
                    self.bars.insert(
                        w.id,
                        AddressBar {
                            element: Some(SendElement(e)),
                            ..Default::default()
                        },
                    );
                }
                None => {
                    self.bars.insert(
                        w.id,
                        AddressBar {
                            element: None,
                            retry_at: now + BAR_RETRY_MS,
                            ..Default::default()
                        },
                    );
                    if matches!(guess, BrowserGuess::Maybe(_)) {
                        self.not_browsers
                            .insert(w.app.exe.clone(), now + NOT_A_BROWSER_MS);
                    }
                    return;
                }
            }
        }
        let Some(bar) = self.bars.get_mut(&w.id) else {
            return;
        };
        let Some(element) = &bar.element else {
            return;
        };
        let read = {
            let _busy = self.shared.beats.uia.busy();
            unsafe { element.0.BuildUpdatedCache(&self.value_cache) }
        };
        let fresh = match read {
            Ok(e) => e,
            Err(_) => {
                bar.element = None;
                return;
            }
        };
        let (value, focused, rect) = unsafe {
            (
                fresh
                    .GetCachedPropertyValue(UIA_ValueValuePropertyId)
                    .map(|v| variant_string(&v))
                    .unwrap_or_default(),
                fresh
                    .CachedHasKeyboardFocus()
                    .map(|b| b.as_bool())
                    .unwrap_or(false),
                fresh
                    .CachedBoundingRectangle()
                    .map(rect_from)
                    .unwrap_or_default(),
            )
        };
        bar.rect = rect;
        bar.offset = rect.offset(-w.rect.x, -w.rect.y);
        if focused {
            // The user is typing: the text isn't the page's URL. A private
            // link's cover stays until the bar shows something else.
            return;
        }
        let url = url::normalize_address_text(&value);
        bar.private = url.as_deref().and_then(private_link_confidence);
        let changed = {
            let mut urls = self.shared.urls.lock();
            let current = urls.get(&w.id).cloned();
            if current == url {
                false
            } else {
                match url {
                    Some(u) => urls.insert(w.id, u),
                    None => urls.remove(&w.id),
                };
                true
            }
        };
        if changed {
            self.shared.notify_tracker(TrackerMsg::Refresh);
        }
    }

    /// Breadth-first walk of the browser's toolbar band looking for the
    /// address bar: Chromium's omnibox class, Firefox's urlbar id, or else
    /// the widest edit field in the band. Never descends into the page.
    fn find_address_bar(
        &self,
        w: &WindowInfo,
        guess: BrowserGuess,
    ) -> Option<IUIAutomationElement> {
        let started = Instant::now();
        let _busy = self.shared.beats.uia.busy();
        let root = unsafe {
            self.automation
                .ElementFromHandleBuildCache(hwnd(w.id), &self.nav_cache)
                .ok()?
        };
        let band = ((w.rect.h as f32) * 0.25).clamp(150.0, 400.0) as i32;
        let band_bottom = w.rect.y + band;
        let known = matches!(guess, BrowserGuess::Known(_));
        let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
        queue.push_back((root, 0));
        let mut visited = 0usize;
        let mut best: Option<(i32, i32, IUIAutomationElement)> = None;

        while let Some((el, depth)) = queue.pop_front() {
            if visited >= BAR_MAX_NODES || started.elapsed() > BAR_SEARCH_TIME {
                break;
            }
            let Ok(children) = (unsafe {
                el.FindAllBuildCache(TreeScope_Children, &self.view_condition, &self.nav_cache)
            }) else {
                continue;
            };
            let n = unsafe { children.Length() }.unwrap_or(0);
            for i in 0..n {
                visited += 1;
                let Ok(c) = (unsafe { children.GetElement(i) }) else {
                    continue;
                };
                let p = cached_props(&c);
                if p.class == url::CHROMIUM_OMNIBOX_CLASS || p.automation_id == url::GECKO_URLBAR_ID
                {
                    return Some(c);
                }
                if p.offscreen || p.rect.is_empty() {
                    continue;
                }
                let at_top = p.rect.y <= w.rect.y + 60;
                let in_band = p.rect.y < band_bottom;
                let big = p.rect.h as f32 > w.rect.h as f32 * 0.6;
                if p.control_type == UIA_EditControlTypeId.0
                    && in_band
                    && p.rect.w >= w.rect.w / 5
                    && best.as_ref().is_none_or(|(bw, by, _)| {
                        p.rect.w > *bw || (p.rect.w == *bw && p.rect.y < *by)
                    })
                {
                    best = Some((p.rect.w, p.rect.y, c.clone()));
                }
                let is_document = p.control_type == UIA_DocumentControlTypeId.0;
                // Page documents are never entered, except a known browser
                // whose whole UI is a document (Vivaldi).
                let enter_document = is_document && known && at_top && big;
                let descend = depth < BAR_MAX_DEPTH
                    && in_band
                    && (!big || at_top)
                    && (!is_document || enter_document);
                if descend {
                    queue.push_back((c, depth + 1));
                }
            }
        }
        best.map(|(_, _, e)| e)
    }

    fn emit_live(&mut self, windows: &[WindowInfo]) {
        let mut candidates: Vec<Candidate> = self
            .tracked
            .values()
            .filter(|t| !t.offscreen)
            .filter_map(|t| {
                let w = windows.iter().find(|w| w.id == t.window)?;
                let r = t.rect.intersect(&w.rect);
                (!r.is_empty()).then(|| Candidate {
                    rect: r.inflate(2),
                    category: Category::Password,
                    confidence: t.confidence,
                    source: CandidateSource::Uia,
                    window: Some(t.window),
                })
            })
            .collect();
        self.shared
            .stats
            .uia_password_fields
            .store(candidates.len() as u64, Ordering::Relaxed);
        let fields: Vec<WindowId> = candidates.iter().filter_map(|c| c.window).collect();
        candidates.extend(self.account_covers(windows, &fields));
        candidates.sort_by_key(|c| (c.window, c.rect.y, c.rect.x, c.rect.w, c.rect.h));
        if self.last_live.as_ref() == Some(&candidates) {
            return;
        }
        let ok = self.shared.emit(crate::SenseUpdate::Live {
            source: CandidateSource::Uia,
            candidates: candidates.clone(),
        });
        self.last_live = ok.then_some(candidates);
    }
}

impl Worker {
    /// Covers for what shows the user's accounts and links: the address bar
    /// of a page whose link carries a token (`private_link`), profile menus
    /// (`browser_account`), and a game launcher window while it shows a
    /// password field, its sign-in screen (`game_account`). Rects follow
    /// each window's current position.
    fn account_covers(
        &self,
        windows: &[WindowInfo],
        password_windows: &[WindowId],
    ) -> Vec<Candidate> {
        let mut out = Vec::new();
        let cand = |rect: Rect, category: Category, confidence: f32, window: WindowId| Candidate {
            rect,
            category,
            confidence,
            source: CandidateSource::Uia,
            window: Some(window),
        };
        for (id, bar) in &self.bars {
            let (Some(confidence), Some(w)) = (bar.private, windows.iter().find(|w| w.id == *id))
            else {
                continue;
            };
            let r = bar
                .offset
                .offset(w.rect.x, w.rect.y)
                .inflate(3)
                .intersect(&w.rect);
            if !r.is_empty() {
                out.push(cand(r, Category::PrivateLink, confidence, *id));
            }
        }
        for (id, m) in &self.menus {
            let Some(w) = windows.iter().find(|w| w.id == *id) else {
                continue;
            };
            if m.whole {
                out.push(cand(w.rect, Category::BrowserAccount, 0.95, *id));
                continue;
            }
            for part in &m.parts {
                let r = part
                    .offset(w.rect.x, w.rect.y)
                    .inflate(2)
                    .intersect(&w.rect);
                if !r.is_empty() {
                    out.push(cand(r, Category::BrowserAccount, 0.9, *id));
                }
            }
        }
        let mut launchers: Vec<WindowId> = password_windows.to_vec();
        launchers.sort_unstable();
        launchers.dedup();
        for id in launchers {
            if let Some(w) = windows.iter().find(|w| w.id == id)
                && classify_app(&w.app) == AppClass::GameLauncher
            {
                out.push(cand(w.rect, Category::GameAccount, 0.9, id));
            }
        }
        out
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            unsafe {
                let _ = self.automation.RemoveFocusChangedEventHandler(&handler);
            }
        }
    }
}

/// The top-level window an element belongs to: the topmost window of its
/// process containing the element's centre, else any window there.
pub(super) fn top_window_for<'a>(
    windows: &'a [WindowInfo],
    pid: u32,
    rect: &Rect,
) -> Option<&'a WindowInfo> {
    let (cx, cy) = (rect.x + rect.w / 2, rect.y + rect.h / 2);
    windows
        .iter()
        .find(|w| w.pid == pid && w.rect.contains_point(cx, cy))
        .or_else(|| windows.iter().find(|w| w.rect.contains_point(cx, cy)))
}

fn close(a: &Rect, b: &Rect, tol: i32) -> bool {
    (a.x - b.x).abs() <= tol
        && (a.y - b.y).abs() <= tol
        && (a.w - b.w).abs() <= tol
        && (a.h - b.h).abs() <= tol
}

struct Query {
    x: i32,
    y: i32,
    window: WindowInfo,
    reply: Sender<Option<Rect>>,
}

/// The query thread's own automation object and cached setup.
struct QuerySetup {
    automation: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    view: IUIAutomationCondition,
}

fn query_setup() -> Option<QuerySetup> {
    let _init = UIA_INIT.lock();
    let automation = create_automation().ok()?;
    let cache = cache_request(
        &automation,
        &[
            UIA_BoundingRectanglePropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_ProcessIdPropertyId,
        ],
    )
    .ok()?;
    let view = unsafe { automation.ControlViewCondition() }.ok()?;
    Some(QuerySetup {
        automation,
        cache,
        view,
    })
}

fn query_thread(shared: Arc<Shared>, rx: Receiver<Query>) {
    per_monitor_dpi_for_thread();
    let Ok(_com) = ComGuard::mta() else {
        return;
    };
    // Set up lazily (and retried) on the first query.
    let mut setup: Option<QuerySetup> = None;
    loop {
        if shared.stopping() {
            return;
        }
        let q = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(q) => q,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if setup.is_none() {
            setup = query_setup();
        }
        let rect = setup
            .as_ref()
            .and_then(|s| element_rect(&s.automation, &s.cache, &s.view, &q));
        let _ = q.reply.send(rect);
    }
}

/// Element under a point inside `q.window`. `ElementFromPoint` first; if it
/// lands on another process (e.g. Veil's own pick overlay), walk down from
/// the window instead, always taking the smallest child under the point.
fn element_rect(
    automation: &IUIAutomation,
    cache: &IUIAutomationCacheRequest,
    view: &IUIAutomationCondition,
    q: &Query,
) -> Option<Rect> {
    let started = Instant::now();
    let window_rect = q.window.rect;
    let clip = |r: Rect| {
        let c = r.intersect(&window_rect);
        (!c.is_empty()).then_some(c)
    };
    unsafe {
        if let Ok(e) = automation.ElementFromPointBuildCache(POINT { x: q.x, y: q.y }, cache) {
            let pid = e.CachedProcessId().map(|p| p as u32).unwrap_or(0);
            let rect = e
                .CachedBoundingRectangle()
                .map(rect_from)
                .unwrap_or_default();
            if pid == q.window.pid && rect.contains_point(q.x, q.y) {
                return clip(rect);
            }
        }
        let mut el = automation
            .ElementFromHandleBuildCache(hwnd(q.window.id), cache)
            .ok()?;
        let mut best = window_rect;
        for _ in 0..32 {
            if started.elapsed() > Duration::from_millis(500) {
                break;
            }
            let Ok(children) = el.FindAllBuildCache(TreeScope_Children, view, cache) else {
                break;
            };
            let n = children.Length().unwrap_or(0);
            let mut next: Option<(i64, IUIAutomationElement, Rect)> = None;
            for i in 0..n {
                let Ok(c) = children.GetElement(i) else {
                    continue;
                };
                let r = c
                    .CachedBoundingRectangle()
                    .map(rect_from)
                    .unwrap_or_default();
                let offscreen = c.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false);
                if offscreen || !r.contains_point(q.x, q.y) {
                    continue;
                }
                if next.as_ref().is_none_or(|(a, _, _)| r.area() < *a) {
                    next = Some((r.area(), c, r));
                }
            }
            match next {
                Some((_, c, r)) => {
                    best = r;
                    el = c;
                }
                None => break,
            }
        }
        clip(best)
    }
}
