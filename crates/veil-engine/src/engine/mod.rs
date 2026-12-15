//! The engine: one [`Engine`] per process, shared by the IPC connections, the
//! orchestrator thread, the watchdog thread and the hotkey/message thread.
//!
//! All mutable state lives in one `Mutex<Inner>`, except the secrets vault
//! (`vault`, whose calls do file and DPAPI work). Component calls made while
//! holding `inner` never block for long: real components are actors (see
//! `components`), so calls are channel sends and queries have short timeouts.
//! Lock order: `vault` → `rx` → `inner` → `hotkeys`; `lock_turn` → `inner` →
//! `pin_lock`; the event hub, `vault_view` and `pin_lock` are leaves.
//!
//! - [`calls`]: every IPC method.
//! - [`lock_calls`]: the PIN lock and settings files.
//! - [`flow`]: sensing/capture input, policy evaluation, watchdog, status.
//! - [`safe_start`]: the safe-start check before going live.
//! - [`power`]: turning Veil off (`engine.shutdown`).

mod browser;
mod calls;
mod flow;
mod lock_calls;
mod power;
mod reports;
mod safe_start;

pub use power::{EXIT_DELAY_MS, ExitHook, is_turned_off};

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::Mutex;
use veil_capture::{PipelineEvent, PipelineOptions, PipelineStats};
use veil_core::config::{
    self, ColorScheme, Config, NotSureMode, OverlayShow, PanicMode, Strictness,
};
use veil_core::frame::{AnalysisFrame, AnalysisKind};
use veil_core::games::{self, PacedArea};
use veil_core::policy::{Spotlight, SpotlightTarget};
use veil_core::scene::{FrameId, WindowId, WindowKind};
use veil_protocol::{
    Check, ClientKind, DiscordChannel, DiscordGate, EngineInfo, ErrorCode, Event, HealthReport,
    Hello, HelloResult, HotkeyAction, Notice, NoticeLevel, PROTOCOL_VERSION, SelfTestReport,
    SpotlightKind, Status, StreamKind,
};
use veil_sense::{SenseCheck, SenseUpdate};

use crate::clock::Clock;
use crate::components::{ComponentFactory, FramePipeline, PolicyEngine, Sensor};
use crate::config_store::ConfigStore;
use crate::events::{Hub, Outbound};
use crate::heads_up::HeadsUpGate;
use crate::health::{self, IntegrationProbe, check};
use crate::hotkeys::{self, HotkeyControl};
use crate::lock::PinLock;
use crate::not_sure::NotSurePrompts;
use crate::paths::EnginePaths;
use crate::perf::PerfSampler;
use crate::platform::Platform;
use crate::report::{ReportBuilder, ReportStore};
use crate::scene::{HiddenStats, Scene};
use crate::session::{Phase, Session};
use crate::watchdog::Watchdog;

pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Features this engine implements (sent in the `hello` result).
pub const CAPABILITIES: &[&str] = &[
    "config",
    "status",
    "health",
    "sources",
    "sessions",
    "standalone",
    "practice",
    "panic",
    "pause",
    "pick_hide",
    "hide_front_app",
    "manual_hides",
    "preview",
    "highlights",
    "discord_regions",
    "discord_gate",
    "paste_check",
    "protection_off",
    "spotlight",
    "reveal",
    "pause_image",
    "not_sure",
    "safe_start",
    "vault",
    "hotkeys",
    "update_repair",
    "reports",
    "lifetime",
    "perf",
    "pin_lock",
    "settings_file",
    "shutdown",
];

/// An IPC error: code + plain-English message (never screen content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, m)
    }

    pub fn not_ready(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotReady, m)
    }

    pub fn no_session(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::NoSession, m)
    }

    pub fn internal(m: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, m)
    }

    /// A guarded call from a connection that isn't unlocked.
    pub fn locked() -> Self {
        Self::new(ErrorCode::Locked, LOCKED_MESSAGE)
    }
}

/// Why a guarded call was refused.
pub const LOCKED_MESSAGE: &str = "Veil is locked. Enter your PIN to change this.";

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<crate::session::Rejected> for ApiError {
    fn from(r: crate::session::Rejected) -> Self {
        Self::new(r.code, r.message)
    }
}

pub type ApiResult = Result<serde_json::Value, ApiError>;

/// How the process was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Started by the app or the Discord mod: sensing and hotkeys start now.
    Normal,
    /// Started at login: idle (plus the repair watcher) until the app or the
    /// Discord mod connects.
    Background,
}

#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub mode: RunMode,
    pub paths: EnginePaths,
    pub token: String,
    pub pipe_name: String,
    /// Minimum time between policy evaluations (~display rate).
    pub eval_interval_ms: u64,
    /// Periodic status events while live or practising.
    pub status_interval_ms: u64,
    /// How often the settings file is checked for outside edits.
    pub config_poll_ms: u64,
    /// The longest a safe-start check waits for screen checks while idle.
    pub safe_start_budget_ms: u64,
    /// How long it waits at least, so app text has a moment to come in.
    pub safe_start_settle_ms: u64,
}

impl EngineOptions {
    pub fn new(mode: RunMode, paths: EnginePaths, token: String, pipe_name: String) -> Self {
        Self {
            mode,
            paths,
            token,
            pipe_name,
            eval_interval_ms: 16,
            status_interval_ms: 250,
            config_poll_ms: 1000,
            safe_start_budget_ms: 1500,
            safe_start_settle_ms: 400,
        }
    }
}

/// Everything the engine talks to, injectable for tests.
pub struct Deps {
    pub factory: Arc<dyn ComponentFactory>,
    pub platform: Arc<dyn Platform>,
    pub clock: Arc<dyn Clock>,
    pub integrations: Arc<dyn IntegrationProbe>,
    pub policy: Box<dyn PolicyEngine>,
}

/// Per-connection identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientCtx {
    pub conn: u64,
    pub pid: Option<u32>,
    pub kind: Option<ClientKind>,
}

#[derive(Debug, Clone)]
struct DiscordClient {
    hwnd: u64,
    pid: u32,
    channel: DiscordChannel,
    self_test: SelfTestReport,
    last_seq: Option<u64>,
    /// What the DM / private channel gate last said (None: unknown).
    gate: Option<DiscordGate>,
    /// `discord.hideShown` asked this client to hide what it shows: its
    /// window stays covered until it reports nothing shown.
    hide_requested: bool,
    /// Discord's theme as the mod last reported it (None: unknown).
    theme: Option<ColorScheme>,
}

/// What the pick the user is making is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PickPurpose {
    /// Click to hide, drag a box (`control.pickHide`).
    #[default]
    Hide,
    /// Pick what to spotlight (`control.spotlight` with `pick`).
    Spotlight,
    /// Click to reveal (`control.reveal`).
    Reveal,
}

