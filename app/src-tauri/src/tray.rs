//! The tray icon: status-aware icon and tooltip, plus a small menu (Open Veil,
//! start/stop, panic, pause, protection off/on, turn Veil off, quit). The view
//! is a pure function of engine status so it can be tested without a tray.

use std::sync::Mutex;

use serde_json::json;
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use veil_core::config::PanicMode;
use veil_protocol::{EngineState, SourceList, Status, StreamKind};

use crate::engine::Engine;
use crate::prefs::Prefs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayIconKind {
    Idle,
    Protecting,
    Paused,
    Panic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectAction {
    Start,
    Stop,
    StopPractice,
    Nothing,
}

/// What the protection item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionAction {
    /// Protection off for this many minutes.
    TurnOff(u32),
    TurnOn,
    /// Paranoid asks first, in the app: open it on Home.
    OpenApp,
    Nothing,
}

/// The settings the tray shows or acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayPrefs {
    pub panic_mode: PanicMode,
    pub paranoid: bool,
    pub protection_off_minutes: u32,
}

impl Default for TrayPrefs {
    fn default() -> Self {
        Self {
            panic_mode: PanicMode::Black,
            paranoid: false,
            protection_off_minutes: 5,
        }
    }
}

/// "4:05" (rounded up), or "1:02:03" past an hour.
pub fn format_remaining(ms: u64) -> String {
    let total = ms.div_ceil(1000);
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    pub icon: TrayIconKind,
    pub tooltip: String,
    pub protect_label: &'static str,
    pub protect_action: ProtectAction,
    pub panic_label: &'static str,
    pub panic_enabled: bool,
    pub pause_label: &'static str,
    pub pause_enabled: bool,
    pub protection_label: String,
    pub protection_action: ProtectionAction,
}

/// The view with default settings but `panic_mode` (tests' shorthand).
#[cfg(test)]
pub fn tray_view(status: Option<&Status>, connected: bool, panic_mode: PanicMode) -> TrayView {
    tray_view_with(
        status,
        connected,
        &TrayPrefs {
            panic_mode,
            ..TrayPrefs::default()
        },
    )
}

pub fn tray_view_with(status: Option<&Status>, connected: bool, prefs: &TrayPrefs) -> TrayView {
    let panic_mode = prefs.panic_mode;
    let mut view = TrayView {
        icon: TrayIconKind::Idle,
        tooltip: "Veil — Engine not running".into(),
        protect_label: "Start protecting",
        protect_action: ProtectAction::Nothing,
        panic_label: "Panic",
        panic_enabled: false,
        pause_label: "Pause",
        pause_enabled: false,
        protection_label: "Turn protection off".into(),
        protection_action: ProtectionAction::Nothing,
    };
    let Some(status) = status.filter(|_| connected) else {
        if connected {
            view.tooltip = "Veil — Idle".into();
        }
        return view;
    };

    let active = matches!(
        status.state,
        EngineState::Live | EngineState::Practice | EngineState::Starting
    );
    let (icon, tooltip, label, action) = match status.state {
        EngineState::Idle => (
            TrayIconKind::Idle,
            "Veil — Idle",
            "Start protecting",
            ProtectAction::Start,
        ),
        EngineState::Practice => (
            TrayIconKind::Protecting,
            "Veil — Practice mode",
            "Stop practice",
            ProtectAction::StopPractice,
        ),
        EngineState::Starting => (
            TrayIconKind::Protecting,
            "Veil — Starting…",
            "Stop protecting",
            ProtectAction::Stop,
        ),
        EngineState::Live => {
            let discord = !matches!(status.session_kind, None | Some(StreamKind::Standalone));
            let tooltip = if discord {
                "Veil — Live in Discord"
            } else {
                "Veil — Protecting"
            };
            (
                TrayIconKind::Protecting,
                tooltip,
                "Stop protecting",
                ProtectAction::Stop,
            )
        }
        EngineState::Stopping => (
            TrayIconKind::Idle,
            "Veil — Stopping…",
            "Stop protecting",
            ProtectAction::Nothing,
        ),
    };
    view.icon = icon;
    view.tooltip = tooltip.into();
    view.protect_label = label;
    view.protect_action = action;
    view.panic_enabled = active;
    view.pause_enabled = active;

    if status.failsafe {
        view.tooltip = "Veil — Safety cover on".into();
    }
    if status.paused {
        view.icon = TrayIconKind::Paused;
        view.tooltip = "Veil — Paused".into();
        view.pause_label = "Resume";
    }
    if active {
        match status.protection_off_ms {
            Some(ms) => {
                // No icon of its own: the amber paused one says "not protecting".
                view.icon = TrayIconKind::Paused;
                view.tooltip =
                    format!("Veil — Protection off, back on in {}", format_remaining(ms));
                view.protection_label = "Turn protection back on".into();
                view.protection_action = ProtectionAction::TurnOn;
            }
            None if prefs.paranoid => {
                view.protection_label = "Turn protection off…".into();
                view.protection_action = ProtectionAction::OpenApp;
            }
            None => {
                let minutes = prefs.protection_off_minutes.max(1);
                view.protection_label = format!("Turn protection off for {minutes} min");
                view.protection_action = ProtectionAction::TurnOff(minutes);
            }
        }
    }
    if status.panic {
        view.icon = TrayIconKind::Panic;
        view.tooltip = match panic_mode {
            PanicMode::Freeze => "Veil — Panic: stream frozen",
            PanicMode::Black => "Veil — Panic: stream covered",
        }
        .into();
        view.panic_label = "End panic";
    }
    view
}

