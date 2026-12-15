//! Where the app looks for the engine's files. Defaults come from
//! `veil_protocol::paths`. `VEIL_HOME` redirects them into one folder with the
//! same layout the engine uses (`crates/veil-engine/src/paths.rs`), so a dev
//! run of the app talks to a sandboxed engine and never touches the real
//! `%APPDATA%\Veil` / `%LOCALAPPDATA%\Veil`. The engine the app spawns inherits
//! the variable.

use std::path::PathBuf;

pub const HOME_ENV: &str = "VEIL_HOME";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    /// `EngineInfo` (pipe + token) written by the running engine.
    pub engine_info: PathBuf,
    /// `InstallManifest` (engine and mod locations).
    pub install_manifest: PathBuf,
    /// Folder holding config.json (opened from Privacy & about).
    pub config_dir: PathBuf,
    /// Local logs.
    pub logs: PathBuf,
    /// Downloaded updates (`pending.json`, `VeilSetup-<version>.exe`).
    pub updates: PathBuf,
    /// There while Veil is turned off (`off.json`, see `crate::power`).
    pub off_marker: PathBuf,
}

impl AppPaths {
    pub fn from_env() -> Self {
        Self::resolve(
            std::env::var_os(HOME_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
        )
    }

    pub fn resolve(home: Option<PathBuf>) -> Self {
        match home {
            Some(dir) => Self {
                engine_info: dir.join("engine.json"),
                install_manifest: dir.join("install.json"),
                config_dir: dir.clone(),
                logs: dir.join("logs"),
                updates: dir.join("updates"),
                off_marker: dir.join("off.json"),
            },
            None => {
                use veil_protocol::paths as p;
                Self {
                    engine_info: p::engine_info_path(),
                    install_manifest: p::install_manifest_path(),
                    config_dir: p::roaming_dir(),
                    logs: p::logs_dir(),
                    updates: p::local_dir().join("updates"),
                    off_marker: p::off_marker_path(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_matches_the_engine_layout() {
        let p = AppPaths::resolve(Some(PathBuf::from(r"C:\tmp\veil-dev")));
        assert_eq!(p.engine_info, PathBuf::from(r"C:\tmp\veil-dev\engine.json"));
        assert_eq!(
            p.install_manifest,
            PathBuf::from(r"C:\tmp\veil-dev\install.json")
        );
        assert_eq!(p.config_dir, PathBuf::from(r"C:\tmp\veil-dev"));
        assert_eq!(p.logs, PathBuf::from(r"C:\tmp\veil-dev\logs"));
        assert_eq!(p.updates, PathBuf::from(r"C:\tmp\veil-dev\updates"));
        assert_eq!(p.off_marker, PathBuf::from(r"C:\tmp\veil-dev\off.json"));
    }

    #[test]
    fn default_is_the_per_user_folders() {
        let p = AppPaths::resolve(None);
        assert_eq!(p.engine_info, veil_protocol::paths::engine_info_path());
        assert_eq!(p.config_dir, veil_protocol::paths::roaming_dir());
        assert_eq!(p.updates, veil_protocol::paths::local_dir().join("updates"));
        assert_eq!(p.off_marker, veil_protocol::paths::off_marker_path());
    }
}