/// How long a spotlit window counts as moving after its last move: only
/// what stays inside it shows meanwhile (see `Spotlight::settling_from`).
const SPOTLIGHT_SETTLE_MS: u64 = 300;

/// Analysis frames remembered for stream reports (when each was captured).
const ANALYSIS_LOG: usize = 64;

/// The longest everything that changed stays covered after protection
/// comes back on, waiting for sensing to read every window again. After
/// this the strictness's own pending areas apply (they still cover what
/// isn't verified).
const RESUME_MAX_MS: u64 = 10_000;

/// How long capture stays up with nothing to do before it is let go (see
/// `Engine::release_unused_capture`).
const UNUSED_CAPTURE_MS: u64 = 5_000;

/// An analysis frame handed to sensing: when it was captured and why it was
/// read (for the report's near misses).
#[derive(Debug, Clone, Copy)]
struct AnalysisNote {
    frame: FrameId,
    captured_ms: u64,
    kind: AnalysisKind,
}

struct Senders {
    sense: Sender<SenseUpdate>,
    events: Sender<PipelineEvent>,
    analysis: Sender<AnalysisFrame>,
}

/// Receiving ends of the component channels (taken by the orchestrator thread).
pub struct Receivers {
    sense: Receiver<SenseUpdate>,
    events: Receiver<PipelineEvent>,
    analysis: Receiver<AnalysisFrame>,
}

struct Inner {
    store: ConfigStore,
    session: Session,
    pipeline: Option<Arc<dyn FramePipeline>>,
    pipeline_error: Option<String>,
    sense: Option<Arc<dyn Sensor>>,
    sense_error: Option<String>,
    sense_checks: Vec<SenseCheck>,
    sense_retry_at: u64,
    policy: Box<dyn PolicyEngine>,
    scene: Scene,
    stats: HiddenStats,
    /// Which newly hidden things get a heads-up note, and when.
    heads_up: HeadsUpGate,
    /// What Veil isn't sure about, and which of it to ask about when.
    not_sure: NotSurePrompts,
    /// Sensing's latest stack of Veil's windows (handed to a new pipeline).
    veil_windows: Vec<veil_core::scene::ScreenLayer>,
    pipeline_stats: PipelineStats,
    last_perf_ms: u64,
    watchdog: Watchdog,
    /// Fail-safe reported by the pipeline's own watchdog.
    pipeline_failsafe: bool,
    /// A component or engine thread panicked during this session.
    crash_failsafe: bool,
    /// The user's preview/highlights choice for this session.
    preview: bool,
    highlights: bool,
    /// The `viewer` settings `highlights` was last derived from
    /// (`viewer.highlights`, `viewer.overlay.show`): a change re-derives it.
    highlights_setting: (bool, OverlayShow),
    /// The focused window, while sensing says it's a game.
    game: Option<WindowId>,
    /// The paced areas last handed to the pipeline (game mode, skip videos
    /// and gameplay).
    paced: Vec<PacedArea>,
    discord: BTreeMap<u64, DiscordClient>,
    /// Browser extension connections (see browser.rs).
    browser: BTreeMap<u64, browser::BrowserConn>,
    browser_state: browser::BrowserState,
    /// The Discord connection whose Go Live the running session protects.
    stream_client: Option<u64>,
    /// Windows' app mode, last read (`style.matchTheme` with "system").
    windows_scheme: Option<ColorScheme>,
    last_scheme_poll_ms: u64,
    clients: BTreeMap<u64, ClientCtx>,
    hotkey_problems: Vec<Check>,
    hotkey_results: Vec<Check>,
    integration_checks: Vec<Check>,
    last_eval_ms: u64,
    last_status: Option<Status>,
    last_status_ms: u64,
    last_health: Option<HealthReport>,
    last_health_ms: u64,
    last_config_poll_ms: u64,
    /// Picks started and not answered yet, oldest first: what each is for,
    /// fixed when it starts, and whether a newer one replaced it (its
    /// cancellation is not news). Capture answers every pick it's asked
    /// for, in order (see `on_pick`).
    picks: VecDeque<(PickPurpose, bool)>,
    /// What covers the stream now (the last snapshot's regions), for click
    /// to reveal.
    last_regions: Vec<veil_core::scene::Region>,
    /// The reveal list capture got last (see `Scene::reveal_watches`).
    last_reveals: Vec<veil_capture::RevealWatch>,
    /// Capture holds a protection-off deadline (`set_uncovered_until`).
    uncovered_sent: bool,
    /// The user's pause picture (stored next to config.json). Kept while
    /// switched off; used only while `stream.pauseImage` is on.
    pause_image: Option<veil_capture::pause_image::PauseImage>,
    /// How many window lists sensing has sent (a safe-start check waits
    /// for a fresh one).
    windows_seq: u64,
    /// A safe-start check gave idle sensing a scope to look with; it goes
    /// back to none when the check ends (unless a session took over).
    safe_start_look: bool,
    /// The windows the last safe-start check offered to minimize.
    safe_start: Option<crate::safe_start::SafeStartRun>,
    /// The running protected stream's report (not while practising).
    report: Option<ReportBuilder>,
    /// A finished report waiting to be saved (outside the state lock).
    finished_report: Option<veil_protocol::StreamReport>,
    /// Recent analysis frames handed to sensing, newest last.
    analysis_log: VecDeque<AnalysisNote>,
    /// Set while evaluating an OCR result: the frame it read.
    ocr_read: Option<AnalysisNote>,
    /// What the last snapshot covered as "checking".
    last_pending: Vec<veil_core::Rect>,
    /// `PipelineStats::dropped_frames` when the stream or practice started.
    dropped_base: u64,
    /// When protection came back on after being off: sensing was idle
    /// meanwhile, so until it has a fresh window list and has read every
    /// window again the whole scope counts as unchecked.
    resume_since: Option<u64>,
    /// Since when capture has had nothing to do (idle, no Discord mod).
    capture_unused_since: Option<u64>,
    activated: bool,
}

