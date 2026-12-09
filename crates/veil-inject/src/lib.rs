//! veil-inject: one-click integration with every Discord install.
//!
//! Default injection point: `<app-x>\modules\discord_desktop_core-<n>\discord_desktop_core\index.js`.
//! Veil prepends one guarded line:
//!
//! ```js
//! try { require("C:\\...\\Veil\\app\\mod\\main.js"); } catch (e) { console.error("[veil] loader failed", e); } // veil-loader
//! module.exports = require('./core.asar');
//! ```
//!
//! Why there and not app.asar: Vencord, Equicord and Replugged replace
//! `resources/app.asar` with a shim (original moved to `_app.asar`), and
//! BetterDiscord adds its own line to this same index.js. Prepending a guarded
//! line keeps every other mod's line intact, works with no mod at all, and
//! Discord still starts if Veil's files are missing (the `try`). See
//! docs/compatibility.md.
//!
//! Every function that touches the file system, the registry or processes has
//! a variant taking explicit roots (`*_in`, `*_with`, [`install::Target`]) so
//! tests run entirely on synthetic fixtures. The plain functions use the real
//! `%LOCALAPPDATA%`, `HKCU` and process table.

pub mod asar;
pub mod browser;
pub mod discover;
#[doc(hidden)]
pub mod fixture;
pub mod fsx;
pub mod install;
pub mod loader;
pub mod mods;
pub mod process;
pub mod registry;
pub mod session;
pub mod shortcut;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
pub use veil_protocol::DiscordChannel;

pub use discover::{channel_exe, channel_folder, channel_label, find_install_at};
pub use mods::detect_other_mods;
pub use process::{FakeProcesses, NoProcesses, ProcessInfo, Processes, SystemProcesses};
pub use session::{EngineActivity, engine_activity};

use crate::fsx::{io_err, read_limited, remove_file_if_exists, write_atomic};

/// The marker comment on Veil's loader line.
pub const LOADER_MARKER: &str = "// veil-loader";

/// Suffix of the one-time backup Veil keeps next to an index.js it edited.
pub const BACKUP_SUFFIX: &str = ".veil.bak";

