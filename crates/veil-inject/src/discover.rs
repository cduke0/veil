//! Finding Discord installs under `%LOCALAPPDATA%`.
//!
//! A Squirrel install root holds `Update.exe` and one or more `app-<version>`
//! folders. Veil targets the newest `app-*` (by numeric version) that has the
//! channel's exe and `modules\discord_desktop_core-<n>\discord_desktop_core\index.js`.
//! If no version has the core module yet, the newest version with the exe is
//! reported with `core_index: None`. A root with no usable `app-*` at all
//! (half-installed or uninstalled leftovers) is ignored.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{DiscordChannel, DiscordInstall};

/// Every channel Veil supports: root folder name under `%LOCALAPPDATA%` and exe name.
pub const CHANNELS: [(DiscordChannel, &str, &str); 4] = [
    (DiscordChannel::Stable, "Discord", "Discord.exe"),
    (DiscordChannel::Ptb, "DiscordPTB", "DiscordPTB.exe"),
    (DiscordChannel::Canary, "DiscordCanary", "DiscordCanary.exe"),
    (
        DiscordChannel::Development,
        "DiscordDevelopment",
        "DiscordDevelopment.exe",
    ),
];

/// The root folder name for a channel (`Discord`, `DiscordPTB`, ...).
pub fn channel_folder(channel: DiscordChannel) -> Option<&'static str> {
    CHANNELS
        .iter()
        .find(|(c, _, _)| *c == channel)
        .map(|(_, f, _)| *f)
}

/// The exe name for a channel (`Discord.exe`, `DiscordPTB.exe`, ...).
pub fn channel_exe(channel: DiscordChannel) -> Option<&'static str> {
    CHANNELS
        .iter()
        .find(|(c, _, _)| *c == channel)
        .map(|(_, _, e)| *e)
}

/// Human name, e.g. "Discord PTB".
pub fn channel_label(channel: DiscordChannel) -> &'static str {
    match channel {
        DiscordChannel::Stable => "Discord",
        DiscordChannel::Ptb => "Discord PTB",
        DiscordChannel::Canary => "Discord Canary",
        DiscordChannel::Development => "Discord Development",
        DiscordChannel::Unknown => "Discord (unknown build)",
    }
}

