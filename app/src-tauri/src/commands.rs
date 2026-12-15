//! Tauri commands called by the frontend (`invoke(name, {camelCaseArgs})`).
//! Every command rejects with [`CallError`] (`{code, message}`).

use std::sync::atomic::Ordering;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use veil_protocol::DiscordChannel;

use crate::Shared;
use crate::args::LaunchArgs;
use crate::browser::{self, BrowserIntegration};
use crate::engine::{ConnectionInfo, Engine};
use crate::error::CallError;
use crate::integrations::{self, DiscordIntegration};
use crate::paths::AppPaths;
use crate::power;
use crate::update::{UpdateStatus, Updater};

const REPO_URL: &str = "https://github.com/cduke0/veil";

#[tauri::command]
pub async fn engine_call(
    engine: State<'_, Engine>,
    method: String,
    params: Option<Value>,
) -> Result<Value, CallError> {
    let params = params
        .filter(|p| !p.is_null())
        .unwrap_or_else(|| Value::Object(Default::default()));
    engine.call_from_frontend(&method, params).await
}

#[tauri::command]
pub fn engine_connection(engine: State<'_, Engine>) -> ConnectionInfo {
    engine.connection()
}

#[tauri::command]
pub fn launch_intent(shared: State<'_, Shared>) -> LaunchArgs {
    shared.launch
}

#[tauri::command]
pub fn app_ready(app: AppHandle, shared: State<'_, Shared>) {
    let first = !shared.ready.swap(true, Ordering::SeqCst);
    if first && shared.launch.wants_window() {
        crate::show_main(&app);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: &'static str,
    pub mica: bool,
    pub debug: bool,
}

#[tauri::command]
pub fn app_info(shared: State<'_, Shared>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION"),
        mica: shared.mica.load(Ordering::Relaxed),
        debug: cfg!(debug_assertions),
    }
}

#[tauri::command]
pub fn set_theme(
    app: AppHandle,
    shared: State<'_, Shared>,
    theme: String,
) -> Result<(), CallError> {
    use tauri::window::{Effect, EffectsBuilder};
    let (window_theme, effect) = match theme.as_str() {
        "system" => (None, Effect::Mica),
        "dark" => (Some(tauri::Theme::Dark), Effect::MicaDark),
        "light" => (Some(tauri::Theme::Light), Effect::MicaLight),
        _ => return Err(CallError::bad_request("Unknown theme.")),
    };
    let Some(main) = app.get_webview_window("main") else {
        return Ok(());
    };
    let _ = main.set_theme(window_theme);
    if shared.mica.load(Ordering::Relaxed) {
        let _ = main.set_effects(EffectsBuilder::new().effect(effect).build());
    }
    Ok(())
}

async fn blocking<T, F>(f: F) -> Result<T, CallError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CallError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| CallError::internal("Something went wrong. Try again."))?
}

#[tauri::command]
pub async fn integrations_list() -> Result<Vec<DiscordIntegration>, CallError> {
    blocking(|| Ok(integrations::list())).await
}

#[tauri::command]
pub async fn integrations_set_enabled(
    channel: DiscordChannel,
    enabled: bool,
) -> Result<DiscordIntegration, CallError> {
    blocking(move || integrations::set_enabled(channel, enabled)).await
}

#[tauri::command]
pub async fn integrations_repair(channel: DiscordChannel) -> Result<DiscordIntegration, CallError> {
    blocking(move || integrations::repair(channel)).await
}

#[tauri::command]
pub async fn integrations_restart_discord(channel: DiscordChannel) -> Result<(), CallError> {
    blocking(move || integrations::restart_discord(channel)).await
}

#[tauri::command]
pub async fn integrations_browser() -> Result<BrowserIntegration, CallError> {
    blocking(|| Ok(browser::status())).await
}

#[tauri::command]
pub async fn integrations_browser_connect() -> Result<BrowserIntegration, CallError> {
    blocking(browser::connect).await
}

/// Veil's page in the store of browser `id`, opened in that browser.
#[tauri::command]
pub async fn integrations_browser_store(id: String) -> Result<(), CallError> {
    blocking(move || {
        let (url, exe) = browser::store_page(&id)?;
        open_in(exe, &url)
    })
    .await
}

