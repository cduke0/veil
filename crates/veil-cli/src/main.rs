//! veil-cli.exe: `status`, `doctor`, `install`, `uninstall`, `repair`,
//! `dev-inject`, and the release tools `update-keygen` and `update-sign`.
//! Every command takes `--json` for machine-readable output and the sandbox
//! overrides in [`context::Overrides`] so tests never touch the real machine.

mod context;
mod doctor;
mod engine;
mod release;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use veil_inject::install::{
    self, Bundle, DevSources, DiscordAction, DiscordReport, InstallOptions, UninstallOptions,
};
use veil_inject::{
    DiscordChannel, DiscordInstall, IntegrationState, RepairAction, RepairOutcome, channel_label,
    mods,
};

use crate::context::{Ctx, Overrides};
use crate::doctor::Level;

#[derive(Debug, Parser)]
#[command(
    name = "veil-cli",
    version,
    about = "Install, repair and check Veil and its Discord integration"
)]
struct Cli {
    /// Print one JSON object instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(flatten)]
    overrides: Overrides,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ChannelArg {
    Stable,
    Ptb,
    Canary,
    Development,
}

impl From<ChannelArg> for DiscordChannel {
    fn from(c: ChannelArg) -> Self {
        match c {
            ChannelArg::Stable => DiscordChannel::Stable,
            ChannelArg::Ptb => DiscordChannel::Ptb,
            ChannelArg::Canary => DiscordChannel::Canary,
            ChannelArg::Development => DiscordChannel::Development,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// What's installed, where Veil is loaded, other mods, engine state.
    Status,
    /// Check everything and explain what's wrong. Exits 1 if something fails.
    Doctor,
    /// Install or update Veil from a bundle folder.
    Install {
        /// Folder with veil-engine.exe, veil-cli.exe, mod\ (and Veil.exe).
        /// Default: this exe's folder.
        #[arg(long, value_name = "DIR")]
        source: Option<PathBuf>,
        /// Don't add Veil to Discord.
        #[arg(long)]
        no_discord: bool,
        /// Only these Discord builds (repeatable). Default: every build found.
        #[arg(long = "channel", value_enum, value_name = "CHANNEL")]
        channels: Vec<ChannelArg>,
        /// Restart Discord builds that are running so Veil loads now.
        #[arg(long)]
        restart_discord: bool,
        /// Don't start the engine afterwards.
        #[arg(long)]
        no_start: bool,
    },
    /// Remove Veil and its Discord loader. Other mods are left untouched.
    Uninstall {
        /// Keep the files in %LOCALAPPDATA%\Veil\app (undoes `dev-inject`).
        #[arg(long)]
        keep_files: bool,
        /// Also delete your settings (%APPDATA%\Veil).
        #[arg(long)]
        purge_settings: bool,
        /// Restart Discord builds that are running so Veil unloads now.
        #[arg(long)]
        restart_discord: bool,
    },
    /// Re-add Veil's loader to Discord builds that lost it (after an update).
    Repair {
        /// Restart Discord builds that were repaired while running.
        #[arg(long)]
        restart_discord: bool,
    },
    /// Developer: point install.json into this source checkout and inject
    /// every Discord build found. Undo with `uninstall --keep-files`.
    DevInject {
        /// The repo root. Default: found from the current folder or this exe.
        #[arg(long, value_name = "DIR")]
        repo: Option<PathBuf>,
        /// Use target\release binaries instead of debug.
        #[arg(long)]
        release: bool,
        /// Only these Discord builds (repeatable).
        #[arg(long = "channel", value_enum, value_name = "CHANNEL")]
        channels: Vec<ChannelArg>,
    },
    /// Release: make the update signing key pair. Writes the private key to
    /// FILE (never over an existing file) and prints the public key.
    UpdateKeygen {
        /// Where to write the private key. Keep it outside any repository.
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Release: write latest.json for an installer, signed with the update
    /// key, for the app's updater.
    #[command(group(clap::ArgGroup::new("key").required(true).args(["key_file", "key_env"])))]
    UpdateSign {
        /// Read the private key from this file.
        #[arg(long, value_name = "FILE")]
        key_file: Option<PathBuf>,
        /// Read the private key from this environment variable.
        #[arg(long, value_name = "VAR")]
        key_env: Option<String>,
        /// The release's version, e.g. 0.2.0.
        #[arg(long = "version", value_name = "VERSION")]
        release_version: String,
        /// The installer to sign (VeilSetup-<version>.exe).
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        /// Where the release serves it:
        /// https://github.com/cduke0/veil/releases/download/<tag>/<file>.exe
        #[arg(long)]
        url: String,
        /// Where to write the manifest.
        #[arg(long, value_name = "FILE", default_value = "latest.json")]
        out: PathBuf,
        /// Optional notes (not signed; the app doesn't show them).
        #[arg(long)]
        notes: Option<String>,
        /// Sign even though the key isn't the one this build trusts (when
        /// rotating keys).
        #[arg(long)]
        allow_other_key: bool,
    },
}

#[derive(Serialize)]
struct Envelope<T: Serialize> {
    ok: bool,
    #[serde(flatten)]
    data: T,
}

fn print_json<T: Serialize>(ok: bool, data: &T) {
    match serde_json::to_string_pretty(&Envelope { ok, data }) {
        Ok(s) => println!("{s}"),
        Err(e) => println!("{{\"ok\":false,\"error\":\"could not encode output: {e}\"}}"),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            if json {
                print_json(false, &serde_json::json!({ "error": format!("{e:#}") }));
            } else {
                eprintln!("error: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    // Release tools touch nothing of the machine's Veil.
    match cli.cmd {
        Cmd::UpdateKeygen { out } => return update_keygen(&out, cli.json),
        Cmd::UpdateSign {
            key_file,
            key_env,
            release_version,
            file,
            url,
            out,
            notes,
            allow_other_key,
        } => {
            let key = match (key_file, key_env) {
                (Some(path), _) => release::KeySource::File(path),
                (None, Some(var)) => release::KeySource::Env(var),
                (None, None) => bail!("give --key-file or --key-env"),
            };
            let args = release::SignArgs {
                key,
                version: release_version,
                file,
                url,
                out,
                notes,
                allow_other_key,
            };
            return update_sign(&args, cli.json);
        }
        _ => {}
    }
    let ctx = context::build(&cli.overrides)?;
    match cli.cmd {
        Cmd::UpdateKeygen { .. } | Cmd::UpdateSign { .. } => unreachable!("handled above"),
        Cmd::Status => status(&ctx, cli.json),
        Cmd::Doctor => doctor(&ctx, cli.json),
        Cmd::Install {
            source,
            no_discord,
            channels,
            restart_discord,
            no_start,
        } => {
            let source = match source {
                Some(s) => s,
                None => exe_dir()?,
            };
            let bundle = Bundle::open(&source)?;
            let opts = InstallOptions {
                discord: !no_discord,
                channels: channels.into_iter().map(Into::into).collect(),
                start_engine: !no_start,
                setup_exe: None,
            };
            let report = install::install(&ctx.target, ctx.host(), &bundle, &opts, &mut |p| {
                if !cli.json {
                    eprintln!("  {:>3}%  {}", p.percent, p.message);
                }
            })?;
            let restarted = maybe_restart(&ctx, &report.needs_restart(), restart_discord);
            if cli.json {
                print_json(
                    true,
                    &serde_json::json!({ "report": report, "restarted": restarted }),
                );
            } else {
                println!(
                    "Installed Veil {} to {}",
                    report.version,
                    report.app_dir.display()
                );
                print_discord(&report.discord, &restarted, "Veil added");
                print_warnings(&report.warnings);
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Uninstall {
            keep_files,
            purge_settings,
            restart_discord,
        } => {
            let report = install::uninstall(
                &ctx.target,
                ctx.host(),
                UninstallOptions {
                    keep_files,
                    purge_settings,
                },
                &mut |p| {
                    if !cli.json {
                        eprintln!("  {:>3}%  {}", p.percent, p.message);
                    }
                },
            )?;
            let restarted = maybe_restart(&ctx, &report.needs_restart(), restart_discord);
            if cli.json {
                print_json(
                    true,
                    &serde_json::json!({ "report": report, "restarted": restarted }),
                );
            } else {
                println!("Veil was removed.");
                print_discord(&report.discord, &restarted, "Veil removed");
                if !purge_settings {
                    println!(
                        "Your settings are kept in {}.",
                        ctx.target.roaming_dir.display()
                    );
                }
                print_warnings(&report.warnings);
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Repair { restart_discord } => repair(&ctx, cli.json, restart_discord),
        Cmd::DevInject {
            repo,
            release,
            channels,
        } => {
            let dev = dev_sources(repo, release)?;
            let channels: Vec<DiscordChannel> = channels.into_iter().map(Into::into).collect();
            let report =
                install::dev_install(&ctx.target, ctx.host(), &dev, &channels, &mut |_| {})?;
            if cli.json {
                print_json(
                    true,
                    &serde_json::json!({ "report": report, "sources": dev }),
                );
            } else {
                println!("install.json now points into {}", dev.mod_dir.display());
                print_discord(&report.discord, &[], "Veil (dev) added");
                print_warnings(&report.warnings);
                println!("Undo with: veil-cli uninstall --keep-files");
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn update_keygen(out: &Path, json: bool) -> Result<ExitCode> {
    let made = release::keygen(out)?;
    if json {
        print_json(true, &made);
    } else {
        println!("Update signing key pair made.");
        println!();
        println!("Public key (RELEASE_PUBLIC_KEY in crates/veil-update/src/lib.rs):");
        println!("  {}", made.public_key);
        println!();
        println!("Private key written to {}.", made.key_file.display());
        println!(
            "Keep it offline and out of every repository, and store its contents in the \
             VEIL_UPDATE_SIGNING_KEY repository secret. See docs/releasing.md."
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn update_sign(args: &release::SignArgs, json: bool) -> Result<ExitCode> {
    let signed = release::sign(args)?;
    if json {
        print_json(true, &signed);
    } else {
        println!(
            "Signed Veil {} ({} bytes, SHA-256 {})",
            signed.version, signed.size, signed.sha256
        );
        println!("  url       {}", signed.url);
        println!("  key       {}", signed.public_key);
        println!("  manifest  {}", signed.manifest.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("can't find this exe's folder")?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("can't find this exe's folder"))
}

/// Restarts these Discord builds if asked. Returns the ones restarted.
fn maybe_restart(ctx: &Ctx, installs: &[DiscordInstall], restart: bool) -> Vec<DiscordChannel> {
    if !restart {
        return Vec::new();
    }
    let mut done = Vec::new();
    for i in installs {
        let ok = veil_inject::close_discord_with(
            i,
            ctx.processes.as_ref(),
            veil_inject::DISCORD_CLOSE_GRACE,
        )
        .and_then(|()| veil_inject::start_discord_with(i, ctx.processes.as_ref()));
        match ok {
            Ok(()) => done.push(i.channel),
            Err(e) => eprintln!("Couldn't restart {}: {e}", channel_label(i.channel)),
        }
    }
    done
}

fn mods_suffix(d: &DiscordReport) -> String {
    if d.other_mods.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = d.other_mods.iter().map(mods::display_name).collect();
        format!(" (alongside {})", names.join(", "))
    }
}

fn print_discord(reports: &[DiscordReport], restarted: &[DiscordChannel], verb: &str) {
    if reports.is_empty() {
        return;
    }
    for d in reports {
        let name = format!("{} {}", channel_label(d.install.channel), d.install.version);
        let what = match &d.action {
            DiscordAction::Injected | DiscordAction::Removed => verb.to_string(),
            DiscordAction::AlreadyInjected => "already set up".into(),
            DiscordAction::NotInjected => "nothing to remove".into(),
            DiscordAction::Skipped(why) => format!("skipped: {why}"),
            DiscordAction::Failed(why) => format!("FAILED: {why}"),
        };
        let restart = if restarted.contains(&d.install.channel) {
            "; restarted"
        } else if d.needs_restart() {
            "; restart Discord to finish"
        } else {
            ""
        };
        println!("  {name}: {what}{}{restart}", mods_suffix(d));
    }
}

fn print_warnings(w: &[String]) {
    for w in w {
        println!("  warning: {w}");
    }
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn status(ctx: &Ctx, json: bool) -> Result<ExitCode> {
    let ov = doctor::overview(ctx);
    if json {
        print_json(true, &ov);
        return Ok(ExitCode::SUCCESS);
    }
    println!("veil-cli {}", ov.cli_version);
    match &ov.installed {
        Some(m) => println!(
            "Installed: Veil {}{} ({})",
            m.version,
            if m.dev { " [dev]" } else { "" },
            m.engine_path.parent().unwrap_or(&m.engine_path).display()
        ),
        None => println!("Installed: no"),
    }
    println!(
        "Repair after Discord updates: {}",
        if ov.background_repair.is_some() {
            "on"
        } else {
            "off"
        }
    );
    match (&ov.engine.running, &ov.engine.version) {
        (true, Some(v)) => println!("Engine: running ({v})"),
        _ => println!("Engine: not running"),
    }
    if ov.discord.is_empty() {
        println!("Discord: none found");
    }
    for d in &ov.discord {
        let i = &d.status.install;
        println!(
            "{} {}  [{}]",
            channel_label(i.channel),
            i.version,
            i.root.display()
        );
        let veil = if d.status.injected && d.status.loader_valid {
            "loaded"
        } else if d.status.injected {
            "broken (points at a missing file)"
        } else if d.enabled {
            "missing (run `veil-cli repair`)"
        } else {
            "off"
        };
        println!("  Veil: {veil}");
        if let Some(t) = &d.loader_target {
            println!("  Loader: {}", t.display());
        }
        if !d.status.other_mods.is_empty() {
            let names: Vec<String> = d.status.other_mods.iter().map(mods::display_name).collect();
            println!("  Other mods: {}", names.join(", "));
        }
        println!("  Running: {}", yes_no(d.status.running));
    }
    Ok(ExitCode::SUCCESS)
}

fn doctor(ctx: &Ctx, json: bool) -> Result<ExitCode> {
    let ov = doctor::overview(ctx);
    let checks = doctor::doctor(ctx, &ov);
    let failed = checks.iter().any(|c| c.level == Level::Fail);
    if json {
        print_json(
            !failed,
            &serde_json::json!({ "checks": checks, "overview": ov }),
        );
    } else {
        for c in &checks {
            let tag = match c.level {
                Level::Ok => "[ok]  ",
                Level::Info => "[info]",
                Level::Warn => "[warn]",
                Level::Fail => "[FAIL]",
            };
            println!("{tag} {}", c.message);
        }
        if failed {
            println!("\nSome checks failed. `veil-cli repair` fixes most Discord problems.");
        } else {
            println!("\nEverything that matters looks fine.");
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn repair(ctx: &Ctx, json: bool, restart_discord: bool) -> Result<ExitCode> {
    let Some(m) = install::installed(&ctx.target) else {
        bail!("Veil isn't installed (no install.json); run VeilSetup.exe or `veil-cli install`");
    };
    let state = IntegrationState::load_from(&ctx.target.integrations_path());
    let outcomes = veil_inject::repair_all_with(
        &ctx.target.discord_base,
        &state,
        &m.mod_dir.join("main.js"),
        ctx.processes.as_ref(),
    );
    let to_restart: Vec<DiscordInstall> = veil_inject::find_installs_in(&ctx.target.discord_base)
        .into_iter()
        .filter(|i| {
            outcomes
                .iter()
                .any(|o| o.channel == i.channel && o.needs_restart)
        })
        .collect();
    let restarted = maybe_restart(ctx, &to_restart, restart_discord);
    let failed = outcomes
        .iter()
        .any(|o| matches!(o.action, RepairAction::Failed(_)));
    if json {
        print_json(
            !failed,
            &serde_json::json!({ "outcomes": outcomes, "restarted": restarted }),
        );
    } else {
        print_repair(&outcomes, &restarted);
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn print_repair(outcomes: &[RepairOutcome], restarted: &[DiscordChannel]) {
    if outcomes.is_empty() {
        println!("No Discord build has the Veil integration switched on.");
    }
    for o in outcomes {
        let what = match &o.action {
            RepairAction::None => "fine".to_string(),
            RepairAction::Repaired => "repaired".to_string(),
            RepairAction::Failed(why) => format!("FAILED: {why}"),
        };
        let restart = if restarted.contains(&o.channel) {
            "; restarted"
        } else if o.needs_restart {
            "; restart Discord to finish"
        } else {
            ""
        };
        println!(
            "  {} {}: {what}{restart}",
            channel_label(o.channel),
            o.version
        );
    }
}

/// Finds the repo root: `--repo`, else the first ancestor of the current
/// folder or this exe with `Cargo.toml` and `mod\package.json`.
fn find_repo(repo: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(r) = repo {
        return Ok(r);
    }
    let starts = [std::env::current_dir().ok(), exe_dir().ok()];
    for start in starts.into_iter().flatten() {
        for dir in start.ancestors() {
            if dir.join("Cargo.toml").is_file() && dir.join("mod").join("package.json").is_file() {
                return Ok(dir.to_path_buf());
            }
        }
    }
    bail!("can't find the Veil source checkout; pass --repo <dir>")
}

fn dev_sources(repo: Option<PathBuf>, release: bool) -> Result<DevSources> {
    let repo = find_repo(repo)?;
    let profile = if release { "release" } else { "debug" };
    let profile_dir = repo.join("target").join(profile);
    // `cargo run` puts this exe next to the engine; prefer that folder (it
    // follows CARGO_TARGET_DIR) unless --release asks otherwise.
    let bin_dir = match exe_dir() {
        Ok(d) if !release && d.join(install::ENGINE_EXE).is_file() => d,
        _ => profile_dir,
    };
    let app = bin_dir.join(install::APP_EXE);
    Ok(DevSources {
        engine: bin_dir.join(install::ENGINE_EXE),
        cli: bin_dir.join(install::CLI_EXE),
        app: app.is_file().then_some(app),
        mod_dir: repo.join("mod").join("dist"),
    })
}

#[cfg(test)]
mod tests;