pub struct Engine {
    opts: EngineOptions,
    factory: Arc<dyn ComponentFactory>,
    platform: Arc<dyn Platform>,
    clock: Arc<dyn Clock>,
    integrations: Arc<dyn IntegrationProbe>,
    hub: Hub,
    inner: Mutex<Inner>,
    tx: Senders,
    rx: Mutex<Option<Receivers>>,
    hotkeys: Mutex<Option<Arc<dyn HotkeyControl>>>,
    /// How `engine.shutdown` ends the process (a leaf lock).
    exit_hook: Mutex<Option<ExitHook>>,
    shutting_down: AtomicBool,
    next_conn: AtomicU64,
    /// One pause picture change at a time (file and memory stay in step).
    pause_io: Mutex<()>,
    /// One safe-start check at a time (they share sensing's scope).
    safe_start_io: Mutex<()>,
    /// The secrets vault: its file and values. Taken before `inner`.
    vault: Mutex<crate::vault::Vault>,
    /// What the rest of the engine needs from the vault (a leaf lock).
    vault_view: Mutex<VaultView>,
    /// Stream reports and the lifetime counter on disk.
    reports: ReportStore,
    /// One report or lifetime file change at a time.
    report_io: Mutex<()>,
    /// The performance meter (its own lock: never held with `inner`).
    perf: Mutex<PerfSampler>,
    /// The PIN lock: who is unlocked, and the stored hash. Never held while
    /// hashing.
    pin_lock: Mutex<PinLock>,
    /// One PIN check, set or removal at a time (held while hashing), so
    /// tries can't run side by side to dodge the wait after wrong PINs.
    lock_turn: Mutex<()>,
}

/// The vault's status and matcher, readable while holding `inner`.
#[derive(Clone)]
struct VaultView {
    status: veil_protocol::VaultStatus,
    matcher: Option<Arc<veil_core::detect::VaultMatcher>>,
}

impl VaultView {
    fn of(vault: &crate::vault::Vault) -> Self {
        Self {
            status: vault.status(),
            matcher: vault.matcher(),
        }
    }
}

/// Background threads started by [`Engine::start_threads`].
pub struct EngineThreads {
    handles: Vec<JoinHandle<()>>,
}

impl EngineThreads {
    /// Wait for the threads (they exit after [`Engine::shutdown`]).
    pub fn join(self) {
        for h in self.handles {
            let _ = h.join();
        }
    }
}

impl Engine {
    pub fn new(opts: EngineOptions, deps: Deps) -> Arc<Self> {
        let store = ConfigStore::open(&opts.paths.config);
        let config = store.config().clone();
        let pause_image =
            match crate::pause_picture::load(&crate::pause_picture::path_for(&opts.paths.config)) {
                Ok(image) => image,
                Err(e) => {
                    tracing::warn!(error = %e, "pause picture not loaded");
                    None
                }
            };
        let vault = crate::vault::Vault::open(opts.paths.vault.clone());
        let vault_view = VaultView::of(&vault);
        let pin_lock = PinLock::open(
            &opts.paths.lock,
            deps.clock.now_ms(),
            crate::lock::wall_ms(),
        );
        let mut policy = deps.policy;
        policy.set_config(config.clone());
        let (sense_tx, sense_rx) = unbounded();
        let (events_tx, events_rx) = unbounded();
        // Capacity 1 as veil-capture recommends: capture accumulates dirty
        // areas while this is full.
        let (analysis_tx, analysis_rx) = bounded(1);
        let inner = Inner {
            store,
            session: Session::default(),
            pipeline: None,
            pipeline_error: None,
            sense: None,
            sense_error: None,
            sense_checks: Vec::new(),
            sense_retry_at: 0,
            policy,
            scene: Scene::new(),
            stats: HiddenStats::default(),
            heads_up: HeadsUpGate::default(),
            not_sure: NotSurePrompts::default(),
            veil_windows: Vec::new(),
            pipeline_stats: PipelineStats::default(),
            last_perf_ms: 0,
            watchdog: Watchdog::default(),
            pipeline_failsafe: false,
            crash_failsafe: false,
            preview: config.viewer.preview,
            highlights: config.viewer.highlights_start_on(false),
            highlights_setting: highlights_setting(&config),
            game: None,
            paced: Vec::new(),
            discord: BTreeMap::new(),
            browser: BTreeMap::new(),
            browser_state: browser::BrowserState::default(),
            stream_client: None,
            windows_scheme: deps.platform.windows_scheme(),
            last_scheme_poll_ms: 0,
            clients: BTreeMap::new(),
            hotkey_problems: hotkeys::plan(&config.hotkeys).problems,
            hotkey_results: Vec::new(),
            integration_checks: Vec::new(),
            last_eval_ms: 0,
            last_status: None,
            last_status_ms: 0,
            last_health: None,
            last_health_ms: 0,
            last_config_poll_ms: 0,
            picks: VecDeque::new(),
            last_regions: Vec::new(),
            last_reveals: Vec::new(),
            uncovered_sent: false,
            pause_image,
            windows_seq: 0,
            safe_start_look: false,
            safe_start: None,
            report: None,
            finished_report: None,
            analysis_log: VecDeque::with_capacity(ANALYSIS_LOG),
            ocr_read: None,
            last_pending: Vec::new(),
            dropped_base: 0,
            resume_since: None,
            capture_unused_since: None,
            activated: false,
        };
        let reports = ReportStore::new(&opts.paths.reports, &opts.paths.lifetime);
        Arc::new(Self {
            opts,
            factory: deps.factory,
            platform: deps.platform,
            clock: deps.clock,
            integrations: deps.integrations,
            hub: Hub::new(),
            inner: Mutex::new(inner),
            tx: Senders {
                sense: sense_tx,
                events: events_tx,
                analysis: analysis_tx,
            },
            rx: Mutex::new(Some(Receivers {
                sense: sense_rx,
                events: events_rx,
                analysis: analysis_rx,
            })),
            hotkeys: Mutex::new(None),
            exit_hook: Mutex::new(None),
            shutting_down: AtomicBool::new(false),
            next_conn: AtomicU64::new(1),
            pause_io: Mutex::new(()),
            safe_start_io: Mutex::new(()),
            vault: Mutex::new(vault),
            vault_view: Mutex::new(vault_view),
            reports,
            report_io: Mutex::new(()),
            perf: Mutex::new(PerfSampler::default()),
            pin_lock: Mutex::new(pin_lock),
            lock_turn: Mutex::new(()),
        })
    }

