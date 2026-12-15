//! Fakes for capture, sensing, the platform and the policy, plus a harness
//! that builds an engine on top of them in a temp folder. Nothing here
//! touches the real `%APPDATA%\Veil`, `%LOCALAPPDATA%\Veil` or Discord.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::Mutex;
use veil_capture::{CaptureTarget, PickKind, PipelineEvent, PipelineOptions, PipelineStats};
use veil_core::Rect;
use veil_core::config::Config;
use veil_core::frame::AnalysisFrame;
use veil_core::policy::PolicyInput;
use veil_core::scene::{
    AppIdentity, CandidateSource, FrameId, ManualHide, Region, RegionSnapshot, WindowId,
    WindowInfo, WindowKind,
};
use veil_protocol::{
    Call, Check, ClientKind, Event, Hello, MonitorSource, PROTOCOL_VERSION, WindowSource,
};
use veil_sense::SenseUpdate;

use crate::clock::ManualClock;
use crate::components::{ComponentFactory, FramePipeline, PolicyEngine, Sensor};
use crate::engine::{ApiResult, ClientCtx, Deps, Engine, EngineOptions, RunMode};
use crate::events::Outbound;
use crate::health::{IntegrationProbe, check};
use crate::paths::EnginePaths;
use crate::platform::Platform;

/// Obviously fake token used by every test engine.
pub const TOKEN: &str = "test-token-not-a-secret-0000";
pub const OUTPUT_HWND: u64 = 9_000;
pub const DISCORD_HWND: u64 = 42;
pub const APP_WINDOW: u64 = 500;

/// A temp folder removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let p = std::env::temp_dir()
            .join("veil-engine-tests")
            .join(crate::random_hex(8));
        std::fs::create_dir_all(&p).expect("temp dir");
        Self(p)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn window_info(id: WindowId, rect: Rect) -> WindowInfo {
    WindowInfo {
        id,
        pid: 1000 + id as u32,
        rect,
        z: 0,
        app: AppIdentity {
            exe: "example.exe".into(),
            title: String::new(),
            class: "ExampleClass".into(),
        },
        kind: WindowKind::Normal,
        url: None,
        private_browsing: Default::default(),
        foreground: false,
        verified: true,
        first_seen_ms: 0,
    }
}

/// Every candidate becomes a region; manual hides are resolved like the
/// real policy would. No pending areas.
pub struct PassthroughPolicy;

impl PolicyEngine for PassthroughPolicy {
    fn set_config(&mut self, _config: Config) {}

