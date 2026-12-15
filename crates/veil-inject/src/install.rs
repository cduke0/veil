//! Installing and uninstalling Veil itself. Shared by `veil-cli install`,
//! `VeilSetup.exe` and the app, so all three behave the same.
//!
//! Install: copy the bundle (app, engine, CLI, setup, mod, browser host and
//! extension) into `%LOCALAPPDATA%\Veil\app`, write `install.json`, enable
//! and inject the Discord integration, register `veil-engine.exe
//! --background` at login, register the browser extension's native host, add
//! the Apps & features entry and a Start menu shortcut, start the engine.
//!
//! Uninstall reverses every step, removes Veil's line from every Discord
//! version (other mods' lines stay), and keeps `%APPDATA%\Veil` (settings)
//! unless asked to purge it.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use veil_protocol::paths::InstallManifest;

use crate::browser::{EXTENSION_DIR, HOST_EXE};
use crate::fsx::{
    self, copy_replace, io_err, is_within, remove_dir_all_if_exists, remove_file_if_exists,
};
use crate::process::{self, ProcessInfo, Processes};
use crate::registry::{
    APP_RUN_VALUE, NOTIFY_KEY, RUN_KEY, RUN_VALUE, Registry, STARTUP_APPROVED_RUN_KEY,
    UNINSTALL_KEY,
};
use crate::{
    DiscordChannel, DiscordInstall, EngineActivity, InjectError, IntegrationState, OtherMod,
    browser, discover, shortcut,
};

pub const APP_EXE: &str = "Veil.exe";
pub const ENGINE_EXE: &str = "veil-engine.exe";
/// The CLI. Not `veil.exe`: Windows file names are case-insensitive, so that
/// would be the same file as `Veil.exe` (the app) in the same folder.
pub const CLI_EXE: &str = "veil-cli.exe";
pub const SETUP_EXE: &str = "VeilSetup.exe";
pub const MOD_DIR: &str = "mod";
/// Files a mod bundle must have. `renderer.css` is optional.
pub const MOD_REQUIRED: [&str; 3] = ["main.js", "preload.js", "renderer.js"];
pub const SHORTCUT_NAME: &str = "Veil.lnk";
pub const DISPLAY_NAME: &str = "Veil";
pub const PUBLISHER: &str = "Veil";
/// The version this build installs.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long Veil's own processes get to exit before being terminated.
const VEIL_CLOSE_GRACE: Duration = Duration::from_secs(3);

// ---------------------------------------------------------------------------
// Where things go

/// Every location install/uninstall touches. [`Target::system`] is the real
/// machine; tests and `--sandbox` runs point all of it into a temp folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    /// `%LOCALAPPDATA%\Veil`
    pub local_dir: PathBuf,
    /// `%APPDATA%\Veil` (settings)
    pub roaming_dir: PathBuf,
    /// `%LOCALAPPDATA%`, where Discord lives.
    pub discord_base: PathBuf,
    /// The Start menu `Programs` folder; `None` skips shortcuts.
    pub start_menu: Option<PathBuf>,
}

impl Target {
    pub fn system() -> Self {
        Self {
            local_dir: veil_protocol::paths::local_dir(),
            roaming_dir: veil_protocol::paths::roaming_dir(),
            discord_base: discover::default_base(),
            start_menu: shortcut::start_menu_programs(),
        }
    }

    /// Everything under one folder: `Local\Veil`, `Roaming\Veil`, `Local`
    /// (Discord) and `StartMenu`.
    pub fn sandbox(root: &Path) -> Self {
        Self {
            local_dir: root.join("Local").join("Veil"),
            roaming_dir: root.join("Roaming").join("Veil"),
            discord_base: root.join("Local"),
            start_menu: Some(root.join("StartMenu")),
        }
    }

    pub fn app_dir(&self) -> PathBuf {
        self.local_dir.join("app")
    }
    pub fn manifest_path(&self) -> PathBuf {
        self.local_dir.join("install.json")
    }
    pub fn integrations_path(&self) -> PathBuf {
        self.local_dir.join("integrations.json")
    }
    pub fn engine_info_path(&self) -> PathBuf {
        self.local_dir.join("engine.json")
    }
    /// There while the user has turned Veil off (`veil_protocol::paths::OffMarker`).
    pub fn off_marker_path(&self) -> PathBuf {
        self.local_dir.join("off.json")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.local_dir.join("logs")
    }
    pub fn config_path(&self) -> PathBuf {
        self.roaming_dir.join("config.json")
    }
    pub fn shortcut_path(&self) -> Option<PathBuf> {
        self.start_menu.as_ref().map(|d| d.join(SHORTCUT_NAME))
    }
}

