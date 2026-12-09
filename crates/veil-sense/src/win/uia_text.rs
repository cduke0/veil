//! Reading on-screen text straight from apps through UI Automation, as a
//! second text source next to OCR.
//!
//! For every window in the shared area (foreground first, then by size) the
//! reader finds the elements that expose their text (documents and edits with
//! the Text pattern, simple edits with the Value pattern), reads only the text
//! that is on screen, runs the same `DetectorSet` as OCR on it and maps every
//! detection back to screen rectangles through the element's own text ranges.
//! Results go to the engine as `SenseUpdate::Live { source: UiaText }`: they
//! add covers, they never remove OCR's.
//!
//! Cost and safety (see docs/sensing.md):
//! - its own thread and automation object, so password scans, address bars
//!   and click-to-hide never wait for it; nothing runs on capture threads;
//! - every call bounded by UIA's connection / transaction timeouts, a window
//!   that times out is left alone for 30 s, and a supervisor replaces the
//!   reader if one call still hangs (that window is then skipped);
//! - per-round and per-window time budgets, capped text per element, capped
//!   detections, foreground first;
//! - Chromium's `GetVisibleRanges` walks the whole document (5.7 s on a
//!   150 kB page): for Chromium and Gecko the visible text is bounded with
//!   `RangeFromPoint` instead, and detections are located by paragraph, then
//!   by a few characters, never by thousands of character moves;
//! - change events (text, structure, scroll, focus) for the foreground window
//!   and the biggest others, debounced, plus a periodic re-read;
//! - the text itself never leaves this module: only rects and categories.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use veil_core::apps::{AppClass, classify_app};
use veil_core::clock::now_ms;
use veil_core::config::Config;
use veil_core::detect::{Detection, DetectorSet, TextContext, TextOrigin};
use veil_core::scene::{Candidate, CandidateSource, WindowId, WindowInfo};
use veil_core::{Category, Rect};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR};
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationEventHandler, IUIAutomationFocusChangedEventHandler,
    IUIAutomationPropertyChangedEventHandler, IUIAutomationStructureChangedEventHandler,
    IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Paragraph, TreeScope_Children, TreeScope_Subtree,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_CalendarControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DataItemControlTypeId,
    UIA_EditControlTypeId, UIA_FrameworkIdPropertyId, UIA_HeaderControlTypeId,
    UIA_HeaderItemControlTypeId, UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId,
    UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_IsTextPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId, UIA_ListItemControlTypeId, UIA_MenuBarControlTypeId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId,
    UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId, UIA_RuntimeIdPropertyId,
    UIA_ScrollBarControlTypeId, UIA_ScrollHorizontalScrollPercentPropertyId,
    UIA_ScrollVerticalScrollPercentPropertyId, UIA_SeparatorControlTypeId, UIA_SliderControlTypeId,
    UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId, UIA_TabItemControlTypeId,
    UIA_Text_TextChangedEventId, UIA_TextPatternId, UIA_ThumbControlTypeId,
    UIA_TitleBarControlTypeId, UIA_ToolTipControlTypeId, UIA_TreeItemControlTypeId,
    UIA_ValueValuePropertyId,
};
use windows::core::{BSTR, Interface};

use super::uia::{UIA_INIT, bstr, cache_request, create_automation, top_window_for};
use super::util::{ComGuard, hwnd, per_monitor_dpi_for_thread, rect_from};
use crate::SenseUpdate;
use crate::apptext::{
    self, Budget, Change, Clock, Follow, Found, MAX_CHAR_MOVE, MAX_DETECTIONS, MAX_PROVIDERS,
    MAX_TEXT_UNITS, Prepared, Units,
};
use crate::shared::{CHECK_UIA_TEXT, Shared};

/// Worker loop granularity (events wake it sooner).
const TICK_MS: u64 = 50;
/// Time for reads and searches in one round, foreground first.
const ROUND_BUDGET_MS: u64 = 150;
/// One window's read stops after this; the rest waits for the next read.
const WINDOW_READ_BUDGET_MS: u64 = 400;
/// Search for text elements: limits.
const WALK_MAX_NODES: usize = 600;
const WALK_MAX_DEPTH: usize = 24;
const WALK_MAX_MS: u64 = 250;
/// Windows with change events registered (foreground + biggest others).
const MAX_EVENT_WINDOWS: usize = 3;
/// A window whose app didn't answer in time is left alone this long.
const COOL_DOWN_MS: u64 = 30_000;
/// A call group running longer than this means a call hung past UIA's own
/// timeouts: the reader is replaced and that window skipped.
const HANG_MS: u64 = 6_000;
const HUNG_SKIP_MS: u64 = 120_000;
/// More replacements than this in `RESTART_WINDOW_MS` and reading stops.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW_MS: u64 = 10 * 60 * 1000;
/// `GetVisibleRanges` slower than this: bound the text with points instead.
const VISIBLE_RANGES_SLOW_MS: u128 = 150;
const STATS_LOG_MS: u64 = 60_000;
const EVENT_QUEUE: usize = 1024;

const UIA_E_TIMEOUT: i32 = 0x8013_1505_u32 as i32;

/// A UIA object moved between MTA threads. UIA client objects created in
/// the multithreaded apartment are free-threaded.
struct Mta<T>(T);
unsafe impl<T> Send for Mta<T> {}

mod events;
mod ranges;
mod supervisor;

pub(crate) use supervisor::TextReader;