    fn evaluate(&self, input: &PolicyInput<'_>) -> RegionSnapshot {
        let mut regions: Vec<Region> = input
            .candidates
            .iter()
            .map(|c| Region {
                rect: c.rect,
                category: c.category,
                source: c.source,
                window: c.window,
            })
            .collect();
        for m in input.manual {
            let (rect, window) = match m {
                ManualHide::Rect { rect } => (Some(*rect), None),
                ManualHide::Window { window } => (
                    input
                        .windows
                        .iter()
                        .find(|w| w.id == *window)
                        .map(|w| w.rect),
                    Some(*window),
                ),
                ManualHide::Element { window, offset } => (
                    input
                        .windows
                        .iter()
                        .find(|w| w.id == *window)
                        .map(|w| offset.offset(w.rect.x, w.rect.y)),
                    Some(*window),
                ),
            };
            if let Some(rect) = rect {
                regions.push(Region {
                    rect,
                    category: veil_core::Category::Manual,
                    source: CandidateSource::Manual,
                    window,
                });
            }
        }
        RegionSnapshot {
            frame: input.frame,
            regions,
            pending_areas: Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct PipeState {
    pub shareable: Option<bool>,
    pub capturing: Option<CaptureTarget>,
    pub starts: usize,
    pub stops: usize,
    pub submitted: Vec<RegionSnapshot>,
    pub verified: Vec<(FrameId, Vec<Rect>)>,
    pub vouched: Vec<(u64, Vec<Rect>)>,
    pub options: Option<PipelineOptions>,
    pub panic: bool,
    pub paused: bool,
    pub preview: bool,
    pub highlights: bool,
    pub picks: Vec<PickKind>,
    /// Every set of paced areas handed over, in order.
    pub paced: Vec<Vec<veil_core::games::PacedArea>>,
    /// Latest Veil window stack and every heads-up note shown.
    pub veil_windows: Vec<veil_core::scene::ScreenLayer>,
    pub notes: Vec<veil_capture::HeadsUp>,
    /// Every area asked to be read again, in order.
    pub read_again: Vec<Rect>,
    /// Call order of submit/verify/reveals, for ordering checks.
    pub log: Vec<&'static str>,
    /// Every reveal list handed over, in order.
    pub reveals: Vec<Vec<veil_capture::RevealWatch>>,
    /// The protection-off deadline capture has (`set_uncovered_until`).
    pub uncovered_until: Option<u64>,
    /// How often everything was asked to be read again (`recheck_all`).
    pub rechecks: usize,
}

pub struct FakePipeline {
    pub state: Mutex<PipeState>,
    pub events: Sender<PipelineEvent>,
    pub analysis: Sender<AnalysisFrame>,
    pub frame: AtomicU64,
    pub heartbeat: AtomicU64,
    pub scope: Mutex<Option<Rect>>,
    pub fail_start: Mutex<Option<String>>,
    pub crashed: AtomicBool,
    pub stats: Mutex<PipelineStats>,
    pub hwnd: u64,
    pub motion: Mutex<veil_capture::motion::MotionLog>,
    /// The viewer preview's picture on the desktop and the source it shows
    /// (for picks made on the preview).
    pub preview: Mutex<Option<(Rect, Rect)>>,
    /// What `changed_reveals` answers (`None`: capture doesn't answer).
    pub changed_reveals: Mutex<Option<Vec<u64>>>,
    /// `preview_hit` gets no answer (capture busy).
    pub preview_silent: Mutex<bool>,
}

impl FakePipeline {
    pub fn last_snapshot(&self) -> Option<RegionSnapshot> {
        self.state.lock().submitted.last().cloned()
    }
}

impl FramePipeline for FakePipeline {
    fn output_hwnd(&self) -> u64 {
        self.hwnd
    }
    fn output_source_id(&self) -> String {
        format!("window:{}:0", self.hwnd)
    }
    fn own_windows(&self) -> Vec<u64> {
        vec![self.hwnd, self.hwnd + 1]
    }
    fn set_output_shareable(&self, shareable: bool) {
        self.state.lock().shareable = Some(shareable);
    }
    fn start_capture(&self, target: CaptureTarget) -> Result<(), String> {
        if let Some(e) = self.fail_start.lock().clone() {
            return Err(e);
        }
        let mut s = self.state.lock();
        s.capturing = Some(target);
        s.starts += 1;
        Ok(())
    }
    fn stop_capture(&self) {
        let mut s = self.state.lock();
        s.capturing = None;
        s.stops += 1;
    }
    fn scope(&self) -> Option<Rect> {
        *self.scope.lock()
    }
    fn latest_frame_id(&self) -> FrameId {
        self.frame.load(Ordering::SeqCst)
    }
    fn motion_span(&self, from: FrameId, to: FrameId) -> veil_capture::motion::MotionSpan {
        self.motion.lock().span(from, to)
    }
    fn submit_regions(&self, snapshot: RegionSnapshot) {
        let mut s = self.state.lock();
        s.submitted.push(snapshot);
        s.log.push("submit");
    }
    fn set_uncovered_until(&self, until_ms: Option<u64>) {
        let mut s = self.state.lock();
        s.uncovered_until = until_ms;
        s.log.push("uncovered_until");
    }
    fn set_reveals(&self, reveals: Vec<veil_capture::RevealWatch>) {
        let mut s = self.state.lock();
        s.reveals.push(reveals);
        s.log.push("reveals");
    }
    fn changed_reveals(&self) -> Option<Vec<u64>> {
        self.changed_reveals.lock().clone()
    }
    fn mark_verified(&self, frame: FrameId, rects: &[Rect]) {
        let mut s = self.state.lock();
        s.verified.push((frame, rects.to_vec()));
        s.log.push("verify");
    }
    fn vouch(&self, at_ms: u64, rects: &[Rect]) {
        let mut s = self.state.lock();
        s.vouched.push((at_ms, rects.to_vec()));
        s.log.push("vouch");
    }
    fn set_options(&self, options: PipelineOptions) {
        self.state.lock().options = Some(options);
    }
    fn set_panic(&self, on: bool) {
        self.state.lock().panic = on;
    }
    fn set_paused(&self, on: bool) {
        self.state.lock().paused = on;
    }
    fn set_preview_visible(&self, on: bool) {
        self.state.lock().preview = on;
    }
    fn set_highlights_visible(&self, on: bool) {
        self.state.lock().highlights = on;
    }
    fn preview_hit(&self, x: i32, y: i32) -> Option<veil_capture::coords::PreviewHit> {
        if *self.preview_silent.lock() {
            return None;
        }
        Some(match *self.preview.lock() {
            Some((client, source)) => {
                veil_capture::coords::preview_hit(client, client, Some(source), x, y)
            }
            None => veil_capture::coords::PreviewHit::Outside,
        })
    }
    fn begin_pick(&self, kind: PickKind) {
        self.state.lock().picks.push(kind);
    }
    fn set_paced_areas(&self, areas: Vec<veil_core::games::PacedArea>) {
        self.state.lock().paced.push(areas);
    }
    fn set_veil_windows(&self, layers: Vec<veil_core::scene::ScreenLayer>) {
        self.state.lock().veil_windows = layers;
    }
    fn show_heads_up(&self, note: veil_capture::HeadsUp) {
        self.state.lock().notes.push(note);
    }
    fn read_again(&self, areas: Vec<Rect>) {
        self.state.lock().read_again.extend(areas);
    }
    fn recheck_all(&self) {
        self.state.lock().rechecks += 1;
    }
    fn stats(&self) -> PipelineStats {
        *self.stats.lock()
    }
    fn heartbeat_ms(&self) -> u64 {
        self.heartbeat.load(Ordering::SeqCst)
    }
    fn crashed(&self) -> bool {
        self.crashed.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
pub struct SenseState {
    pub config: Option<Config>,
    /// The vault matcher last handed over (outer `None`: never called).
    pub vault: Option<Option<Arc<veil_core::detect::VaultMatcher>>>,
    pub scope: Option<(Option<Rect>, Option<WindowId>)>,
    pub own: Vec<WindowId>,
    pub extension: Vec<WindowId>,
    /// `last_window_change_ms` (0 unless a test sets it).
    pub last_window_change_ms: u64,
    pub frames: Vec<FrameId>,
    pub stopped: bool,
    pub last_exclude: Vec<u32>,
}

pub struct FakeSense {
    pub state: Mutex<SenseState>,
    pub updates: Sender<SenseUpdate>,
    pub heartbeat: AtomicU64,
    pub window_at: Mutex<Option<WindowInfo>>,
    pub element_at: Mutex<Option<Rect>>,
    pub foreground: Mutex<Option<WindowInfo>>,
    pub crashed: AtomicBool,
    pub ready: AtomicBool,
}

impl Sensor for FakeSense {
    fn set_config(&self, config: Config) {
        self.state.lock().config = Some(config);
    }
    fn set_vault(&self, vault: Option<Arc<veil_core::detect::VaultMatcher>>) {
        self.state.lock().vault = Some(vault);
    }
    fn set_scope(&self, scope: Option<Rect>, shared_window: Option<WindowId>) {
        self.state.lock().scope = Some((scope, shared_window));
    }
    fn set_own_windows(&self, windows: Vec<WindowId>) {
        self.state.lock().own = windows;
    }
    fn set_extension_windows(&self, windows: Vec<WindowId>) {
        self.state.lock().extension = windows;
    }
    fn last_window_change_ms(&self) -> u64 {
        self.state.lock().last_window_change_ms
    }
    fn ready_for_frame(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }
    fn submit_frame(&self, frame: AnalysisFrame) {
        self.state.lock().frames.push(frame.frame);
    }
    fn window_at(&self, _x: i32, _y: i32) -> Option<WindowInfo> {
        self.window_at.lock().clone()
    }
    fn element_rect_at(&self, _x: i32, _y: i32) -> Option<Rect> {
        *self.element_at.lock()
    }
    fn last_foreground(&self, exclude_pids: &[u32]) -> Option<WindowInfo> {
        self.state.lock().last_exclude = exclude_pids.to_vec();
        self.foreground
            .lock()
            .clone()
            .filter(|w| !exclude_pids.contains(&w.pid))
    }
    fn heartbeat_ms(&self) -> u64 {
        self.heartbeat.load(Ordering::SeqCst)
    }
    fn crashed(&self) -> bool {
        self.crashed.load(Ordering::SeqCst)
    }
    fn stop(&self) {
        self.state.lock().stopped = true;
    }
}

pub struct FakeFactory {
    pub pipeline: Mutex<Option<Arc<FakePipeline>>>,
    pub sense: Mutex<Option<Arc<FakeSense>>>,
    pub fail_pipeline: Mutex<Option<String>>,
    pub fail_sense: Mutex<Option<String>>,
    pub pipelines_created: AtomicUsize,
    pub senses_started: AtomicUsize,
    clock: Arc<ManualClock>,
}

impl FakeFactory {
    pub fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            pipeline: Mutex::new(None),
            sense: Mutex::new(None),
            fail_pipeline: Mutex::new(None),
            fail_sense: Mutex::new(None),
            pipelines_created: AtomicUsize::new(0),
            senses_started: AtomicUsize::new(0),
            clock,
        }
    }

    pub fn pipeline(&self) -> Arc<FakePipeline> {
        self.pipeline
            .lock()
            .clone()
            .expect("no pipeline created yet")
    }

    pub fn sense(&self) -> Arc<FakeSense> {
        self.sense.lock().clone().expect("no sense started yet")
    }
}

impl ComponentFactory for FakeFactory {
    fn create_pipeline(
        &self,
        options: PipelineOptions,
        events: Sender<PipelineEvent>,
        analysis: Sender<AnalysisFrame>,
    ) -> Result<Arc<dyn FramePipeline>, String> {
        if let Some(e) = self.fail_pipeline.lock().clone() {
            return Err(e);
        }
        let n = self.pipelines_created.fetch_add(1, Ordering::SeqCst) as u64;
        let p = Arc::new(FakePipeline {
            state: Mutex::new(PipeState {
                options: Some(options),
                ..Default::default()
            }),
            events,
            analysis,
            frame: AtomicU64::new(0),
            motion: Mutex::new(Default::default()),
            heartbeat: AtomicU64::new(crate::clock::Clock::now_ms(&*self.clock)),
            scope: Mutex::new(None),
            fail_start: Mutex::new(None),
            crashed: AtomicBool::new(false),
            stats: Mutex::new(PipelineStats::default()),
            hwnd: OUTPUT_HWND + n * 10,
            preview: Mutex::new(None),
            changed_reveals: Mutex::new(Some(Vec::new())),
            preview_silent: Mutex::new(false),
        });
        *self.pipeline.lock() = Some(p.clone());
        Ok(p)
    }

    fn start_sense(
        &self,
        config: Config,
        updates: Sender<SenseUpdate>,
    ) -> Result<Arc<dyn Sensor>, String> {
        if let Some(e) = self.fail_sense.lock().clone() {
            return Err(e);
        }
        self.senses_started.fetch_add(1, Ordering::SeqCst);
        let s = Arc::new(FakeSense {
            state: Mutex::new(SenseState {
                config: Some(config),
                ..Default::default()
            }),
            updates,
            heartbeat: AtomicU64::new(crate::clock::Clock::now_ms(&*self.clock)),
            window_at: Mutex::new(None),
            element_at: Mutex::new(None),
            foreground: Mutex::new(None),
            crashed: AtomicBool::new(false),
            ready: AtomicBool::new(true),
        });
        *self.sense.lock() = Some(s.clone());
        Ok(s)
    }
}

pub struct FakePlatform {
    pub monitors: Mutex<Vec<MonitorSource>>,
    pub windows: Mutex<Vec<WindowSource>>,
    pub origins: Mutex<HashMap<u64, (i32, i32)>>,
    pub rects: Mutex<HashMap<u64, Rect>>,
    /// Windows' app mode (`None`: can't be read).
    pub scheme: Mutex<Option<veil_core::config::ColorScheme>>,
    /// The process that owns each window (`window_pid`).
    pub pids: Mutex<HashMap<u64, u32>>,
    /// Every window minimized, in order (`minimize_window`).
    pub minimized: Mutex<Vec<u64>>,
    /// What `process_samples` reads (the processes the performance meter
    /// sees), whatever the roots.
    pub procs: Mutex<Vec<crate::perf::ProcSample>>,
    /// The roots `process_samples` was last asked for.
    pub proc_roots: Mutex<Vec<(veil_protocol::ProcessKind, u32)>>,
    /// Browser page areas by browser process (`browser_pages`).
    pub browser_pages: Mutex<HashMap<u32, Vec<crate::platform::BrowserPageArea>>>,
    /// Monitor DPI per window (`window_dpi`); 96 when not set.
    pub dpis: Mutex<HashMap<u64, u32>>,
    /// `windows_above` per window: (bounds, pid); nothing above when not set,
    /// `None` for windows listed in `above_unknown`.
    pub above: Mutex<HashMap<u64, Vec<(Rect, u32)>>>,
    pub above_unknown: Mutex<Vec<u64>>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        let monitors = vec![
            MonitorSource {
                source_id: "screen:0:0".into(),
                name: "Display 1".into(),
                rect: Rect::new(0, 0, 1920, 1080),
                primary: true,
            },
            MonitorSource {
                source_id: "screen:1:0".into(),
                name: "Display 2".into(),
                rect: Rect::new(1920, 0, 2560, 1440),
                primary: false,
            },
        ];
        let windows = vec![WindowSource {
            source_id: format!("window:{APP_WINDOW}:0"),
            title: "Example".into(),
            exe: "example.exe".into(),
            rect: Rect::new(100, 100, 800, 600),
        }];
        let mut rects = HashMap::new();
        rects.insert(APP_WINDOW, Rect::new(100, 100, 800, 600));
        rects.insert(DISCORD_HWND, Rect::new(2000, 100, 1200, 800));
        let mut origins = HashMap::new();
        origins.insert(DISCORD_HWND, (2008, 131));
        Self {
            monitors: Mutex::new(monitors),
            windows: Mutex::new(windows),
            origins: Mutex::new(origins),
            rects: Mutex::new(rects),
            scheme: Mutex::new(None),
            pids: Mutex::new(HashMap::new()),
            minimized: Mutex::new(Vec::new()),
            procs: Mutex::new(Vec::new()),
            proc_roots: Mutex::new(Vec::new()),
            browser_pages: Mutex::new(HashMap::new()),
            dpis: Mutex::new(HashMap::new()),
            above: Mutex::new(HashMap::new()),
            above_unknown: Mutex::new(Vec::new()),
        }
    }
}

impl Platform for FakePlatform {
    fn monitors(&self) -> Vec<MonitorSource> {
        self.monitors.lock().clone()
    }
    fn windows(&self, exclude: &[u64]) -> Vec<WindowSource> {
        self.windows
            .lock()
            .iter()
            .filter(|w| {
                crate::platform::window_handle(&w.source_id).is_none_or(|h| !exclude.contains(&h))
            })
            .cloned()
            .collect()
    }
    fn client_origin(&self, hwnd: u64) -> Option<(i32, i32)> {
        self.origins.lock().get(&hwnd).copied()
    }
    fn window_rect(&self, hwnd: u64) -> Option<Rect> {
        self.rects.lock().get(&hwnd).copied()
    }
    fn monitor_of_window(&self, hwnd: u64) -> Option<Rect> {
        let r = self.window_rect(hwnd)?;
        self.monitors
            .lock()
            .iter()
            .find(|m| m.rect.contains_point(r.x, r.y))
            .map(|m| m.rect)
    }
    fn virtual_desktop(&self) -> Rect {
        Rect::new(0, 0, 4480, 1440)
    }
    fn windows_scheme(&self) -> Option<veil_core::config::ColorScheme> {
        *self.scheme.lock()
    }
    fn window_pid(&self, hwnd: u64) -> Option<u32> {
        self.pids.lock().get(&hwnd).copied()
    }
    fn browser_pages(&self, pid: u32) -> Vec<crate::platform::BrowserPageArea> {
        self.browser_pages
            .lock()
            .get(&pid)
            .cloned()
            .unwrap_or_default()
    }
    fn client_rect(&self, hwnd: u64) -> Option<Rect> {
        self.browser_pages
            .lock()
            .values()
            .flatten()
            .find(|p| p.widget == hwnd)
            .map(|p| p.rect)
    }
    fn window_dpi(&self, hwnd: u64) -> Option<u32> {
        Some(self.dpis.lock().get(&hwnd).copied().unwrap_or(96))
    }
    fn windows_above(&self, hwnd: u64) -> Option<Vec<(Rect, u32)>> {
        if self.above_unknown.lock().contains(&hwnd) {
            return None;
        }
        Some(self.above.lock().get(&hwnd).cloned().unwrap_or_default())
    }
    fn minimize_window(&self, hwnd: u64) -> bool {
        if !self.pids.lock().contains_key(&hwnd) {
            return false;
        }
        self.minimized.lock().push(hwnd);
        true
    }

    fn process_samples(
        &self,
        roots: &[(veil_protocol::ProcessKind, u32)],
    ) -> Vec<crate::perf::ProcSample> {
        *self.proc_roots.lock() = roots.to_vec();
        self.procs.lock().clone()
    }
}

pub struct FakeIntegrations;

impl IntegrationProbe for FakeIntegrations {
    fn checks(&self) -> Vec<Check> {
        vec![check(
            "integration.discord.stable",
            true,
            false,
            "Veil is set up in Discord",
        )]
    }
}

pub fn hello(client: ClientKind, token: &str) -> Hello {
    Hello {
        token: token.into(),
        client,
        client_version: "0.0.0-test".into(),
        protocol_version: PROTOCOL_VERSION,
    }
}

/// An engine on fakes, in a temp folder, with one authenticated test client.
pub struct Harness {
    pub engine: Arc<Engine>,
    pub factory: Arc<FakeFactory>,
    pub platform: Arc<FakePlatform>,
    pub clock: Arc<ManualClock>,
    pub dir: TempDir,
    pub ctx: ClientCtx,
    pub events: Receiver<Outbound>,
}

impl Harness {
    pub fn new() -> Self {
        Self::build(RunMode::Normal, |_| {})
    }

    pub fn with_mode(mode: RunMode) -> Self {
        Self::build(mode, |_| {})
    }

    /// `setup` runs on the temp folder before the engine starts (e.g. to
    /// write a config.json).
    pub fn build(mode: RunMode, setup: impl FnOnce(&Path)) -> Self {
        Self::build_with(mode, setup, |_| {})
    }

    /// A normal engine with some options changed.
    pub fn with_options(options: impl FnOnce(&mut EngineOptions)) -> Self {
        Self::build_with(RunMode::Normal, |_| {}, options)
    }

    fn build_with(
        mode: RunMode,
        setup: impl FnOnce(&Path),
        options: impl FnOnce(&mut EngineOptions),
    ) -> Self {
        let dir = TempDir::new();
        setup(dir.path());
        let paths = EnginePaths::under(dir.path());
        let clock = Arc::new(ManualClock::new(10_000));
        let factory = Arc::new(FakeFactory::new(clock.clone()));
        let platform = Arc::new(FakePlatform::default());
        let mut opts =
            EngineOptions::new(mode, paths, TOKEN.into(), crate::ipc::random_pipe_name());
        opts.config_poll_ms = 0;
        options(&mut opts);
        let engine = Engine::new(
            opts,
            Deps {
                factory: factory.clone(),
                platform: platform.clone(),
                clock: clock.clone(),
                integrations: Arc::new(FakeIntegrations),
                policy: Box::new(PassthroughPolicy),
            },
        );
        if mode == RunMode::Normal {
            engine.activate();
        }
        let mut ctx = engine.connect(Some(777));
        engine
            .authenticate(&mut ctx, &hello(ClientKind::Test, TOKEN))
            .expect("auth");
        let (tx, rx) = unbounded();
        engine.subscribe(ctx.conn, tx);
        Self {
            engine,
            factory,
            platform,
            clock,
            dir,
            ctx,
            events: rx,
        }
    }

    pub fn call(&self, call: Call) -> ApiResult {
        self.engine.handle(&self.ctx, call)
    }

    pub fn call_as(&self, ctx: &ClientCtx, call: Call) -> ApiResult {
        self.engine.handle(ctx, call)
    }

    /// Drain events received so far.
    pub fn events(&self) -> Vec<Event> {
        self.events
            .try_iter()
            .filter_map(|o| match o {
                Outbound::Line(l) => serde_json::from_str(&l).ok(),
                Outbound::Close => None,
            })
            .collect()
    }

    pub fn advance(&self, ms: u64) {
        self.clock.advance(ms);
    }

    pub fn clock_now(&self) -> u64 {
        crate::clock::Clock::now_ms(&*self.clock)
    }

    /// Keep both fake heartbeats fresh at the current time.
    pub fn beat(&self) {
        let now = crate::clock::Clock::now_ms(&*self.clock);
        if let Some(p) = self.factory.pipeline.lock().as_ref() {
            p.heartbeat.store(now, Ordering::SeqCst);
        }
        if let Some(s) = self.factory.sense.lock().as_ref() {
            s.heartbeat.store(now, Ordering::SeqCst);
        }
    }
}
