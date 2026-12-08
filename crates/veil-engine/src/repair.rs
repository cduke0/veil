//! "Repair after Discord updates" (the engine's `--background` duty).
//!
//! Discord updates install a new `app-<version>` folder (or a new
//! `discord_desktop_core-<n>` module) without Veil's loader line, and a
//! BetterDiscord reinstall rewrites `index.js`. The watcher notices this and
//! calls `veil_inject::repair_all` with the mod's `main.js` from install.json.
//!
//! How changes are noticed:
//! - `ReadDirectoryChangesW` (recursive: names and last-write) on every
//!   existing Discord root, so an update is seen within seconds;
//! - a slow periodic rescan (default 10 minutes) as a fallback, which also
//!   picks up roots created after the watcher started.
//!
//! Every change is debounced (updates write thousands of files) and then
//! compared against a fingerprint of each root (newest `app-*`, its
//! `discord_desktop_core-*` modules and the newest core's index.js size and
//! time). Only a real difference triggers a repair. One repair also runs at
//! start-up, for updates that happened while the engine wasn't running.
//!
//! Results become notices for connected clients
//! (`discord_updated_restart_needed`, `discord_repaired`,
//! `discord_repair_failed`). Logs carry channels and outcomes, never paths.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use veil_inject::{RepairAction, RepairOutcome};
use veil_protocol::paths::InstallManifest;
use veil_protocol::{Notice, NoticeLevel};

use crate::health::{channel_id, channel_label};

pub const CODE_RESTART_NEEDED: &str = "discord_updated_restart_needed";
pub const CODE_REPAIRED: &str = "discord_repaired";
pub const CODE_REPAIR_FAILED: &str = "discord_repair_failed";

/// Something that can repair every enabled Discord install.
pub trait Repairer: Send + Sync {
    fn repair_all(&self, mod_main_js: &Path) -> Vec<RepairOutcome>;
}

/// `veil_inject::repair_all`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealRepairer;

impl Repairer for RealRepairer {
    fn repair_all(&self, mod_main_js: &Path) -> Vec<RepairOutcome> {
        veil_inject::repair_all(mod_main_js)
    }
}

/// What a Discord root looks like right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub app: String,
    pub core_modules: Vec<String>,
    pub index: Option<(u64, Option<SystemTime>)>,
}

fn version_key(name: &str, prefix: &str) -> Vec<u64> {
    name[prefix.len()..]
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

fn dir_names(dir: &Path, prefix: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(prefix))
        .collect()
}

fn newest(names: &[String], prefix: &str) -> Option<String> {
    names
        .iter()
        .max_by(|a, b| version_key(a, prefix).cmp(&version_key(b, prefix)))
        .cloned()
}

/// `None` for a missing root or one without any `app-*` (half-installed).
pub fn fingerprint(root: &Path) -> Option<Fingerprint> {
    let apps = dir_names(root, "app-");
    let app = newest(&apps, "app-")?;
    let modules = root.join(&app).join("modules");
    let mut core_modules = dir_names(&modules, "discord_desktop_core-");
    core_modules.sort();
    let index = newest(&core_modules, "discord_desktop_core-").and_then(|core| {
        let path = modules
            .join(core)
            .join("discord_desktop_core")
            .join("index.js");
        fs::metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()))
    });
    Some(Fingerprint {
        app,
        core_modules,
        index,
    })
}

pub fn scan(roots: &[PathBuf]) -> BTreeMap<PathBuf, Option<Fingerprint>> {
    roots.iter().map(|r| (r.clone(), fingerprint(r))).collect()
}

/// Decides when to repair. Pure: driven by `note_change` and `poll`.
#[derive(Debug)]
pub struct RepairPlanner {
    known: BTreeMap<PathBuf, Option<Fingerprint>>,
    first_change: Option<u64>,
    last_change: Option<u64>,
    last_scan: u64,
    started: bool,
    /// Quiet time after the last change before rescanning.
    pub debounce_ms: u64,
    /// Rescan at the latest this long after the first change, even if busy.
    pub max_wait_ms: u64,
    /// Periodic fallback rescan.
    pub rescan_ms: u64,
}

