//! `veil-browser-host.exe`: the Chrome native messaging host for Veil's
//! browser extension (docs/browser-extension.md). The browser starts it when
//! the extension connects; it passes `browser.*` calls to the engine's pipe
//! and the replies and `browserActive` back, and exits when stdin closes.
//!
//! stdout carries framed messages and nothing else. Nothing here logs,
//! prints or keeps message contents.

#![cfg_attr(not(windows), allow(dead_code))]

mod frame;
mod host;
mod lines;
mod parents;
mod router;
#[cfg(windows)]
mod win;

#[cfg(all(test, windows))]
mod e2e_tests;

use std::path::PathBuf;
use std::process::ExitCode;

/// Puts engine.json (and everything else) in one folder for dev runs; the
/// engine honours the same variable.
const HOME_ENV: &str = "VEIL_HOME";

fn engine_json() -> PathBuf {
    match std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home).join("engine.json"),
        None => veil_protocol::paths::engine_info_path(),
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    let me = std::process::id();
    let browser_pid = parents::browser_ancestor(&win::process_table(), me).unwrap_or(0);
    let mut connector = win::PipeConnector {
        engine_json: engine_json(),
    };
    let mut stdout = std::io::stdout().lock();
    let counts = host::run(
        &mut connector,
        std::io::stdin(),
        &mut stdout,
        browser_pid,
        host::Settings::default(),
    );
    host::log(&format!(
        "done: {} forwarded, {} dropped",
        counts.forwarded, counts.dropped
    ));
    ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    let _ = engine_json();
    host::log("only runs on Windows");
    ExitCode::FAILURE
}
