//! Where the engine reads and writes. Defaults come from
//! `veil_protocol::paths`; setting `VEIL_HOME` puts config.json, engine.json,
//! off.json, install.json, vault.dat, lock.json, logs\, reports\ and lifetime.json in
//! that one folder instead (dev runs and tests never touch the real
//! `%APPDATA%\Veil` / `%LOCALAPPDATA%\Veil`).

use std::path::{Path, PathBuf};

/// Environment variable that redirects every engine path into one folder.
pub const HOME_ENV: &str = "VEIL_HOME";

/// The four per-user Discord install roots under `%LOCALAPPDATA%`.
pub const DISCORD_ROOT_NAMES: [&str; 4] = [
    "Discord",
    "DiscordPTB",
    "DiscordCanary",
    "DiscordDevelopment",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnginePaths {
    /// The user's settings (`Config`).
    pub config: PathBuf,
    /// `EngineInfo` (pipe + token) written while the engine runs.
    pub engine_info: PathBuf,
    /// Present while the user has turned Veil off: the engine won't start.
    pub off_marker: PathBuf,
    /// `InstallManifest` written by setup (where the mod bundle lives).
    pub install_manifest: PathBuf,
    /// Rolling engine logs.
    pub logs: PathBuf,
    /// The secrets vault (DPAPI-locked, see `crate::vault`).
    pub vault: PathBuf,
    /// Stream reports, one JSON file each.
    pub reports: PathBuf,
    /// The lifetime counter.
    pub lifetime: PathBuf,
    /// The PIN lock (a slow salted hash of the PIN; see `crate::lock`).
    pub lock: PathBuf,
    /// Set when everything was redirected into one folder.
    pub sandbox: Option<PathBuf>,
}

impl EnginePaths {
    /// `VEIL_HOME` if set, otherwise the real per-user locations.
    pub fn from_env() -> Self {
        match std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            Some(home) => Self::under(PathBuf::from(home)),
            None => Self::system(),
        }
    }

    pub fn system() -> Self {
        use veil_protocol::paths as p;
        Self {
            config: p::config_path(),
            engine_info: p::engine_info_path(),
            off_marker: p::off_marker_path(),
            install_manifest: p::install_manifest_path(),
            logs: p::logs_dir(),
            vault: p::vault_path(),
            reports: p::reports_dir(),
            lifetime: p::lifetime_path(),
            lock: p::lock_path(),
            sandbox: None,
        }
    }

    /// Everything inside `dir`.
    pub fn under(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            config: dir.join("config.json"),
            engine_info: dir.join("engine.json"),
            off_marker: dir.join("off.json"),
            install_manifest: dir.join("install.json"),
            logs: dir.join("logs"),
            vault: dir.join("vault.dat"),
            reports: dir.join("reports"),
            lifetime: dir.join("lifetime.json"),
            lock: dir.join("lock.json"),
            sandbox: Some(dir),
        }
    }

    /// Suffix for per-user kernel object names (single-instance mutex,
    /// shutdown event), so a sandboxed engine can run next to the real one.
    pub fn instance_tag(&self) -> String {
        match &self.sandbox {
            None => String::new(),
            Some(dir) => {
                let key = dir.to_string_lossy().to_lowercase();
                format!("-{:016x}", crate::fnv64(key.as_bytes()))
            }
        }
    }

    /// Name of the per-session mutex that keeps one engine per user session.
    pub fn instance_mutex_name(&self) -> String {
        format!("Local\\VeilEngine.Instance{}", self.instance_tag())
    }

    /// Name of the event that asks a running engine to shut down cleanly.
    pub fn shutdown_event_name(&self) -> String {
        format!("Local\\VeilEngine.Shutdown{}", self.instance_tag())
    }
}

/// Discord install roots to watch for updates (`%LOCALAPPDATA%\Discord`, ...).
pub fn discord_roots(local_appdata: &Path) -> Vec<PathBuf> {
    DISCORD_ROOT_NAMES
        .iter()
        .map(|n| local_appdata.join(n))
        .collect()
}

/// `%LOCALAPPDATA%`, if set.
pub fn local_appdata() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_puts_everything_in_one_folder() {
        let p = EnginePaths::under("C:\\tmp\\veil-test");
        assert_eq!(p.config, PathBuf::from("C:\\tmp\\veil-test\\config.json"));
        assert_eq!(
            p.engine_info,
            PathBuf::from("C:\\tmp\\veil-test\\engine.json")
        );
        assert_eq!(p.off_marker, PathBuf::from("C:\\tmp\\veil-test\\off.json"));
        assert_eq!(p.logs, PathBuf::from("C:\\tmp\\veil-test\\logs"));
        assert_eq!(p.vault, PathBuf::from("C:\\tmp\\veil-test\\vault.dat"));
        assert_eq!(p.reports, PathBuf::from("C:\\tmp\\veil-test\\reports"));
        assert_eq!(
            p.lifetime,
            PathBuf::from("C:\\tmp\\veil-test\\lifetime.json")
        );
        assert_eq!(p.lock, PathBuf::from("C:\\tmp\\veil-test\\lock.json"));
        assert!(p.instance_tag().starts_with('-'));
        assert_eq!(
            p.instance_tag(),
            EnginePaths::under("c:\\TMP\\veil-test").instance_tag()
        );
    }

    #[test]
    fn system_paths_have_no_tag() {
        let p = EnginePaths::system();
        assert_eq!(p.instance_tag(), "");
        assert_eq!(p.instance_mutex_name(), "Local\\VeilEngine.Instance");
        assert!(p.config.ends_with("Veil\\config.json") || p.config.ends_with("Veil/config.json"));
        // The vault stays on this PC: %LOCALAPPDATA%, next to engine.json.
        assert_eq!(p.vault.parent(), p.engine_info.parent());
        assert!(p.vault.ends_with("vault.dat"));
        assert_eq!(p.off_marker.parent(), p.engine_info.parent());
    }

    #[test]
    fn discord_roots_cover_every_channel() {
        let roots = discord_roots(Path::new("C:\\Users\\x\\AppData\\Local"));
        assert_eq!(roots.len(), 4);
        assert!(roots[2].ends_with("DiscordCanary"));
    }
}