impl RepairPlanner {
    pub fn new(debounce_ms: u64, rescan_ms: u64) -> Self {
        Self {
            known: BTreeMap::new(),
            first_change: None,
            last_change: None,
            last_scan: 0,
            started: false,
            debounce_ms,
            max_wait_ms: debounce_ms.saturating_mul(10),
            rescan_ms,
        }
    }

    pub fn note_change(&mut self, now: u64) {
        self.first_change.get_or_insert(now);
        self.last_change = Some(now);
    }

    /// Milliseconds until `poll` might want to act (for wait timeouts).
    pub fn next_due(&self, now: u64) -> u64 {
        let periodic = (self.last_scan + self.rescan_ms).saturating_sub(now);
        match (self.first_change, self.last_change) {
            (Some(first), Some(last)) => periodic
                .min((last + self.debounce_ms).saturating_sub(now))
                .min((first + self.max_wait_ms).saturating_sub(now)),
            _ => periodic,
        }
    }

    /// True when a repair should run now.
    pub fn poll(&mut self, now: u64, roots: &[PathBuf]) -> bool {
        if !self.started {
            self.started = true;
            self.known = scan(roots);
            self.last_scan = now;
            return true;
        }
        let settled = match (self.first_change, self.last_change) {
            (Some(first), Some(last)) => {
                now.saturating_sub(last) >= self.debounce_ms
                    || now.saturating_sub(first) >= self.max_wait_ms
            }
            _ => false,
        };
        let periodic = now.saturating_sub(self.last_scan) >= self.rescan_ms;
        if !settled && !periodic {
            return false;
        }
        self.first_change = None;
        self.last_change = None;
        self.last_scan = now;
        let fresh = scan(roots);
        let changed = fresh != self.known;
        self.known = fresh;
        changed
    }
}

/// The mod's main.js from install.json, if Veil is installed.
pub fn mod_main_js(manifest: &Path) -> Option<PathBuf> {
    let bytes = fs::read(manifest).ok()?;
    let m: InstallManifest = serde_json::from_slice(&bytes).ok()?;
    Some(m.mod_dir.join("main.js"))
}

/// Notices for the outcomes worth telling the user about.
pub fn outcome_notices(outcomes: &[RepairOutcome]) -> Vec<Notice> {
    outcomes
        .iter()
        .filter_map(|o| {
            let label = channel_label(o.channel);
            match &o.action {
                RepairAction::None => None,
                RepairAction::Repaired if o.needs_restart => Some(Notice {
                    level: NoticeLevel::Warn,
                    code: CODE_RESTART_NEEDED.into(),
                    message: format!("{label} updated. Restart it to turn Veil protection back on."),
                }),
                RepairAction::Repaired => Some(Notice {
                    level: NoticeLevel::Info,
                    code: CODE_REPAIRED.into(),
                    message: format!("{label} updated and Veil re-enabled itself."),
                }),
                RepairAction::Failed(_) => Some(Notice {
                    level: NoticeLevel::Error,
                    code: CODE_REPAIR_FAILED.into(),
                    message: format!(
                        "{label} updated, but Veil couldn't re-enable itself. Open Veil > Integrations to repair it."
                    ),
                }),
            }
        })
        .collect()
}

/// Run one repair pass and report.
pub fn run_repair(manifest: &Path, repairer: &dyn Repairer, on_notice: &dyn Fn(Notice)) {
    let Some(main_js) = mod_main_js(manifest) else {
        tracing::info!("Veil isn't installed (no install manifest); skipping Discord repair");
        return;
    };
    let outcomes = repairer.repair_all(&main_js);
    for o in &outcomes {
        let action = match &o.action {
            RepairAction::None => "none",
            RepairAction::Repaired => "repaired",
            RepairAction::Failed(_) => "failed",
        };
        tracing::info!(
            channel = channel_id(o.channel),
            action,
            needs_restart = o.needs_restart,
            "Discord integration checked"
        );
    }
    for n in outcome_notices(&outcomes) {
        on_notice(n);
    }
}

/// Settings for the watcher thread.
#[derive(Debug, Clone)]
pub struct WatcherConfig {
    pub roots: Vec<PathBuf>,
    pub manifest: PathBuf,
    pub debounce_ms: u64,
    pub rescan_ms: u64,
}

