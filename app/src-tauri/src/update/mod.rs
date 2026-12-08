//! Automatic updates from Veil's GitHub releases. See docs/app.md#updates.
//!
//! Release builds of the installed app only. About a minute after start, then
//! every 6 hours while `app.autoUpdate` is on (and whenever the user presses
//! Check now), it fetches the newest release's `latest.json`. A newer release
//! signed with the release key is downloaded to `updates\`, checked, and
//! marked ready (`pending.json`). The update is installed by
//! `VeilSetup.exe /update /relaunch` when the user presses Restart now or the
//! next time Veil starts, never while the engine has a session open.
//!
//! Nothing about the user goes with a request: no identifiers, cookies or
//! headers beyond `User-Agent: Veil-Updater`. Logs hold error kinds and
//! version numbers only.

mod check;
mod http;
mod pending;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;
use tokio::time::Instant;
use veil_inject::EngineActivity;
use veil_protocol::EngineState;
use veil_protocol::paths::InstallManifest;
use veil_update::{PublicKey, Version};

pub use check::ErrorKind;

use crate::error::CallError;
use crate::paths::AppPaths;

/// The first check after Veil starts (or after the setting is turned on).
const FIRST_CHECK: Duration = Duration::from_secs(60);
/// Then this often.
const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Not checked yet this run.
    Idle,
    Checking,
    Downloading,
    UpToDate,
    /// Downloaded and verified: installs on restart.
    Ready,
    /// The last check didn't finish (`error` says why).
    Failed,
}

/// Sent to the frontend as the `update-status` event and by `update_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// This build's version.
    pub current: String,
    /// This copy updates itself (an installed release build, not sandboxed).
    pub supported: bool,
    pub state: State,
    /// The version downloading or ready.
    pub version: Option<String>,
    /// Download progress, when GitHub announced the size.
    pub percent: Option<u8>,
    pub error: Option<ErrorKind>,
    /// When the last check finished (ms since 1970).
    pub checked_at: Option<u64>,
}

/// Whether this copy of Veil updates itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Yes,
    /// Development builds never check.
    DebugBuild,
    /// `VEIL_HOME` is set: a sandboxed run never checks.
    Sandboxed,
    /// Not the installed copy (or a dev install): nothing to update.
    NotInstalled,
}

pub fn support(
    debug: bool,
    sandboxed: bool,
    manifest: Option<&InstallManifest>,
    exe: Option<&Path>,
) -> Support {
    if debug {
        return Support::DebugBuild;
    }
    if sandboxed {
        return Support::Sandboxed;
    }
    let installed = manifest.is_some_and(|m| {
        !m.dev
            && m.app_path
                .as_deref()
                .zip(exe)
                .is_some_and(|(app, exe)| veil_inject::fsx::same_path(app, exe))
    });
    if installed {
        Support::Yes
    } else {
        Support::NotInstalled
    }
}

/// May an update close Veil now? Never during a session: a known status that
/// isn't idle says no at once; otherwise the engine is asked over its pipe,
/// and no sure answer counts as a session.
pub fn may_apply(state: Option<EngineState>, probe: impl FnOnce() -> EngineActivity) -> bool {
    if state.is_some_and(|s| s != EngineState::Idle) {
        return false;
    }
    probe().may_stop()
}