    pub fn options(&self) -> &EngineOptions {
        &self.opts
    }

    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    /// What goes into engine.json.
    pub fn info(&self) -> EngineInfo {
        EngineInfo {
            pipe: self.opts.pipe_name.clone(),
            token: self.opts.token.clone(),
            pid: std::process::id(),
            engine_version: ENGINE_VERSION.into(),
            protocol_version: PROTOCOL_VERSION,
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub fn current_config(&self) -> Config {
        self.inner.lock().store.config().clone()
    }

    // -- activation ----------------------------------------------------------

    /// Start sensing and hotkeys (immediately in normal mode; on the first
    /// app/mod connection in background mode). Idempotent.
    pub fn activate(&self) {
        let mut inner = self.inner.lock();
        if inner.activated {
            return;
        }
        inner.activated = true;
        tracing::info!("engine active");
        // Failure is logged and reported in health; the watchdog retries.
        let _ = self.ensure_sense(&mut inner);
        self.apply_hotkeys(&inner);
    }

    pub fn set_hotkey_control(&self, ctl: Arc<dyn HotkeyControl>) {
        *self.hotkeys.lock() = Some(ctl);
        let inner = self.inner.lock();
        if inner.activated {
            self.apply_hotkeys(&inner);
        }
    }

    fn apply_hotkeys(&self, inner: &Inner) {
        let plan = hotkeys::plan(&inner.store.config().hotkeys);
        if let Some(ctl) = self.hotkeys.lock().as_ref() {
            ctl.apply(plan.bindings);
        }
    }

    /// Registration results from the message thread.
    pub fn on_hotkeys_registered(&self, results: Vec<Check>) {
        let failed = results.iter().filter(|c| !c.ok).count();
        if failed > 0 {
            tracing::warn!(failed, "some hotkeys couldn't be registered");
        }
        self.inner.lock().hotkey_results = results;
    }

    // -- connections ---------------------------------------------------------

    pub fn connect(&self, pid: Option<u32>) -> ClientCtx {
        ClientCtx {
            conn: self.next_conn.fetch_add(1, Ordering::SeqCst),
            pid,
            kind: None,
        }
    }

    /// Check a `hello`. On success the connection is authenticated.
    pub fn authenticate(
        &self,
        ctx: &mut ClientCtx,
        hello: &Hello,
    ) -> Result<HelloResult, ApiError> {
        if !constant_time_eq(hello.token.as_bytes(), self.opts.token.as_bytes()) {
            tracing::warn!(conn = ctx.conn, "rejected a client with a wrong token");
            return Err(ApiError::new(ErrorCode::Unauthorized, "wrong token"));
        }
        if hello.protocol_version != PROTOCOL_VERSION {
            return Err(ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "protocol version {} isn't supported (this engine speaks {PROTOCOL_VERSION})",
                    hello.protocol_version
                ),
            ));
        }
        ctx.kind = Some(hello.client);
        tracing::info!(conn = ctx.conn, client = ?hello.client, "client connected");
        self.inner.lock().clients.insert(ctx.conn, ctx.clone());
        if self.opts.mode == RunMode::Background
            && matches!(hello.client, ClientKind::App | ClientKind::DiscordMod)
        {
            self.activate();
        }
        Ok(HelloResult {
            engine_version: ENGINE_VERSION.into(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: CAPABILITIES.iter().map(|s| (*s).to_string()).collect(),
        })
    }

    /// Start sending events to an authenticated connection.
    pub fn subscribe(&self, conn: u64, tx: Sender<Outbound>) {
        let browser = self
            .inner
            .lock()
            .clients
            .get(&conn)
            .is_some_and(|c| c.kind == Some(ClientKind::Browser));
        if browser {
            self.hub.add_browser(conn, tx);
        } else {
            self.hub.add(conn, tx);
        }
    }

    pub fn disconnect(&self, conn: u64) {
        self.hub.remove(conn);
        self.pin_lock.lock().forget(conn);
        let mut inner = self.inner.lock();
        inner.clients.remove(&conn);
        self.browser_disconnected(&mut inner, conn);
        if let Some(d) = inner.discord.remove(&conn) {
            let still_attached = inner.discord.values().any(|o| o.hwnd == d.hwnd);
            if !still_attached {
                let frame = self.latest_frame(&inner);
                inner.scene.clear_dom(d.hwnd, frame);
                // Still open without its mod: nobody can say what it shows.
                match self.platform.window_rect(d.hwnd) {
                    Some(bounds) => inner.scene.set_dom_pending(d.hwnd, Some(bounds), frame),
                    None => inner.scene.clear_dom_pending(d.hwnd, frame),
                }
            }
            tracing::info!(conn, "Discord client disconnected");
        }
    }

    // -- notices -------------------------------------------------------------

    pub fn notice(&self, level: NoticeLevel, code: &str, message: impl Into<String>) {
        let message = message.into();
        tracing::info!(code, level = ?level, "notice");
        self.hub.notice(Notice {
            level,
            code: code.into(),
            message,
        });
    }

    /// Repair outcomes from the update watcher. Problems stay visible to
    /// clients that connect later.
    pub fn repair_notice(&self, notice: Notice) {
        if notice.level == NoticeLevel::Info {
            self.hub.notice(notice);
        } else {
            self.hub.sticky_notice(notice);
        }
    }

    // -- threads -------------------------------------------------------------

    /// Start the orchestrator and watchdog threads.
    pub fn start_threads(self: &Arc<Self>) -> std::io::Result<EngineThreads> {
        let rx = self
            .rx
            .lock()
            .take()
            .ok_or_else(|| std::io::Error::other("engine threads already started"))?;
        let orch = {
            let engine = self.clone();
            std::thread::Builder::new()
                .name("veil-orchestrator".into())
                .spawn(move || engine.orchestrator_loop(rx))?
        };
        let watch = {
            let engine = self.clone();
            std::thread::Builder::new()
                .name("veil-watchdog".into())
                .spawn(move || engine.watchdog_loop())?
        };
        Ok(EngineThreads {
            handles: vec![orch, watch],
        })
    }

    /// Clean shutdown: stop capturing (the output window goes back to its
    /// black standby card), destroy the windows, stop sensing. Idempotent.
    pub fn shutdown(&self) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        tracing::info!("engine shutting down");
        let (pipeline, sense) = {
            let mut inner = self.inner.lock();
            if let Some(p) = &inner.pipeline {
                p.stop_capture();
                p.set_panic(false);
                p.set_output_shareable(false);
            }
            // A stream that was running still gets its report.
            self.finish_report(&mut inner);
            inner.session.reset();
            inner.watchdog.disarm();
            (inner.pipeline.take(), inner.sense.take())
        };
        self.flush_report();
        if let Some(s) = sense {
            s.stop();
        }
        drop(pipeline);
        if let Some(ctl) = self.hotkeys.lock().as_ref() {
            ctl.apply(Vec::new());
        }
    }

    // -- shared helpers -------------------------------------------------------

    fn latest_frame(&self, inner: &Inner) -> u64 {
        inner
            .pipeline
            .as_ref()
            .map(|p| p.latest_frame_id())
            .unwrap_or(0)
    }