#[cfg(windows)]
fn open_in(exe: Option<&str>, url: &str) -> Result<(), CallError> {
    // That browser if Windows knows it by name, else the default one.
    let opened = exe.is_some_and(|exe| {
        crate::win::shell_run(std::ffi::OsStr::new(exe), std::ffi::OsStr::new(url)).is_ok()
    });
    if opened {
        return Ok(());
    }
    open_path(std::ffi::OsStr::new(url))
}

#[cfg(not(windows))]
fn open_in(_exe: Option<&str>, url: &str) -> Result<(), CallError> {
    open_path(std::ffi::OsStr::new(url))
}

/// The practice sheet: a page of obviously fake private details
/// (app/public/practice-sheet.html, self-contained, no network). The engine
/// ignores every window of a Veil process (veil-core policy), so the sheet
/// can't live in a Veil window: it opens in the user's own browser, which
/// practice mode scans like any other app.
pub const PRACTICE_SHEET_HTML: &str = include_str!("../../public/practice-sheet.html");

#[tauri::command]
pub async fn open_test_sheet() -> Result<(), CallError> {
    blocking(|| {
        let path = std::env::temp_dir().join("veil-practice-sheet.html");
        std::fs::write(&path, PRACTICE_SHEET_HTML).map_err(|e| {
            tracing::warn!(error = %e, "couldn't write the practice sheet");
            CallError::internal("Couldn't open the practice sheet.")
        })?;
        open_path(path.as_os_str())
    })
    .await
}

/// Practice mode: a real Windows notification with fake text, so the user can
/// watch Veil hide it (a notification inside the sheet is just page content).
#[tauri::command]
pub async fn send_test_notification() -> Result<(), CallError> {
    blocking(|| {
        #[cfg(windows)]
        {
            crate::notify::send_test().map_err(CallError::internal)
        }
        #[cfg(not(windows))]
        {
            Err(CallError::internal("Notifications need Windows."))
        }
    })
    .await
}

/// Nothing to close: the sheet is a browser tab the user owns.
#[tauri::command]
pub async fn close_test_sheet() -> Result<(), CallError> {
    Ok(())
}

/// The most a settings file may hold (the engine refuses larger imports).
const SETTINGS_FILE_MAX: usize = veil_protocol::SETTINGS_FILE_MAX_BYTES;

/// A plain file name for the save dialog: letters, digits, `-`, `_` and
/// `.`, ending in `.json`.
pub fn safe_file_name(suggested: &str) -> String {
    let name: String = suggested
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect();
    let name = name.trim_matches('.');
    if name.is_empty() {
        return "veil-settings.json".into();
    }
    if name.to_ascii_lowercase().ends_with(".json") {
        name.to_string()
    } else {
        format!("{name}.json")
    }
}

/// A settings file the user picked: its name (no folder) and text.
#[derive(Clone, Serialize)]
pub struct PickedFile {
    name: String,
    /// User data: never logged.
    text: String,
}

impl std::fmt::Debug for PickedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickedFile")
            .field("len", &self.text.len())
            .finish_non_exhaustive()
    }
}

fn main_hwnd(app: &AppHandle) -> Option<isize> {
    #[cfg(windows)]
    {
        app.get_webview_window("main")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        None
    }
}