/// `%LOCALAPPDATA%`, where Discord installs live.
pub fn default_base() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// A dotted numeric version, compared component by component (missing
/// components count as 0, so "1.0" == "1.0.0").
#[derive(Debug, Clone)]
pub struct Version(pub Vec<u64>);

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Version {
    /// "1.0.9271" -> [1, 0, 9271]. Each component's leading digits count;
    /// returns None if the first component has none.
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<u64> = s
            .split('.')
            .map(|p| {
                let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<u64>().ok()
            })
            .collect::<Option<Vec<u64>>>()?;
        if parts.is_empty() {
            None
        } else {
            Some(Self(parts))
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.0.len().max(other.0.len());
        for i in 0..n {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `app-<version>` folders under a root, newest first.
pub fn app_dirs(root: &Path) -> Vec<(Version, PathBuf)> {
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(Version, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = name.strip_prefix("app-").and_then(Version::parse)?;
            Some((v, e.path()))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

/// The newest `modules\discord_desktop_core-<n>\discord_desktop_core\index.js`
/// in an app folder (a bare `discord_desktop_core` counts as n = 0).
pub fn core_index(app_dir: &Path) -> Option<PathBuf> {
    core_indexes(app_dir).into_iter().next()
}

/// Every desktop_core index.js in an app folder, newest module first.
pub fn core_indexes(app_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(app_dir.join("modules")) else {
        return Vec::new();
    };
    let mut found: Vec<(u64, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = if name == "discord_desktop_core" {
                0
            } else {
                name.strip_prefix("discord_desktop_core-")?.parse().ok()?
            };
            let index = e.path().join("discord_desktop_core").join("index.js");
            index.is_file().then_some((n, index))
        })
        .collect();
    found.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    found.into_iter().map(|(_, p)| p).collect()
}

/// The `version` from `resources\build_info.json`, if present.
fn build_info_version(app_dir: &Path) -> Option<String> {
    let raw = fs::read(app_dir.join("resources").join("build_info.json")).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let s = v.get("version")?.as_str()?.trim();
    Version::parse(s).map(|_| s.to_string())
}

/// The install of one channel under `root`, or None if it isn't usable.
pub fn find_install_at(root: &Path, channel: DiscordChannel) -> Option<DiscordInstall> {
    let exe = channel_exe(channel)?;
    let candidates: Vec<(Version, PathBuf)> = app_dirs(root)
        .into_iter()
        .filter(|(_, dir)| dir.join(exe).is_file())
        .collect();
    let (chosen, core) = candidates
        .iter()
        .find_map(|(v, dir)| core_index(dir).map(|c| ((v, dir), Some(c))))
        .or_else(|| candidates.first().map(|(v, d)| ((v, d), None)))?;
    let (version, app_dir) = chosen;
    let version = build_info_version(app_dir).unwrap_or_else(|| {
        version
            .0
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".")
    });
    Some(DiscordInstall {
        channel,
        root: root.to_path_buf(),
        app_dir: app_dir.clone(),
        version,
        core_index: core,
    })
}

/// Every usable Discord install under `base` (normally `%LOCALAPPDATA%`).
pub fn find_installs_in(base: &Path) -> Vec<DiscordInstall> {
    CHANNELS
        .iter()
        .filter_map(|(channel, folder, _)| find_install_at(&base.join(folder), *channel))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::DiscordFixture;

    #[test]
    fn version_ordering_is_numeric() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("1.0.10") > v("1.0.9"));
        assert!(v("1.0.9271") > v("1.0.9270"));
        assert!(v("2") > v("1.9.9"));
        assert_eq!(v("1.0"), v("1.0.0"));
        assert_eq!(v("1.0.9-beta").0, vec![1, 0, 9]);
        assert!(Version::parse("abc").is_none());
        assert!(Version::parse("1..2").is_none());
    }

    #[test]
    fn finds_all_four_channels() {
        let fx = DiscordFixture::temp();
        for (c, ..) in CHANNELS {
            fx.install(c, "1.0.100");
        }
        let found = find_installs_in(fx.base());
        assert_eq!(found.len(), 4);
        assert_eq!(
            found.iter().map(|i| i.channel).collect::<Vec<_>>(),
            vec![
                DiscordChannel::Stable,
                DiscordChannel::Ptb,
                DiscordChannel::Canary,
                DiscordChannel::Development
            ]
        );
        for i in &found {
            assert!(i.core_index.as_ref().unwrap().is_file());
            assert_eq!(i.version, "1.0.100");
        }
    }

    #[test]
    fn picks_newest_app_and_core_module_numerically() {
        let fx = DiscordFixture::temp();
        fx.install(DiscordChannel::Stable, "1.0.9");
        let newest = fx.install(DiscordChannel::Stable, "1.0.10");
        fx.add_core_module(&newest, 3);
        fx.add_core_module(&newest, 12);
        let i = find_install_at(&fx.root(DiscordChannel::Stable), DiscordChannel::Stable).unwrap();
        assert_eq!(i.version, "1.0.10");
        assert!(i.app_dir.ends_with("app-1.0.10"));
        assert!(
            i.core_index
                .unwrap()
                .to_string_lossy()
                .contains("discord_desktop_core-12")
        );
    }

    #[test]
    fn version_prefers_build_info() {
        let fx = DiscordFixture::temp();
        let app = fx.install(DiscordChannel::Ptb, "1.0.50");
        fs::write(
            app.join("resources").join("build_info.json"),
            r#"{"releaseChannel":"ptb","version":"1.0.51"}"#,
        )
        .unwrap();
        let i = find_install_at(&fx.root(DiscordChannel::Ptb), DiscordChannel::Ptb).unwrap();
        assert_eq!(i.version, "1.0.51");
    }

    #[test]
    fn ignores_half_installed_roots() {
        let fx = DiscordFixture::temp();
        // Only Update.exe and a log (leftover after uninstall).
        let canary = fx.root(DiscordChannel::Canary);
        fs::create_dir_all(&canary).unwrap();
        fs::write(canary.join("Update.exe"), b"stub").unwrap();
        fs::write(canary.join("SquirrelSetup.log"), b"log").unwrap();
        // An empty app folder (interrupted install).
        let ptb = fx.root(DiscordChannel::Ptb);
        fs::create_dir_all(ptb.join("app-1.0.1")).unwrap();
        fs::write(ptb.join("Update.exe"), b"stub").unwrap();
        assert!(find_installs_in(fx.base()).is_empty());
    }

    #[test]
    fn skips_newer_but_incomplete_app_folder() {
        let fx = DiscordFixture::temp();
        fx.install(DiscordChannel::Stable, "1.0.200");
        // Discord is mid-update: the new folder has the exe but no core module yet.
        let root = fx.root(DiscordChannel::Stable);
        let partial = root.join("app-1.0.201");
        fs::create_dir_all(&partial).unwrap();
        fs::write(partial.join("Discord.exe"), b"stub").unwrap();
        // And an even newer empty folder.
        fs::create_dir_all(root.join("app-1.0.202")).unwrap();
        let i = find_install_at(&root, DiscordChannel::Stable).unwrap();
        assert_eq!(i.version, "1.0.200");
        assert!(i.core_index.is_some());
    }

    #[test]
    fn reports_install_without_core_module() {
        let fx = DiscordFixture::temp();
        let root = fx.root(DiscordChannel::Development);
        let app = root.join("app-1.0.7");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("DiscordDevelopment.exe"), b"stub").unwrap();
        let i = find_install_at(&root, DiscordChannel::Development).unwrap();
        assert_eq!(i.core_index, None);
        assert_eq!(i.version, "1.0.7");
    }
}