    fn ensure_pipeline(&self, inner: &mut Inner) -> Result<Arc<dyn FramePipeline>, ApiError> {
        if let Some(p) = &inner.pipeline {
            if !p.crashed() {
                return Ok(p.clone());
            }
            if inner.session.phase.capturing() {
                return Err(ApiError::not_ready(
                    "capture stopped working; stop protection and start it again",
                ));
            }
            tracing::warn!("replacing a crashed capture pipeline");
            inner.pipeline = None;
        }
        let options = pipeline_options(inner);
        match self.factory.create_pipeline(
            options,
            self.tx.events.clone(),
            self.tx.analysis.clone(),
        ) {
            Ok(p) => {
                tracing::info!("capture pipeline ready");
                inner.pipeline_error = None;
                if let Some(s) = &inner.sense {
                    s.set_own_windows(p.own_windows());
                    p.set_analysis_gate(s.analysis_gate());
                }
                p.set_veil_windows(inner.veil_windows.clone());
                inner.pipeline = Some(p.clone());
                Ok(p)
            }
            Err(e) => {
                if inner.pipeline_error.as_deref() == Some(e.as_str()) {
                    tracing::debug!("capture pipeline still unavailable");
                } else {
                    tracing::warn!("capture pipeline unavailable: {e}");
                }
                inner.pipeline_error = Some(e.clone());
                Err(ApiError::not_ready(format!("capture isn't available: {e}")))
            }
        }
    }

    fn ensure_sense(&self, inner: &mut Inner) -> Result<Arc<dyn Sensor>, ApiError> {
        if let Some(s) = &inner.sense {
            if !s.crashed() {
                return Ok(s.clone());
            }
            tracing::warn!("restarting crashed sensing");
            s.stop();
            inner.sense = None;
            // What it said about games no longer holds.
            if inner.game.take().is_some() {
                self.sync_pipeline(inner);
                self.sync_paced(inner);
            }
            // Its gate says nothing any more.
            if let Some(p) = &inner.pipeline {
                p.set_analysis_gate(None);
            }
        }
        match self
            .factory
            .start_sense(inner.store.config().clone(), self.tx.sense.clone())
        {
            Ok(s) => {
                tracing::info!("sensing ready");
                inner.sense_error = None;
                s.set_vault(self.vault_view.lock().matcher.clone());
                if let Some(p) = &inner.pipeline {
                    s.set_own_windows(p.own_windows());
                    p.set_analysis_gate(s.analysis_gate());
                }
                if inner.session.phase.capturing() {
                    let (scope, shared_window) = sense_scope(inner);
                    s.set_scope(scope, shared_window);
                }
                inner.sense = Some(s.clone());
                Ok(s)
            }
            Err(e) => {
                if inner.sense_error.as_deref() == Some(e.as_str()) {
                    tracing::debug!("sensing still unavailable");
                } else {
                    tracing::warn!("sensing unavailable: {e}");
                }
                inner.sense_error = Some(e.clone());
                Err(ApiError::not_ready(format!(
                    "screen sensing isn't available: {e}"
                )))
            }
        }
    }

    /// Push panic/pause/preview/highlights/options to the pipeline.
    fn sync_pipeline(&self, inner: &Inner) {
        let Some(p) = &inner.pipeline else { return };
        p.set_options(pipeline_options(inner));
        p.set_panic(effective_panic(inner));
        p.set_paused(inner.session.paused);
        p.set_preview_visible(effective_preview(inner));
        p.set_highlights_visible(effective_highlights(inner));
    }

    /// Hand the pipeline the areas whose moving pictures are read at a pace
    /// of their own, when they changed (`veil_core::games::paced_areas`).
    /// None while nothing is captured, while everything is covered until
    /// checked anyway, or while protection is off (nothing is read then).
    fn sync_paced(&self, inner: &mut Inner) {
        let areas = match (&inner.session.scope, inner.session.phase.capturing()) {
            (Some(scope), true)
                if !inner.watchdog.sense_stalled()
                    && !inner.crash_failsafe
                    && !sensing_paused(inner) =>
            {
                let mut areas = games::paced_areas(&games::PaceInput {
                    config: inner.store.config(),
                    scope: *scope,
                    shared_window: inner.session.shared_window,
                    windows: inner.scene.windows(),
                    game: inner.game,
                });
                // Pages the browser extension reads whole (see browser.rs).
                areas.extend(
                    inner
                        .browser_state
                        .paced
                        .iter()
                        .map(|a| games::PacedArea {
                            rect: a.rect.intersect(scope),
                            pace: a.pace,
                        })
                        .filter(|a| !a.rect.is_empty()),
                );
                areas
            }
            _ => Vec::new(),
        };
        if areas == inner.paced {
            return;
        }
        tracing::debug!(areas = areas.len(), "paced areas changed");
        if let Some(p) = &inner.pipeline {
            p.set_paced_areas(areas.clone());
        }
        inner.paced = areas;
    }

    /// Apply a new config everywhere (after save or an outside edit).
    fn apply_config(&self, inner: &mut Inner) {
        let config = inner.store.config().clone();
        // A changed highlights setting applies to the running session at
        // once (replacing a hotkey toggle); other edits leave the toggle be.
        let setting = highlights_setting(&config);
        if setting != inner.highlights_setting {
            inner.highlights_setting = setting;
            inner.highlights = config
                .viewer
                .highlights_start_on(inner.session.phase == Phase::Practice);
        }
        inner.policy.set_config(config.clone());
        if config.not_sure != NotSureMode::Ask {
            inner.not_sure.reset();
        }
        if let Some(s) = &inner.sense {
            s.set_config(config.clone());
        }
        inner.hotkey_problems = hotkeys::plan(&config.hotkeys).problems;
        if inner.activated {
            self.apply_hotkeys(inner);
        }
        self.sync_pipeline(inner);
        self.sync_paced(inner);
        // What was read under the old rules gets read again under the new.
        if let Some(p) = &inner.pipeline {
            p.recheck_all();
        }
        let frame = self.latest_frame(inner);
        inner.scene.touch(frame);
        self.hub.broadcast(&Event::Config(config));
    }

    /// Is protection off right now? Once its time is up it's turned back
    /// on here (whoever looks first: an evaluation or the watchdog tick).
    fn protection_off_now(&self, inner: &mut Inner, now: u64) -> bool {
        match inner.session.protection_off_until {
            Some(until) if now < until && inner.session.phase.capturing() => true,
            Some(_) => {
                inner.session.protection_off_until = None;
                tracing::info!("protection back on: time is up");
                self.protection_back_on(inner);
                false
            }
            None => false,
        }
    }