/// Largest desktop_core index.js Veil will edit (the real one is ~40 bytes).
pub const MAX_INDEX_JS: u64 = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum InjectError {
    #[error("Discord install not found")]
    NotFound,
    #[error("Discord is running; close it first")]
    DiscordRunning,
    /// An update found a session open in the engine (or couldn't tell), so
    /// it left Veil running and changed nothing.
    #[error("Veil is streaming; the update waits until the stream ends")]
    EngineBusy,
    #[error("file error at {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordInstall {
    pub channel: DiscordChannel,
    /// e.g. `%LOCALAPPDATA%\Discord`
    pub root: PathBuf,
    /// Newest `app-<version>` folder.
    pub app_dir: PathBuf,
    pub version: String,
    /// The desktop_core index.js Veil injects into, if the module is installed.
    pub core_index: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtherMod {
    Vencord,
    Equicord,
    BetterDiscord,
    Replugged,
    /// Some other loader we don't recognise (path or hint).
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallStatus {
    pub install: DiscordInstall,
    pub injected: bool,
    /// Loader line points at a mod bundle that exists.
    pub loader_valid: bool,
    pub other_mods: Vec<OtherMod>,
    pub running: bool,
}

// ---------------------------------------------------------------------------
// Discovery and status

/// Every Discord install for the current user (Stable, PTB, Canary, Development).
pub fn find_installs() -> Vec<DiscordInstall> {
    find_installs_in(&discover::default_base())
}

/// Every Discord install under `base` (stands in for `%LOCALAPPDATA%`).
pub fn find_installs_in(base: &Path) -> Vec<DiscordInstall> {
    discover::find_installs_in(base)
}

pub fn status(install: &DiscordInstall) -> InstallStatus {
    status_with(install, &SystemProcesses)
}

/// [`status`] with an explicit process table.
pub fn status_with(install: &DiscordInstall, procs: &dyn Processes) -> InstallStatus {
    let raw = install
        .core_index
        .as_deref()
        .and_then(|p| read_limited(p, MAX_INDEX_JS).ok());
    let injected = raw.as_deref().is_some_and(loader::has_loader);
    let loader_valid = raw
        .as_deref()
        .and_then(loader::find_loader)
        .is_some_and(|t| t.is_file());
    InstallStatus {
        install: install.clone(),
        injected,
        loader_valid,
        other_mods: mods::detect_other_mods(install),
        running: !running_processes(install, procs).is_empty(),
    }
}

/// Where Veil's loader line in this install points, if it has one.
pub fn loader_target(install: &DiscordInstall) -> Option<PathBuf> {
    let raw = read_limited(install.core_index.as_deref()?, MAX_INDEX_JS).ok()?;
    loader::find_loader(&raw)
}

/// This install's Discord processes (main process and Electron helpers).
pub fn running_processes(install: &DiscordInstall, procs: &dyn Processes) -> Vec<ProcessInfo> {
    match channel_exe(install.channel) {
        Some(exe) => process::under(procs, &install.root, Some(&[exe])),
        None => process::under(procs, &install.root, None),
    }
}

// ---------------------------------------------------------------------------
// Inject / uninject

fn backup_path(index_js: &Path) -> PathBuf {
    let mut s = index_js.as_os_str().to_owned();
    s.push(BACKUP_SUFFIX);
    PathBuf::from(s)
}

fn text_err(path: &Path, e: loader::TextError) -> InjectError {
    InjectError::Other(format!("{e} ({})", path.display()))
}

/// Add (or update) Veil's loader line pointing at `mod_main_js`. Idempotent.
pub fn inject(install: &DiscordInstall, mod_main_js: &Path) -> Result<(), InjectError> {
    let index = install.core_index.as_deref().ok_or(InjectError::NotFound)?;
    inject_file(index, mod_main_js).map(|_| ())
}

/// Adds or updates Veil's line in one index.js. Returns whether the file
/// changed. Writes atomically and keeps a one-time backup of the file as it
/// was before Veil first touched it.
pub fn inject_file(index_js: &Path, mod_main_js: &Path) -> Result<bool, InjectError> {
    let main_js = std::path::absolute(mod_main_js).map_err(|e| io_err(mod_main_js, e))?;
    let raw = read_limited(index_js, MAX_INDEX_JS).map_err(|e| io_err(index_js, e))?;
    let line = loader::loader_line(&main_js);
    let Some(new) = loader::apply_inject(&raw, &line).map_err(|e| text_err(index_js, e))? else {
        return Ok(false);
    };
    let backup = backup_path(index_js);
    if !loader::has_loader(&raw) && !backup.exists() {
        write_atomic(&backup, &raw).map_err(|e| io_err(&backup, e))?;
    }
    write_atomic(index_js, &new).map_err(|e| io_err(index_js, e))?;
    tracing::info!(file = %index_js.display(), "veil loader line written");
    Ok(true)
}

/// Removes Veil's line from one index.js (and Veil's backup next to it).
/// Returns whether the file changed. Every other line stays as it was.
pub fn uninject_file(index_js: &Path) -> Result<bool, InjectError> {
    let raw = read_limited(index_js, MAX_INDEX_JS).map_err(|e| io_err(index_js, e))?;
    let changed = match loader::apply_uninject(&raw).map_err(|e| text_err(index_js, e))? {
        Some(new) => {
            write_atomic(index_js, &new).map_err(|e| io_err(index_js, e))?;
            tracing::info!(file = %index_js.display(), "veil loader line removed");
            true
        }
        None => false,
    };
    let backup = backup_path(index_js);
    remove_file_if_exists(&backup).map_err(|e| io_err(&backup, e))?;
    Ok(changed)
}

/// Removes Veil's line from every `app-*` version under a Discord root (old
/// versions Squirrel keeps around included). Returns how many files changed.
pub fn uninject_root(root: &Path) -> Result<usize, InjectError> {
    let mut changed = 0;
    let mut first_err = None;
    for (_, app) in discover::app_dirs(root) {
        for index in discover::core_indexes(&app) {
            match uninject_file(&index) {
                Ok(true) => changed += 1,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(file = %index.display(), "could not remove veil loader line");
                    first_err.get_or_insert(e);
                }
            }
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(changed),
    }
}

/// Remove Veil's loader line, leaving everything else (other mods) untouched.
/// Cleans every version of this Discord, not just the newest.
pub fn uninject(install: &DiscordInstall) -> Result<(), InjectError> {
    uninject_root(&install.root)?;
    // A core module outside the usual layout (shouldn't happen, but be sure).
    if let Some(index) = &install.core_index {
        uninject_file(index)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Integration state

/// Which Discord installs the user wants Veil in. Persisted to
/// `%LOCALAPPDATA%\Veil\integrations.json`. A channel missing from the map
/// counts as disabled.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IntegrationState {
    pub discord: std::collections::BTreeMap<String, bool>,
}

/// `%LOCALAPPDATA%\Veil\integrations.json`
pub fn integrations_path() -> PathBuf {
    veil_protocol::paths::integrations_path()
}

impl IntegrationState {
    pub fn load() -> Self {
        Self::load_from(&integrations_path())
    }

    /// Loads from `path`; a missing or unreadable file means "nothing enabled".
    pub fn load_from(path: &Path) -> Self {
        read_limited(path, 1024 * 1024)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), InjectError> {
        self.save_to(&integrations_path())
    }

    /// Saves atomically to `path`.
    pub fn save_to(&self, path: &Path) -> Result<(), InjectError> {
        fsx::write_json_atomic(path, self)
    }

    /// The map key for a channel ("stable", "ptb", "canary", "development").
    pub fn channel_key(channel: DiscordChannel) -> String {
        serde_json::to_value(channel)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    pub fn discord_enabled(&self, channel: DiscordChannel) -> bool {
        self.discord
            .get(&Self::channel_key(channel))
            .copied()
            .unwrap_or(false)
    }

    pub fn set_discord_enabled(&mut self, channel: DiscordChannel, enabled: bool) {
        self.discord.insert(Self::channel_key(channel), enabled);
    }
}

// ---------------------------------------------------------------------------
// Repair

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairOutcome {
    pub channel: DiscordChannel,
    pub version: String,
    pub action: RepairAction,
    /// Discord is running without Veil loaded; it needs a restart.
    pub needs_restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairAction {
    /// Already fine.
    None,
    /// Loader line added to a new Discord version or fixed.
    Repaired,
    Failed(String),
}

/// For every install whose integration is enabled: make sure the loader line
/// is present and valid. Called by `veil-engine --background` when Discord
/// updates, and by `veil-cli repair`.
pub fn repair_all(mod_main_js: &Path) -> Vec<RepairOutcome> {
    repair_all_with(
        &discover::default_base(),
        &IntegrationState::load(),
        mod_main_js,
        &SystemProcesses,
    )
}

/// [`repair_all`] with explicit roots, state and process table. A line that
/// is missing, points at a missing file, or points anywhere but
/// `mod_main_js` is (re)written.
pub fn repair_all_with(
    base: &Path,
    state: &IntegrationState,
    mod_main_js: &Path,
    procs: &dyn Processes,
) -> Vec<RepairOutcome> {
    let mut out = Vec::new();
    for install in find_installs_in(base) {
        if !state.discord_enabled(install.channel) {
            continue;
        }
        let outcome = |action, needs_restart| RepairOutcome {
            channel: install.channel,
            version: install.version.clone(),
            action,
            needs_restart,
        };
        if !mod_main_js.is_file() {
            out.push(outcome(
                RepairAction::Failed(format!(
                    "Veil's Discord files are missing ({})",
                    mod_main_js.display()
                )),
                false,
            ));
            continue;
        }
        let Some(index) = install.core_index.as_deref() else {
            out.push(outcome(
                RepairAction::Failed("Discord hasn't finished installing its core module".into()),
                false,
            ));
            continue;
        };
        let current = read_limited(index, MAX_INDEX_JS)
            .ok()
            .and_then(|raw| loader::find_loader(&raw));
        if current
            .as_deref()
            .is_some_and(|t| fsx::same_path(t, mod_main_js) && t.is_file())
        {
            out.push(outcome(RepairAction::None, false));
            continue;
        }
        match inject_file(index, mod_main_js) {
            Ok(_) => {
                let running = !running_processes(&install, procs).is_empty();
                out.push(outcome(RepairAction::Repaired, running));
            }
            Err(e) => out.push(outcome(RepairAction::Failed(e.to_string()), false)),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Closing and starting Discord

/// How long Discord gets to close by itself before it is terminated.
pub const DISCORD_CLOSE_GRACE: Duration = Duration::from_secs(3);

/// Fully quit a Discord install (all its processes).
pub fn close_discord(install: &DiscordInstall) -> Result<(), InjectError> {
    close_discord_with(install, &SystemProcesses, DISCORD_CLOSE_GRACE)
}

/// Asks every process of this install to close, waits up to `grace`, then
/// terminates what's left. Other Discord builds are not touched.
pub fn close_discord_with(
    install: &DiscordInstall,
    procs: &dyn Processes,
    grace: Duration,
) -> Result<(), InjectError> {
    let targets = running_processes(install, procs);
    process::close_all(procs, &targets, grace).map_err(|e| io_err(&install.root, e))
}

/// Start a Discord install the normal way (`Update.exe --processStart`).
pub fn start_discord(install: &DiscordInstall) -> Result<(), InjectError> {
    start_discord_with(install, &SystemProcesses)
}

/// [`start_discord`] with an explicit process launcher. Falls back to the
/// app folder's exe when the install has no `Update.exe`.
pub fn start_discord_with(
    install: &DiscordInstall,
    procs: &dyn Processes,
) -> Result<(), InjectError> {
    let exe = channel_exe(install.channel).ok_or(InjectError::NotFound)?;
    let update = install.root.join("Update.exe");
    if update.is_file() {
        return procs
            .spawn(&update, &["--processStart".into(), exe.into()])
            .map_err(|e| io_err(&update, e));
    }
    let direct = install.app_dir.join(exe);
    if !direct.is_file() {
        return Err(InjectError::NotFound);
    }
    procs.spawn(&direct, &[]).map_err(|e| io_err(&direct, e))
}

#[cfg(test)]
mod tests;