/// The source to protect when "Start protecting" is picked from the tray:
/// the last one the user chose (if it still exists), else the primary monitor.
/// Returns `(source id, display bounds for screen sources)`.
pub fn pick_tray_source(
    list: &SourceList,
    last: Option<&str>,
) -> Option<(String, Option<veil_core::Rect>)> {
    if let Some(last) = last {
        if let Some(m) = list.monitors.iter().find(|m| m.source_id == last) {
            return Some((m.source_id.clone(), Some(m.rect)));
        }
        if list.windows.iter().any(|w| w.source_id == last) {
            return Some((last.to_string(), None));
        }
    }
    list.monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| list.monitors.first())
        .map(|m| (m.source_id.clone(), Some(m.rect)))
}

// ---------------------------------------------------------------------------
// Tauri side

pub struct TrayHandles {
    tray: TrayIcon,
    protect: MenuItem<tauri::Wry>,
    panic: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
    protection: MenuItem<tauri::Wry>,
    last: Mutex<Option<TrayView>>,
}

fn icon_bytes(kind: TrayIconKind) -> &'static [u8] {
    match kind {
        TrayIconKind::Idle => include_bytes!("../icons/tray/idle.png"),
        TrayIconKind::Protecting => include_bytes!("../icons/tray/protecting.png"),
        TrayIconKind::Paused => include_bytes!("../icons/tray/paused.png"),
        TrayIconKind::Panic => include_bytes!("../icons/tray/panic.png"),
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Veil", true, None::<&str>)?;
    let protect = MenuItem::with_id(app, "protect", "Start protecting", false, None::<&str>)?;
    let panic = MenuItem::with_id(app, "panic", "Panic", false, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause", false, None::<&str>)?;
    let protection = MenuItem::with_id(
        app,
        "protection",
        "Turn protection off",
        false,
        None::<&str>,
    )?;
    let turn_off = MenuItem::with_id(app, "turn_off", "Turn Veil off…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Veil", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &protect,
            &panic,
            &pause,
            &protection,
            &PredefinedMenuItem::separator(app)?,
            &turn_off,
            &quit,
        ],
    )?;
    let tray = TrayIconBuilder::with_id("veil")
        .icon(Image::from_bytes(icon_bytes(TrayIconKind::Idle))?)
        .tooltip("Veil")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_main(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TrayHandles {
        tray,
        protect,
        panic,
        pause,
        protection,
        last: Mutex::new(None),
    });
    refresh(app);
    Ok(())
}

