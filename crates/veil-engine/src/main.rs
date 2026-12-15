//! veil-engine: the per-user process that protects streams.
//!
//! ```text
//! veil-engine                 started by the Veil app or the Discord mod
//! veil-engine --background    started at login (HKCU Run): Discord update repair, otherwise idle
//! veil-engine --version
//! veil-engine --log-level debug --console
//! ```
//!
//! One engine per user session (named mutex): a second launch exits cleanly
//! with code 0, so `--background` after a normal start is a no-op. While the
//! user has turned Veil off (`off.json`), any launch exits at once with
//! code 0. See docs/engine.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    win::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("veil-engine only runs on Windows");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
mod win {
    use std::path::Path;
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::time::Duration;

    use anyhow::Context;
    use clap::Parser;
    use crossbeam_channel::{Sender, bounded};
    use veil_engine::clock::SystemClock;
    use veil_engine::components::RealComponents;
    use veil_engine::config_store::write_atomic;
    use veil_engine::engine::{Deps, Engine, EngineOptions, RunMode};
    use veil_engine::health::RealIntegrations;
    use veil_engine::ipc::pipe::PipeServer;
    use veil_engine::paths::{self, EnginePaths};
    use veil_engine::platform::WinPlatform;
    use veil_engine::repair::{RealRepairer, RepairWatcher, WatcherConfig};
    use veil_engine::winmsg::{Callbacks, MessageWindow};
    use veil_engine::winutil::{self, Event, SingleInstance};
    use veil_protocol::EngineInfo;

