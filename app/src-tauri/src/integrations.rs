//! The Integrations page: Discord installs via veil-inject. Everything here is
//! blocking file work, so the commands run it on the blocking pool.

use std::path::PathBuf;

use serde::Serialize;
use veil_inject::{DiscordInstall, InjectError, InstallStatus, IntegrationState, OtherMod};
use veil_protocol::DiscordChannel;

use crate::error::CallError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordIntegration {
    pub channel: DiscordChannel,
    pub name: &'static str,
    pub version: String,
    /// The user wants Veil in this install (IntegrationState).
    pub enabled: bool,
    pub injected: bool,
    pub loader_valid: bool,
    pub running: bool,
    /// discord_desktop_core is installed (Veil has somewhere to inject).
    pub core_found: bool,
    pub other_mods: Vec<String>,
}

pub fn channel_name(channel: DiscordChannel) -> &'static str {
    match channel {
        DiscordChannel::Stable => "Discord",
        DiscordChannel::Ptb => "Discord PTB",
        DiscordChannel::Canary => "Discord Canary",
        DiscordChannel::Development => "Discord Development",
        DiscordChannel::Unknown => "Discord (other)",
    }
}

pub fn channel_key(channel: DiscordChannel) -> String {
    serde_json::to_value(channel)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

/// Mod ids for the UI. Unknown loaders are reported without their path.
pub fn mod_id(m: &OtherMod) -> &'static str {
    match m {
        OtherMod::Vencord => "vencord",
        OtherMod::Equicord => "equicord",
        OtherMod::BetterDiscord => "betterdiscord",
        OtherMod::Replugged => "replugged",
        OtherMod::Unknown(_) => "unknown",
    }
}

pub fn to_dto(status: &InstallStatus, enabled: bool) -> DiscordIntegration {
    let mut other_mods: Vec<String> = status
        .other_mods
        .iter()
        .map(|m| mod_id(m).to_string())
        .collect();
    other_mods.dedup();
    DiscordIntegration {
        channel: status.install.channel,
        name: channel_name(status.install.channel),
        version: status.install.version.clone(),
        enabled,
        injected: status.injected,
        loader_valid: status.loader_valid,
        running: status.running,
        core_found: status.install.core_index.is_some(),
        other_mods,
    }
}

pub fn inject_error(e: InjectError) -> CallError {
    match e {
        InjectError::DiscordRunning => CallError::new(
            "discord_running",
            "Discord is running. Close it and try again.",
        ),
        InjectError::NotFound => CallError::new("not_found", "That Discord install wasn't found."),
        InjectError::EngineBusy => CallError::new("busy", "Finish your stream first."),
        InjectError::Io { .. } => CallError::new(
            "failed",
            "Veil couldn't change Discord's files. Check that Discord is installed for this Windows account.",
        ),
        // The detail can include file paths; keep it out of the UI.
        InjectError::Other(_) => CallError::new(
            "failed",
            "Veil couldn't update Discord. Try Repair, or reinstall Veil.",
        ),
    }
}

fn find(channel: DiscordChannel) -> Result<DiscordInstall, CallError> {
    veil_inject::find_installs()
        .into_iter()
        .find(|i| i.channel == channel)
        .ok_or_else(|| inject_error(InjectError::NotFound))
}

fn mod_main_js() -> Result<PathBuf, CallError> {
    let missing = || {
        CallError::new(
            "mod_missing",
            "Veil's Discord files weren't found. Reinstall Veil to fix this.",
        )
    };
    let manifest = crate::engine_path::read_install_manifest().ok_or_else(missing)?;
    let main = manifest.mod_dir.join("main.js");
    if main.is_file() {
        Ok(main)
    } else {
        Err(missing())
    }
}

fn current(channel: DiscordChannel) -> Result<DiscordIntegration, CallError> {
    let install = find(channel)?;
    let state = IntegrationState::load();
    Ok(to_dto(
        &veil_inject::status(&install),
        state.discord_enabled(channel),
    ))
}

pub fn list() -> Vec<DiscordIntegration> {
    let state = IntegrationState::load();
    veil_inject::find_installs()
        .iter()
        .map(|i| to_dto(&veil_inject::status(i), state.discord_enabled(i.channel)))
        .collect()
}

/// A sandboxed dev run (`VEIL_HOME`) never edits the real Discord installs.
fn not_sandboxed(sandboxed: bool) -> Result<(), CallError> {
    if sandboxed {
        Err(CallError::new(
            "sandboxed",
            "This is a sandboxed dev run (VEIL_HOME is set), so Veil won't change your real Discord.",
        ))
    } else {
        Ok(())
    }
}

pub fn sandboxed() -> bool {
    std::env::var_os(crate::paths::HOME_ENV).is_some_and(|v| !v.is_empty())
}