/// Recompute the view from the engine's latest status and apply what changed.
pub fn refresh(app: &AppHandle) {
    let (Some(handles), Some(engine)) = (app.try_state::<TrayHandles>(), app.try_state::<Engine>())
    else {
        return;
    };
    let prefs = app
        .try_state::<Prefs>()
        .map(|p| p.tray())
        .unwrap_or_default();
    let status = engine.status();
    let view = tray_view_with(status.as_ref(), engine.is_connected(), &prefs);
    let Ok(mut last) = handles.last.lock() else {
        return;
    };
    if last.as_ref() == Some(&view) {
        return;
    }
    let icon_changed = last.as_ref().map(|l| l.icon) != Some(view.icon);
    if icon_changed && let Ok(img) = Image::from_bytes(icon_bytes(view.icon)) {
        let _ = handles.tray.set_icon(Some(img));
    }
    let _ = handles.tray.set_tooltip(Some(&view.tooltip));
    let _ = handles.protect.set_text(view.protect_label);
    let _ = handles
        .protect
        .set_enabled(view.protect_action != ProtectAction::Nothing);
    let _ = handles.panic.set_text(view.panic_label);
    let _ = handles.panic.set_enabled(view.panic_enabled);
    let _ = handles.pause.set_text(view.pause_label);
    let _ = handles.pause.set_enabled(view.pause_enabled);
    let _ = handles.protection.set_text(&view.protection_label);
    let _ = handles
        .protection
        .set_enabled(view.protection_action != ProtectionAction::Nothing);
    *last = Some(view);
}

fn current_view(app: &AppHandle) -> Option<TrayView> {
    app.try_state::<TrayHandles>()?.last.lock().ok()?.clone()
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        "open" => crate::show_main(app),
        "quit" => app.exit(0),
        // The app asks first (and for the PIN when Veil is locked).
        "turn_off" => {
            crate::show_main(app);
            let _ = app.emit("turn-off-request", ());
        }
        "protect" => {
            let Some(view) = current_view(app) else {
                return;
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                protect(&app, view.protect_action).await;
            });
        }
        "protection" => {
            let Some(view) = current_view(app) else {
                return;
            };
            let (method, params) = match view.protection_action {
                ProtectionAction::Nothing => return,
                ProtectionAction::OpenApp => {
                    crate::show_main(app);
                    let _ = app.emit("navigate", json!({ "page": "home", "welcome": false }));
                    return;
                }
                ProtectionAction::TurnOn => ("control.protectionOn", json!({})),
                ProtectionAction::TurnOff(minutes) => {
                    ("control.protectionOff", json!({ "minutes": minutes }))
                }
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let engine = app.state::<Engine>();
                if let Err(e) = engine.call(method, params).await {
                    tracing::warn!(method, code = %e.code, "tray action failed");
                    crate::show_main(&app);
                    // Locked: the app asks for the PIN (the tray can't).
                    if e.code == "locked" {
                        let _ = app.emit(
                            "navigate",
                            crate::Navigate {
                                page: Some(crate::args::Page::Home),
                                welcome: false,
                                unlock: Some(crate::args::UnlockFrom::Tray),
                            },
                        );
                    }
                }
            });
        }
        id @ ("panic" | "pause") => {
            let method = if id == "panic" {
                "control.panic"
            } else {
                "control.pause"
            };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let engine = app.state::<Engine>();
                if let Err(e) = engine.call(method, json!({})).await {
                    tracing::warn!(method, code = %e.code, "tray action failed");
                }
            });
        }
        _ => {}
    }
}