/// The installer's arguments: update silently, then reopen Veil (in the tray
/// when it was started there).
pub fn installer_args(tray: bool) -> Vec<OsString> {
    let mut args = vec![OsString::from("/update"), OsString::from("/relaunch")];
    if tray {
        args.push(OsString::from("/tray"));
    }
    args
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn current_version() -> Version {
    veil_update::parse_version(env!("CARGO_PKG_VERSION")).unwrap_or_else(|| Version::new(0, 0, 0))
}

enum Wake {
    /// Check now (the user asked).
    Manual,
    /// `app.autoUpdate` was turned on: check soon.
    AutoOn,
}

/// Managed Tauri state.
pub struct Updater {
    app: AppHandle,
    dir: PathBuf,
    engine_info: PathBuf,
    key: Option<PublicKey>,
    status: Mutex<UpdateStatus>,
    /// `app.autoUpdate` from the last config the engine sent (None before).
    auto: Mutex<Option<bool>>,
    wake: mpsc::UnboundedSender<Wake>,
    wake_rx: Mutex<Option<mpsc::UnboundedReceiver<Wake>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Updater {
    pub fn new(app: AppHandle, paths: &AppPaths) -> Self {
        let sandboxed = std::env::var_os(crate::paths::HOME_ENV).is_some_and(|v| !v.is_empty());
        let manifest = veil_inject::install::read_manifest(&paths.install_manifest);
        let exe = std::env::current_exe().ok();
        let support = support(
            cfg!(debug_assertions),
            sandboxed,
            manifest.as_ref(),
            exe.as_deref(),
        );
        let key = veil_update::release_key().ok();
        let supported = support == Support::Yes && key.is_some();
        tracing::info!(?support, "updates");
        let (wake, wake_rx) = mpsc::unbounded_channel();
        Self {
            app,
            dir: paths.updates.clone(),
            engine_info: paths.engine_info.clone(),
            key,
            status: Mutex::new(UpdateStatus {
                current: env!("CARGO_PKG_VERSION").to_string(),
                supported,
                state: State::Idle,
                version: None,
                percent: None,
                error: None,
                checked_at: None,
            }),
            auto: Mutex::new(None),
            wake,
            wake_rx: Mutex::new(Some(wake_rx)),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        lock(&self.status).clone()
    }

    fn supported(&self) -> bool {
        lock(&self.status).supported
    }

    fn update(&self, f: impl FnOnce(&mut UpdateStatus)) {
        let changed = {
            let mut s = lock(&self.status);
            let before = s.clone();
            f(&mut s);
            (*s != before).then(|| s.clone())
        };
        if let Some(s) = changed {
            let _ = self.app.emit("update-status", s);
        }
    }

    fn set_ready(&self, version: &str) {
        let version = version.to_string();
        self.update(|s| {
            s.state = State::Ready;
            s.version = Some(version);
            s.percent = None;
            s.error = None;
        });
    }

    /// At start, before anything else: a pending update is cleaned up when
    /// it's installed, kept when it was tried a moment ago, or installed now
    /// when Veil isn't streaming. Returns true when the installer was started
    /// and the app should quit.
    pub fn startup(&self, tray: bool) -> bool {
        if !self.supported() {
            return false;
        }
        let Some(key) = self.key else {
            return false;
        };
        let Some(mut p) = pending::read(&self.dir) else {
            // Leftovers from an interrupted download.
            pending::clear(&self.dir);
            return false;
        };
        match pending::at_start(&p, &current_version(), now_ms()) {
            pending::AtStart::Installed => {
                tracing::info!(version = env!("CARGO_PKG_VERSION"), "update installed");
                pending::clear(&self.dir);
                false
            }
            pending::AtStart::GiveUp => {
                tracing::warn!(
                    attempts = p.attempts,
                    "dropping an update that didn't install"
                );
                pending::clear(&self.dir);
                false
            }
            pending::AtStart::Wait => {
                if pending::verify(&self.dir, &p, &key).is_ok() {
                    self.set_ready(&p.version);
                } else {
                    pending::clear(&self.dir);
                }
                false
            }
            pending::AtStart::Apply => {
                let Ok((exe, _)) = pending::verify(&self.dir, &p, &key) else {
                    tracing::warn!("the downloaded update didn't verify; dropped");
                    pending::clear(&self.dir);
                    return false;
                };
                self.set_ready(&p.version);
                let probe = || {
                    veil_inject::engine_activity(
                        &self.engine_info,
                        veil_inject::session::PROBE_TIMEOUT,
                    )
                };
                if !may_apply(None, probe) {
                    tracing::info!("update waits: Veil is streaming");
                    return false;
                }
                self.launch_installer(&exe, &mut p, tray).is_ok()
            }
        }
    }

    fn launch_installer(&self, exe: &Path, p: &mut Pending, tray: bool) -> Result<(), CallError> {
        let failed = || CallError::new("failed", "Veil couldn't start the update.");
        // Counted first, so an installer that keeps failing can't loop.
        if pending::record_attempt(&self.dir, p, now_ms()).is_err() {
            tracing::warn!("couldn't record the update attempt; not installing");
            return Err(failed());
        }
        use veil_inject::Processes as _;
        match veil_inject::SystemProcesses.spawn(exe, &installer_args(tray)) {
            Ok(()) => {
                tracing::info!(version = %p.version, attempt = p.attempts, "installing update");
                Ok(())
            }
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), "couldn't start the installer");
                Err(failed())
            }
        }
    }

    /// Restart now: install the ready update unless Veil is streaming. On
    /// success the installer is running and the caller quits the app.
    pub fn restart(&self, state: Option<EngineState>) -> Result<(), CallError> {
        let not_ready = || CallError::new("not_ready", "No update is ready.");
        if !self.supported() {
            return Err(not_ready());
        }
        let key = self.key.ok_or_else(not_ready)?;
        let mut p = pending::read(&self.dir).ok_or_else(not_ready)?;
        let probe =
            || veil_inject::engine_activity(&self.engine_info, veil_inject::session::PROBE_TIMEOUT);
        if !may_apply(state, probe) {
            return Err(CallError::new("busy", "Finish your stream first."));
        }
        let Ok((exe, _)) = pending::verify(&self.dir, &p, &key) else {
            pending::clear(&self.dir);
            self.update(|s| {
                s.state = State::Idle;
                s.version = None;
            });
            return Err(CallError::new(
                "failed",
                "The downloaded update was damaged. Veil will download it again.",
            ));
        };
        self.launch_installer(&exe, &mut p, false)
    }

    /// From every config the engine sends.
    pub fn set_auto(&self, on: bool) {
        let before = lock(&self.auto).replace(on);
        if on && before != Some(true) {
            let _ = self.wake.send(Wake::AutoOn);
        }
    }

    /// Check now (Check now in General). Works with the setting off too: the
    /// user asked.
    pub fn request_check(&self) -> Result<(), CallError> {
        if !self.supported() {
            return Err(CallError::new(
                "not_ready",
                "Updates are checked by the installed app only.",
            ));
        }
        let _ = self.wake.send(Wake::Manual);
        Ok(())
    }

    /// Starts the schedule.
    pub fn start(&self) {
        if !self.supported() {
            return;
        }
        let Some(rx) = lock(&self.wake_rx).take() else {
            return;
        };
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move { schedule(app, rx).await });
    }
}

