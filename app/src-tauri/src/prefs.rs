//! App preferences the backend acts on (from `config.app` and `config.stream`):
//! close to tray, launch at login, automatic updates, and the panic mode shown
//! in the tray tooltip. Only ever applied from a config received from the
//! engine.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tauri::{AppHandle, Manager};
use veil_core::config::{Config, PanicMode, Strictness};

use crate::tray::TrayPrefs;

pub struct Prefs {
    close_to_tray: AtomicBool,
    panic_black: AtomicBool,
    /// Paranoid: the tray opens the app to turn protection off (it asks there).
    paranoid: AtomicBool,
    /// `stream.protectionOffMinutes`, for the tray's "Turn protection off".
    protection_off_minutes: AtomicU32,
    /// The launch-at-login value last applied (None until a config arrives).
    login_item: Mutex<Option<bool>>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            // Matches the config default, so closing hides to the tray even
            // before the engine has answered.
            close_to_tray: AtomicBool::new(true),
            panic_black: AtomicBool::new(true),
            paranoid: AtomicBool::new(false),
            protection_off_minutes: AtomicU32::new(5),
            login_item: Mutex::new(None),
        }
    }
}

impl Prefs {
    pub fn close_to_tray(&self) -> bool {
        self.close_to_tray.load(Ordering::Relaxed)
    }

    pub fn panic_mode(&self) -> PanicMode {
        if self.panic_black.load(Ordering::Relaxed) {
            PanicMode::Black
        } else {
            PanicMode::Freeze
        }
    }

    /// What the tray needs from the settings.
    pub fn tray(&self) -> TrayPrefs {
        TrayPrefs {
            panic_mode: self.panic_mode(),
            paranoid: self.paranoid.load(Ordering::Relaxed),
            protection_off_minutes: self.protection_off_minutes.load(Ordering::Relaxed),
        }
    }
}

/// The HKCU Run command for launch at login.
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

/// What to do with the Run value given the wanted state and what's there now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItemChange {
    Set,
    Delete,
    Keep,
}

pub fn login_item_change(wanted: bool, current: Option<&str>, desired: &str) -> LoginItemChange {
    match (wanted, current) {
        (true, Some(c)) if c.eq_ignore_ascii_case(desired) => LoginItemChange::Keep,
        (true, _) => LoginItemChange::Set,
        (false, Some(_)) => LoginItemChange::Delete,
        (false, None) => LoginItemChange::Keep,
    }
}

/// Called for every config the engine hands us.
pub fn on_config(app: &AppHandle, config: &Config) {
    let Some(prefs) = app.try_state::<Prefs>() else {
        return;
    };
    prefs
        .close_to_tray
        .store(config.app.close_to_tray, Ordering::Relaxed);
    prefs.panic_black.store(
        config.stream.panic_mode == PanicMode::Black,
        Ordering::Relaxed,
    );
    prefs
        .paranoid
        .store(config.strictness == Strictness::Paranoid, Ordering::Relaxed);
    prefs
        .protection_off_minutes
        .store(config.stream.protection_off_minutes, Ordering::Relaxed);
    crate::update::on_config(app, config.app.auto_update);
    // Startup is left alone until the one-minute setup is done: setup asks.
    if config.onboarded {
        let wanted = config.app.launch_at_login;
        let changed = match prefs.login_item.lock() {
            Ok(mut last) if *last != Some(wanted) => {
                *last = Some(wanted);
                true
            }
            _ => false,
        };
        if changed {
            apply_login_item(wanted);
        }
    }
    crate::tray::refresh(app);
}

#[cfg(windows)]
fn apply_login_item(wanted: bool) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let desired = run_command(&exe);
    let current = match crate::win::run_value() {
        Ok(v) => v,
        Err(code) => {
            tracing::warn!(code, "launch at login: couldn't read the Run key");
            return;
        }
    };
    let change = login_item_change(wanted, current.as_deref(), &desired);
    if change == LoginItemChange::Keep {
        return;
    }
    if cfg!(debug_assertions) && std::env::var_os("VEIL_DEV_LOGIN_ITEM").is_none() {
        tracing::info!(
            ?change,
            "launch at login: skipped in a debug build (set VEIL_DEV_LOGIN_ITEM=1 to apply)"
        );
        return;
    }
    if std::env::var_os(crate::paths::HOME_ENV).is_some_and(|v| !v.is_empty()) {
        tracing::info!(
            ?change,
            "launch at login: skipped in a sandboxed run (VEIL_HOME)"
        );
        return;
    }
    let result = match change {
        LoginItemChange::Set => crate::win::set_run_value(&desired),
        LoginItemChange::Delete => crate::win::delete_run_value(),
        LoginItemChange::Keep => Ok(()),
    };
    match result {
        Ok(()) => tracing::info!(?change, "launch at login updated"),
        Err(code) => tracing::warn!(?change, code, "launch at login: registry write failed"),
    }
}

#[cfg(not(windows))]
fn apply_login_item(_wanted: bool) {}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn run_command_quotes_path() {
        let exe = PathBuf::from(r"C:\Users\Example User\AppData\Local\Veil\app\Veil.exe");
        assert_eq!(
            run_command(&exe),
            r#""C:\Users\Example User\AppData\Local\Veil\app\Veil.exe" --tray"#
        );
    }

    #[test]
    fn login_item_changes() {
        let d = r#""C:\Veil\Veil.exe" --tray"#;
        assert_eq!(login_item_change(true, None, d), LoginItemChange::Set);
        assert_eq!(login_item_change(true, Some(d), d), LoginItemChange::Keep);
        assert_eq!(
            login_item_change(true, Some(&d.to_uppercase()), d),
            LoginItemChange::Keep
        );
        assert_eq!(
            login_item_change(true, Some(r#""D:\old\Veil.exe" --tray"#), d),
            LoginItemChange::Set
        );
        assert_eq!(
            login_item_change(false, Some(d), d),
            LoginItemChange::Delete
        );
        assert_eq!(login_item_change(false, None, d), LoginItemChange::Keep);
    }

    #[test]
    fn defaults_match_config_defaults() {
        let p = Prefs::default();
        let c = Config::default();
        assert_eq!(p.close_to_tray(), c.app.close_to_tray);
        assert_eq!(p.panic_mode(), c.stream.panic_mode);
        let t = p.tray();
        assert_eq!(t.paranoid, c.strictness == Strictness::Paranoid);
        assert_eq!(t.protection_off_minutes, c.stream.protection_off_minutes);
    }
}
