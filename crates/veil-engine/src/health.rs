//! Health checks: what `health.check` returns and the `health` event carries.
//!
//! The engine aggregates: capture pipeline, output window, sensing (plus the
//! per-source checks veil-sense reports), heartbeats while a session runs,
//! hotkey registrations, each attached Discord's self-test, the Discord
//! integration state on disk, and the settings file. `ok` is false only when
//! a **critical** check fails (Veil can't protect right now).

use veil_protocol::{Check, DiscordChannel, HealthReport};

pub fn check(id: impl Into<String>, ok: bool, critical: bool, message: impl Into<String>) -> Check {
    Check {
        id: id.into(),
        ok,
        critical,
        message: message.into(),
    }
}

pub fn report(checks: Vec<Check>) -> HealthReport {
    HealthReport {
        ok: checks.iter().filter(|c| c.critical).all(|c| c.ok),
        checks,
    }
}

pub fn channel_id(c: DiscordChannel) -> &'static str {
    match c {
        DiscordChannel::Stable => "stable",
        DiscordChannel::Ptb => "ptb",
        DiscordChannel::Canary => "canary",
        DiscordChannel::Development => "development",
        DiscordChannel::Unknown => "unknown",
    }
}

pub fn channel_label(c: DiscordChannel) -> &'static str {
    match c {
        DiscordChannel::Stable => "Discord",
        DiscordChannel::Ptb => "Discord PTB",
        DiscordChannel::Canary => "Discord Canary",
        DiscordChannel::Development => "Discord Development",
        DiscordChannel::Unknown => "Discord",
    }
}

/// Reads the Discord integration state (installs, loader line) for health.
pub trait IntegrationProbe: Send + Sync {
    fn checks(&self) -> Vec<Check>;
}

/// The real thing: veil-inject's install discovery and status (read-only).
#[derive(Debug, Default, Clone, Copy)]
pub struct RealIntegrations;

impl IntegrationProbe for RealIntegrations {
    fn checks(&self) -> Vec<Check> {
        let state = veil_inject::IntegrationState::load();
        veil_inject::find_installs()
            .into_iter()
            .filter(|i| state.discord_enabled(i.channel))
            .map(|install| {
                let st = veil_inject::status(&install);
                let label = channel_label(install.channel);
                let (ok, message) = if st.injected && st.loader_valid {
                    (true, format!("Veil is set up in {label}"))
                } else if !st.injected {
                    (
                        false,
                        format!("{label} needs repair: Veil's loader is missing (Discord may have updated)"),
                    )
                } else {
                    (false, format!("{label} needs repair: Veil's files have moved"))
                };
                check(
                    format!("integration.discord.{}", channel_id(install.channel)),
                    ok,
                    false,
                    message,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_critical_failures_make_health_bad() {
        let r = report(vec![
            check("capture", true, true, "ok"),
            check("hotkey.panic", false, false, "taken"),
        ]);
        assert!(r.ok);
        let r = report(vec![
            check("capture", false, true, "no device"),
            check("hotkey.panic", true, false, "ok"),
        ]);
        assert!(!r.ok);
        assert!(report(vec![]).ok);
    }

    #[test]
    fn channel_names() {
        assert_eq!(channel_id(DiscordChannel::Canary), "canary");
        assert_eq!(channel_label(DiscordChannel::Ptb), "Discord PTB");
    }
}