pub fn set_enabled(
    channel: DiscordChannel,
    enabled: bool,
) -> Result<DiscordIntegration, CallError> {
    not_sandboxed(sandboxed())?;
    if enabled {
        enable(channel)?;
    } else {
        let install = find(channel)?;
        // Save "off" first so the engine's background repair can't put the
        // line back between the two steps.
        let mut state = IntegrationState::load();
        state.discord.insert(channel_key(channel), false);
        state.save().map_err(inject_error)?;
        veil_inject::uninject(&install).map_err(inject_error)?;
    }
    tracing::info!(channel = %channel_key(channel), enabled, "discord integration changed");
    current(channel)
}

/// Repair = turn it on again (re-adds a missing or stale loader line).
pub fn repair(channel: DiscordChannel) -> Result<DiscordIntegration, CallError> {
    not_sandboxed(sandboxed())?;
    enable(channel)?;
    tracing::info!(channel = %channel_key(channel), "discord integration repaired");
    current(channel)
}

/// Enable and inject one install with the same code VeilSetup and veil-cli
/// use (`install::integrate_discord`), so all three behave the same.
fn enable(channel: DiscordChannel) -> Result<(), CallError> {
    use veil_inject::install::{DiscordAction, Host, Target, integrate_discord};
    // integrate_discord doesn't touch the registry; an in-memory one makes
    // that explicit.
    let registry = veil_inject::registry::MemoryRegistry::default();
    let host = Host {
        registry: &registry,
        processes: &veil_inject::SystemProcesses,
    };
    let reports = integrate_discord(&Target::system(), host, &mod_main_js()?, &[channel])
        .map_err(inject_error)?;
    match reports.into_iter().next().map(|r| r.action) {
        None => Err(inject_error(InjectError::NotFound)),
        Some(DiscordAction::Failed(_)) => {
            tracing::warn!(channel = %channel_key(channel), "discord inject failed");
            Err(CallError::new(
                "failed",
                "Veil couldn't add itself to Discord. Try Repair, or reinstall Veil.",
            ))
        }
        // Injected, already there, or skipped until Discord finishes installing
        // (the engine's background repair adds it then).
        Some(_) => Ok(()),
    }
}

pub fn restart_discord(channel: DiscordChannel) -> Result<(), CallError> {
    not_sandboxed(sandboxed())?;
    let install = find(channel)?;
    veil_inject::close_discord(&install).map_err(inject_error)?;
    veil_inject::start_discord(&install).map_err(inject_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> InstallStatus {
        InstallStatus {
            install: DiscordInstall {
                channel: DiscordChannel::Ptb,
                root: PathBuf::from(r"C:\fake\DiscordPTB"),
                app_dir: PathBuf::from(r"C:\fake\DiscordPTB\app-1.0.1"),
                version: "1.0.1".into(),
                core_index: Some(PathBuf::from(r"C:\fake\index.js")),
            },
            injected: true,
            loader_valid: false,
            other_mods: vec![
                OtherMod::Vencord,
                OtherMod::Unknown(r"C:\fake\loader".into()),
            ],
            running: true,
        }
    }

    #[test]
    fn dto_shape() {
        let v = serde_json::to_value(to_dto(&status(), true)).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "channel": "ptb",
                "name": "Discord PTB",
                "version": "1.0.1",
                "enabled": true,
                "injected": true,
                "loaderValid": false,
                "running": true,
                "coreFound": true,
                "otherMods": ["vencord", "unknown"],
            })
        );
    }

    #[test]
    fn sandboxed_runs_refuse_discord_changes() {
        assert_eq!(not_sandboxed(true).unwrap_err().code, "sandboxed");
        assert!(not_sandboxed(false).is_ok());
    }

    #[test]
    fn names_and_keys() {
        assert_eq!(channel_name(DiscordChannel::Stable), "Discord");
        assert_eq!(channel_name(DiscordChannel::Canary), "Discord Canary");
        assert_eq!(channel_key(DiscordChannel::Development), "development");
        assert_eq!(mod_id(&OtherMod::BetterDiscord), "betterdiscord");
    }

    #[test]
    fn errors_are_friendly() {
        assert_eq!(
            inject_error(InjectError::DiscordRunning).code,
            "discord_running"
        );
        assert_eq!(inject_error(InjectError::NotFound).code, "not_found");
        let io = inject_error(InjectError::Io {
            path: PathBuf::from(r"C:\Users\someone\secret"),
            source: std::io::Error::other("x"),
        });
        assert_eq!(io.code, "failed");
        assert!(!io.message.contains("someone"));
        let other = inject_error(InjectError::Other(r"bad text (C:\Users\someone\x)".into()));
        assert_eq!(other.code, "failed");
        assert!(!other.message.contains("someone"));
    }
}