async fn protect(app: &AppHandle, action: ProtectAction) {
    let engine = app.state::<Engine>();
    let result = match action {
        ProtectAction::Nothing => return,
        ProtectAction::Stop => engine.call("session.stop", json!({})).await,
        ProtectAction::StopPractice => {
            engine
                .call("practice.set", json!({ "enabled": false }))
                .await
        }
        ProtectAction::Start => {
            let list = match engine.call("sources.list", json!({})).await {
                Ok(v) => serde_json::from_value::<SourceList>(v).unwrap_or_default(),
                Err(e) => {
                    tracing::warn!(code = %e.code, "tray: sources.list failed");
                    crate::show_main(app);
                    return;
                }
            };
            let last = engine.last_source();
            let Some((source, bounds)) = pick_tray_source(&list, last.as_deref()) else {
                tracing::warn!("tray: nothing to protect");
                crate::show_main(app);
                return;
            };
            engine
                .call(
                    "session.start",
                    json!({
                        "realSourceId": source,
                        "sourceName": null,
                        "displayBounds": bounds,
                        "context": { "kind": "standalone" },
                    }),
                )
                .await
        }
    };
    if let Err(e) = result {
        tracing::warn!(code = %e.code, "tray protect action failed");
        crate::show_main(app);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use veil_core::Rect;
    use veil_protocol::{MonitorSource, WindowSource};

    use super::*;

    fn status(state: EngineState) -> Status {
        Status {
            state,
            ..Status::default()
        }
    }

    #[test]
    fn disconnected_view() {
        let v = tray_view(None, false, PanicMode::Freeze);
        assert_eq!(v.icon, TrayIconKind::Idle);
        assert_eq!(v.tooltip, "Veil — Engine not running");
        assert_eq!(v.protect_action, ProtectAction::Nothing);
        assert!(!v.panic_enabled && !v.pause_enabled);
        // A stale status while disconnected is ignored.
        let s = status(EngineState::Live);
        assert_eq!(tray_view(Some(&s), false, PanicMode::Freeze), v);
    }

    #[test]
    fn idle_view() {
        let v = tray_view(Some(&status(EngineState::Idle)), true, PanicMode::Freeze);
        assert_eq!(v.icon, TrayIconKind::Idle);
        assert_eq!(v.tooltip, "Veil — Idle");
        assert_eq!(v.protect_label, "Start protecting");
        assert_eq!(v.protect_action, ProtectAction::Start);
        assert!(!v.panic_enabled);
    }

    #[test]
    fn live_standalone_and_discord() {
        let mut s = status(EngineState::Live);
        s.session_kind = Some(StreamKind::Standalone);
        let v = tray_view(Some(&s), true, PanicMode::Freeze);
        assert_eq!(v.icon, TrayIconKind::Protecting);
        assert_eq!(v.tooltip, "Veil — Protecting");
        assert_eq!(v.protect_action, ProtectAction::Stop);
        assert!(v.panic_enabled && v.pause_enabled);

        s.session_kind = Some(StreamKind::GuildVoice);
        let v = tray_view(Some(&s), true, PanicMode::Freeze);
        assert_eq!(v.tooltip, "Veil — Live in Discord");
    }

    #[test]
    fn practice_view() {
        let v = tray_view(
            Some(&status(EngineState::Practice)),
            true,
            PanicMode::Freeze,
        );
        assert_eq!(v.icon, TrayIconKind::Protecting);
        assert_eq!(v.protect_label, "Stop practice");
        assert_eq!(v.protect_action, ProtectAction::StopPractice);
    }

    #[test]
    fn paused_and_panic_override() {
        let mut s = status(EngineState::Live);
        s.paused = true;
        let v = tray_view(Some(&s), true, PanicMode::Freeze);
        assert_eq!(v.icon, TrayIconKind::Paused);
        assert_eq!(v.pause_label, "Resume");

        s.panic = true;
        let v = tray_view(Some(&s), true, PanicMode::Freeze);
        assert_eq!(v.icon, TrayIconKind::Panic);
        assert_eq!(v.tooltip, "Veil — Panic: stream frozen");
        assert_eq!(v.panic_label, "End panic");
        let v = tray_view(Some(&s), true, PanicMode::Black);
        assert_eq!(v.tooltip, "Veil — Panic: stream covered");
    }

    #[test]
    fn stopping_disables_protect() {
        let v = tray_view(
            Some(&status(EngineState::Stopping)),
            true,
            PanicMode::Freeze,
        );
        assert_eq!(v.protect_action, ProtectAction::Nothing);
        assert!(!v.panic_enabled);
    }

    #[test]
    fn protection_off_and_back_on() {
        let mut s = status(EngineState::Live);
        let prefs = TrayPrefs {
            protection_off_minutes: 15,
            ..TrayPrefs::default()
        };
        let v = tray_view_with(Some(&s), true, &prefs);
        assert_eq!(v.protection_label, "Turn protection off for 15 min");
        assert_eq!(v.protection_action, ProtectionAction::TurnOff(15));

        s.protection_off_ms = Some(272_400);
        let v = tray_view_with(Some(&s), true, &prefs);
        assert_eq!(v.icon, TrayIconKind::Paused);
        assert_eq!(v.tooltip, "Veil — Protection off, back on in 4:33");
        assert_eq!(v.protection_action, ProtectionAction::TurnOn);
        assert_eq!(v.protection_label, "Turn protection back on");

        // Panic still shows as panic.
        s.panic = true;
        assert_eq!(
            tray_view_with(Some(&s), true, &prefs).icon,
            TrayIconKind::Panic
        );
    }

    #[test]
    fn paranoid_opens_the_app_to_ask() {
        let s = status(EngineState::Live);
        let prefs = TrayPrefs {
            paranoid: true,
            ..TrayPrefs::default()
        };
        let v = tray_view_with(Some(&s), true, &prefs);
        assert_eq!(v.protection_action, ProtectionAction::OpenApp);
        assert_eq!(v.protection_label, "Turn protection off…");
    }

    #[test]
    fn protection_item_needs_a_session() {
        for state in [EngineState::Idle, EngineState::Stopping] {
            let v = tray_view_with(Some(&status(state)), true, &TrayPrefs::default());
            assert_eq!(v.protection_action, ProtectionAction::Nothing);
        }
        assert_eq!(
            tray_view(None, false, PanicMode::Freeze).protection_action,
            ProtectionAction::Nothing
        );
        assert_eq!(format_remaining(7_200_000), "2:00:00");
        assert_eq!(format_remaining(1), "0:01");
    }

    #[test]
    fn failsafe_tooltip() {
        let mut s = status(EngineState::Live);
        s.failsafe = true;
        s.by_category = BTreeMap::new();
        assert_eq!(
            tray_view(Some(&s), true, PanicMode::Freeze).tooltip,
            "Veil — Safety cover on"
        );
    }

    fn sources() -> SourceList {
        SourceList {
            monitors: vec![
                MonitorSource {
                    source_id: "screen:1:0".into(),
                    name: "Display 2".into(),
                    rect: Rect::new(1920, 0, 1920, 1080),
                    primary: false,
                },
                MonitorSource {
                    source_id: "screen:0:0".into(),
                    name: "Display 1".into(),
                    rect: Rect::new(0, 0, 1920, 1080),
                    primary: true,
                },
            ],
            windows: vec![WindowSource {
                source_id: "window:42:0".into(),
                title: "Fake window".into(),
                exe: "notepad.exe".into(),
                rect: Rect::new(10, 10, 800, 600),
            }],
        }
    }

    #[test]
    fn tray_source_prefers_last_then_primary() {
        let list = sources();
        assert_eq!(
            pick_tray_source(&list, None),
            Some(("screen:0:0".into(), Some(Rect::new(0, 0, 1920, 1080))))
        );
        assert_eq!(
            pick_tray_source(&list, Some("screen:1:0")),
            Some(("screen:1:0".into(), Some(Rect::new(1920, 0, 1920, 1080))))
        );
        assert_eq!(
            pick_tray_source(&list, Some("window:42:0")),
            Some(("window:42:0".into(), None))
        );
        // A window that has since closed falls back to the primary monitor.
        assert_eq!(
            pick_tray_source(&list, Some("window:99:0")).map(|s| s.0),
            Some("screen:0:0".into())
        );
        assert_eq!(pick_tray_source(&SourceList::default(), None), None);
    }
}
