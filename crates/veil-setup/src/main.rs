//! VeilSetup.exe: one window, one button. Installs Veil for the current user
//! (never elevated), adds it to every Discord build it finds alongside
//! Vencord/BetterDiscord/etc., asks before restarting Discord, then opens the
//! Veil app. Also the uninstaller (`/uninstall`), with silent modes (`/S`),
//! and the app updater's installer (`/update /relaunch [/tray]`, see
//! docs/app.md#updates). The install logic itself lives in
//! `veil_inject::install`, shared with `veil-cli install` and the app.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod args;
mod flow;
mod pack;
mod payload;
#[cfg(windows)]
mod ui;
mod wizard;

use std::sync::Arc;

use flow::SetupEnv;
use wizard::Mode;

/// Exit codes: 0 ok, 1 failed, 2 bad arguments, 3 already running, 4 not
/// updated because Veil is streaming (`/update`), 1602 cancelled.
fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            show(&format!("{e}\n\n{}", args::USAGE), true);
            return 2;
        }
    };
    if args.help {
        show(args::USAGE, false);
        return 0;
    }
    let _single = match single_instance() {
        Some(guard) => guard,
        None => {
            if !args.silent {
                show("Veil Setup is already running.", false);
            }
            return 3;
        }
    };
    let env = match SetupEnv::new(&args) {
        Ok(e) => Arc::new(e),
        Err(e) => {
            if !args.silent {
                show(&e, true);
            }
            return 1;
        }
    };
    let mode = if args.uninstall {
        Mode::Uninstall
    } else {
        Mode::Install
    };

    if args.silent {
        return silent(&env, mode, &args);
    }
    if mode == Mode::Install
        && let Err(e) = flow::find_source(&env)
    {
        show(&e, true);
        return 1;
    }
    #[cfg(windows)]
    {
        ui::run(env, mode)
    }
    #[cfg(not(windows))]
    {
        silent(&env, mode, &args)
    }
}

fn silent(env: &SetupEnv, mode: Mode, args: &args::Args) -> i32 {
    let code = if args.update {
        match flow::run_update(env, &mut |_| {}) {
            Ok(_) => 0,
            Err(flow::UpdateError::Busy) => 4,
            Err(flow::UpdateError::Failed(e)) => {
                flow::log(&format!("update failed: {e}"));
                1
            }
        }
    } else {
        let result = match mode {
            Mode::Install => flow::run_install(env, !args.no_discord, &mut |_| {}).map(|_| ()),
            Mode::Uninstall => flow::run_uninstall(env, args.purge, &mut |_| {}).map(|_| ()),
        };
        match result {
            Ok(()) => 0,
            Err(e) => {
                flow::log(&format!("silent run failed: {e}"));
                1
            }
        }
    };
    // The app closed itself for this; it comes back whatever happened.
    if args.relaunch {
        flow::relaunch(env, args.tray);
    }
    code
}

fn show(text: &str, error: bool) {
    #[cfg(windows)]
    ui::message(text, error);
    #[cfg(not(windows))]
    eprintln!("{}{text}", if error { "error: " } else { "" });
}

/// Holds a named mutex while setup runs, so two copies can't race.
#[cfg(windows)]
fn single_instance() -> Option<impl Drop> {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows::Win32::System::Threading::CreateMutexW;

    struct Guard(HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: we own the mutex handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    // SAFETY: creating a named mutex; GetLastError is read right after.
    unsafe {
        let h = CreateMutexW(None, true, windows_core::w!("Local\\VeilSetup")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(Guard(h))
    }
}

#[cfg(not(windows))]
fn single_instance() -> Option<impl Drop> {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {}
    }
    Some(Guard)
}