use pending::Pending;

async fn schedule(app: AppHandle, mut rx: mpsc::UnboundedReceiver<Wake>) {
    let mut due = Instant::now() + FIRST_CHECK;
    loop {
        let wake = tokio::select! {
            () = tokio::time::sleep_until(due) => None,
            w = rx.recv() => match w {
                Some(w) => Some(w),
                None => return,
            },
        };
        match wake {
            Some(Wake::AutoOn) => {
                due = due.min(Instant::now() + FIRST_CHECK);
            }
            Some(Wake::Manual) => {
                run_check(&app).await;
                due = Instant::now() + INTERVAL;
            }
            None => {
                let auto = *lock(&app.state::<Updater>().auto) == Some(true);
                if auto {
                    run_check(&app).await;
                }
                due = Instant::now() + INTERVAL;
            }
        }
    }
}

async fn run_check(app: &AppHandle) {
    let updater = app.state::<Updater>();
    let Some(key) = updater.key else {
        return;
    };
    updater.update(|s| {
        if s.state != State::Ready {
            s.state = State::Checking;
            s.version = None;
            s.percent = None;
        }
        s.error = None;
    });
    let dir = updater.dir.clone();
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let on_download = &mut |version: &Version, percent: Option<u8>| {
            let version = version.to_string();
            handle.state::<Updater>().update(|s| {
                if s.state != State::Ready || s.version.as_deref() != Some(version.as_str()) {
                    s.state = State::Downloading;
                    s.version = Some(version);
                    s.percent = percent;
                }
            });
        };
        #[cfg(windows)]
        let transport = http::WinHttp;
        #[cfg(not(windows))]
        let transport = Offline;
        check::run(
            &transport,
            veil_update::MANIFEST_URL,
            &dir,
            &current_version(),
            &key,
            on_download,
        )
    })
    .await;
    let checked_at = Some(now_ms());
    match result {
        Ok(Ok(check::Outcome::UpToDate)) => {
            // A pending update the newest release no longer names (it was
            // withdrawn) goes too.
            pending::clear(&updater.dir);
            updater.update(|s| {
                s.state = State::UpToDate;
                s.version = None;
                s.percent = None;
                s.checked_at = checked_at;
            });
        }
        Ok(Ok(check::Outcome::Ready(p))) => {
            tracing::info!(version = %p.version, "update downloaded and verified");
            updater.set_ready(&p.version);
            updater.update(|s| s.checked_at = checked_at);
        }
        Ok(Err(kind)) => {
            tracing::info!(?kind, "update check didn't finish");
            updater.update(|s| {
                s.checked_at = checked_at;
                if s.state == State::Ready {
                    return;
                }
                s.state = State::Failed;
                s.version = None;
                s.percent = None;
                s.error = Some(kind);
            });
        }
        Err(_) => updater.update(|s| {
            if s.state != State::Ready {
                s.state = State::Failed;
                s.error = Some(ErrorKind::Network);
            }
        }),
    }
}

/// Elsewhere than Windows there's no HTTP stack: every check fails.
#[cfg(not(windows))]
struct Offline;