    /// Let capture go when nothing has needed it for a while: no stream or
    /// practice, and no Discord mod connected (it keeps the protected
    /// window's id ready for its next Go Live). The output, preview and
    /// overlay windows close and capture's GPU work and threads stop; the
    /// next `session.prepare`, stream or practice builds it again.
    fn release_unused_capture(&self, inner: &mut Inner, now: u64) {
        let unused = inner.pipeline.is_some()
            && inner.session.phase == Phase::Idle
            && !inner
                .clients
                .values()
                .any(|c| c.kind == Some(ClientKind::DiscordMod));
        if !unused {
            inner.capture_unused_since = None;
            return;
        }
        let since = *inner.capture_unused_since.get_or_insert(now);
        if now.saturating_sub(since) < UNUSED_CAPTURE_MS {
            return;
        }
        inner.capture_unused_since = None;
        // The component's own thread tears it down (see `components::Host`).
        inner.pipeline = None;
        inner.paced.clear();
        inner.last_reveals.clear();
        tracing::info!("capture released: nothing to protect");
    }

    /// Point sensing at what is protected (see [`sense_scope`]).
    fn sync_sense_scope(&self, inner: &Inner) {
        if let Some(s) = &inner.sense {
            let (scope, shared_window) = sense_scope(inner);
            s.set_scope(scope, shared_window);
        }
    }

    /// Protection was just turned off: nothing is covered, so nothing needs
    /// reading. Sensing idles (no OCR, no UI Automation scans) and the engine
    /// takes no analysis frames, so capture stops reading pixels back; it
    /// only keeps showing the screen and noting what changes.
    fn protection_turned_off(&self, inner: &mut Inner) {
        inner.resume_since = None;
        self.sync_sense_scope(inner);
    }

    /// Protection just came back on: cover everything again at once. What
    /// sensing knew is out of date, so everything that changed while it was
    /// off stays covered until it's been read again (as at a stream's
    /// start), and everything gets a second look.
    fn protection_back_on(&self, inner: &mut Inner) {
        let frame = self.latest_frame(inner);
        if inner.session.phase.capturing() {
            inner.scene.forget_sensing(frame);
            inner.resume_since = Some(self.clock.now_ms());
            self.sync_sense_scope(inner);
            if let Some(p) = &inner.pipeline {
                p.recheck_all();
            }
        }
        inner.scene.touch(frame);
        self.evaluate_locked(inner, true);
        self.publish_status(inner);
        self.notice(NoticeLevel::Info, "protection_on", "Protection is back on.");
    }

    fn status_of(&self, inner: &Inner) -> Status {
        let phase = inner.session.phase;
        let streaming = phase.streaming();
        let capturing = phase.capturing();
        Status {
            state: phase.engine_state(),
            panic: inner.session.panic,
            paused: inner.session.paused,
            failsafe: failsafe_engaged(inner),
            game_in_front: capturing && inner.game.is_some(),
            hidden_count: if capturing {
                inner.stats.hidden_count
            } else {
                0
            },
            session_hidden_total: inner.stats.session_total,
            by_category: if capturing {
                inner.stats.by_category.clone()
            } else {
                BTreeMap::new()
            },
            fps: if capturing {
                inner.pipeline_stats.fps
            } else {
                0.0
            },
            latency_ms: if capturing {
                inner.pipeline_stats.latency_ms
            } else {
                0.0
            },
            session_id: if streaming {
                inner.session.id.clone()
            } else {
                None
            },
            session_kind: if streaming { inner.session.kind } else { None },
            output_source_id: match (&inner.pipeline, streaming) {
                (Some(p), true) => Some(p.output_source_id()),
                _ => None,
            },
            preview: phase == Phase::Practice || inner.preview,
            // On for this session, or whether it would start on when idle.
            highlights: if capturing {
                inner.highlights
            } else {
                inner.store.config().viewer.highlights_start_on(false)
            },
            discord_shown: if capturing {
                // A window waiting to hide what it showed is covered whole.
                inner
                    .discord
                    .values()
                    .filter(|d| !d.hide_requested)
                    .filter_map(|d| d.gate)
                    .find(|g| g.shown)
                    .and_then(|g| g.kind)
            } else {
                None
            },
            protection_off_ms: match inner.session.protection_off_until {
                Some(until) if capturing => Some(until.saturating_sub(self.clock.now_ms())),
                _ => None,
            },
            spotlight: if capturing {
                spotlight_kind(inner)
            } else {
                None
            },
            revealed_count: if capturing {
                inner.scene.revealed_count() as u32
            } else {
                0
            },
            not_sure: if capturing {
                inner.not_sure.prompt()
            } else {
                None
            },
        }
    }

    /// Broadcast the status now (state changes).
    fn publish_status(&self, inner: &mut Inner) {
        self.note_report(inner);
        let status = self.status_of(inner);
        inner.last_status = Some(status_key(&status));
        inner.last_status_ms = self.clock.now_ms();
        self.hub.broadcast(&Event::Status(status));
    }

    fn health_of(&self, inner: &Inner) -> HealthReport {
        let mut checks = Vec::new();
        let capturing = inner.session.phase.capturing();
        match (&inner.pipeline, &inner.pipeline_error) {
            (Some(p), _) if p.crashed() => checks.push(check(
                "capture",
                false,
                true,
                "Capture stopped working. Stop protection and start it again.",
            )),
            (Some(p), _) => {
                checks.push(check("capture", true, true, "Capture is ready"));
                let hwnd = p.output_hwnd();
                checks.push(check(
                    "output_window",
                    hwnd != 0,
                    true,
                    if hwnd != 0 {
                        "The protected window is ready to share"
                    } else {
                        "The protected window couldn't be created"
                    },
                ));
            }
            (None, Some(e)) => checks.push(check(
                "capture",
                false,
                true,
                format!("Capture isn't available: {e}"),
            )),
            (None, None) => checks.push(check(
                "capture",
                true,
                true,
                "Capture starts when protection starts",
            )),
        }
        match (&inner.sense, &inner.sense_error) {
            (Some(s), _) if s.crashed() => checks.push(check(
                "sense",
                false,
                true,
                "Screen checks stopped working. Veil is restarting them.",
            )),
            (Some(_), _) => checks.push(check("sense", true, true, "Screen checks are running")),
            (None, Some(e)) => checks.push(check(
                "sense",
                false,
                true,
                format!("Screen checks aren't available: {e}"),
            )),
            (None, None) => checks.push(check(
                "sense",
                true,
                true,
                "Screen checks start when Veil is opened",
            )),
        }
        for c in &inner.sense_checks {
            checks.push(check(
                format!("sense.{}", c.id),
                c.ok,
                false,
                c.message.clone(),
            ));
        }
        if capturing && inner.watchdog.armed() {
            checks.push(check(
                "pipeline.heartbeat",
                !inner.watchdog.pipeline_stalled(),
                true,
                if inner.watchdog.pipeline_stalled() {
                    "Capture stalled; viewers see a frozen or black frame"
                } else {
                    "Capture is keeping up"
                },
            ));
            checks.push(check(
                "sense.heartbeat",
                !inner.watchdog.sense_stalled(),
                true,
                if inner.watchdog.sense_stalled() {
                    "Screen checks fell behind; changing areas stay covered"
                } else {
                    "Screen checks are keeping up"
                },
            ));
        }
        if inner.crash_failsafe {
            checks.push(check(
                "engine",
                false,
                true,
                "Part of Veil stopped unexpectedly; the stream is blacked out until you restart protection",
            ));
        }
        checks.extend(hotkey_checks(inner));
        for d in inner.discord.values() {
            let failing: Vec<&str> = d
                .self_test
                .checks
                .iter()
                .filter(|c| c.critical && !c.ok)
                .map(|c| c.id.as_str())
                .collect();
            let label = health::channel_label(d.channel);
            checks.push(check(
                format!("discord.selftest.{}", health::channel_id(d.channel)),
                failing.is_empty(),
                false,
                if failing.is_empty() {
                    format!("{label}: Go Live protection is ready")
                } else {
                    format!(
                        "{label}: Go Live can't be protected (failed checks: {})",
                        failing.join(", ")
                    )
                },
            ));
        }
        checks.extend(Self::browser_checks(inner));
        checks.extend(inner.integration_checks.iter().cloned());
        if let Some(e) = inner.store.last_error() {
            checks.push(check("config", false, false, e));
        }
        if let Some(message) = vault_problem(self.vault_view.lock().status) {
            checks.push(check("vault", false, false, message));
        }
        health::report(checks)
    }