/// The registry and process table install/uninstall act on.
#[derive(Clone, Copy)]
pub struct Host<'a> {
    pub registry: &'a dyn Registry,
    pub processes: &'a dyn Processes,
}

/// Reads `install.json`; `None` if missing or unreadable.
pub fn read_manifest(path: &Path) -> Option<InstallManifest> {
    let raw = fsx::read_limited(path, 1024 * 1024).ok()?;
    serde_json::from_slice(&raw).ok()
}

// ---------------------------------------------------------------------------
// The bundle

/// A folder holding a Veil build: `veil-engine.exe`, `veil-cli.exe`, `mod\*.js`,
/// and optionally `Veil.exe`, `VeilSetup.exe`, `veil-browser-host.exe` and
/// the built browser extension (`browser\manifest.json` and its scripts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bundle {
    pub dir: PathBuf,
    pub app: Option<PathBuf>,
    pub engine: PathBuf,
    pub cli: PathBuf,
    pub setup: Option<PathBuf>,
    pub mod_dir: PathBuf,
    pub browser_host: Option<PathBuf>,
    pub extension_dir: Option<PathBuf>,
}

impl Bundle {
    pub fn open(dir: &Path) -> Result<Self, InjectError> {
        let opt = |name: &str| Some(dir.join(name)).filter(|p| p.is_file());
        let need = |name: &str| {
            opt(name).ok_or_else(|| {
                InjectError::Other(format!(
                    "{} is not a Veil bundle: {name} is missing",
                    dir.display()
                ))
            })
        };
        let engine = need(ENGINE_EXE)?;
        let cli = need(CLI_EXE)?;
        let mod_dir = dir.join(MOD_DIR);
        for f in MOD_REQUIRED {
            if !mod_dir.join(f).is_file() {
                return Err(InjectError::Other(format!(
                    "{} is not a Veil bundle: mod\\{f} is missing",
                    dir.display()
                )));
            }
        }
        let extension_dir =
            Some(dir.join(EXTENSION_DIR)).filter(|d| d.join("manifest.json").is_file());
        Ok(Self {
            dir: dir.to_path_buf(),
            app: opt(APP_EXE),
            engine,
            cli,
            setup: opt(SETUP_EXE),
            mod_dir,
            browser_host: opt(HOST_EXE),
            extension_dir,
        })
    }

