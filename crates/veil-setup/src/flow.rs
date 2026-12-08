//! What setup does, independent of the UI: find the files to install,
//! install, uninstall, restart Discord, open the app. Used by both the
//! window and silent mode.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use veil_inject::install::{
    self, Bundle, Host, InstallOptions, InstallReport, Progress, Target, UninstallOptions,
    UninstallReport, UpdateOptions,
};
use veil_inject::registry::Registry;
use veil_inject::{
    DiscordInstall, InjectError, InstallStatus, NoProcesses, Processes, SystemProcesses, session,
};

use crate::args::Args;
use crate::payload;

/// Where setup acts: the real machine, or a sandbox folder.
pub struct SetupEnv {
    pub target: Target,
    pub registry: Box<dyn Registry>,
    pub processes: Box<dyn Processes>,
    pub sandbox: bool,
    pub source: Option<PathBuf>,
}

impl SetupEnv {
    pub fn new(args: &Args) -> Result<Self, String> {
        let (target, registry, processes): (Target, Box<dyn Registry>, Box<dyn Processes>) =
            match &args.sandbox {
                Some(dir) => (
                    Target::sandbox(dir),
                    open_hive(&dir.join("registry.hive"))?,
                    Box::new(NoProcesses),
                ),
                None => (Target::system(), real_registry(), Box::new(SystemProcesses)),
            };
        Ok(Self {
            target,
            registry,
            processes,
            sandbox: args.sandbox.is_some(),
            source: args.source.clone(),
        })
    }

    pub fn host(&self) -> Host<'_> {
        Host {
            registry: self.registry.as_ref(),
            processes: self.processes.as_ref(),
        }
    }

    /// Every Discord install, with other mods and whether it's running.
    pub fn discord(&self) -> Vec<InstallStatus> {
        veil_inject::find_installs_in(&self.target.discord_base)
            .iter()
            .map(|i| veil_inject::status_with(i, self.processes.as_ref()))
            .collect()
    }

    pub fn installed_version(&self) -> Option<String> {
        install::installed(&self.target).map(|m| m.version)
    }
}

#[cfg(windows)]
fn real_registry() -> Box<dyn Registry> {
    Box::new(veil_inject::registry::WinRegistry::current_user())
}
#[cfg(not(windows))]
fn real_registry() -> Box<dyn Registry> {
    Box::new(veil_inject::registry::MemoryRegistry::default())
}

#[cfg(windows)]
fn open_hive(path: &Path) -> Result<Box<dyn Registry>, String> {
    veil_inject::registry::WinRegistry::app_hive(path)
        .map(|r| Box::new(r) as Box<dyn Registry>)
        .map_err(|e| format!("Couldn't open {}: {e}", path.display()))
}
#[cfg(not(windows))]
fn open_hive(_path: &Path) -> Result<Box<dyn Registry>, String> {
    Ok(Box::new(veil_inject::registry::MemoryRegistry::default()))
}

/// Where the files to install come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// `/source DIR`
    Folder(PathBuf),
    /// Built into this exe.
    Embedded,
    /// A Veil folder next to this exe (dev builds, or the installed copy).
    NextToExe(PathBuf),
}

const NO_PAYLOAD: &str = "This copy of Veil Setup doesn't include Veil itself (it was built without \
a payload), and there are no Veil files next to it.\n\nBuild the full installer with \
scripts\\package.ps1, or run it with /source <folder>.";