    fn publish_health_if_changed(&self, inner: &mut Inner) {
        let report = self.health_of(inner);
        if inner.last_health.as_ref() != Some(&report) {
            inner.last_health = Some(report.clone());
            self.hub.broadcast(&Event::Health(report));
        }
    }

    /// Run the same action as the IPC call, then tell clients. While a PIN
    /// is set, hotkeys for guarded actions (protection off, click to
    /// reveal) don't act: a key press can't enter a PIN, so the user is
    /// told to use the Veil app.
    pub fn on_hotkey(&self, action: HotkeyAction) {
        let ctx = ClientCtx {
            conn: 0,
            pid: None,
            kind: None,
        };
        if let Some(method) = self.hotkey_guarded_method(action)
            && !self.pin_lock.lock().allows(ctx.conn, self.clock.now_ms())
        {
            tracing::info!(
                action = hotkeys::action_name(action),
                method,
                "hotkey refused: Veil is locked"
            );
            self.notice(
                NoticeLevel::Warn,
                "hotkey_locked",
                "Veil is locked, so that hotkey did nothing. Open Veil and enter your PIN to do it there.",
            );
            return;
        }
        let result = match action {
            HotkeyAction::Panic => self.control_panic(None),
            HotkeyAction::Pause => self.control_pause(None),
            HotkeyAction::PickHide => self.control_pick(veil_protocol::PickMode::Click),
            HotkeyAction::HideFrontApp => self.control_hide_front_app(&ctx, false),
            HotkeyAction::Preview => self.control_preview(None),
            HotkeyAction::Highlights => self.control_highlights(None),
            HotkeyAction::ProtectionOff => self.hotkey_protection_off(),
            HotkeyAction::Spotlight => self.control_spotlight(&ctx, None, None),
            HotkeyAction::Reveal => self.control_reveal(),
        };
        match result {
            Ok(_) => self
                .hub
                .broadcast(&Event::Hotkey(veil_protocol::HotkeyEvent { action })),
            Err(e) => tracing::info!(
                action = hotkeys::action_name(action),
                code = ?e.code,
                "hotkey did nothing"
            ),
        }
    }
}

impl Engine {
    /// The guarded method a hotkey would run now, if any. The protection-off
    /// hotkey only turns protection down when it's on.
    fn hotkey_guarded_method(&self, action: HotkeyAction) -> Option<&'static str> {
        let method = match action {
            HotkeyAction::ProtectionOff => {
                if self.inner.lock().session.protection_off_until.is_some() {
                    "control.protectionOn"
                } else {
                    "control.protectionOff"
                }
            }
            HotkeyAction::Reveal => "control.reveal",
            HotkeyAction::Panic => "control.panic",
            HotkeyAction::Pause => "control.pause",
            HotkeyAction::PickHide => "control.pickHide",
            HotkeyAction::HideFrontApp => "control.hideFrontApp",
            HotkeyAction::Preview => "control.preview",
            HotkeyAction::Highlights => "control.highlights",
            HotkeyAction::Spotlight => "control.spotlight",
        };
        crate::ipc::conn::guarded(method).then_some(method)
    }

    /// The protection-off hotkey: back on when it's off, else off for the
    /// configured time. A key press can't confirm, so under Paranoid it says
    /// where to do it instead.
    fn hotkey_protection_off(&self) -> ApiResult {
        let (off, paranoid) = {
            let inner = self.inner.lock();
            (
                inner.session.protection_off_until.is_some(),
                inner.store.config().strictness == Strictness::Paranoid,
            )
        };
        if off {
            return self.control_protection_on();
        }
        let result = self.control_protection_off(None, false);
        // Only when that is why it was refused (not, say, no session).
        if paranoid
            && result
                .as_ref()
                .is_err_and(|e| e.message == calls::PARANOID_CONFIRM)
        {
            self.notice(
                NoticeLevel::Warn,
                "protection_off_needs_confirm",
                "Under Paranoid, turn protection off from the Veil app so you can confirm it.",
            );
        }
        result
    }
}

/// The spotlit window, if it's on screen and not Veil's own.
fn spotlit_window(inner: &Inner, id: WindowId) -> Option<veil_core::Rect> {
    inner
        .scene
        .window(id)
        .filter(|w| w.kind != WindowKind::VeilOwn)
        .map(|w| w.rect)
}

/// What the spotlight shows, for the status.
fn spotlight_kind(inner: &Inner) -> Option<SpotlightKind> {
    let s = inner.session.spotlight?;
    Some(match s.target {
        SpotlightTarget::Area(_) => SpotlightKind::Area,
        SpotlightTarget::Window(id) if spotlit_window(inner, id).is_some() => SpotlightKind::Window,
        SpotlightTarget::Window(_) => SpotlightKind::WindowGone,
    })
}