impl WatcherConfig {
    pub fn new(roots: Vec<PathBuf>, manifest: PathBuf) -> Self {
        Self {
            roots,
            manifest,
            debounce_ms: 5_000,
            rescan_ms: 10 * 60 * 1000,
        }
    }
}

#[cfg(windows)]
pub use win::RepairWatcher;

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::thread::JoinHandle;

    use veil_protocol::Notice;
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Threading::WaitForMultipleObjects;
    use windows::core::PCWSTR;

    use super::{RepairPlanner, Repairer, WatcherConfig, run_repair};
    use crate::clock::Clock;
    use crate::winutil::{Event, OwnedHandle, io_err, wide};

    /// One overlapped ReadDirectoryChangesW on a Discord root.
    struct DirWatch {
        root: PathBuf,
        dir: OwnedHandle,
        event: Event,
        ov: Box<OVERLAPPED>,
        buf: Vec<u32>,
        armed: bool,
    }

    impl DirWatch {
        fn open(root: &std::path::Path) -> io::Result<Self> {
            let w = wide(&root.to_string_lossy());
            let h = unsafe {
                CreateFileW(
                    PCWSTR(w.as_ptr()),
                    FILE_LIST_DIRECTORY.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                    None,
                )
            }
            .map_err(io_err)?;
            let mut watch = Self {
                root: root.to_path_buf(),
                dir: OwnedHandle::new(h),
                event: Event::new(true)?,
                ov: Box::new(OVERLAPPED::default()),
                buf: vec![0u32; 16 * 1024],
                armed: false,
            };
            watch.arm()?;
            Ok(watch)
        }

        fn arm(&mut self) -> io::Result<()> {
            *self.ov = OVERLAPPED::default();
            self.ov.hEvent = self.event.raw();
            let len = (self.buf.len() * 4) as u32;
            unsafe {
                ReadDirectoryChangesW(
                    self.dir.raw(),
                    self.buf.as_mut_ptr() as *mut c_void,
                    len,
                    true,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE,
                    None,
                    Some(&mut *self.ov),
                    None,
                )
            }
            .map_err(io_err)?;
            self.armed = true;
            Ok(())
        }

        /// The event fired: collect the result and re-arm.
        fn complete(&mut self) -> io::Result<()> {
            let mut n = 0u32;
            self.armed = false;
            unsafe { GetOverlappedResult(self.dir.raw(), &*self.ov, &mut n, false) }
                .map_err(io_err)?;
            // n == 0 means the buffer overflowed: still "something changed".
            self.arm()
        }
    }

    impl Drop for DirWatch {
        fn drop(&mut self) {
            if self.armed {
                let mut n = 0u32;
                unsafe {
                    let _ = CancelIoEx(self.dir.raw(), Some(&*self.ov));
                    // Wait for the cancellation so the buffer outlives the I/O.
                    let _ = GetOverlappedResult(self.dir.raw(), &*self.ov, &mut n, true);
                }
            }
        }
    }

    pub struct RepairWatcher {
        stop: Arc<Event>,
        thread: Option<JoinHandle<()>>,
    }

    impl RepairWatcher {
        pub fn spawn(
            cfg: WatcherConfig,
            repairer: Arc<dyn Repairer>,
            clock: Arc<dyn Clock>,
            on_notice: Box<dyn Fn(Notice) + Send>,
        ) -> io::Result<Self> {
            let stop = Arc::new(Event::new(true)?);
            let stop2 = stop.clone();
            let thread = std::thread::Builder::new()
                .name("veil-repair".into())
                .spawn(move || run(cfg, &*repairer, &*clock, &*on_notice, &stop2))?;
            Ok(Self {
                stop,
                thread: Some(thread),
            })
        }

        pub fn stop(mut self) {
            self.stop.set();
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for RepairWatcher {
        fn drop(&mut self) {
            self.stop.set();
        }
    }

    fn open_missing(watches: &mut Vec<DirWatch>, roots: &[PathBuf]) {
        for root in roots {
            if root.is_dir() && !watches.iter().any(|w| &w.root == root) {
                match DirWatch::open(root) {
                    Ok(w) => watches.push(w),
                    Err(e) => tracing::debug!(kind = ?e.kind(), "couldn't watch a Discord folder"),
                }
            }
        }
    }

    fn run(
        cfg: WatcherConfig,
        repairer: &dyn Repairer,
        clock: &dyn Clock,
        on_notice: &dyn Fn(Notice),
        stop: &Event,
    ) {
        let mut planner = RepairPlanner::new(cfg.debounce_ms, cfg.rescan_ms);
        let mut watches: Vec<DirWatch> = Vec::new();
        open_missing(&mut watches, &cfg.roots);
        tracing::info!(watched = watches.len(), "Discord update watcher started");
        loop {
            let now = clock.now_ms();
            if planner.poll(now, &cfg.roots) {
                run_repair(&cfg.manifest, repairer, on_notice);
                open_missing(&mut watches, &cfg.roots);
            }
            let timeout = planner.next_due(clock.now_ms()).clamp(50, 60_000) as u32;
            let mut handles = vec![stop.raw()];
            handles.extend(watches.iter().map(|w| w.event.raw()));
            let r = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
            if r == WAIT_OBJECT_0 {
                break;
            }
            if r == WAIT_TIMEOUT {
                continue;
            }
            let idx = r.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            if idx >= 1 && idx < handles.len() {
                planner.note_change(clock.now_ms());
                if watches[idx - 1].complete().is_err() {
                    // The folder went away or can't be watched any more.
                    watches.remove(idx - 1);
                }
            } else {
                // WAIT_FAILED or abandoned: don't spin.
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
        tracing::info!("Discord update watcher stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use veil_protocol::DiscordChannel;

    fn make_install(root: &Path, app: &str, core: &str, index: &str) {
        let dir = root
            .join(app)
            .join("modules")
            .join(core)
            .join("discord_desktop_core");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("index.js"), index).unwrap();
    }

    #[test]
    fn fingerprint_tracks_newest_app_and_core() {
        let tmp = TempDir::new();
        let root = tmp.path().join("Discord");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Update.exe"), b"").unwrap();
        assert_eq!(fingerprint(&root), None, "Update.exe only: ignored");
        assert_eq!(fingerprint(&tmp.path().join("Missing")), None);

        make_install(
            &root,
            "app-1.0.9",
            "discord_desktop_core-1",
            "module.exports = 1;",
        );
        make_install(&root, "app-1.0.10", "discord_desktop_core-2", "x");
        let f = fingerprint(&root).unwrap();
        assert_eq!(f.app, "app-1.0.10", "numeric, not lexical, version order");
        assert_eq!(f.core_modules, vec!["discord_desktop_core-2".to_string()]);
        assert_eq!(f.index.map(|i| i.0), Some(1));
    }

    #[test]
    fn planner_repairs_at_start_then_only_on_real_changes() {
        let tmp = TempDir::new();
        let root = tmp.path().join("DiscordCanary");
        make_install(&root, "app-1.0.1", "discord_desktop_core-1", "a");
        let roots = vec![root.clone()];
        let mut p = RepairPlanner::new(1_000, 60_000);
        assert!(p.poll(0, &roots), "initial repair");
        assert!(!p.poll(10, &roots));

        // Noise without a real change: nothing to do after the debounce.
        p.note_change(100);
        assert!(!p.poll(500, &roots), "still debouncing");
        assert!(!p.poll(1_200, &roots), "settled, but nothing changed");

        // A new version appears.
        make_install(&root, "app-1.0.2", "discord_desktop_core-1", "a");
        p.note_change(2_000);
        assert!(!p.poll(2_500, &roots));
        assert!(p.poll(3_000, &roots));
        assert!(!p.poll(3_100, &roots));

        // Missed event: the periodic rescan catches index.js being rewritten.
        make_install(
            &root,
            "app-1.0.2",
            "discord_desktop_core-1",
            "rewritten by another mod",
        );
        assert!(!p.poll(30_000, &roots));
        assert!(p.poll(63_001, &roots));
    }

    #[test]
    fn planner_fires_during_continuous_noise() {
        let tmp = TempDir::new();
        let root = tmp.path().join("Discord");
        make_install(&root, "app-1.0.1", "discord_desktop_core-1", "a");
        let roots = vec![root.clone()];
        let mut p = RepairPlanner::new(1_000, 600_000);
        assert!(p.poll(0, &roots));
        make_install(&root, "app-1.0.2", "discord_desktop_core-1", "a");
        let mut fired = false;
        for t in (100..20_000).step_by(500) {
            p.note_change(t);
            if p.poll(t, &roots) {
                fired = true;
                assert!(t >= 10_000);
                break;
            }
        }
        assert!(fired, "max wait forces a rescan");
        assert!(p.next_due(30_000) <= 600_000);
    }

    #[test]
    fn notices_for_outcomes() {
        let outcomes = vec![
            RepairOutcome {
                channel: DiscordChannel::Stable,
                version: "1.0.2".into(),
                action: RepairAction::Repaired,
                needs_restart: true,
            },
            RepairOutcome {
                channel: DiscordChannel::Ptb,
                version: "1.0.2".into(),
                action: RepairAction::None,
                needs_restart: false,
            },
            RepairOutcome {
                channel: DiscordChannel::Canary,
                version: "1.0.2".into(),
                action: RepairAction::Repaired,
                needs_restart: false,
            },
            RepairOutcome {
                channel: DiscordChannel::Development,
                version: "1.0.2".into(),
                action: RepairAction::Failed("C:\\Users\\someone\\private path".into()),
                needs_restart: false,
            },
        ];
        let n = outcome_notices(&outcomes);
        assert_eq!(n.len(), 3);
        assert_eq!(n[0].code, CODE_RESTART_NEEDED);
        assert_eq!(n[0].level, NoticeLevel::Warn);
        assert_eq!(n[1].code, CODE_REPAIRED);
        assert_eq!(n[2].code, CODE_REPAIR_FAILED);
        assert!(!n[2].message.contains("someone"), "no paths in notices");
    }

    #[test]
    fn manifest_points_at_main_js() {
        let tmp = TempDir::new();
        let manifest = tmp.path().join("install.json");
        assert_eq!(mod_main_js(&manifest), None);
        let m = InstallManifest {
            version: "0.1.0".into(),
            app_path: None,
            engine_path: tmp.path().join("veil-engine.exe"),
            cli_path: tmp.path().join("veil.exe"),
            mod_dir: tmp.path().join("mod"),
            dev: true,
        };
        fs::write(&manifest, serde_json::to_vec(&m).unwrap()).unwrap();
        assert_eq!(
            mod_main_js(&manifest),
            Some(tmp.path().join("mod").join("main.js"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn watcher_repairs_after_a_new_version_appears() {
        use crate::clock::SystemClock;
        use crossbeam_channel::unbounded;
        use parking_lot::Mutex;
        use std::sync::Arc;
        use std::time::Duration;

        struct Recorder(Mutex<Vec<PathBuf>>);
        impl Repairer for Recorder {
            fn repair_all(&self, main_js: &Path) -> Vec<RepairOutcome> {
                self.0.lock().push(main_js.to_path_buf());
                vec![RepairOutcome {
                    channel: DiscordChannel::Stable,
                    version: "1".into(),
                    action: RepairAction::Repaired,
                    needs_restart: true,
                }]
            }
        }

        let tmp = TempDir::new();
        let root = tmp.path().join("Discord");
        make_install(&root, "app-1.0.1", "discord_desktop_core-1", "a");
        let manifest = tmp.path().join("install.json");
        let m = InstallManifest {
            version: "0.1.0".into(),
            app_path: None,
            engine_path: tmp.path().join("e.exe"),
            cli_path: tmp.path().join("c.exe"),
            mod_dir: tmp.path().join("mod"),
            dev: true,
        };
        fs::write(&manifest, serde_json::to_vec(&m).unwrap()).unwrap();

        let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
        let (tx, rx) = unbounded();
        let mut cfg =
            WatcherConfig::new(vec![root.clone(), tmp.path().join("DiscordPTB")], manifest);
        cfg.debounce_ms = 150;
        let w = RepairWatcher::spawn(
            cfg,
            recorder.clone(),
            Arc::new(SystemClock),
            Box::new(move |n| {
                let _ = tx.send(n);
            }),
        )
        .unwrap();
        // Start-up repair.
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.code, CODE_RESTART_NEEDED);
        // Discord installs an update.
        make_install(&root, "app-1.0.2", "discord_desktop_core-1", "fresh");
        let second = rx.recv_timeout(Duration::from_secs(5));
        w.stop();
        assert!(second.is_ok(), "update should trigger a repair");
        let calls = recorder.0.lock();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].ends_with("main.js"));
    }
}