/// Decides where to install from, without extracting anything yet.
pub fn find_source(env: &SetupEnv) -> Result<SourceKind, String> {
    if let Some(dir) = &env.source {
        Bundle::open(dir).map_err(|e| e.to_string())?;
        return Ok(SourceKind::Folder(dir.clone()));
    }
    if payload::embedded().is_some() {
        return Ok(SourceKind::Embedded);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    match exe_dir {
        Some(dir) if Bundle::open(&dir).is_ok() => Ok(SourceKind::NextToExe(dir)),
        _ => Err(NO_PAYLOAD.into()),
    }
}

/// A temp folder removed when dropped.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The files to install, unpacked if they're built in (removed again when
/// the returned guard is dropped).
fn open_bundle(
    env: &SetupEnv,
    progress: &mut dyn FnMut(Progress),
) -> Result<(Bundle, SourceKind, Option<TempDir>), String> {
    let source = find_source(env)?;
    let mut temp = None;
    let dir = match &source {
        SourceKind::Folder(d) | SourceKind::NextToExe(d) => d.clone(),
        SourceKind::Embedded => {
            progress(Progress {
                percent: 2,
                message: "Unpacking".into(),
            });
            let dir = std::env::temp_dir().join(format!(
                "VeilSetup-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ));
            temp = Some(TempDir(dir.clone()));
            let bytes = payload::embedded().ok_or(NO_PAYLOAD)?;
            crate::pack::unpack(bytes, &dir)
                .map_err(|e| format!("This installer is damaged ({e}). Download it again."))?;
            dir
        }
    };
    let bundle = Bundle::open(&dir).map_err(|e| e.to_string())?;
    Ok((bundle, source, temp))
}

pub fn run_install(
    env: &SetupEnv,
    discord: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, String> {
    let (bundle, source, _temp) = open_bundle(env, progress)?;
    let opts = InstallOptions {
        discord,
        channels: Vec::new(),
        start_engine: true,
        // The payload normally carries a small VeilSetup.exe to act as the
        // uninstaller; fall back to a copy of this exe.
        setup_exe: std::env::current_exe().ok(),
    };
    log(&format!("install from {source:?}, discord={discord}"));
    let report = install::install(&env.target, env.host(), &bundle, &opts, progress)
        .map_err(|e| e.to_string())?;
    log(&format!(
        "installed {}: {} discord build(s), {} warning(s)",
        report.version,
        report.discord.len(),
        report.warnings.len()
    ));
    Ok(report)
}

/// Why `/update` didn't update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// Veil is streaming, or the engine couldn't say it isn't: nothing was
    /// changed. The app tries again later.
    Busy,
    Failed(String),
}

/// `/update`: the app's updater. Never closes an engine with a session open
/// (see [`install::update`]); keeps the user's Discord choices.
pub fn run_update(
    env: &SetupEnv,
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, UpdateError> {
    let (bundle, source, _temp) = open_bundle(env, progress).map_err(UpdateError::Failed)?;
    let opts = UpdateOptions {
        start_engine: true,
        setup_exe: std::env::current_exe().ok(),
    };
    log(&format!(
        "update to {} from {source:?}",
        veil_inject::install::VERSION
    ));
    let engine_json = env.target.engine_info_path();
    let activity = || veil_inject::engine_activity(&engine_json, session::PROBE_TIMEOUT);
    match install::update(&env.target, env.host(), &bundle, &opts, &activity, progress) {
        Ok(report) => {
            log(&format!(
                "updated to {}: {} discord build(s), {} warning(s)",
                report.version,
                report.discord.len(),
                report.warnings.len()
            ));
            Ok(report)
        }
        Err(InjectError::EngineBusy) => {
            log("update postponed: Veil is streaming");
            Err(UpdateError::Busy)
        }
        Err(e) => Err(UpdateError::Failed(e.to_string())),
    }
}

/// The app's arguments when setup opens it again (`/relaunch`).
pub fn relaunch_args(tray: bool) -> Vec<OsString> {
    if tray {
        vec![OsString::from("--tray")]
    } else {
        Vec::new()
    }
}

/// `/relaunch`: opens the Veil app again after a silent install or update,
/// as the user who ran setup. Never from an elevated setup: the app would run
/// elevated too.
pub fn relaunch(env: &SetupEnv, tray: bool) {
    let app = install::installed(&env.target)
        .and_then(|m| m.app_path)
        .unwrap_or_else(|| env.target.app_dir().join(install::APP_EXE));
    if !app.is_file() {
        log("not reopening the app: it isn't installed");
        return;
    }
    if !env.sandbox && !runs_unelevated() {
        log("not reopening the app from an elevated setup");
        return;
    }
    if let Err(e) = env.processes.spawn(&app, &relaunch_args(tray)) {
        log(&format!("couldn't reopen the app: {e}"));
    }
}

/// This process runs without admin rights (a normal user token). Unknown
/// counts as elevated.
#[cfg(windows)]
fn runs_unelevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle for this process; the token handle is closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: the buffer is a TOKEN_ELEVATION of the size given.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    }
    .is_ok();
    // SAFETY: we own the token handle.
    unsafe {
        let _ = CloseHandle(token);
    }
    ok && elevation.TokenIsElevated == 0
}

#[cfg(not(windows))]
fn runs_unelevated() -> bool {
    true
}

pub fn run_uninstall(
    env: &SetupEnv,
    purge_settings: bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<UninstallReport, String> {
    log(&format!("uninstall, purge={purge_settings}"));
    let r = install::uninstall(
        &env.target,
        env.host(),
        UninstallOptions {
            keep_files: false,
            purge_settings,
        },
        progress,
    )
    .map_err(|e| e.to_string())?;
    log(&format!("uninstalled, {} warning(s)", r.warnings.len()));
    Ok(r)
}

/// Closes and reopens these Discord builds. Returns problems, if any.
pub fn restart_discord(
    env: &SetupEnv,
    installs: &[DiscordInstall],
    progress: &mut dyn FnMut(Progress),
) -> Vec<String> {
    let mut problems = Vec::new();
    for (n, i) in installs.iter().enumerate() {
        let name = veil_inject::channel_label(i.channel);
        progress(Progress {
            percent: (10 + 80 * n / installs.len().max(1)) as u8,
            message: format!("Restarting {name}"),
        });
        let r = veil_inject::close_discord_with(
            i,
            env.processes.as_ref(),
            veil_inject::DISCORD_CLOSE_GRACE,
        )
        .and_then(|()| veil_inject::start_discord_with(i, env.processes.as_ref()));
        if let Err(e) = r {
            problems.push(format!("Couldn't restart {name}: {e}"));
        }
    }
    progress(Progress {
        percent: 100,
        message: "Done".into(),
    });
    problems
}

/// Opens the Veil app on its welcome screen.
pub fn open_app(env: &SetupEnv, app: &Path) {
    if let Err(e) = env.processes.spawn(app, &[OsString::from("--welcome")]) {
        log(&format!("couldn't open the app: {e}"));
    }
}

/// Appends a line to `%TEMP%\VeilSetup.log` (paths and counts only).
pub fn log(line: &str) {
    let path = std::env::temp_dir().join("VeilSetup.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {line}");
    }
}

/// "Discord 1.0.9271 (with Vencord)", for display.
pub fn describe(s: &InstallStatus) -> String {
    let mut out = format!(
        "{} {}",
        veil_inject::channel_label(s.install.channel),
        s.install.version
    );
    if !s.other_mods.is_empty() {
        let names: Vec<String> = s
            .other_mods
            .iter()
            .map(veil_inject::mods::display_name)
            .collect();
        out.push_str(&format!(" (with {})", names.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_inject::DiscordChannel;
    use veil_inject::fixture::{DiscordFixture, veil_bundle};

    fn sandbox_env(dir: &Path, source: Option<PathBuf>) -> SetupEnv {
        SetupEnv::new(&Args {
            sandbox: Some(dir.to_path_buf()),
            source,
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn install_and_uninstall_in_sandbox() {
        let tmp = tempfile::tempdir().unwrap();
        let fx = DiscordFixture::at(tmp.path().join("Local"));
        let app = fx.install(DiscordChannel::Stable, "1.0.5");
        fx.vencord(&app);
        let payload = veil_bundle(&tmp.path().join("payload"), true);
        let env = sandbox_env(tmp.path(), Some(payload));

        let found = env.discord();
        assert_eq!(found.len(), 1);
        assert_eq!(describe(&found[0]), "Discord 1.0.5 (with Vencord)");
        assert!(env.installed_version().is_none());

        let mut last = 0;
        let r = run_install(&env, true, &mut |p| last = p.percent).unwrap();
        assert_eq!(last, 100);
        assert_eq!(env.installed_version().as_deref(), Some(r.version.as_str()));
        // No VeilSetup.exe in the bundle: this (test) exe was copied as the uninstaller.
        assert!(env.target.app_dir().join("VeilSetup.exe").is_file());
        assert!(restart_discord(&env, &r.needs_restart(), &mut |_| {}).is_empty());

        let u = run_uninstall(&env, true, &mut |_| {}).unwrap();
        assert_eq!(u.discord.len(), 1);
        assert!(env.installed_version().is_none());
        assert!(!env.target.local_dir.exists());
    }

    #[test]
    fn missing_payload_is_explained() {
        let tmp = tempfile::tempdir().unwrap();
        let env = sandbox_env(tmp.path(), Some(tmp.path().join("nothing-here")));
        let e = find_source(&env).unwrap_err();
        assert!(e.contains("not a Veil bundle"), "{e}");
    }

    /// A fake process table the test can still read after setup owns it.
    struct Shared(std::sync::Arc<veil_inject::FakeProcesses>);
    impl Processes for Shared {
        fn list(&self) -> Vec<veil_inject::ProcessInfo> {
            self.0.list()
        }
        fn request_close(&self, pid: u32) -> bool {
            self.0.request_close(pid)
        }
        fn terminate(&self, pid: u32) -> std::io::Result<()> {
            self.0.terminate(pid)
        }
        fn spawn(&self, exe: &Path, args: &[OsString]) -> std::io::Result<()> {
            self.0.spawn(exe, args)
        }
        fn current_pid(&self) -> u32 {
            self.0.current_pid()
        }
    }

    #[test]
    fn update_in_sandbox_then_relaunch() {
        let tmp = tempfile::tempdir().unwrap();
        let fx = DiscordFixture::at(tmp.path().join("Local"));
        fx.install(DiscordChannel::Stable, "1.0.5");
        let payload = veil_bundle(&tmp.path().join("payload"), true);
        let mut env = sandbox_env(tmp.path(), Some(payload));
        let procs = std::sync::Arc::new(veil_inject::FakeProcesses::default());
        env.processes = Box::new(Shared(procs.clone()));

        // Nothing installed: nothing to update.
        assert!(matches!(
            run_update(&env, &mut |_| {}),
            Err(UpdateError::Failed(_))
        ));
        run_install(&env, true, &mut |_| {}).unwrap();
        procs.spawned.lock().unwrap().clear();

        // No engine.json in the sandbox: no engine, so the update goes ahead.
        let r = run_update(&env, &mut |_| {}).unwrap();
        assert_eq!(r.version, install::VERSION);

        relaunch(&env, true);
        relaunch(&env, false);
        let spawned = procs.spawned();
        let app = env.target.app_dir().join(install::APP_EXE);
        let reopened: Vec<_> = spawned.iter().filter(|(exe, _)| *exe == app).collect();
        assert_eq!(reopened.len(), 2, "{spawned:?}");
        assert_eq!(reopened[0].1, vec![OsString::from("--tray")]);
        assert!(reopened[1].1.is_empty());
    }

    #[test]
    fn update_waits_when_the_engine_cant_say_it_isnt_streaming() {
        let tmp = tempfile::tempdir().unwrap();
        let payload = veil_bundle(&tmp.path().join("payload"), true);
        let env = sandbox_env(tmp.path(), Some(payload));
        run_install(&env, false, &mut |_| {}).unwrap();
        let manifest = std::fs::read(env.target.manifest_path()).unwrap();
        // An engine.json that can't be read: the engine's state is unknown.
        std::fs::write(env.target.engine_info_path(), b"{ not json").unwrap();
        assert_eq!(run_update(&env, &mut |_| {}), Err(UpdateError::Busy));
        assert_eq!(std::fs::read(env.target.manifest_path()).unwrap(), manifest);
    }

    #[test]
    fn relaunch_args_and_nothing_to_relaunch() {
        assert_eq!(relaunch_args(true), vec![OsString::from("--tray")]);
        assert!(relaunch_args(false).is_empty());
        let tmp = tempfile::tempdir().unwrap();
        let mut env = sandbox_env(tmp.path(), None);
        let procs = std::sync::Arc::new(veil_inject::FakeProcesses::default());
        env.processes = Box::new(Shared(procs.clone()));
        relaunch(&env, false);
        assert!(procs.spawned().is_empty());
    }
}
