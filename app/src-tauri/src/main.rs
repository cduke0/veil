//! Veil.exe: the desktop app. Main UI for everything (onboarding, dashboard,
//! live controls, rules, hotkeys, integrations) and the tray icon. A client of
//! veil-engine over the IPC pipe, like the Discord mod. See docs/app.md.
//!
//! The backend owns: the engine connection (spawning the engine if needed),
//! the tray, single instance + `--page`/`--welcome`/`--tray`, close to tray,
//! launch at login, turning Veil off and on, capture exclusion of its own
//! windows, the source picker's thumbnails, and the Discord integration
//! commands (veil-inject). The React UI owns every screen.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod args;
mod browser;
mod commands;
#[cfg(windows)]
mod dialog;
mod engine;
mod engine_path;
mod error;
mod framing;
mod integrations;
mod logging;
#[cfg(windows)]
mod notify;
mod paths;
mod power;
mod prefs;
mod thumbnails;
mod tray;
mod update;
#[cfg(windows)]
mod win;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Window, WindowEvent};

use crate::args::{LaunchArgs, Page, UnlockFrom};
use crate::engine::Engine;
use crate::prefs::Prefs;

/// How long to wait for the frontend's `app_ready` before showing the window anyway.
const SHOW_FALLBACK: Duration = Duration::from_secs(3);

pub struct Shared {
    /// Arguments of the first launch.
    pub launch: LaunchArgs,
    /// The frontend called `app_ready`.
    pub ready: AtomicBool,
    /// Mica was applied to the main window.
    pub mica: AtomicBool,
    /// The app is quitting (for an update, or Veil is turning off): the
    /// window stays hidden.
    pub exiting: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Navigate {
    pub page: Option<Page>,
    pub welcome: bool,
    /// Show the PIN prompt.
    pub unlock: Option<UnlockFrom>,
}

fn main() {
    let _log_guard = logging::init();
    let launch = args::parse_args(std::env::args().skip(1));
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        tray = launch.tray,
        "Veil starting"
    );
    // Turned off: a start at login stays off; opening Veil turns it back on.
    if !power::on_launch(&paths::AppPaths::from_env(), launch.wants_window()) {
        tracing::info!("Veil is turned off; not starting");
        return;
    }

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            on_second_instance(app, &argv)
        }))
        .manage(Shared {
            launch,
            ready: AtomicBool::new(false),
            mica: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
        })
        .manage(Prefs::default())
        .setup(|app| {
            setup(app.handle());
            Ok(())
        })
        .on_window_event(on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::engine_call,
            commands::engine_connection,
            commands::launch_intent,
            commands::app_ready,
            commands::app_info,
            commands::set_theme,
            commands::integrations_list,
            commands::integrations_set_enabled,
            commands::integrations_repair,
            commands::integrations_restart_discord,
            commands::integrations_browser,
            commands::integrations_browser_connect,
            commands::integrations_browser_store,
            commands::open_test_sheet,
            commands::close_test_sheet,
            commands::send_test_notification,
            commands::open_external,
            commands::settings_file_save,
            commands::settings_file_open,
            commands::source_thumbnails,
            commands::quit_app,
            commands::turn_off,
            commands::turn_on,
            commands::update_status,
            commands::update_check,
            commands::update_restart,
        ])
        .run(tauri::generate_context!());
    if let Err(e) = result {
        tracing::error!(error = %e, "Veil couldn't start");
        std::process::exit(1);
    }
}

fn setup(app: &AppHandle) {
    app.manage(Engine::new(app.clone()));
    app.manage(update::Updater::new(
        app.clone(),
        &paths::AppPaths::from_env(),
    ));

    // Only the first instance gets here (the single-instance plugin ends a
    // second one before setup), so this is a real start of Veil: install a
    // downloaded update now, unless Veil is streaming.
    let launch = app.state::<Shared>().launch;
    let tray = launch.tray && !launch.wants_navigation();
    if app.state::<update::Updater>().startup(tray) {
        quit_quietly(app);
        return;
    }

    if let Some(main) = app.get_webview_window("main") {
        exclude_from_capture(&main);
        apply_mica(app, &main);
    } else {
        tracing::error!("main window missing");
    }

    if let Err(e) = tray::create(app) {
        tracing::warn!(error = %e, "couldn't create the tray icon");
    }

    app.state::<Engine>().start();
    app.state::<update::Updater>().start();

    if launch.wants_window() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(SHOW_FALLBACK).await;
            if !app.state::<Shared>().ready.load(Ordering::SeqCst) {
                tracing::warn!("frontend didn't report ready; showing the window anyway");
                show_main(&app);
            }
        });
    }
}

/// Keep a Veil window out of every capture (rule 8). Every Veil window gets
/// this; the practice sheet opens in the user's browser instead.
fn exclude_from_capture(window: &WebviewWindow) {
    #[cfg(windows)]
    match window.hwnd() {
        Ok(hwnd) => match win::exclude_from_capture(hwnd.0 as isize) {
            Ok(()) => tracing::debug!(label = window.label(), "window excluded from capture"),
            Err(code) => tracing::warn!(
                label = window.label(),
                code,
                "couldn't exclude a window from capture"
            ),
        },
        Err(e) => tracing::warn!(error = %e, "no window handle"),
    }
    #[cfg(not(windows))]
    let _ = window;
}

fn apply_mica(app: &AppHandle, window: &WebviewWindow) {
    #[cfg(windows)]
    {
        use tauri::window::{Effect, EffectsBuilder};
        let build = win::windows_build().unwrap_or(0);
        if build < 22000 {
            tracing::debug!(build, "no Mica before Windows 11");
            return;
        }
        match window.set_effects(EffectsBuilder::new().effect(Effect::Mica).build()) {
            Ok(()) => app.state::<Shared>().mica.store(true, Ordering::Relaxed),
            Err(e) => tracing::warn!(error = %e, "couldn't apply Mica"),
        }
    }
    #[cfg(not(windows))]
    let _ = (app, window);
}

pub fn show_main(app: &AppHandle) {
    if app.state::<Shared>().exiting.load(Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Quit without showing the window again: the update's installer is running
/// (it replaces the app and opens Veil again when it's done), or Veil is
/// turning off.
pub fn quit_quietly(app: &AppHandle) {
    app.state::<Shared>().exiting.store(true, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    app.exit(0);
    // Should the event loop not wind down, don't hold the installer up or
    // leave Veil half running.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        std::process::exit(0);
    });
}

fn on_second_instance(app: &AppHandle, argv: &[String]) {
    let launch = args::parse_args(argv.iter().skip(1));
    if launch.wants_window() {
        show_main(app);
    }
    if launch.wants_navigation() {
        let _ = app.emit(
            "navigate",
            Navigate {
                page: launch.page,
                welcome: launch.welcome,
                unlock: launch.unlock,
            },
        );
    }
}

fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != "main" {
        return;
    }
    if let WindowEvent::CloseRequested { api, .. } = event {
        let app = window.app_handle();
        if app.state::<Prefs>().close_to_tray() {
            api.prevent_close();
            let _ = window.hide();
        } else {
            app.exit(0);
        }
    }
}