#[cfg(not(windows))]
impl http::Transport for Offline {
    fn get(
        &self,
        _host: &str,
        _path: &str,
        _sink: &mut dyn http::Sink,
    ) -> Result<http::Reply, http::FetchError> {
        Err(http::FetchError::Network)
    }
}

/// `prefs::on_config` hands over `app.autoUpdate`.
pub fn on_config(app: &AppHandle, auto_update: bool) {
    if let Some(u) = app.try_state::<Updater>() {
        u.set_auto(auto_update);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn manifest(app: Option<&str>, dev: bool) -> InstallManifest {
        InstallManifest {
            version: "0.1.0".into(),
            app_path: app.map(PathBuf::from),
            engine_path: PathBuf::from(r"C:\Veil\app\veil-engine.exe"),
            cli_path: PathBuf::from(r"C:\Veil\app\veil-cli.exe"),
            mod_dir: PathBuf::from(r"C:\Veil\app\mod"),
            dev,
        }
    }

    #[test]
    fn only_the_installed_release_build_updates() {
        let exe = Path::new(r"C:\Veil\app\Veil.exe");
        let installed = manifest(Some(r"C:\Veil\app\Veil.exe"), false);
        assert_eq!(
            support(false, false, Some(&installed), Some(exe)),
            Support::Yes
        );
        assert_eq!(
            support(
                false,
                false,
                Some(&installed),
                Some(Path::new(r"c:/veil/APP/veil.exe"))
            ),
            Support::Yes
        );
        assert_eq!(
            support(true, false, Some(&installed), Some(exe)),
            Support::DebugBuild
        );
        assert_eq!(
            support(false, true, Some(&installed), Some(exe)),
            Support::Sandboxed
        );
        // A copy run from somewhere else, a dev install, or no install.
        assert_eq!(
            support(
                false,
                false,
                Some(&installed),
                Some(Path::new(r"D:\src\target\release\Veil.exe"))
            ),
            Support::NotInstalled
        );
        let dev = manifest(Some(r"C:\Veil\app\Veil.exe"), true);
        assert_eq!(
            support(false, false, Some(&dev), Some(exe)),
            Support::NotInstalled
        );
        assert_eq!(
            support(false, false, None, Some(exe)),
            Support::NotInstalled
        );
        let no_app = manifest(None, false);
        assert_eq!(
            support(false, false, Some(&no_app), Some(exe)),
            Support::NotInstalled
        );
        assert_eq!(
            support(false, false, Some(&installed), None),
            Support::NotInstalled
        );
    }

    #[test]
    fn never_applies_during_a_session() {
        let asked = Cell::new(0);
        let probe = |a: EngineActivity| {
            let asked = &asked;
            move || {
                asked.set(asked.get() + 1);
                a
            }
        };
        // A status that says a session is open: no, without asking.
        for state in [
            EngineState::Practice,
            EngineState::Starting,
            EngineState::Live,
            EngineState::Stopping,
        ] {
            assert!(
                !may_apply(Some(state), probe(EngineActivity::Idle)),
                "{state:?}"
            );
        }
        assert_eq!(asked.get(), 0);
        // Idle or unknown status: the engine is asked, and only a sure
        // "no session" says yes.
        for state in [Some(EngineState::Idle), None] {
            assert!(may_apply(state, probe(EngineActivity::Idle)));
            assert!(may_apply(state, probe(EngineActivity::NotRunning)));
            assert!(!may_apply(state, probe(EngineActivity::Busy)));
            assert!(!may_apply(state, probe(EngineActivity::Unknown)));
        }
        assert_eq!(asked.get(), 8);
    }

    #[test]
    fn installer_arguments() {
        assert_eq!(
            installer_args(false),
            vec![OsString::from("/update"), OsString::from("/relaunch")]
        );
        assert_eq!(
            installer_args(true),
            vec![
                OsString::from("/update"),
                OsString::from("/relaunch"),
                OsString::from("/tray")
            ]
        );
    }

    #[test]
    fn status_serializes_for_the_frontend() {
        let s = UpdateStatus {
            current: "0.1.0".into(),
            supported: true,
            state: State::UpToDate,
            version: None,
            percent: None,
            error: Some(ErrorKind::TooLarge),
            checked_at: Some(5),
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({
                "current": "0.1.0",
                "supported": true,
                "state": "up_to_date",
                "version": null,
                "percent": null,
                "error": "too_large",
                "checkedAt": 5
            })
        );
        assert_eq!(current_version().to_string(), env!("CARGO_PKG_VERSION"));
    }
}
