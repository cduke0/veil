//! `status` and `doctor`: what's installed, where Veil is loaded, which other
//! mods are present, whether the engine answers, whether settings are valid.
//! Read-only. Never prints settings content (word lists etc.).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use veil_core::config::Config;
use veil_inject::install::{self, Target};
use veil_inject::registry::{RUN_KEY, RUN_VALUE};
use veil_inject::{
    DiscordInstall, InstallStatus, IntegrationState, OtherMod, channel_label, fsx, mods,
};
use veil_protocol::paths::InstallManifest;

use crate::context::Ctx;
use crate::engine::{self, EngineProbe};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordState {
    #[serde(flatten)]
    pub status: InstallStatus,
    /// The user wants Veil in this install.
    pub enabled: bool,
    /// Where Veil's line points, if present.
    pub loader_target: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub cli_version: String,
    pub installed: Option<InstallManifest>,
    pub background_repair: Option<String>,
    pub engine: EngineProbe,
    pub discord: Vec<DiscordState>,
}

pub fn overview(ctx: &Ctx) -> Overview {
    let t = &ctx.target;
    let state = IntegrationState::load_from(&t.integrations_path());
    let discord = veil_inject::find_installs_in(&t.discord_base)
        .into_iter()
        .map(|i| DiscordState {
            enabled: state.discord_enabled(i.channel),
            loader_target: veil_inject::loader_target(&i),
            status: veil_inject::status_with(&i, ctx.processes.as_ref()),
        })
        .collect();
    Overview {
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        installed: install::installed(t),
        background_repair: ctx.registry.get_string(RUN_KEY, RUN_VALUE),
        engine: engine::probe(&t.engine_info_path(), Duration::from_secs(2)),
        discord,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: String,
    pub level: Level,
    pub message: String,
}

fn check(id: impl Into<String>, level: Level, message: impl Into<String>) -> Check {
    Check {
        id: id.into(),
        level,
        message: message.into(),
    }
}

fn channel_id(i: &DiscordInstall) -> String {
    IntegrationState::channel_key(i.channel)
}

fn file_check(id: &str, what: &str, path: &Path) -> Check {
    if path.is_file() {
        check(id, Level::Ok, format!("{what}: {}", path.display()))
    } else {
        check(
            id,
            Level::Fail,
            format!("{what} is missing: {}", path.display()),
        )
    }
}

fn install_checks(t: &Target, ov: &Overview, out: &mut Vec<Check>) {
    let Some(m) = &ov.installed else {
        if t.manifest_path().exists() {
            out.push(check(
                "install.manifest",
                Level::Fail,
                format!(
                    "{} is unreadable; reinstall Veil",
                    t.manifest_path().display()
                ),
            ));
        } else {
            out.push(check(
                "install.manifest",
                Level::Warn,
                "Veil isn't installed (no install.json). Run VeilSetup.exe or `veil-cli install`.",
            ));
        }
        return;
    };
    out.push(check(
        "install.manifest",
        Level::Ok,
        format!(
            "Veil {} installed{}",
            m.version,
            if m.dev {
                " (dev: points into a source checkout)"
            } else {
                ""
            }
        ),
    ));
    out.push(file_check("install.engine", "Engine", &m.engine_path));
    out.push(file_check("install.cli", "CLI", &m.cli_path));
    match &m.app_path {
        Some(app) => out.push(file_check("install.app", "App", app)),
        None => out.push(check(
            "install.app",
            Level::Info,
            "The Veil app isn't part of this install",
        )),
    }
    let missing: Vec<&str> = install::MOD_REQUIRED
        .iter()
        .copied()
        .filter(|f| !m.mod_dir.join(f).is_file())
        .collect();
    if missing.is_empty() {
        out.push(check(
            "install.mod",
            Level::Ok,
            format!("Discord mod bundle: {}", m.mod_dir.display()),
        ));
    } else {
        out.push(check(
            "install.mod",
            Level::Fail,
            format!(
                "Discord mod bundle in {} is missing {}",
                m.mod_dir.display(),
                missing.join(", ")
            ),
        ));
    }
    if m.version != ov.cli_version {
        out.push(check(
            "install.version",
            Level::Warn,
            format!(
                "install.json says {} but this CLI is {}",
                m.version, ov.cli_version
            ),
        ));
    }
    if !m.dev {
        match &ov.background_repair {
            Some(cmd) if cmd.to_lowercase().contains(&m.engine_path.display().to_string().to_lowercase()) => {
                out.push(check(
                    "install.background",
                    Level::Ok,
                    "Repair after Discord updates runs at login",
                ))
            }
            Some(_) => out.push(check(
                "install.background",
                Level::Warn,
                "The launch-at-login entry points at a different engine; run `veil-cli install` again",
            )),
            None => out.push(check(
                "install.background",
                Level::Warn,
                "Repair after Discord updates isn't registered to run at login",
            )),
        }
    }
}

fn discord_checks(ov: &Overview, out: &mut Vec<Check>) {
    if ov.discord.is_empty() {
        out.push(check(
            "discord",
            Level::Info,
            "No Discord install found (Stable, PTB, Canary or Development)",
        ));
        return;
    }
    let expected = ov.installed.as_ref().map(|m| m.mod_dir.join("main.js"));
    for d in &ov.discord {
        let i = &d.status.install;
        let id = format!("discord.{}", channel_id(i));
        let name = format!("{} {}", channel_label(i.channel), i.version);
        let (level, msg) = if i.core_index.is_none() {
            (
                Level::Warn,
                format!("{name}: Discord hasn't finished installing (no core module yet)"),
            )
        } else if d.status.injected && !d.status.loader_valid {
            (
                Level::Fail,
                format!("{name}: Veil's loader points at a missing file; run `veil-cli repair`"),
            )
        } else if d.status.injected {
            let points_elsewhere = match (&d.loader_target, &expected) {
                (Some(t), Some(e)) => !fsx::same_path(t, e),
                _ => false,
            };
            if !d.enabled {
                (
                    Level::Warn,
                    format!("{name}: Veil is loaded but the integration is switched off"),
                )
            } else if points_elsewhere {
                (
                    Level::Warn,
                    format!(
                        "{name}: Veil loads from a different folder than install.json; run `veil-cli repair`"
                    ),
                )
            } else {
                (Level::Ok, format!("{name}: Veil is set up"))
            }
        } else if d.enabled {
            (
                Level::Fail,
                format!(
                    "{name}: Veil's loader line is missing (Discord updated?); run `veil-cli repair`"
                ),
            )
        } else {
            (Level::Info, format!("{name}: Discord integration is off"))
        };
        out.push(check(id.clone(), level, msg));

        if !d.status.other_mods.is_empty() {
            let names: Vec<String> = d.status.other_mods.iter().map(mods::display_name).collect();
            let unknown = d
                .status
                .other_mods
                .iter()
                .any(|m| matches!(m, OtherMod::Unknown(_)));
            out.push(check(
                format!("{id}.mods"),
                if unknown { Level::Warn } else { Level::Info },
                if unknown {
                    format!(
                        "Other mods: {}. Veil's line is still added; if Discord misbehaves, try without the unknown loader.",
                        names.join(", ")
                    )
                } else {
                    format!("Other mods: {} (works alongside Veil)", names.join(", "))
                },
            ));
        }
        if d.status.running {
            out.push(check(
                format!("{id}.running"),
                Level::Info,
                format!("{name} is running"),
            ));
        }
    }
}

fn engine_check(ov: &Overview) -> Check {
    let e = &ov.engine;
    if !e.running {
        return check(
            "engine",
            Level::Info,
            e.problem
                .clone()
                .unwrap_or_else(|| "engine not running".into()),
        );
    }
    let version = e.version.clone().unwrap_or_default();
    match &e.health {
        Some(h) if h.ok => check(
            "engine",
            Level::Ok,
            format!("Engine {version} is running and healthy"),
        ),
        Some(h) => {
            let failing: Vec<&str> = h
                .checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| c.id.as_str())
                .collect();
            check(
                "engine",
                Level::Warn,
                format!(
                    "Engine {version} is running; failing checks: {}",
                    failing.join(", ")
                ),
            )
        }
        None => check(
            "engine",
            Level::Warn,
            format!("Engine {version} is running but didn't report its health"),
        ),
    }
}