    /// (source, path relative to the install folder) for every file to copy.
    fn files(&self, setup_fallback: Option<&Path>) -> io::Result<Vec<(PathBuf, PathBuf)>> {
        let mut out = vec![
            (self.engine.clone(), PathBuf::from(ENGINE_EXE)),
            (self.cli.clone(), PathBuf::from(CLI_EXE)),
        ];
        if let Some(app) = &self.app {
            out.push((app.clone(), PathBuf::from(APP_EXE)));
        }
        if let Some(setup) = self.setup.as_deref().or(setup_fallback) {
            out.push((setup.to_path_buf(), PathBuf::from(SETUP_EXE)));
        }
        if let Some(host) = &self.browser_host {
            out.push((host.clone(), PathBuf::from(HOST_EXE)));
        }
        for e in fs::read_dir(&self.mod_dir)?.flatten() {
            if e.file_type()?.is_file() {
                out.push((e.path(), Path::new(MOD_DIR).join(e.file_name())));
            }
        }
        if let Some(ext) = &self.extension_dir {
            for e in fs::read_dir(ext)?.flatten() {
                if e.file_type()?.is_file() {
                    out.push((e.path(), Path::new(EXTENSION_DIR).join(e.file_name())));
                }
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Reports

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub percent: u8,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "detail")]
pub enum DiscordAction {
    /// Veil's line was added or updated.
    Injected,
    /// It was already there and correct.
    AlreadyInjected,
    /// Veil's line was removed.
    Removed,
    /// There was nothing to remove.
    NotInjected,
    /// Not touched, with the reason.
    Skipped(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordReport {
    pub install: DiscordInstall,
    pub other_mods: Vec<OtherMod>,
    /// Discord was running when this was done.
    pub running: bool,
    pub action: DiscordAction,
}

impl DiscordReport {
    /// Running and changed: a restart is needed for the change to take effect.
    pub fn needs_restart(&self) -> bool {
        self.running
            && matches!(
                self.action,
                DiscordAction::Injected | DiscordAction::Removed
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub version: String,
    pub app_dir: PathBuf,
    pub manifest: InstallManifest,
    pub discord: Vec<DiscordReport>,
    /// Non-fatal problems (shortcut, engine start, ...), plain English.
    pub warnings: Vec<String>,
}

impl InstallReport {
    /// Discord installs that are running and need a restart to load Veil.
    pub fn needs_restart(&self) -> Vec<DiscordInstall> {
        self.discord
            .iter()
            .filter(|d| d.needs_restart())
            .map(|d| d.install.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallReport {
    pub discord: Vec<DiscordReport>,
    pub removed: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

impl UninstallReport {
    pub fn needs_restart(&self) -> Vec<DiscordInstall> {
        self.discord
            .iter()
            .filter(|d| d.needs_restart())
            .map(|d| d.install.clone())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Install

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    /// Turn on the Discord integration (inject into every install found).
    pub discord: bool,
    /// Only these channels; empty means all.
    pub channels: Vec<DiscordChannel>,
    /// Start `veil-engine.exe --background` at the end.
    pub start_engine: bool,
    /// Copied as `VeilSetup.exe` (the uninstaller) when the bundle has none.
    pub setup_exe: Option<PathBuf>,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            discord: true,
            channels: Vec::new(),
            start_engine: true,
            setup_exe: None,
        }
    }
}

fn step(progress: &mut dyn FnMut(Progress), percent: u8, message: &str) {
    tracing::info!(percent, "{message}");
    progress(Progress {
        percent,
        message: message.to_string(),
    });
}

/// Retries a file operation that antivirus or the indexer may briefly block.
fn retry<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut last = None;
    for attempt in 0..6u64 {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(50 * (attempt + 1)));
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("retry failed")))
}

/// Closes Veil's own running processes (engine, app) so files can be replaced.
/// Veil's processes: anything running from the install folder or from a
/// folder an update moved aside (`app.old*`), plus the engine and app paths
/// `install.json` names.
fn veil_processes(target: &Target, host: Host<'_>) -> Vec<ProcessInfo> {
    let mut procs = process::under(host.processes, &target.app_dir(), None);
    let mut add = |p: ProcessInfo| {
        if !procs.contains(&p) {
            procs.push(p);
        }
    };
    if let Ok(rd) = fs::read_dir(&target.local_dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("app.old") {
                process::under(host.processes, &e.path(), None)
                    .into_iter()
                    .for_each(&mut add);
            }
        }
    }
    if let Some(m) = read_manifest(&target.manifest_path()) {
        let exact: Vec<PathBuf> = [Some(m.engine_path), m.app_path]
            .into_iter()
            .flatten()
            .collect();
        for p in host.processes.list() {
            if exact.iter().any(|e| fsx::same_path(e, &p.exe)) {
                add(p);
            }
        }
    }
    procs
}

/// Closes Veil's processes, the app before the rest: the app (like the
/// Discord mod) starts the engine again when it goes away, and an engine
/// started from the old files mid-update would keep running the old version.
fn stop_veil(target: &Target, host: Host<'_>) -> Vec<String> {
    let is_app = |p: &ProcessInfo| {
        p.exe
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(APP_EXE))
    };
    let (apps, rest): (Vec<_>, Vec<_>) = veil_processes(target, host).into_iter().partition(is_app);
    let mut warnings = Vec::new();
    for group in [apps, rest] {
        if let Err(e) = process::close_all(host.processes, &group, VEIL_CLOSE_GRACE) {
            warnings.push(format!("Some Veil processes did not exit: {e}"));
        }
    }
    warnings
}

fn unique_sibling(dir: &Path, stem: &str) -> PathBuf {
    let mut n = 0u32;
    loop {
        let candidate = dir.join(if n == 0 {
            stem.to_string()
        } else {
            format!("{stem}-{n}")
        });
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// Copies the bundle into `app_dir`: staged next to it first, then swapped in.
/// If the old folder can't be moved (something still holds it), files are
/// replaced one by one instead.
fn copy_bundle(
    bundle: &Bundle,
    target: &Target,
    setup_fallback: Option<&Path>,
) -> Result<(), InjectError> {
    let app_dir = target.app_dir();
    let files = bundle
        .files(setup_fallback)
        .map_err(|e| io_err(&bundle.dir, e))?;
    if fsx::same_path(&bundle.dir, &app_dir) {
        // Re-running setup from the installed folder: only add a missing setup copy.
        for (src, rel) in files {
            let dst = app_dir.join(&rel);
            if !dst.exists() {
                copy_replace(&src, &dst).map_err(|e| io_err(&dst, e))?;
            }
        }
        return Ok(());
    }
    fs::create_dir_all(&target.local_dir).map_err(|e| io_err(&target.local_dir, e))?;

    // Leftovers from an earlier interrupted run.
    sweep_leftovers(target);

    let staging = target.local_dir.join("app.new");
    remove_dir_all_if_exists(&staging).map_err(|e| io_err(&staging, e))?;
    for (src, rel) in &files {
        let dst = staging.join(rel);
        if let Some(dir) = dst.parent() {
            fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
        }
        retry(|| fs::copy(src, &dst)).map_err(|e| io_err(src, e))?;
    }

    if !app_dir.exists() {
        retry(|| fs::rename(&staging, &app_dir)).map_err(|e| io_err(&app_dir, e))?;
        return Ok(());
    }
    let old = unique_sibling(&target.local_dir, "app.old");
    if retry(|| fs::rename(&app_dir, &old)).is_ok() {
        if let Err(e) = retry(|| fs::rename(&staging, &app_dir)) {
            // Put the old version back rather than leave nothing installed.
            let _ = fs::rename(&old, &app_dir);
            return Err(io_err(&app_dir, e));
        }
        let _ = remove_dir_all_if_exists(&old);
        return Ok(());
    }

    // Fallback: replace in place (locked files are renamed aside).
    for (_, rel) in &files {
        let src = staging.join(rel);
        let dst = app_dir.join(rel);
        retry(|| copy_replace(&src, &dst)).map_err(|e| io_err(&dst, e))?;
    }
    // Drop mod and extension files that are no longer part of the bundle.
    let keep: Vec<PathBuf> = files.iter().map(|(_, rel)| rel.clone()).collect();
    for dir in [MOD_DIR, EXTENSION_DIR] {
        if let Ok(rd) = fs::read_dir(app_dir.join(dir)) {
            for e in rd.flatten() {
                let rel = Path::new(dir).join(e.file_name());
                if !keep.contains(&rel) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    let _ = remove_dir_all_if_exists(&staging);
    Ok(())
}

/// Best-effort cleanup of staging folders, swapped-out installs and files
/// renamed aside by earlier runs.
fn sweep_leftovers(target: &Target) {
    if let Ok(rd) = fs::read_dir(&target.local_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("app.old") {
                let _ = remove_dir_all_if_exists(&e.path());
            }
        }
    }
    for dir in [target.app_dir(), target.app_dir().join(MOD_DIR)] {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().contains(".veil-old-") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    // Uninstallers that moved themselves out of the app folder.
    if let Ok(rd) = fs::read_dir(std::env::temp_dir()) {
        for e in rd.flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with("veil-uninstall-")
            {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Enables and injects the Discord integration for every install found
/// (optionally only some channels). Saves the integration state.
pub fn integrate_discord(
    target: &Target,
    host: Host<'_>,
    mod_main_js: &Path,
    channels: &[DiscordChannel],
) -> Result<Vec<DiscordReport>, InjectError> {
    let mut state = IntegrationState::load_from(&target.integrations_path());
    let mut reports = Vec::new();
    for install in crate::find_installs_in(&target.discord_base) {
        if !channels.is_empty() && !channels.contains(&install.channel) {
            continue;
        }
        state.set_discord_enabled(install.channel, true);
        reports.push(inject_one(install, host, mod_main_js));
    }
    state.save_to(&target.integrations_path())?;
    Ok(reports)
}

/// Checks Veil's line in the Discord builds the integration is on for, and
/// leaves the user's choices as they are: nothing is turned on or off. For
/// updates.
pub fn refresh_discord(target: &Target, host: Host<'_>, mod_main_js: &Path) -> Vec<DiscordReport> {
    let state = IntegrationState::load_from(&target.integrations_path());
    crate::find_installs_in(&target.discord_base)
        .into_iter()
        .filter(|i| state.discord_enabled(i.channel))
        .map(|i| inject_one(i, host, mod_main_js))
        .collect()
}

fn inject_one(install: DiscordInstall, host: Host<'_>, mod_main_js: &Path) -> DiscordReport {
    let status = crate::status_with(&install, host.processes);
    let action = match install.core_index.as_deref() {
        None => DiscordAction::Skipped(
            "Discord hasn't finished installing; Veil will be added once it has".into(),
        ),
        Some(index) => match crate::inject_file(index, mod_main_js) {
            Ok(true) => DiscordAction::Injected,
            Ok(false) => DiscordAction::AlreadyInjected,
            Err(e) => DiscordAction::Failed(e.to_string()),
        },
    };
    DiscordReport {
        install,
        other_mods: status.other_mods,
        running: status.running,
        action,
    }
}

fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

/// Adds `veil-engine.exe --background` to launch at login.
pub fn register_background(host: Host<'_>, engine: &Path) -> io::Result<()> {
    host.registry.set_string(
        RUN_KEY,
        RUN_VALUE,
        &format!("{} --background", quoted(engine)),
    )
}

/// Writes the Apps & features entry for the install in `app_dir`.
pub fn register_uninstall_entry(host: Host<'_>, app_dir: &Path, version: &str) -> io::Result<()> {
    let r = host.registry;
    let setup = app_dir.join(SETUP_EXE);
    let cli = app_dir.join(CLI_EXE);
    let (uninstall, quiet) = if setup.is_file() {
        (
            format!("{} /uninstall", quoted(&setup)),
            format!("{} /S /uninstall", quoted(&setup)),
        )
    } else {
        let s = format!("{} uninstall", quoted(&cli));
        (s.clone(), s)
    };
    let icon = [app_dir.join(APP_EXE), setup, cli]
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| app_dir.join(APP_EXE));
    let size_kb = u32::try_from(fsx::dir_size(app_dir).div_ceil(1024)).unwrap_or(u32::MAX);
    r.set_string(UNINSTALL_KEY, "DisplayName", DISPLAY_NAME)?;
    r.set_string(UNINSTALL_KEY, "DisplayVersion", version)?;
    r.set_string(UNINSTALL_KEY, "Publisher", PUBLISHER)?;
    r.set_string(
        UNINSTALL_KEY,
        "DisplayIcon",
        &format!("{},0", quoted(&icon)),
    )?;
    r.set_string(UNINSTALL_KEY, "UninstallString", &uninstall)?;
    r.set_string(UNINSTALL_KEY, "QuietUninstallString", &quiet)?;
    r.set_string(
        UNINSTALL_KEY,
        "InstallLocation",
        &app_dir.display().to_string(),
    )?;
    r.set_dword(UNINSTALL_KEY, "EstimatedSize", size_kb)?;
    r.set_dword(UNINSTALL_KEY, "NoModify", 1)?;
    r.set_dword(UNINSTALL_KEY, "NoRepair", 1)?;
    Ok(())
}

/// Installs (or updates) Veil from `bundle`. Safe to run again: every step is
/// idempotent, and a running engine or app is closed and restarted.
pub fn install(
    target: &Target,
    host: Host<'_>,
    bundle: &Bundle,
    opts: &InstallOptions,
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, InjectError> {
    let mut warnings = Vec::new();

    step(progress, 5, "Closing Veil if it's running");
    warnings.extend(stop_veil(target, host));

    step(progress, 15, "Copying Veil");
    copy_bundle(bundle, target, opts.setup_exe.as_deref())?;
    // Discord's mod may have started the engine again from the old files
    // while they were being copied: close it, so the new version is the one
    // that runs.
    warnings.extend(stop_veil(target, host));
    // Installing is asking for Veil: one the user had turned off is on again.
    // (An update leaves it as it was.)
    match remove_file_if_exists(&target.off_marker_path()) {
        Ok(true) => tracing::info!("Veil was turned off; installing turns it back on"),
        Ok(false) => {}
        Err(e) => warnings.push(format!("Couldn't turn Veil back on: {e}")),
    }

    let discord = |manifest: &InstallManifest, progress: &mut dyn FnMut(Progress)| {
        if !opts.discord {
            return Ok(Vec::new());
        }
        step(progress, 65, "Adding Veil to Discord");
        integrate_discord(
            target,
            host,
            &manifest.mod_dir.join("main.js"),
            &opts.channels,
        )
    };
    finish(target, host, discord, opts.start_engine, warnings, progress)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOptions {
    /// Start `veil-engine.exe --background` at the end (unless a stream
    /// started meanwhile and the engine was left running).
    pub start_engine: bool,
    /// Copied as `VeilSetup.exe` when the bundle has none.
    pub setup_exe: Option<PathBuf>,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        Self {
            start_engine: true,
            setup_exe: None,
        }
    }
}

/// Installs a newer build over an existing install: the app's updater runs
/// the installer this way (`VeilSetup.exe /update`). Unlike [`install`]:
///
/// - It never interrupts a stream. `engine_activity` is asked before Veil is
///   closed; a session open, or no sure answer, fails with
///   [`InjectError::EngineBusy`] and nothing changes. It's asked again after
///   the copy, and an engine that started a session meanwhile is left alone.
/// - It keeps the user's Discord choices: only builds the integration is on
///   for are checked ([`refresh_discord`]); nothing is turned on.
/// - It needs an existing, non-dev install.
pub fn update(
    target: &Target,
    host: Host<'_>,
    bundle: &Bundle,
    opts: &UpdateOptions,
    engine_activity: &dyn Fn() -> EngineActivity,
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, InjectError> {
    match read_manifest(&target.manifest_path()) {
        None => return Err(InjectError::Other("Veil isn't installed".into())),
        Some(m) if m.dev => {
            return Err(InjectError::Other(
                "a development install isn't updated".into(),
            ));
        }
        Some(_) => {}
    }
    let mut warnings = Vec::new();

    step(progress, 3, "Checking Veil isn't streaming");
    let before = engine_activity();
    if !before.may_stop() {
        tracing::info!(?before, "update refused: the engine may be streaming");
        return Err(InjectError::EngineBusy);
    }

    step(progress, 5, "Closing Veil");
    warnings.extend(stop_veil(target, host));

    step(progress, 15, "Copying Veil");
    copy_bundle(bundle, target, opts.setup_exe.as_deref())?;
    // As in install, an engine started from the old files during the copy is
    // closed, but only when that can't cut a stream off.
    let after = engine_activity();
    let mut start_engine = opts.start_engine;
    if after.may_stop() {
        warnings.extend(stop_veil(target, host));
    } else {
        tracing::info!(?after, "left the engine running: it may be streaming");
        warnings.push(
            "A stream started during the update, so the engine was left running. \
             The new version starts with Veil next time."
                .into(),
        );
        start_engine = false;
    }

    let discord = |manifest: &InstallManifest, progress: &mut dyn FnMut(Progress)| {
        step(progress, 65, "Checking Veil in Discord");
        Ok(refresh_discord(
            target,
            host,
            &manifest.mod_dir.join("main.js"),
        ))
    };
    finish(target, host, discord, start_engine, warnings, progress)
}

/// What install and update share after the copy: install.json, Discord, the
/// Run key, Apps & features, the shortcut, starting the engine.
fn finish(
    target: &Target,
    host: Host<'_>,
    discord: impl FnOnce(
        &InstallManifest,
        &mut dyn FnMut(Progress),
    ) -> Result<Vec<DiscordReport>, InjectError>,
    start_engine: bool,
    mut warnings: Vec<String>,
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, InjectError> {
    let app_dir = target.app_dir();
    step(progress, 55, "Saving install details");
    let manifest = InstallManifest {
        version: VERSION.to_string(),
        app_path: Some(app_dir.join(APP_EXE)).filter(|p| p.is_file()),
        engine_path: app_dir.join(ENGINE_EXE),
        cli_path: app_dir.join(CLI_EXE),
        mod_dir: app_dir.join(MOD_DIR),
        dev: false,
    };
    fsx::write_json_atomic(&target.manifest_path(), &manifest)?;

    let discord = discord(&manifest, progress)?;

    step(progress, 80, "Turning on repair after Discord updates");
    register_background(host, &manifest.engine_path)
        .map_err(|e| InjectError::Other(format!("could not register launch at login: {e}")))?;

    let host_exe = app_dir.join(HOST_EXE);
    if host_exe.is_file() {
        step(
            progress,
            85,
            "Letting the Veil browser extension reach Veil",
        );
        if let Err(e) = browser::register_host(target, host.registry, &host_exe) {
            warnings.push(format!(
                "Couldn't set up the browser extension's connection: {e}"
            ));
        }
        // Once Veil is in the browsers' stores, they offer to add it.
        if browser::STORE_IDS.any() {
            let found =
                browser::find_browsers(&browser::Bases::of(target), &browser::STORE_IDS.all());
            let asked = browser::offer_extension(host.registry, &found, &browser::STORE_IDS);
            if !asked.is_empty() {
                tracing::info!(
                    browsers = asked.len(),
                    "browsers asked to add the extension"
                );
            }
        }
    }

    step(progress, 88, "Adding Veil to Apps & features");
    register_uninstall_entry(host, &app_dir, VERSION)
        .map_err(|e| InjectError::Other(format!("could not add the uninstall entry: {e}")))?;

    if let (Some(app), Some(lnk)) = (&manifest.app_path, target.shortcut_path()) {
        step(progress, 93, "Adding a Start menu shortcut");
        let s = shortcut::Shortcut {
            target: app,
            args: "",
            description: "Veil: protect your screen shares",
            working_dir: Some(&app_dir),
            icon: None,
        };
        if let Err(e) = shortcut::create(&lnk, &s) {
            warnings.push(format!("Couldn't add the Start menu shortcut: {e}"));
        }
    }

    if start_engine {
        step(progress, 97, "Starting Veil");
        if let Err(e) = host
            .processes
            .spawn(&manifest.engine_path, &[OsString::from("--background")])
        {
            warnings.push(format!("Couldn't start the Veil engine: {e}"));
        }
    }

    step(progress, 100, "Done");
    Ok(InstallReport {
        version: VERSION.to_string(),
        app_dir,
        manifest,
        discord,
        warnings,
    })
}

// ---------------------------------------------------------------------------
// Dev install

/// Binaries and mod bundle in a source checkout, for `veil-cli dev-inject`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevSources {
    pub engine: PathBuf,
    pub cli: PathBuf,
    pub app: Option<PathBuf>,
    pub mod_dir: PathBuf,
}

/// Points `install.json` into a source checkout and injects every Discord
/// install found. Copies nothing and registers nothing; undo with
/// `uninstall` with `keep_files`.
pub fn dev_install(
    target: &Target,
    host: Host<'_>,
    dev: &DevSources,
    channels: &[DiscordChannel],
    progress: &mut dyn FnMut(Progress),
) -> Result<InstallReport, InjectError> {
    let main_js = dev.mod_dir.join("main.js");
    if !main_js.is_file() {
        return Err(InjectError::Other(format!(
            "{} is missing; build the mod first (pnpm --filter @veil/mod build)",
            main_js.display()
        )));
    }
    step(progress, 10, "Writing install.json (dev)");
    let manifest = InstallManifest {
        version: VERSION.to_string(),
        app_path: dev.app.clone().filter(|p| p.is_file()),
        engine_path: dev.engine.clone(),
        cli_path: dev.cli.clone(),
        mod_dir: dev.mod_dir.clone(),
        dev: true,
    };
    fsx::write_json_atomic(&target.manifest_path(), &manifest)?;
    step(progress, 40, "Adding Veil to Discord");
    let discord = integrate_discord(target, host, &main_js, channels)?;
    let mut warnings = Vec::new();
    if !dev.engine.is_file() {
        warnings.push(format!(
            "{} isn't built yet (cargo build -p veil-engine)",
            dev.engine.display()
        ));
    }
    step(progress, 100, "Done");
    Ok(InstallReport {
        version: VERSION.to_string(),
        app_dir: dev
            .engine
            .parent()
            .map_or_else(|| dev.mod_dir.clone(), Path::to_path_buf),
        manifest,
        discord,
        warnings,
    })
}

// ---------------------------------------------------------------------------
// Uninstall

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UninstallOptions {
    /// Keep `%LOCALAPPDATA%\Veil\app` and logs (used to undo `dev-inject`).
    pub keep_files: bool,
    /// Also delete `%APPDATA%\Veil` (the user's settings).
    pub purge_settings: bool,
}

/// If this program runs from inside `dir`, moves its exe to the temp folder so
/// `dir` can be deleted (a running exe can be renamed, not deleted).
fn move_self_out(dir: &Path) -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    if !is_within(&me, dir) {
        return None;
    }
    let name = me.file_name()?.to_string_lossy().into_owned();
    let dest = std::env::temp_dir().join(format!("veil-uninstall-{}-{name}", std::process::id()));
    fs::rename(&me, &dest).ok()?;
    Some(dest)
}

/// Removes Veil: its line from every Discord version, the login entry, the
/// Apps & features entry, the shortcut, its state files and (unless
/// `keep_files`) its install folder. Other mods are never touched. Settings in
/// `%APPDATA%\Veil` stay unless `purge_settings`.
pub fn uninstall(
    target: &Target,
    host: Host<'_>,
    opts: UninstallOptions,
    progress: &mut dyn FnMut(Progress),
) -> Result<UninstallReport, InjectError> {
    let mut warnings = Vec::new();
    let mut removed = Vec::new();

    step(progress, 5, "Closing Veil if it's running");
    warnings.extend(stop_veil(target, host));

    step(progress, 20, "Removing Veil from Discord");
    let mut discord = Vec::new();
    for install in crate::find_installs_in(&target.discord_base) {
        let status = crate::status_with(&install, host.processes);
        let action = match crate::uninject_root(&install.root) {
            Ok(0) => DiscordAction::NotInjected,
            Ok(_) => DiscordAction::Removed,
            Err(e) => DiscordAction::Failed(e.to_string()),
        };
        discord.push(DiscordReport {
            install,
            other_mods: status.other_mods,
            running: status.running,
            action,
        });
    }
    // Roots that no longer look like a full install can still hold old versions.
    for (_, folder, _) in discover::CHANNELS {
        let root = target.discord_base.join(folder);
        if discord.iter().any(|d| d.install.root == root) || !root.is_dir() {
            continue;
        }
        if let Err(e) = crate::uninject_root(&root) {
            warnings.push(format!("Couldn't clean {}: {e}", root.display()));
        }
    }
    for d in &discord {
        if let DiscordAction::Failed(msg) = &d.action {
            warnings.push(format!(
                "Couldn't remove Veil from {}: {msg}",
                crate::channel_label(d.install.channel)
            ));
        }
    }

    step(
        progress,
        45,
        "Removing launch at login and the uninstall entry",
    );
    for (key, value) in [
        (RUN_KEY, RUN_VALUE),
        (STARTUP_APPROVED_RUN_KEY, RUN_VALUE),
        (RUN_KEY, APP_RUN_VALUE),
        (STARTUP_APPROVED_RUN_KEY, APP_RUN_VALUE),
    ] {
        if let Err(e) = host.registry.delete_value(key, value) {
            warnings.push(format!("Couldn't remove a registry value: {e}"));
        }
    }
    if let Err(e) = host.registry.delete_key(UNINSTALL_KEY) {
        warnings.push(format!("Couldn't remove the Apps & features entry: {e}"));
    }
    if let Err(e) = host.registry.delete_key(NOTIFY_KEY) {
        warnings.push(format!("Couldn't remove Veil's notification entry: {e}"));
    }
    warnings.extend(browser::unregister_host(target, host.registry));
    warnings.extend(browser::withdraw_offer(host.registry, &browser::STORE_IDS));

    step(progress, 55, "Removing the Start menu shortcut");
    if let Some(lnk) = target.shortcut_path() {
        match remove_file_if_exists(&lnk) {
            Ok(true) => removed.push(lnk),
            Ok(false) => {}
            Err(e) => warnings.push(format!("Couldn't remove the shortcut: {e}")),
        }
    }

    step(progress, 65, "Removing Veil's files");
    for p in [
        target.manifest_path(),
        target.integrations_path(),
        target.engine_info_path(),
        target.off_marker_path(),
    ] {
        match remove_file_if_exists(&p) {
            Ok(true) => removed.push(p),
            Ok(false) => {}
            Err(e) => warnings.push(format!("Couldn't remove {}: {e}", p.display())),
        }
    }
    if !opts.keep_files {
        move_self_out(&target.local_dir);
        match remove_dir_all_if_exists(&target.local_dir) {
            Ok(true) => removed.push(target.local_dir.clone()),
            Ok(false) => {}
            Err(e) => warnings.push(format!(
                "Couldn't remove everything in {}: {e}",
                target.local_dir.display()
            )),
        }
    }

    if opts.purge_settings {
        step(progress, 90, "Removing your settings");
        match remove_dir_all_if_exists(&target.roaming_dir) {
            Ok(true) => removed.push(target.roaming_dir.clone()),
            Ok(false) => {}
            Err(e) => warnings.push(format!(
                "Couldn't remove {}: {e}",
                target.roaming_dir.display()
            )),
        }
    }

    step(progress, 100, "Done");
    Ok(UninstallReport {
        discord,
        removed,
        warnings,
    })
}

/// Is Veil installed here (an `install.json` exists)?
pub fn installed(target: &Target) -> Option<InstallManifest> {
    read_manifest(&target.manifest_path())
}

#[cfg(test)]
mod tests;