/// Run a file dialog on a thread of its own (it needs COM and a message loop).
async fn on_dialog_thread<T, F>(f: F) -> Result<T, CallError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, CallError> + Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("veil-file-dialog".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|_| CallError::internal("Couldn't open the file dialog."))?;
    rx.await
        .map_err(|_| CallError::internal("Couldn't open the file dialog."))?
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Save the engine's settings export where the user picks (Windows' save
/// dialog, kept out of captures). Resolves the file name, or null when the
/// user cancelled.
#[tauri::command]
pub async fn settings_file_save(
    app: AppHandle,
    text: String,
    suggested_name: String,
) -> Result<Option<String>, CallError> {
    if text.len() > SETTINGS_FILE_MAX {
        return Err(CallError::bad_request(
            "Those settings are too large to save.",
        ));
    }
    let owner = main_hwnd(&app);
    let name = safe_file_name(&suggested_name);
    on_dialog_thread(move || {
        #[cfg(windows)]
        {
            let path = crate::dialog::pick_save(owner, &name).map_err(|e| {
                tracing::warn!(error = %e, "save dialog failed");
                CallError::internal("Couldn't open the save dialog.")
            })?;
            let Some(path) = path else { return Ok(None) };
            std::fs::write(&path, text.as_bytes()).map_err(|e| {
                tracing::warn!(kind = ?e.kind(), "couldn't write a settings file");
                CallError::new("failed", "Couldn't write that file. Try another folder.")
            })?;
            tracing::info!("settings file saved");
            Ok(Some(file_name(&path)))
        }
        #[cfg(not(windows))]
        {
            let _ = (owner, name, text);
            Err(CallError::new(
                "unsupported",
                "Not supported on this system.",
            ))
        }
    })
    .await
}

/// Pick a settings file to import (Windows' open dialog, kept out of
/// captures) and read it. Null when the user cancelled.
#[tauri::command]
pub async fn settings_file_open(app: AppHandle) -> Result<Option<PickedFile>, CallError> {
    let owner = main_hwnd(&app);
    on_dialog_thread(move || {
        #[cfg(windows)]
        {
            let path = crate::dialog::pick_open(owner).map_err(|e| {
                tracing::warn!(error = %e, "open dialog failed");
                CallError::internal("Couldn't open the file dialog.")
            })?;
            let Some(path) = path else { return Ok(None) };
            let too_large = || {
                CallError::bad_request(
                    "That file is too large to be Veil settings (384 KB at most).",
                )
            };
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if size > SETTINGS_FILE_MAX as u64 {
                return Err(too_large());
            }
            let bytes = std::fs::read(&path).map_err(|e| {
                tracing::warn!(kind = ?e.kind(), "couldn't read a settings file");
                CallError::new("failed", "Couldn't read that file.")
            })?;
            if bytes.len() > SETTINGS_FILE_MAX {
                return Err(too_large());
            }
            let text = String::from_utf8(bytes)
                .map_err(|_| CallError::bad_request("That file isn't a Veil settings file."))?;
            Ok(Some(PickedFile {
                name: file_name(&path),
                text,
            }))
        }
        #[cfg(not(windows))]
        {
            let _ = owner;
            Err(CallError::new(
                "unsupported",
                "Not supported on this system.",
            ))
        }
    })
    .await
}

#[tauri::command]
pub async fn open_external(target: String) -> Result<(), CallError> {
    let path: std::ffi::OsString = match target.as_str() {
        "github" => REPO_URL.into(),
        "logs_folder" => {
            let dir = crate::paths::AppPaths::from_env().logs;
            let _ = std::fs::create_dir_all(&dir);
            dir.into_os_string()
        }
        "config_folder" => {
            let dir = crate::paths::AppPaths::from_env().config_dir;
            let _ = std::fs::create_dir_all(&dir);
            dir.into_os_string()
        }
        // Selected in its folder, ready to drag onto the extensions page.
        "browser_extension_folder" => {
            let dir = blocking(browser::extension_dir).await?;
            return blocking(move || reveal_path(dir.as_os_str())).await;
        }
        _ => return Err(CallError::bad_request("Unknown link.")),
    };
    blocking(move || open_path(&path)).await
}

#[cfg(windows)]
fn reveal_path(path: &std::ffi::OsStr) -> Result<(), CallError> {
    crate::win::reveal(path).map_err(|e| {
        tracing::warn!(error = %e, "explorer reveal failed");
        CallError::new("failed", "Windows couldn't open that.")
    })
}

#[cfg(not(windows))]
fn reveal_path(path: &std::ffi::OsStr) -> Result<(), CallError> {
    open_path(path)
}

#[cfg(windows)]
fn open_path(path: &std::ffi::OsStr) -> Result<(), CallError> {
    crate::win::shell_open(path).map_err(|e| {
        tracing::warn!(error = %e, "shell open failed");
        CallError::new("failed", "Windows couldn't open that.")
    })
}