/// Validates `config.json` without ever printing its content.
pub fn config_check(path: &Path) -> Check {
    let raw = match std::fs::read(path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return check(
                "config",
                Level::Ok,
                "No settings saved yet (defaults apply)",
            );
        }
        Err(_) => {
            return check(
                "config",
                Level::Fail,
                format!("Couldn't read {}", path.display()),
            );
        }
    };
    match serde_json::from_slice::<Config>(&raw) {
        Ok(cfg) => {
            let mut clean = cfg.clone();
            clean.sanitize();
            if clean == cfg {
                check("config", Level::Ok, "Settings are valid")
            } else {
                check(
                    "config",
                    Level::Warn,
                    "Some settings are out of range and will be adjusted when Veil loads them",
                )
            }
        }
        // Only the position and kind of error: serde's message can quote content.
        Err(e) => check(
            "config",
            Level::Fail,
            format!(
                "{} isn't valid ({:?} error at line {}, column {}); Veil will use defaults",
                path.display(),
                e.classify(),
                e.line(),
                e.column()
            ),
        ),
    }
}

pub fn doctor(ctx: &Ctx, ov: &Overview) -> Vec<Check> {
    let mut out = Vec::new();
    install_checks(&ctx.target, ov, &mut out);
    discord_checks(ov, &mut out);
    out.push(engine_check(ov));
    out.push(config_check(&ctx.target.config_path()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_check_levels_and_privacy() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        assert_eq!(config_check(&p).level, Level::Ok);
        std::fs::write(&p, br#"{"personalWords":["SecretSuburb"],"enabled":true}"#).unwrap();
        assert_eq!(config_check(&p).level, Level::Ok);
        // Out of range values are a warning.
        std::fs::write(&p, br#"{"stream":{"holdbackMs":99999}}"#).unwrap();
        assert_eq!(config_check(&p).level, Level::Warn);
        // A type error must not echo the user's words.
        std::fs::write(&p, br#"{"personalWords":"SecretSuburb"}"#).unwrap();
        let c = config_check(&p);
        assert_eq!(c.level, Level::Fail);
        assert!(!c.message.contains("SecretSuburb"), "{}", c.message);
        std::fs::write(&p, b"{ broken").unwrap();
        assert_eq!(config_check(&p).level, Level::Fail);
    }
}
