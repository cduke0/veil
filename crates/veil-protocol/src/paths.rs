//! Where Veil keeps things on disk. Shared by the engine, CLI, setup and (by
//! convention) the Discord mod's main-process loader. Nothing here is ever
//! uploaded anywhere.
//!
//! ```text
//! %LOCALAPPDATA%\Veil\
//!   app\                 installed binaries + mod bundle (replaced on update)
//!     Veil.exe           the desktop app (main UI, tray)
//!     veil-engine.exe
//!     veil-cli.exe       command line (not veil.exe: it would collide with Veil.exe)
//!     VeilSetup.exe      installer and uninstaller
//!     mod\main.js preload.js renderer.js renderer.css
//!   install.json         InstallManifest: where the engine and mod live (dev installs point into the repo)
//!   engine.json          EngineInfo: pipe name + per-run token (written by the running engine)
//!   off.json             OffMarker: present while the user has turned Veil off; nothing
//!                        starts the engine until the user opens Veil again
//!   integrations.json    which Discord builds the user turned the integration on for
//!   vault.dat            the secrets vault, locked with Windows DPAPI (this account, this PC)
//!   lock.json            the PIN lock: a slow salted hash of the PIN, never the PIN
//!   logs\                local logs, rotated, no screen text
//!   reports\             stream reports, one small JSON file each (counts, kinds, times)
//!   lifetime.json        the lifetime counter (totals only)
//!   updates\             the app's downloaded update: VeilSetup-<version>.exe and
//!                        pending.json (version, hash, signature, tries), until installed
//! %APPDATA%\Veil\
//!   config.json          the user's settings (Config)
//! ```

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// `%LOCALAPPDATA%\Veil`
pub fn local_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Veil")
}

/// `%APPDATA%\Veil`
pub fn roaming_dir() -> PathBuf {
    env_dir("APPDATA").join("Veil")
}

pub fn app_dir() -> PathBuf {
    local_dir().join("app")
}

pub fn config_path() -> PathBuf {
    roaming_dir().join("config.json")
}

pub fn engine_info_path() -> PathBuf {
    local_dir().join("engine.json")
}

/// Present while the user has turned Veil off (`engine.shutdown`). While it
/// exists the engine exits at once when started, and the app (at login),
/// the Discord mod and the installer's update never start it. Opening the
/// Veil app, or installing, removes it. Its presence is what counts: an
/// unreadable file still means off.
pub fn off_marker_path() -> PathBuf {
    local_dir().join("off.json")
}

pub fn install_manifest_path() -> PathBuf {
    local_dir().join("install.json")
}

pub fn integrations_path() -> PathBuf {
    local_dir().join("integrations.json")
}

/// The secrets vault. Under `%LOCALAPPDATA%` (never roamed to another PC),
/// never in config.json.
pub fn vault_path() -> PathBuf {
    local_dir().join("vault.dat")
}

/// The PIN lock's file. Local, not roaming: a PIN hash never follows the
/// user to another PC.
pub fn lock_path() -> PathBuf {
    local_dir().join("lock.json")
}

pub fn logs_dir() -> PathBuf {
    local_dir().join("logs")
}

/// Stream reports (`<id>.json` each).
pub fn reports_dir() -> PathBuf {
    local_dir().join("reports")
}

/// The lifetime counter.
pub fn lifetime_path() -> PathBuf {
    local_dir().join("lifetime.json")
}

/// The content of `off.json`: when the user turned Veil off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OffMarker {
    /// Unix milliseconds.
    #[serde(default)]
    pub since: u64,
}

/// Written by setup / `veil-cli install` / `veil-cli dev-inject`. The Discord mod's
/// loader reads it to find the engine and its own bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallManifest {
    pub version: String,
    /// The Veil desktop app (`Veil.exe`). Optional for headless dev installs.
    #[serde(default)]
    pub app_path: Option<PathBuf>,
    pub engine_path: PathBuf,
    pub cli_path: PathBuf,
    /// Folder containing main.js, preload.js, renderer.js, renderer.css.
    pub mod_dir: PathBuf,
    /// True when pointing into a source checkout (`veil-cli dev-inject`).
    pub dev: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_marker_sits_next_to_engine_json() {
        assert_eq!(off_marker_path().parent(), engine_info_path().parent());
        assert!(off_marker_path().ends_with("off.json"));
    }

    #[test]
    fn off_marker_round_trips_and_tolerates_an_empty_object() {
        let m = OffMarker {
            since: 1_765_000_000_000,
        };
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(json, r#"{"since":1765000000000}"#);
        assert_eq!(serde_json::from_str::<OffMarker>(&json).unwrap(), m);
        assert_eq!(
            serde_json::from_str::<OffMarker>("{}").unwrap(),
            OffMarker::default()
        );
    }
}