/// The spotlight for this evaluation, noting whether its window moved: a
/// window that moved shows only what stays inside it until it settles.
fn spotlight_now(inner: &mut Inner, now: u64) -> Option<Spotlight> {
    let mut s = inner.session.spotlight?;
    if let SpotlightTarget::Window(id) = s.target {
        let rect = spotlit_window(inner, id);
        if rect != s.last_rect {
            if let (Some(before), Some(_)) = (s.last_rect, rect) {
                s.settling_from = Some(before);
                s.moved_ms = now;
            }
            s.last_rect = rect;
        }
        if s.settling_from.is_some() && now >= s.moved_ms.saturating_add(SPOTLIGHT_SETTLE_MS) {
            s.settling_from = None;
        }
    }
    inner.session.spotlight = Some(s);
    Some(Spotlight {
        target: s.target,
        settling_from: s.settling_from,
    })
}

/// A spotlit window stopped moving a moment ago: show all of it again.
fn spotlight_settled(inner: &Inner, now: u64) -> bool {
    inner.session.spotlight.is_some_and(|s| {
        s.settling_from.is_some() && now >= s.moved_ms.saturating_add(SPOTLIGHT_SETTLE_MS)
    })
}

fn hotkey_checks(inner: &Inner) -> Vec<Check> {
    let mut out: Vec<Check> = inner.hotkey_problems.clone();
    for r in &inner.hotkey_results {
        if !out.iter().any(|c| c.id == r.id) {
            out.push(r.clone());
        }
    }
    out
}

/// Protection is off in a capturing session: sensing idles and no analysis
/// frames are taken.
fn sensing_paused(inner: &Inner) -> bool {
    inner.session.phase.capturing() && inner.session.protection_off_until.is_some()
}

/// What sensing should look at: the session's scope while capturing with
/// protection on; nothing while protection is off.
fn sense_scope(inner: &Inner) -> (Option<veil_core::Rect>, Option<WindowId>) {
    if sensing_paused(inner) {
        (None, None)
    } else {
        (inner.session.scope, inner.session.shared_window)
    }
}

/// Is the whole scope still unchecked after protection came back on? Ends
/// once sensing has a fresh window list in which every window is verified
/// (read whole since the scope was set), or after [`RESUME_MAX_MS`].
fn resuming(inner: &mut Inner, now: u64) -> bool {
    let Some(since) = inner.resume_since else {
        return false;
    };
    let read_again = inner.scene.primed() && inner.scene.windows().iter().all(|w| w.verified);
    let timed_out = now.saturating_sub(since) >= RESUME_MAX_MS;
    if read_again || timed_out {
        inner.resume_since = None;
        tracing::debug!(timed_out, "screen read again after protection was off");
        return false;
    }
    true
}

fn failsafe_engaged(inner: &Inner) -> bool {
    inner.watchdog.sense_stalled()
        || inner.watchdog.pipeline_stalled()
        || inner.pipeline_failsafe
        || inner.crash_failsafe
}

/// Panic as the pipeline should show it: the user's, or forced by a stall/crash.
fn effective_panic(inner: &Inner) -> bool {
    inner.session.panic || inner.crash_failsafe || inner.watchdog.pipeline_stalled()
}

fn effective_preview(inner: &Inner) -> bool {
    match inner.session.phase {
        Phase::Practice => true,
        p if p.capturing() => inner.preview,
        _ => false,
    }
}

/// The highlight overlay: practice and protected sessions start it per
/// `ViewerConfig::highlights_start_on`; the hotkey flips it per session.
/// Game mode suspends it while a game is in front (`game.hideHighlights`),
/// without touching the session's toggle.
fn effective_highlights(inner: &Inner) -> bool {
    inner.session.phase.capturing()
        && inner.highlights
        && !games::hide_highlights_for_game(inner.store.config(), inner.game)
}

/// What the app shows when the secrets vault couldn't be opened.
fn vault_problem(status: veil_protocol::VaultStatus) -> Option<&'static str> {
    use veil_protocol::VaultStatus as S;
    match status {
        S::Ready => None,
        S::Locked => Some(
            "Your secrets vault is locked to another Windows account or PC, so its values aren't being hidden. Clear it on the Vault page to start a new one.",
        ),
        S::Damaged => Some(
            "Your secrets vault file is damaged, so its values aren't being hidden. Clear it on the Vault page to start a new one.",
        ),
        S::Unavailable => {
            Some("Veil couldn't read your secrets vault, so its values aren't being hidden.")
        }
    }
}

fn highlights_setting(config: &Config) -> (bool, OverlayShow) {
    (config.viewer.highlights, config.viewer.overlay.show)
}

/// The theme labels and solid blocks follow with `style.matchTheme`:
/// Discord's, as the mod whose Go Live is protected reports it, else the
/// app's (Windows' app mode for "system").
fn stream_scheme(inner: &Inner) -> ColorScheme {
    let discord = match inner.session.kind {
        Some(kind) if inner.session.phase.streaming() && kind != StreamKind::Standalone => inner
            .stream_client
            .and_then(|c| inner.discord.get(&c))
            .and_then(|d| d.theme),
        _ => None,
    };
    config::stream_scheme(
        inner.store.config().app.theme,
        discord,
        inner.windows_scheme,
    )
}

fn pipeline_options(inner: &Inner) -> PipelineOptions {
    let cfg = inner.store.config();
    let forced_black =
        inner.crash_failsafe || (inner.watchdog.pipeline_stalled() && cfg.stream.fail_closed);
    PipelineOptions {
        style: cfg.style.clone(),
        scheme: stream_scheme(inner),
        holdback_ms: cfg.stream.delay_range_ms().0,
        max_delay_ms: cfg.stream.delay_range_ms().1,
        panic_mode: if forced_black {
            PanicMode::Black
        } else {
            cfg.stream.panic_mode
        },
        fail_closed: cfg.stream.fail_closed,
        pause_text: cfg.stream.pause_text.clone(),
        pause_detail: cfg.stream.pause_detail.clone(),
        pause_image: inner.pause_image.clone().filter(|_| cfg.stream.pause_image),
        show_preview: effective_preview(inner),
        show_highlights: effective_highlights(inner),
        overlay: cfg.viewer.overlay.clone(),
        reduce_motion: cfg.app.reduce_motion,
        frame_interval_us: cfg.performance.frame_interval_us(),
        motion_check_ms: cfg.performance.motion_check_ms,
    }
}

/// Status without the fields that jitter every frame.
fn status_key(s: &Status) -> Status {
    let mut k = s.clone();
    k.fps = 0.0;
    k.latency_ms = 0.0;
    // The countdown changes every tick; a change of second is news.
    k.protection_off_ms = k.protection_off_ms.map(|ms| ms.div_ceil(1000));
    k
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod browser_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_tests;

#[cfg(test)]
mod not_sure_tests;

#[cfg(test)]
mod safe_start_tests;

#[cfg(test)]
mod vault_tests;

#[cfg(test)]
mod report_tests;

#[cfg(test)]
mod lock_tests;

#[cfg(test)]
mod power_tests;