#[cfg(not(windows))]
fn open_path(_path: &std::ffi::OsStr) -> Result<(), CallError> {
    Err(CallError::new(
        "unsupported",
        "Not supported on this system.",
    ))
}

/// Live pictures for the source picker: a JPEG `data:` URL per id, or null
/// when a source has none (the picker shows an icon). Ids left out of the
/// answer weren't reached in time; the picker keeps their last picture.
/// Rejects with `busy` while the previous call still runs.
#[tauri::command]
pub async fn source_thumbnails(
    ids: Vec<String>,
    max_width: u32,
) -> Result<Vec<crate::thumbnails::Thumbnail>, CallError> {
    blocking(move || crate::thumbnails::capture(ids, max_width)).await
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// Finish turning Veil off: the frontend has asked the engine first
/// (`engine.shutdown`, which marks Veil off and ends it). With no engine
/// connected there's nothing to ask, so the app marks Veil off itself. Then
/// the app quits; it stays off until the user opens Veil again.
#[tauri::command]
pub fn turn_off(app: AppHandle, engine: State<'_, Engine>) -> Result<(), CallError> {
    let paths = AppPaths::from_env();
    if !power::is_off(&paths) {
        if engine.is_connected() {
            return Err(CallError::new(
                "busy",
                "Veil's engine is still running. Try turning Veil off again.",
            ));
        }
        if let Err(e) = power::mark_off(&paths) {
            tracing::warn!(kind = ?e.kind(), "couldn't save that Veil is off");
            return Err(CallError::internal(
                "Couldn't save that Veil is off, so it stays on.",
            ));
        }
    }
    tracing::info!("Veil is off");
    crate::quit_quietly(&app);
    Ok(())
}

/// Turn Veil back on while the app is open (opening Veil does this by itself).
#[tauri::command]
pub fn turn_on() -> Result<(), CallError> {
    match power::turn_on(&AppPaths::from_env()) {
        Ok(_) => Ok(()),
        Err(e) => {
            tracing::warn!(kind = ?e.kind(), "couldn't turn Veil back on");
            Err(CallError::internal("Couldn't turn Veil back on."))
        }
    }
}

#[tauri::command]
pub fn update_status(updater: State<'_, Updater>) -> UpdateStatus {
    updater.status()
}

/// Check now. Answers at once; progress comes as `update-status` events.
#[tauri::command]
pub fn update_check(updater: State<'_, Updater>) -> Result<UpdateStatus, CallError> {
    updater.request_check()?;
    Ok(updater.status())
}

/// Restart now: installs the ready update and quits (the installer opens
/// Veil again). Refuses with `busy` while the engine has a session open.
#[tauri::command]
pub async fn update_restart(app: AppHandle) -> Result<(), CallError> {
    let handle = app.clone();
    blocking(move || {
        let state = handle.state::<Engine>().status().map(|s| s.state);
        handle.state::<Updater>().restart(state)
    })
    .await?;
    crate::quit_quietly(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PRACTICE_SHEET_HTML as SHEET;
    use super::safe_file_name;

    #[test]
    fn save_dialog_names_are_plain_json_file_names() {
        assert_eq!(
            safe_file_name("veil-settings-2026-12-06.json"),
            "veil-settings-2026-12-06.json"
        );
        assert_eq!(safe_file_name(r"..\..\evil"), "evil.json");
        assert_eq!(safe_file_name("a/b:c*?.JSON"), "abc.JSON");
        assert_eq!(safe_file_name(""), "veil-settings.json");
        assert_eq!(safe_file_name("..."), "veil-settings.json");
        assert!(safe_file_name(&"x".repeat(500)).len() <= 69);
    }

    #[test]
    fn practice_sheet_is_offline_and_scanner_safe() {
        // Locked down: no network, nothing external.
        assert!(SHEET.contains("default-src 'none'"));
        assert!(!SHEET.contains("http://") && !SHEET.contains("https://"));
        // Token-shaped strings are only assembled at runtime.
        for literal in [
            "sk_live_",
            "ghp_",
            "-----BEGIN OPENSSH",
            "AKIAIOSFODNN7EXAMPLE",
        ] {
            assert!(
                !SHEET.contains(literal),
                "{literal} must not appear literally"
            );
        }
    }
}