use events::{Ev, EventSink, FocusEvents, Registration, WindowEvents};
use ranges::{
    bounding_rects, locate_flat, locate_in_paragraphs, points_range, reads_as, same_view,
    visible_range,
};
use supervisor::Ctl;

// ---------------------------------------------------------------------------
// Worker

fn run_worker(shared: Arc<Shared>, ctl: Arc<Ctl>, generation: u64) {
    per_monitor_dpi_for_thread();
    let com = match ComGuard::mta() {
        Ok(c) => c,
        Err(msg) => {
            shared.set_health(CHECK_UIA_TEXT, false, msg);
            return;
        }
    };
    let mut worker = loop {
        if shared.stopping() || !ctl.current(generation) {
            return;
        }
        match Worker::new(shared.clone(), ctl.clone(), generation) {
            Ok(w) => break w,
            Err(msg) => {
                shared.set_health(CHECK_UIA_TEXT, false, msg);
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until && !shared.stopping() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    };
    while !shared.stopping() && ctl.current(generation) {
        worker.step();
    }
    worker.deactivate();
    drop(worker);
    drop(com);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Bound the visible text with `RangeFromPoint` (Chromium, Gecko).
    Points,
    /// `GetVisibleRanges` (native text controls, where it is cheap).
    Visible,
    /// No text pattern: read the value, cover the whole element.
    Value,
}

/// A detection placed on screen, with its text range for cheap re-measuring
/// while the text is unchanged.
struct Placed {
    found: Found,
    range: Option<Mta<IUIAutomationTextRange>>,
}

struct Provider {
    element: Mta<IUIAutomationElement>,
    pattern: Option<Mta<IUIAutomationTextPattern>>,
    runtime_id: Vec<i32>,
    framework: String,
    mode: Mode,
    /// Fingerprint of the text last read (`None` = re-detect next time).
    sig: Option<u64>,
    placed: Vec<Placed>,
    /// Points mode: the last visible text range and the hits that bounded it.
    bound: Option<Bound>,
}

/// The visible text of a points-mode element, with the text found at its
/// first (top-left) and last (bottom-right) sample points. While those two
/// still find the same text, the view hasn't scrolled and the range can be
/// reused: two hit tests instead of six.
struct Bound {
    union: Mta<IUIAutomationTextRange>,
    first: Mta<IUIAutomationTextRange>,
    last: Mta<IUIAutomationTextRange>,
    visible: Rect,
    at_ms: u64,
}

/// A points-mode bound is recomputed in full at least this often.
const FULL_BOUND_MS: u64 = 5_000;

struct WinState {
    root: Option<Mta<IUIAutomationElement>>,
    /// Window rect the results were measured at (moves shift them).
    rect: Rect,
    clock: Clock,
    providers: Vec<Provider>,
    /// Last read that went through.
    confirmed_ms: u64,
    events: Option<Registration>,
    /// Don't retry event registration before this.
    events_retry_ms: u64,
}

impl WinState {
    fn new(now: u64, rect: Rect) -> Self {
        Self {
            root: None,
            rect,
            clock: Clock::new(now),
            providers: Vec::new(),
            confirmed_ms: now,
            events: None,
            events_retry_ms: 0,
        }
    }

    fn clear_results(&mut self) {
        for p in &mut self.providers {
            p.placed.clear();
            p.sig = None;
        }
    }

    fn has_results(&self) -> bool {
        self.providers.iter().any(|p| !p.placed.is_empty())
    }
}

/// What a window read needs to know.
struct ReadCtx<'a> {
    window: &'a WindowInfo,
    config: &'a Config,
    code_like: bool,
    started: Instant,
    /// Don't trust cached visible-text bounds (something changed).
    full: bool,
}

/// What went wrong talking to an app.
#[derive(Debug)]
enum Failure {
    /// The app didn't answer within UIA's timeout.
    Timeout,
    /// The element is gone (navigated, closed) or the call failed.
    Gone,
}

fn failure(e: &windows::core::Error) -> Failure {
    if e.code().0 == UIA_E_TIMEOUT {
        Failure::Timeout
    } else {
        Failure::Gone
    }
}

struct Worker {
    shared: Arc<Shared>,
    ctl: Arc<Ctl>,
    generation: u64,
    automation: IUIAutomation,
    walk_cache: IUIAutomationCacheRequest,
    rect_cache: IUIAutomationCacheRequest,
    value_cache: IUIAutomationCacheRequest,
    focus_cache: IUIAutomationCacheRequest,
    view: IUIAutomationCondition,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    overflow: Arc<AtomicBool>,
    focus_handler: Option<IUIAutomationFocusChangedEventHandler>,
    detectors: Option<(u64, DetectorSet)>,
    windows: HashMap<WindowId, WinState>,
    last_emit: Option<Vec<Candidate>>,
    active: bool,
    next_stats_log: u64,
}

impl Worker {
    fn new(shared: Arc<Shared>, ctl: Arc<Ctl>, generation: u64) -> Result<Self, String> {
        let _init = UIA_INIT.lock();
        let automation = create_automation()?;
        let fail = |what: &str, e: windows::core::Error| {
            format!(
                "Reading text from apps isn't available: {what} ({:#010x})",
                e.code().0 as u32
            )
        };
        let walk_cache = cache_request(
            &automation,
            &[
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsTextPatternAvailablePropertyId,
                UIA_IsValuePatternAvailablePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_FrameworkIdPropertyId,
                UIA_RuntimeIdPropertyId,
            ],
        )
        .and_then(|c| unsafe { c.AddPattern(UIA_TextPatternId) }.map(|()| c))
        .map_err(|e| fail("element cache", e))?;
        let rect_cache = cache_request(
            &automation,
            &[UIA_BoundingRectanglePropertyId, UIA_IsOffscreenPropertyId],
        )
        .map_err(|e| fail("rect cache", e))?;
        let value_cache = cache_request(
            &automation,
            &[
                UIA_ValueValuePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
            ],
        )
        .map_err(|e| fail("value cache", e))?;
        let focus_cache = cache_request(
            &automation,
            &[UIA_ProcessIdPropertyId, UIA_BoundingRectanglePropertyId],
        )
        .map_err(|e| fail("focus cache", e))?;
        let view = unsafe { automation.ControlViewCondition() }.map_err(|e| fail("view", e))?;
        let (tx, rx) = bounded(EVENT_QUEUE);
        shared.set_health(CHECK_UIA_TEXT, true, "Reading text from apps is ready");
        Ok(Self {
            shared,
            ctl,
            generation,
            automation,
            walk_cache,
            rect_cache,
            value_cache,
            focus_cache,
            view,
            tx,
            rx,
            overflow: Arc::new(AtomicBool::new(false)),
            focus_handler: None,
            detectors: None,
            windows: HashMap::new(),
            last_emit: None,
            active: false,
            next_stats_log: now_ms() + STATS_LOG_MS,
        })
    }

    fn sink(&self) -> EventSink {
        EventSink {
            tx: self.tx.clone(),
            overflow: self.overflow.clone(),
            shared: self.shared.clone(),
        }
    }

    fn step(&mut self) {
        let config = self.shared.config();
        let scope = self.shared.scope();
        let on = config.scanning.uia && config.scanning.read_app_text;
        let active = scope.rect.is_some() && on;
        if !active {
            if self.active {
                self.deactivate();
            }
            let msg = if on {
                "Reading text from apps is ready"
            } else {
                "Reading text from apps is off"
            };
            self.shared.set_health(CHECK_UIA_TEXT, true, msg);
            std::thread::sleep(Duration::from_millis(100));
            return;
        }
        if !self.active {
            self.activate();
        }
        let now = now_ms();
        let next = self
            .windows
            .values()
            .map(|w| w.clock.next_due())
            .min()
            .unwrap_or(now + TICK_MS);
        let wait = next.saturating_sub(now).clamp(1, TICK_MS);
        match self.rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(ev) => {
                self.on_event(ev);
                while let Ok(ev) = self.rx.try_recv() {
                    self.on_event(ev);
                }
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
        }
        if self.overflow.swap(false, Ordering::AcqRel) {
            let now = now_ms();
            for st in self.windows.values_mut() {
                st.clock.on_change(Change::Structure, now);
            }
        }
        if let Some(rect) = scope.rect {
            self.tick(rect, scope.shared_window, &config);
        }
    }

    fn activate(&mut self) {
        self.active = true;
        self.shared
            .set_health(CHECK_UIA_TEXT, true, "Reading text from apps");
        let handler: IUIAutomationFocusChangedEventHandler =
            FocusEvents { sink: self.sink() }.into();
        self.ctl.begin(0);
        let ok = unsafe {
            self.automation
                .AddFocusChangedEventHandler(&self.focus_cache, &handler)
        };
        self.ctl.end();
        if ok.is_ok() {
            self.focus_handler = Some(handler);
        }
    }

    fn deactivate(&mut self) {
        self.active = false;
        self.ctl.begin(0);
        if self.focus_handler.take().is_some() || self.windows.values().any(|w| w.events.is_some())
        {
            // Every handler of this automation object (focus and windows).
            unsafe {
                let _ = self.automation.RemoveAllEventHandlers();
            }
        }
        self.ctl.end();
        self.windows.clear();
        while self.rx.try_recv().is_ok() {}
        if self.last_emit.as_ref().is_some_and(|l| !l.is_empty()) {
            self.ctl.emit(
                self.generation,
                &self.shared,
                SenseUpdate::Live {
                    source: CandidateSource::UiaText,
                    candidates: Vec::new(),
                },
            );
        }
        self.last_emit = None;
        let s = &self.shared.stats;
        s.uia_text_windows.store(0, Ordering::Relaxed);
        s.uia_text_elements.store(0, Ordering::Relaxed);
        s.uia_text_candidates.store(0, Ordering::Relaxed);
    }

    fn on_event(&mut self, ev: Ev) {
        let now = now_ms();
        match ev {
            Ev::Window(id, change) => {
                if let Some(st) = self.windows.get_mut(&id) {
                    st.clock.on_change(change, now);
                }
            }
            Ev::Focus { pid, rect } => {
                let windows = self.shared.windows();
                if let Some(w) = top_window_for(&windows, pid, &rect)
                    && let Some(st) = self.windows.get_mut(&w.id)
                {
                    st.clock.on_change(Change::Focus, now);
                }
            }
        }
    }

    fn detectors(&mut self, config: &Config) -> &DetectorSet {
        let generation = self.shared.config_generation.load(Ordering::Acquire);
        if self
            .detectors
            .as_ref()
            .is_none_or(|(g, _)| *g != generation)
        {
            self.detectors = Some((generation, self.shared.detector_set(config)));
        }
        // Just set above.
        &self.detectors.as_ref().expect("detector set").1
    }

    fn tick(&mut self, scope: Rect, shared_window: Option<WindowId>, config: &Config) {
        let now = now_ms();
        let windows = self.shared.windows();
        let hung: HashSet<WindowId> = {
            let mut hung = self.ctl.hung.lock();
            hung.retain(|_, until| *until > now);
            hung.keys().copied().collect()
        };
        // Pages the browser extension reports are read by it, not here.
        let extension = self.shared.extension_windows();
        let targets = apptext::order_targets(
            apptext::in_scope(&windows, scope, shared_window)
                .into_iter()
                .filter(|w| {
                    !hung.contains(&w.id)
                        && !extension.contains(&w.id)
                        && apptext::should_read(w, config)
                })
                .collect(),
        );

        // Forget windows that left (closed, out of scope, now covered whole).
        let gone: Vec<WindowId> = self
            .windows
            .keys()
            .filter(|id| !targets.iter().any(|w| w.id == **id))
            .copied()
            .collect();
        for id in gone {
            self.forget(id);
        }
        for w in &targets {
            let st = self
                .windows
                .entry(w.id)
                .or_insert_with(|| WinState::new(now, w.rect));
            match apptext::follow(st.rect, w.rect) {
                Follow::Same => {}
                Follow::Moved(dx, dy) => {
                    for p in &mut st.providers {
                        for placed in &mut p.placed {
                            apptext::shift(std::slice::from_mut(&mut placed.found), dx, dy);
                        }
                    }
                    st.rect = w.rect;
                    // Content moved with the window; confirm soon.
                    st.clock.on_change(Change::Scroll, now);
                }
                Follow::Resized => {
                    // Text reflows: keep the old covers until the new read.
                    st.clock.read_soon(now);
                    st.clock.discover_soon(now);
                }
            }
            if st.has_results() && !apptext::still_trusted(st.confirmed_ms, now) {
                st.clear_results();
            }
        }

        self.sync_events(&targets);

        let budget = Budget::new(now, ROUND_BUDGET_MS);
        for w in &targets {
            if budget.exhausted(now_ms())
                || self.shared.stopping()
                || !self.ctl.current(self.generation)
            {
                break;
            }
            let now = now_ms();
            let (discover, read) = match self.windows.get(&w.id) {
                Some(st) => (st.clock.discover_due(now), st.clock.read_due(now)),
                None => continue,
            };
            if discover {
                self.discover(w);
            }
            if read || discover {
                self.read_window(w, config, discover);
            }
        }
        self.emit(&targets);
        self.log_stats();
    }

    fn forget(&mut self, id: WindowId) {
        if let Some(mut st) = self.windows.remove(&id) {
            self.unregister(&mut st);
        }
    }

    // -- events ------------------------------------------------------------

    fn sync_events(&mut self, targets: &[WindowInfo]) {
        let wanted: Vec<WindowId> = targets
            .iter()
            .take(MAX_EVENT_WINDOWS)
            .map(|w| w.id)
            .collect();
        let unwanted: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(id, st)| st.events.is_some() && !wanted.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for id in unwanted {
            if let Some(mut st) = self.windows.remove(&id) {
                self.unregister(&mut st);
                self.windows.insert(id, st);
            }
        }
        let now = now_ms();
        for id in wanted {
            let Some(st) = self.windows.get(&id) else {
                continue;
            };
            if st.events.is_some() || now < st.events_retry_ms || now < st.clock.cooldown_until {
                continue;
            }
            let Some(root) = st.root.as_ref().map(|r| r.0.clone()) else {
                continue;
            };
            let registration = self.register(id, root);
            if let Some(st) = self.windows.get_mut(&id) {
                match registration {
                    Some(r) => st.events = Some(r),
                    None => st.events_retry_ms = now + COOL_DOWN_MS,
                }
            }
        }
    }

    fn register(&self, window: WindowId, root: IUIAutomationElement) -> Option<Registration> {
        let text: IUIAutomationEventHandler = WindowEvents {
            window,
            sink: self.sink(),
        }
        .into();
        let structure: IUIAutomationStructureChangedEventHandler = text.cast().ok()?;
        let property: IUIAutomationPropertyChangedEventHandler = text.cast().ok()?;
        let no_cache: Option<&IUIAutomationCacheRequest> = None;
        self.ctl.begin(window);
        let result = unsafe {
            self.automation
                .AddAutomationEventHandler(
                    UIA_Text_TextChangedEventId,
                    &root,
                    TreeScope_Subtree,
                    no_cache,
                    &text,
                )
                .and_then(|()| {
                    self.automation.AddStructureChangedEventHandler(
                        &root,
                        TreeScope_Subtree,
                        no_cache,
                        &structure,
                    )
                })
                .and_then(|()| {
                    self.automation.AddPropertyChangedEventHandlerNativeArray(
                        &root,
                        TreeScope_Subtree,
                        no_cache,
                        &property,
                        &[
                            UIA_ScrollVerticalScrollPercentPropertyId,
                            UIA_ScrollHorizontalScrollPercentPropertyId,
                        ],
                    )
                })
        };
        self.ctl.end();
        let registration = Registration {
            root: Mta(root),
            text: Mta(text),
            structure: Mta(structure),
            property: Mta(property),
        };
        match result {
            Ok(()) => Some(registration),
            Err(_) => {
                // Partly registered: take back what went through.
                self.remove_handlers(window, &registration);
                None
            }
        }
    }

    fn unregister(&self, st: &mut WinState) {
        if let Some(r) = st.events.take() {
            self.remove_handlers(0, &r);
        }
    }

    fn remove_handlers(&self, window: WindowId, r: &Registration) {
        self.ctl.begin(window);
        unsafe {
            let _ = self.automation.RemoveAutomationEventHandler(
                UIA_Text_TextChangedEventId,
                &r.root.0,
                &r.text.0,
            );
            let _ = self
                .automation
                .RemoveStructureChangedEventHandler(&r.root.0, &r.structure.0);
            let _ = self
                .automation
                .RemovePropertyChangedEventHandler(&r.root.0, &r.property.0);
        }
        self.ctl.end();
    }

    // -- finding text elements ---------------------------------------------

    fn discover(&mut self, w: &WindowInfo) {
        let now = now_ms();
        let Some(mut st) = self.windows.remove(&w.id) else {
            return;
        };
        self.ctl.begin(w.id);
        let walked = self.walk(w);
        self.ctl.end();
        match walked {
            Ok((root, found)) => {
                let mut old: Vec<Provider> = std::mem::take(&mut st.providers);
                let mut merged = Vec::with_capacity(found.len());
                for mut p in found {
                    // Same element as before: keep what was read from it.
                    if !p.runtime_id.is_empty()
                        && let Some(i) = old.iter().position(|o| o.runtime_id == p.runtime_id)
                    {
                        let o = old.swap_remove(i);
                        p.sig = o.sig;
                        p.placed = o.placed;
                        p.bound = o.bound;
                        if o.mode == Mode::Points && p.mode == Mode::Visible {
                            p.mode = Mode::Points;
                        }
                    }
                    merged.push(p);
                }
                st.providers = merged;
                let root_changed = st.root.as_ref().is_none_or(|r| {
                    unsafe { self.automation.CompareElements(&r.0, &root) }
                        .map(|b| !b.as_bool())
                        .unwrap_or(true)
                });
                if root_changed {
                    // Events are registered again on the new root by
                    // `sync_events`.
                    self.unregister(&mut st);
                    st.root = Some(Mta(root));
                }
                st.clock.discovered(now, w.foreground);
            }
            Err(Failure::Timeout) => {
                self.shared
                    .stats
                    .uia_text_timeouts
                    .fetch_add(1, Ordering::Relaxed);
                st.clear_results();
                st.clock.cool_down(now, COOL_DOWN_MS);
            }
            Err(Failure::Gone) => {
                st.providers.clear();
                st.clock.discovered(now, w.foreground);
            }
        }
        self.windows.insert(w.id, st);
    }

    /// Breadth-first search of the window's control view for text elements,
    /// within node, depth and time limits. Text elements aren't entered (their
    /// text covers their children); nor are password fields, offscreen parts
    /// and controls that never hold text elements.
    fn walk(&self, w: &WindowInfo) -> Result<(IUIAutomationElement, Vec<Provider>), Failure> {
        let started = Instant::now();
        let root = unsafe {
            self.automation
                .ElementFromHandleBuildCache(hwnd(w.id), &self.walk_cache)
        }
        .map_err(|e| failure(&e))?;
        let mut providers: Vec<Provider> = Vec::new();
        let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
        // The window itself may be the text element (a bare edit window).
        if let Some(p) = self.as_provider(&root, w) {
            providers.push(p);
        } else {
            queue.push_back((root.clone(), 0));
        }
        let mut visited = 0usize;
        while let Some((el, depth)) = queue.pop_front() {
            if visited >= WALK_MAX_NODES
                || providers.len() >= MAX_PROVIDERS
                || started.elapsed() > Duration::from_millis(WALK_MAX_MS)
            {
                break;
            }
            let children = match unsafe {
                el.FindAllBuildCache(TreeScope_Children, &self.view, &self.walk_cache)
            } {
                Ok(c) => c,
                Err(e) if e.code().0 == UIA_E_TIMEOUT => return Err(Failure::Timeout),
                Err(_) => continue,
            };
            let n = unsafe { children.Length() }.unwrap_or(0);
            for i in 0..n {
                visited += 1;
                let Ok(c) = (unsafe { children.GetElement(i) }) else {
                    continue;
                };
                let password = cached_bool(&c, UIA_IsPasswordPropertyId);
                let offscreen = unsafe { c.CachedIsOffscreen() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                if password || offscreen {
                    continue;
                }
                if let Some(p) = self.as_provider(&c, w) {
                    if providers.len() < MAX_PROVIDERS {
                        providers.push(p);
                    }
                    continue;
                }
                let control = unsafe { c.CachedControlType() }.map(|t| t.0).unwrap_or(0);
                if cached_bool(&c, UIA_IsTextPatternAvailablePropertyId)
                    || NO_TEXT_INSIDE.contains(&control)
                {
                    continue;
                }
                if depth + 1 < WALK_MAX_DEPTH {
                    queue.push_back((c, depth + 1));
                }
            }
        }
        Ok((root, providers))
    }

    /// A text element worth reading: Text pattern (any control type) or an
    /// edit with a value, visible, not a password field.
    fn as_provider(&self, e: &IUIAutomationElement, w: &WindowInfo) -> Option<Provider> {
        if cached_bool(e, UIA_IsPasswordPropertyId) {
            return None;
        }
        let rect = unsafe { e.CachedBoundingRectangle() }
            .map(rect_from)
            .unwrap_or_default();
        if rect.intersect(&w.rect).is_empty() {
            return None;
        }
        let control = unsafe { e.CachedControlType() }.map(|t| t.0).unwrap_or(0);
        let framework = unsafe { e.CachedFrameworkId() }
            .map(|s| bstr(&s))
            .unwrap_or_default();
        let runtime_id = unsafe { e.GetCachedPropertyValue(UIA_RuntimeIdPropertyId) }
            .map(|v| super::uia::variant_i32s(&v))
            .unwrap_or_default();
        if cached_bool(e, UIA_IsTextPatternAvailablePropertyId) {
            let pattern =
                unsafe { e.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
                    .ok()?;
            let points =
                framework.eq_ignore_ascii_case("chrome") || framework.eq_ignore_ascii_case("gecko");
            return Some(Provider {
                element: Mta(e.clone()),
                pattern: Some(Mta(pattern)),
                runtime_id,
                framework,
                mode: if points { Mode::Points } else { Mode::Visible },
                sig: None,
                placed: Vec::new(),
                bound: None,
            });
        }
        if control == UIA_EditControlTypeId.0
            && cached_bool(e, UIA_IsValuePatternAvailablePropertyId)
        {
            return Some(Provider {
                element: Mta(e.clone()),
                pattern: None,
                runtime_id,
                framework,
                mode: Mode::Value,
                sig: None,
                placed: Vec::new(),
                bound: None,
            });
        }
        None
    }

    // -- reading -----------------------------------------------------------

    /// Read every text element of a window. `full`: something changed (an
    /// event, a new search), so don't trust cached visible-text bounds.
    fn read_window(&mut self, w: &WindowInfo, config: &Config, full: bool) {
        let now = now_ms();
        let started = Instant::now();
        let Some(mut st) = self.windows.remove(&w.id) else {
            return;
        };
        let rc = ReadCtx {
            window: w,
            config,
            code_like: config.scanning.terminals
                && matches!(
                    classify_app(&w.app),
                    AppClass::Terminal | AppClass::CodeEditor
                ),
            started,
            full: full || st.clock.pending.is_some(),
        };
        let mut timed_out = false;
        let mut lost = false;
        self.ctl.begin(w.id);
        let mut providers = std::mem::take(&mut st.providers);
        let mut gone = vec![false; providers.len()];
        for (i, p) in providers.iter_mut().enumerate() {
            if started.elapsed() > Duration::from_millis(WINDOW_READ_BUDGET_MS) {
                break;
            }
            match self.read_provider(p, &rc) {
                Ok(()) => {}
                Err(Failure::Timeout) => {
                    timed_out = true;
                    break;
                }
                Err(Failure::Gone) => {
                    // Navigated away, closed: forget it, look again soon.
                    gone[i] = true;
                    lost = true;
                }
            }
        }
        self.ctl.end();
        let mut gone = gone.into_iter();
        providers.retain(|_| !gone.next().unwrap_or(false));
        st.providers = providers;
        let cost = started.elapsed().as_millis() as u64;
        let done = now_ms();
        if timed_out {
            self.shared
                .stats
                .uia_text_timeouts
                .fetch_add(1, Ordering::Relaxed);
            st.clear_results();
            st.clock.cool_down(done, COOL_DOWN_MS);
        } else {
            st.rect = w.rect;
            st.confirmed_ms = now;
            st.clock.read_done(done, cost, w.foreground);
            if lost {
                st.clock.discover_soon(done);
            }
        }
        self.windows.insert(w.id, st);
        let s = &self.shared.stats;
        s.uia_text_reads.fetch_add(1, Ordering::Relaxed);
        s.uia_text_read_ms_total.fetch_add(cost, Ordering::Relaxed);
        s.uia_text_read_ms_max.fetch_max(cost, Ordering::Relaxed);
        s.uia_text_last_read_ms.store(cost, Ordering::Relaxed);
        if cost > 200 {
            tracing::debug!(ms = cost, "slow app text read; backing off");
        }
    }

    fn read_provider(&mut self, p: &mut Provider, rc: &ReadCtx<'_>) -> Result<(), Failure> {
        let cache = if p.mode == Mode::Value {
            &self.value_cache
        } else {
            &self.rect_cache
        };
        let fresh = unsafe { p.element.0.BuildUpdatedCache(cache) }.map_err(|e| failure(&e))?;
        let rect = unsafe { fresh.CachedBoundingRectangle() }
            .map(rect_from)
            .unwrap_or_default();
        let offscreen = unsafe { fresh.CachedIsOffscreen() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        let visible = rect.intersect(&rc.window.rect);
        if offscreen || visible.is_empty() {
            p.placed.clear();
            p.sig = None;
            p.bound = None;
            return Ok(());
        }
        let ctx = TextContext {
            origin: TextOrigin::Uia,
            app: Some(&rc.window.app),
            code_like: rc.code_like,
        };
        if p.mode == Mode::Value {
            if cached_bool(&fresh, UIA_IsPasswordPropertyId) {
                p.placed.clear();
                return Ok(());
            }
            let value = unsafe { fresh.GetCachedPropertyValue(UIA_ValueValuePropertyId) }
                .map(|v| variant_string(&v, MAX_TEXT_UNITS as usize))
                .unwrap_or_default();
            self.shared
                .stats
                .uia_text_units
                .fetch_add(value.encode_utf16().count() as u64, Ordering::Relaxed);
            let sig = apptext::fingerprint(&value);
            if p.sig == Some(sig) {
                // Same value: the whole-element cover follows the element.
                for placed in &mut p.placed {
                    placed.found.rects = vec![visible.inflate(2)];
                }
                return Ok(());
            }
            let prepared = Prepared::new(&value);
            drop(value);
            let detections = self.detectors(rc.config).scan(&prepared.text, &ctx);
            p.placed = whole_element(&detections, visible);
            p.sig = Some(sig);
            return Ok(());
        }

        let Some(pattern) = p.pattern.as_ref().map(|t| t.0.clone()) else {
            return Ok(());
        };
        let range = match p.mode {
            Mode::Points => self.bounded_range(p, &pattern, visible, rc.full)?,
            _ => {
                let t = Instant::now();
                let r = visible_range(&pattern)?;
                if t.elapsed().as_millis() > VISIBLE_RANGES_SLOW_MS {
                    p.mode = Mode::Points;
                }
                r
            }
        };
        let Some(range) = range else {
            p.placed.clear();
            p.sig = None;
            return Ok(());
        };
        let raw = unsafe { range.GetText(MAX_TEXT_UNITS) }.map_err(|e| failure(&e))?;
        self.shared
            .stats
            .uia_text_units
            .fetch_add(raw.len() as u64, Ordering::Relaxed);
        let text = bstr(&raw);
        drop(raw);
        let sig = apptext::fingerprint(&text);
        if p.sig == Some(sig) {
            // Same text: just re-measure where it is now.
            p.placed.retain_mut(|placed| {
                let Some(r) = &placed.range else { return true };
                match bounding_rects(&r.0) {
                    Ok(rects) => {
                        placed.found.rects =
                            apptext::cover_rects(&apptext::merge_lines(rects), visible);
                        !placed.found.rects.is_empty()
                    }
                    Err(_) => false,
                }
            });
            return Ok(());
        }
        let prepared = Prepared::new(&text);
        drop(text);
        let mut detections = self.detectors(rc.config).scan(&prepared.text, &ctx);
        detections.truncate(MAX_DETECTIONS);
        if detections.is_empty() {
            p.placed.clear();
            p.sig = Some(sig);
            return Ok(());
        }
        let units = apptext::units_order(&p.framework);
        let (placed, failures) =
            self.place(&range, &prepared, &detections, visible, units, rc.started)?;
        if failures > 0 {
            self.shared
                .stats
                .uia_text_map_failures
                .fetch_add(failures as u64, Ordering::Relaxed);
        }
        p.placed = placed;
        // Try again next read if something couldn't be placed.
        p.sig = (failures == 0).then_some(sig);
        Ok(())
    }

    /// The visible text of a points-mode element: the cached range when the
    /// view provably hasn't moved, else a fresh bound.
    fn bounded_range(
        &self,
        p: &mut Provider,
        pattern: &IUIAutomationTextPattern,
        visible: Rect,
        full: bool,
    ) -> Result<Option<IUIAutomationTextRange>, Failure> {
        let now = now_ms();
        if !full
            && let Some(b) = &p.bound
            && b.visible == visible
            && now.saturating_sub(b.at_ms) < FULL_BOUND_MS
            && same_view(pattern, b)?
        {
            return Ok(Some(b.union.0.clone()));
        }
        p.bound = None;
        let Some((union, first, last)) = points_range(pattern, visible)? else {
            return Ok(None);
        };
        p.bound = Some(Bound {
            union: Mta(union.clone()),
            first: Mta(first),
            last: Mta(last),
            visible,
            at_ms: now,
        });
        Ok(Some(union))
    }

    /// Find each detection in the element's text and measure it. A cursor
    /// walks forward by paragraph (cheap everywhere), then a few characters
    /// inside the paragraph; the located range must read back as the
    /// detection's text. Units are tried in the framework's likely order.
    fn place(
        &self,
        range: &IUIAutomationTextRange,
        prepared: &Prepared,
        detections: &[Detection],
        visible: Rect,
        units: [Units; 3],
        started: Instant,
    ) -> Result<(Vec<Placed>, usize), Failure> {
        let mut placed = Vec::new();
        let mut failures = 0usize;
        let cursor = unsafe { range.Clone() }.map_err(|e| failure(&e))?;
        unsafe {
            cursor
                .MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &cursor,
                    TextPatternRangeEndpoint_Start,
                )
                .map_err(|e| failure(&e))?;
        }
        let mut cursor_para = 0u32;
        let mut cursor_ok = true;
        for d in detections {
            if started.elapsed() > Duration::from_millis(WINDOW_READ_BUDGET_MS) {
                failures += 1;
                continue;
            }
            let expected = prepared.slice(d.range.clone());
            let read_len = prepared.utf16_len(d.range.clone()) as i32 + 32;
            let mut found: Option<IUIAutomationTextRange> = None;
            let tries: &[Units] = if prepared.mixed_units {
                &units
            } else {
                &units[..1]
            };
            // By paragraph, then characters.
            if cursor_ok && let Some(first) = prepared.span(d.range.clone(), tries[0]) {
                if first.start.para > cursor_para {
                    let want = (first.start.para - cursor_para) as i32;
                    let moved = unsafe {
                        cursor.MoveEndpointByUnit(
                            TextPatternRangeEndpoint_Start,
                            TextUnit_Paragraph,
                            want,
                        )
                    }
                    .map_err(|e| failure(&e))?;
                    if moved == want {
                        cursor_para = first.start.para;
                    } else {
                        cursor_ok = false;
                    }
                }
                if cursor_ok {
                    for &u in tries {
                        let Some(span) = prepared.span(d.range.clone(), u) else {
                            continue;
                        };
                        if let Some(r) = locate_in_paragraphs(&cursor, span)?
                            && reads_as(&r, expected, read_len)?
                        {
                            found = Some(r);
                            break;
                        }
                    }
                }
            }
            // Fallback: characters from the start, only when that's short.
            if found.is_none() {
                for &u in tries {
                    let Some((s, e)) = prepared.flat(d.range.clone(), u) else {
                        continue;
                    };
                    if s as usize > MAX_CHAR_MOVE {
                        continue;
                    }
                    if let Some(r) = locate_flat(range, s, e)?
                        && reads_as(&r, expected, read_len)?
                    {
                        found = Some(r);
                        break;
                    }
                }
            }
            let Some(r) = found else {
                failures += 1;
                continue;
            };
            let rects = bounding_rects(&r).map_err(|e| failure(&e))?;
            let rects = apptext::cover_rects(&apptext::merge_lines(rects), visible);
            if rects.is_empty() {
                // Placed but not on screen (outside the viewport).
                continue;
            }
            placed.push(Placed {
                found: Found {
                    category: d.category,
                    confidence: d.confidence,
                    rects,
                },
                range: Some(Mta(r)),
            });
        }
        Ok((placed, failures))
    }

    // -- output ------------------------------------------------------------

    fn emit(&mut self, targets: &[WindowInfo]) {
        let mut found: Vec<(WindowId, &Found)> = Vec::new();
        let mut elements = 0usize;
        for w in targets {
            if let Some(st) = self.windows.get(&w.id) {
                elements += st.providers.len();
                for p in &st.providers {
                    found.extend(p.placed.iter().map(|pl| (w.id, &pl.found)));
                }
            }
        }
        let candidates = apptext::candidates(&found);
        let s = &self.shared.stats;
        s.uia_text_windows
            .store(self.windows.len() as u64, Ordering::Relaxed);
        s.uia_text_elements
            .store(elements as u64, Ordering::Relaxed);
        s.uia_text_candidates
            .store(candidates.len() as u64, Ordering::Relaxed);
        if self.last_emit.as_ref() == Some(&candidates) {
            return;
        }
        let ok = self.ctl.emit(
            self.generation,
            &self.shared,
            SenseUpdate::Live {
                source: CandidateSource::UiaText,
                candidates: candidates.clone(),
            },
        );
        self.last_emit = ok.then_some(candidates);
    }

    fn log_stats(&mut self) {
        let now = now_ms();
        if now < self.next_stats_log {
            return;
        }
        self.next_stats_log = now + STATS_LOG_MS;
        let s = self.shared.stats_snapshot();
        tracing::debug!(
            reads = s.uia_text_reads,
            avg_ms = s.uia_text_avg_read_ms,
            max_ms = s.uia_text_max_read_ms,
            windows = s.uia_text_windows,
            elements = s.uia_text_elements,
            candidates = s.uia_text_candidates,
            events = s.uia_text_events,
            map_failures = s.uia_text_map_failures,
            timeouts = s.uia_text_timeouts,
            "app text reader"
        );
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.focus_handler.is_some() || self.windows.values().any(|w| w.events.is_some()) {
            unsafe {
                let _ = self.automation.RemoveAllEventHandlers();
            }
        }
    }
}

/// Control types that never contain text elements worth reading.
const NO_TEXT_INSIDE: &[i32] = &[
    UIA_ButtonControlTypeId.0,
    UIA_CalendarControlTypeId.0,
    UIA_CheckBoxControlTypeId.0,
    UIA_DataItemControlTypeId.0,
    UIA_HeaderControlTypeId.0,
    UIA_HeaderItemControlTypeId.0,
    UIA_HyperlinkControlTypeId.0,
    UIA_ImageControlTypeId.0,
    UIA_ListItemControlTypeId.0,
    UIA_MenuBarControlTypeId.0,
    UIA_MenuControlTypeId.0,
    UIA_MenuItemControlTypeId.0,
    UIA_ProgressBarControlTypeId.0,
    UIA_RadioButtonControlTypeId.0,
    UIA_ScrollBarControlTypeId.0,
    UIA_SeparatorControlTypeId.0,
    UIA_SliderControlTypeId.0,
    UIA_SpinnerControlTypeId.0,
    UIA_SplitButtonControlTypeId.0,
    UIA_TabItemControlTypeId.0,
    UIA_ThumbControlTypeId.0,
    UIA_TitleBarControlTypeId.0,
    UIA_ToolTipControlTypeId.0,
    UIA_TreeItemControlTypeId.0,
];

/// Value-pattern detections: no positions, so the whole element is covered.
fn whole_element(detections: &[Detection], visible: Rect) -> Vec<Placed> {
    let mut by_category: Vec<(Category, f32)> = Vec::new();
    for d in detections {
        match by_category.iter_mut().find(|(c, _)| *c == d.category) {
            Some((_, conf)) => *conf = conf.max(d.confidence),
            None => by_category.push((d.category, d.confidence)),
        }
    }
    by_category
        .into_iter()
        .map(|(category, confidence)| Placed {
            found: Found {
                category,
                confidence,
                rects: vec![visible.inflate(2)],
            },
            range: None,
        })
        .collect()
}

fn cached_bool(e: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> bool {
    unsafe { e.GetCachedPropertyValue(property) }
        .ok()
        .and_then(|v| bool::try_from(&v).ok())
        .unwrap_or(false)
}

fn variant_string(v: &VARIANT, max_units: usize) -> String {
    unsafe {
        if v.vt() != VT_BSTR {
            return String::new();
        }
        let b: &BSTR = &v.Anonymous.Anonymous.Anonymous.bstrVal;
        let units: &[u16] = b;
        String::from_utf16_lossy(&units[..units.len().min(max_units)])
    }
}

#[cfg(test)]
mod live_tests;