    #[derive(Debug, Parser)]
    #[command(
        name = "veil-engine",
        version,
        about = "Veil's protection engine (started by the Veil app or the Discord mod)"
    )]
    struct Args {
        /// Started at login: watch Discord installs for updates, otherwise idle
        /// until the Veil app or Discord connects.
        #[arg(long)]
        background: bool,
        /// Log filter, e.g. "info", "debug", "veil_engine=trace".
        #[arg(long, default_value = "info", value_name = "LEVEL")]
        log_level: String,
        /// Also print logs to stderr (debugging).
        #[arg(long)]
        console: bool,
    }

    pub fn main() -> ExitCode {
        winutil::attach_parent_console();
        let args = Args::parse();
        winutil::set_dpi_awareness();
        let paths = EnginePaths::from_env();
        let _log_guard =
            match veil_engine::logging::init(&paths.logs, &args.log_level, args.console) {
                Ok(g) => Some(g),
                Err(e) => {
                    eprintln!("veil-engine: logging unavailable: {e}");
                    None
                }
            };
        veil_engine::logging::install_panic_hook();
        match run(args, paths) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                tracing::error!("engine stopped with an error: {e:#}");
                ExitCode::FAILURE
            }
        }
    }

    fn run(args: Args, paths: EnginePaths) -> anyhow::Result<()> {
        let mode = if args.background {
            RunMode::Background
        } else {
            RunMode::Normal
        };
        // Turned off by the user: stay off until they open the Veil app.
        if veil_engine::engine::is_turned_off(&paths) {
            tracing::info!(
                background = args.background,
                "Veil is turned off; not starting"
            );
            return Ok(());
        }
        let Some(_instance) = SingleInstance::acquire(&paths.instance_mutex_name())
            .context("single-instance check")?
        else {
            tracing::info!(
                background = args.background,
                "an engine is already running; exiting"
            );
            return Ok(());
        };
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            background = args.background,
            sandboxed = paths.sandbox.is_some(),
            "engine starting"
        );

        let token = veil_engine::random_hex(32);
        let pipe_name = veil_engine::ipc::random_pipe_name();
        let engine = Engine::new(
            EngineOptions::new(mode, paths.clone(), token, pipe_name.clone()),
            Deps {
                factory: Arc::new(RealComponents),
                platform: Arc::new(WinPlatform),
                clock: Arc::new(SystemClock),
                integrations: Arc::new(RealIntegrations),
                // Engine::new hands the loaded config to the policy.
                policy: Box::new(veil_core::policy::Policy::new(veil_core::Config::default())),
            },
        );

        let (shutdown_tx, shutdown_rx) = bounded::<()>(4);
        winutil::on_console_close(shutdown_tx.clone());
        {
            // `engine.shutdown` (Turn Veil off) ends the process this way.
            let tx = shutdown_tx.clone();
            engine.set_exit_hook(Arc::new(move || {
                let _ = tx.try_send(());
            }));
        }
        let shutdown_event =
            Event::named(&paths.shutdown_event_name()).context("shutdown event")?;
        watch_event(shutdown_event, shutdown_tx.clone());

        let messages = {
            let on_hotkey = engine.clone();
            let on_registered = engine.clone();
            let on_end = engine.clone();
            let info_path = paths.engine_info.clone();
            let tx = shutdown_tx.clone();
            MessageWindow::spawn(Callbacks {
                on_hotkey: Box::new(move |a| on_hotkey.on_hotkey(a)),
                on_registered: Box::new(move |c| on_registered.on_hotkeys_registered(c)),
                on_end_session: Box::new(move || {
                    // Windows may end the process right after this returns:
                    // clean up synchronously, then let main finish.
                    tracing::info!("Windows session ending");
                    on_end.shutdown();
                    remove_engine_info(&info_path, &on_end.info());
                    let _ = tx.try_send(());
                }),
            })
        };
        let messages = match messages {
            Ok(m) => {
                engine.set_hotkey_control(Arc::new(m.hotkeys()));
                Some(m)
            }
            Err(e) => {
                tracing::warn!("message window unavailable (no hotkeys): {e}");
                None
            }
        };

        let threads = engine.start_threads().context("engine threads")?;
        let server = PipeServer::start(&pipe_name, engine.clone()).context("IPC pipe")?;
        let info: EngineInfo = engine.info();
        write_atomic(&paths.engine_info, &serde_json::to_vec_pretty(&info)?)
            .context("writing engine.json")?;
        tracing::info!("engine.json written");

        if mode == RunMode::Normal {
            engine.activate();
        }

        // A sandboxed engine (VEIL_HOME) only repairs Discord when the sandbox
        // has its own install.json: dev runs and tests never touch Discord.
        let repair_enabled = paths.sandbox.is_none() || paths.install_manifest.exists();
        let watcher = match paths::local_appdata().filter(|_| repair_enabled) {
            Some(local) => {
                let cfg = WatcherConfig::new(
                    paths::discord_roots(&local),
                    paths.install_manifest.clone(),
                );
                let notify = engine.clone();
                RepairWatcher::spawn(
                    cfg,
                    Arc::new(RealRepairer),
                    Arc::new(SystemClock),
                    Box::new(move |n| notify.repair_notice(n)),
                )
                .map_err(|e| tracing::warn!("Discord update watcher unavailable: {e}"))
                .ok()
            }
            None => None,
        };

        // Run until asked to stop.
        let _ = shutdown_rx.recv();
        tracing::info!("shutdown requested");
        engine.shutdown();
        server.stop();
        if let Some(w) = watcher {
            w.stop();
        }
        if let Some(m) = messages {
            m.stop();
        }
        threads.join();
        remove_engine_info(&paths.engine_info, &info);
        tracing::info!("engine stopped");
        // Give the non-blocking log writer a moment to flush.
        std::thread::sleep(Duration::from_millis(20));
        Ok(())
    }

    /// Forward the named shutdown event to the shutdown channel. The thread
    /// ends with the process.
    fn watch_event(event: Event, tx: Sender<()>) {
        let spawned = std::thread::Builder::new()
            .name("veil-shutdown-event".into())
            .spawn(move || {
                if event.wait(u32::MAX) {
                    let _ = tx.try_send(());
                }
            });
        if spawned.is_err() {
            tracing::warn!("shutdown event watcher unavailable");
        }
    }

    /// Remove engine.json, but only if it's still ours (idempotent).
    fn remove_engine_info(path: &Path, ours: &EngineInfo) {
        let still_ours = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<EngineInfo>(&b).ok())
            .is_some_and(|i| i.token == ours.token);
        if still_ours && std::fs::remove_file(path).is_err() {
            tracing::warn!("couldn't remove engine.json");
        }
    }
}
