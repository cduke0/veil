//! The PIN lock and settings files through the engine's API: every guarded
//! method refused while locked and allowed once unlocked, unlocking per
//! connection and running out, wrong PINs, hotkeys, Discord's Show, and
//! importing and exporting settings.

use serde_json::Value;
use veil_core::config::{Config, Strictness};
use veil_protocol::{
    Call, ClientKind, ConfigSet, DiscordGate, Empty, ErrorCode, Event, GateKind, HideFront,
    HotkeyAction, PauseImageData, PickHide, PickMode, PinClear, PinSet, PinUnlock, ProtectionOff,
    SettingsText, SpotlightParams, Toggle,
};

use super::{ApiError, ClientCtx};
use crate::ipc::conn::{GUARDED, METHODS, guarded};
use crate::lock::UNLOCK_MS;
use crate::testutil::{Harness, TOKEN, hello};

const PIN: &str = "482916";

fn e() -> Empty {
    Empty {}
}

fn code(r: Result<Value, ApiError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

fn client(h: &Harness, kind: ClientKind) -> ClientCtx {
    let mut ctx = h.engine.connect(Some(5150));
    h.engine
        .authenticate(&mut ctx, &hello(kind, TOKEN))
        .unwrap();
    ctx
}

fn set_pin(h: &Harness, pin: &str) {
    let r = h
        .call(Call::LockSet(PinSet {
            pin: pin.into(),
            old_pin: None,
        }))
        .unwrap();
    assert_eq!(r["ok"], true);
}

fn unlock(h: &Harness, ctx: &ClientCtx, pin: &str, discord: bool) -> Value {
    h.call_as(
        ctx,
        Call::LockUnlock(PinUnlock {
            pin: pin.into(),
            discord,
        }),
    )
    .unwrap()
}

fn lock_status(h: &Harness, ctx: &ClientCtx) -> Value {
    h.call_as(ctx, Call::LockStatus(e())).unwrap()
}

fn start(h: &Harness) {
    h.call(Call::SessionStart(veil_protocol::SessionStart {
        real_source_id: "screen:0:0".into(),
        source_name: None,
        display_bounds: None,
        output_source_id: None,
        context: veil_protocol::StreamContext {
            kind: veil_protocol::StreamKind::Standalone,
            guild_id: None,
            channel_id: None,
        },
    }))
    .unwrap();
}

/// One call of every guarded method.
fn guarded_calls(h: &Harness) -> Vec<Call> {
    let export = h.call(Call::ConfigExport(e())).unwrap();
    vec![
        Call::ConfigImport(SettingsText {
            text: export["text"].as_str().unwrap().to_string(),
        }),
        Call::ConfigSet(ConfigSet {
            config: Config {
                strictness: Strictness::Relaxed,
                ..h.engine.current_config()
            },
        }),
        Call::ControlProtectionOff(ProtectionOff::default()),
        Call::ControlReveal(e()),
        Call::ControlClearManual(e()),
        Call::PauseSetImage(PauseImageData {
            data: "bm90IGEgcGljdHVyZQ==".into(),
        }),
        Call::PauseClearImage(e()),
        Call::VaultRemove(veil_protocol::VaultRemove { id: "x".into() }),
        Call::VaultClear(e()),
        // Last: it turns Veil off.
        Call::EngineShutdown(e()),
    ]
}

/// One call of every open method that changes something (reads are
/// covered by `every_method_is_guarded_or_deliberately_open`).
fn open_calls() -> Vec<Call> {
    vec![
        Call::ControlPanic(Toggle { on: Some(true) }),
        Call::ControlPanic(Toggle { on: Some(false) }),
        Call::ControlPause(Toggle { on: Some(true) }),
        Call::ControlPause(Toggle { on: Some(false) }),
        Call::ControlPickHide(PickHide {
            mode: PickMode::Click,
        }),
        Call::ControlHideFrontApp(HideFront::default()),
        Call::ControlPreview(Toggle::default()),
        Call::ControlHighlights(Toggle::default()),
        Call::ControlSpotlight(SpotlightParams {
            on: Some(false),
            pick: None,
        }),
        Call::ControlClearReveals(e()),
        Call::ControlProtectionOn(e()),
        Call::DiscordHideShown(e()),
        Call::ConfigGet(e()),
        Call::ConfigExport(e()),
        Call::StatusGet(e()),
        Call::PauseGetImage(e()),
        Call::LockStatus(e()),
    ]
}

#[test]
fn without_a_pin_nothing_is_locked() {
    let h = Harness::new();
    start(&h);
    let other = client(&h, ClientKind::DiscordMod);
    assert_eq!(
        lock_status(&h, &other),
        serde_json::json!({"set": false, "unlocked": true, "unlockMs": null, "retryMs": null, "damaged": false})
    );
    for call in guarded_calls(&h) {
        let method = call.method();
        if let Err(err) = h.call_as(&other, call) {
            assert_ne!(err.code, ErrorCode::Locked, "{method}");
        }
    }
    // Locking without a PIN does nothing; unlocking has nothing to check.
    h.call(Call::LockLock(e())).unwrap();
    assert_eq!(lock_status(&h, &other)["unlocked"], true);
    assert_eq!(
        code(h.call(Call::LockUnlock(PinUnlock {
            pin: PIN.into(),
            discord: false
        }))),
        ErrorCode::BadRequest
    );
}

#[test]
fn every_guarded_method_is_refused_while_locked_and_allowed_once_unlocked() {
    let h = Harness::new();
    start(&h);
    set_pin(&h, PIN);
    let app = client(&h, ClientKind::App);
    assert_eq!(lock_status(&h, &app)["set"], true);
    assert_eq!(lock_status(&h, &app)["unlocked"], false);

    let calls = guarded_calls(&h);
    let methods: Vec<&str> = calls.iter().map(Call::method).collect();
    for m in GUARDED {
        assert!(methods.contains(m), "{m} has no test call");
    }
    let before = h.engine.current_config();
    for call in guarded_calls(&h) {
        let method = call.method();
        let err = h.call_as(&app, call).expect_err(method);
        assert_eq!(err.code, ErrorCode::Locked, "{method}");
        assert_eq!(err.message, super::LOCKED_MESSAGE);
    }
    assert_eq!(h.engine.current_config(), before, "nothing changed");
    assert!(status_off_ms(&h).is_null(), "protection stayed on");
    // A "not sure" prompt's Show needs the PIN; Keep never does.
    let answer = |choice| {
        Call::NotSureAnswer(veil_protocol::NotSureAnswer {
            id: "x".into(),
            choice,
        })
    };
    assert_eq!(
        code(h.call_as(&app, answer(veil_protocol::NotSureChoice::Show))),
        ErrorCode::Locked
    );
    if let Err(err) = h.call_as(&app, answer(veil_protocol::NotSureChoice::Keep)) {
        assert_ne!(err.code, ErrorCode::Locked, "notSure.answer keep");
    }

    // Open methods work while locked.
    for call in open_calls() {
        let method = call.method();
        assert!(!guarded(method));
        if let Err(err) = h.call_as(&app, call) {
            assert_ne!(err.code, ErrorCode::Locked, "{method}");
        }
    }

    assert!(!h.engine.is_shutting_down(), "Veil stayed on");

    // Unlocked: every guarded method goes through (or fails for its own reasons).
    assert_eq!(unlock(&h, &app, PIN, false)["ok"], true);
    for call in guarded_calls(&h) {
        if matches!(call, Call::EngineShutdown(_)) {
            continue;
        }
        let method = call.method();
        if let Err(err) = h.call_as(&app, call) {
            assert_ne!(err.code, ErrorCode::Locked, "{method}");
        }
    }
    assert_eq!(h.engine.current_config().strictness, Strictness::Relaxed);
    assert!(status_off_ms(&h).is_u64(), "protection is off");
    assert_eq!(
        h.call_as(&app, Call::EngineShutdown(e())).unwrap(),
        serde_json::json!({})
    );
    assert!(h.engine.is_shutting_down(), "Veil turned off");
    // Every method is classified (see conn.rs); the lock methods check PINs themselves.
    assert!(
        METHODS
            .iter()
            .filter(|m| m.starts_with("lock."))
            .all(|m| !guarded(m))
    );
}

fn status_off_ms(h: &Harness) -> Value {
    h.call(Call::StatusGet(e())).unwrap()["protectionOffMs"].clone()
}

#[test]
fn unlocking_is_per_connection_and_runs_out_unless_used() {
    let h = Harness::new();
    set_pin(&h, PIN);
    let a = client(&h, ClientKind::App);
    let b = client(&h, ClientKind::Cli);
    let set_relaxed = |ctx: &ClientCtx| {
        h.call_as(
            ctx,
            Call::ConfigSet(ConfigSet {
                config: Config {
                    strictness: Strictness::Relaxed,
                    ..Config::default()
                },
            }),
        )
    };
    assert_eq!(unlock(&h, &a, PIN, false)["ok"], true);
    assert!(set_relaxed(&a).is_ok());
    assert_eq!(
        code(set_relaxed(&b)),
        ErrorCode::Locked,
        "b is still locked"
    );
    let st = lock_status(&h, &a);
    assert_eq!(st["unlocked"], true);
    assert_eq!(st["unlockMs"], UNLOCK_MS);

    // Each guarded call keeps it unlocked a while longer.
    h.advance(UNLOCK_MS - 1_000);
    assert!(set_relaxed(&a).is_ok());
    h.advance(UNLOCK_MS - 1_000);
    assert!(set_relaxed(&a).is_ok());
    // Left alone for the whole time: locked again.
    h.advance(UNLOCK_MS);
    assert_eq!(code(set_relaxed(&a)), ErrorCode::Locked);
    assert_eq!(lock_status(&h, &a)["unlocked"], false);
    assert!(lock_status(&h, &a)["unlockMs"].is_null());

    // lock.lock locks every connection at once; a closed connection forgets.
    unlock(&h, &a, PIN, false);
    unlock(&h, &b, PIN, false);
    h.call_as(&b, Call::LockLock(e())).unwrap();
    assert_eq!(code(set_relaxed(&a)), ErrorCode::Locked);
    assert_eq!(code(set_relaxed(&b)), ErrorCode::Locked);
    unlock(&h, &a, PIN, false);
    h.engine.disconnect(a.conn);
    assert_eq!(lock_status(&h, &a)["unlocked"], false);
}

#[test]
fn wrong_pins_back_off_and_never_unlock() {
    let h = Harness::new();
    set_pin(&h, PIN);
    let app = client(&h, ClientKind::App);
    for _ in 0..2 {
        let r = unlock(&h, &app, "000000", false);
        assert_eq!(r, serde_json::json!({"ok": false, "retryMs": null}));
    }
    let r = unlock(&h, &app, "000000", false);
    assert_eq!(r, serde_json::json!({"ok": false, "retryMs": 30_000}));
    // During the wait even the right PIN isn't checked.
    h.advance(10_000);
    let r = unlock(&h, &app, PIN, false);
    assert_eq!(r, serde_json::json!({"ok": false, "retryMs": 20_000}));
    assert_eq!(lock_status(&h, &app)["retryMs"], 20_000);
    assert_eq!(lock_status(&h, &app)["unlocked"], false);
    // The wait is for everyone, not per connection.
    let other = client(&h, ClientKind::DiscordMod);
    assert_eq!(unlock(&h, &other, PIN, false)["ok"], false);
    h.advance(20_000);
    assert_eq!(unlock(&h, &app, PIN, false)["ok"], true);
    assert_eq!(lock_status(&h, &app)["retryMs"], Value::Null);

    // Malformed PINs are refused without counting as a try.
    for bad in ["12", "1234567890123", "12ab", ""] {
        assert_eq!(
            code(h.call_as(
                &app,
                Call::LockUnlock(PinUnlock {
                    pin: bad.into(),
                    discord: false
                })
            )),
            ErrorCode::BadRequest
        );
    }
    assert_eq!(lock_status(&h, &app)["retryMs"], Value::Null);
}

#[test]
fn the_wait_after_wrong_pins_survives_an_engine_restart() {
    let h = Harness::new();
    set_pin(&h, PIN);
    for _ in 0..3 {
        unlock(&h, &h.ctx, "111111", false);
    }
    h.advance(30_000);
    // The fourth wrong PIN: a minute's wait.
    assert_eq!(unlock(&h, &h.ctx, "111111", false)["retryMs"], 60_000);
    let file = std::fs::read(h.dir.path().join("lock.json")).unwrap();
    let h2 = Harness::build(super::RunMode::Normal, |dir| {
        std::fs::write(dir.join("lock.json"), &file).unwrap();
    });
    let st = lock_status(&h2, &h2.ctx);
    assert_eq!(st["set"], true);
    assert_eq!(st["unlocked"], false);
    let wait = st["retryMs"].as_u64().expect("still waiting");
    assert!(wait > 50_000 && wait <= 60_000, "{wait}");
    assert_eq!(unlock(&h2, &h2.ctx, PIN, false)["ok"], false);
}

#[test]
fn changing_and_removing_the_pin_need_the_current_one() {
    let h = Harness::new();
    set_pin(&h, PIN);
    let app = client(&h, ClientKind::App);
    // No current PIN given, or a wrong one: refused.
    assert_eq!(
        code(h.call_as(
            &app,
            Call::LockSet(PinSet {
                pin: "1357".into(),
                old_pin: None
            })
        )),
        ErrorCode::BadRequest
    );
    let r = h
        .call_as(
            &app,
            Call::LockSet(PinSet {
                pin: "1357".into(),
                old_pin: Some("999999".into()),
            }),
        )
        .unwrap();
    assert_eq!(r["ok"], false);
    // A new PIN must be 4-12 digits.
    assert_eq!(
        code(h.call_as(
            &app,
            Call::LockSet(PinSet {
                pin: "13a7".into(),
                old_pin: Some(PIN.into()),
            })
        )),
        ErrorCode::BadRequest
    );
    let r = h
        .call_as(
            &app,
            Call::LockSet(PinSet {
                pin: "1357".into(),
                old_pin: Some(PIN.into()),
            }),
        )
        .unwrap();
    assert_eq!(r["ok"], true);
    // The changer is unlocked; everyone else (the old PIN's holders) is locked.
    assert_eq!(lock_status(&h, &app)["unlocked"], true);
    assert_eq!(lock_status(&h, &h.ctx)["unlocked"], false);
    assert_eq!(unlock(&h, &h.ctx, PIN, false)["ok"], false);
    assert_eq!(unlock(&h, &h.ctx, "1357", false)["ok"], true);

    let r = h
        .call_as(&app, Call::LockClear(PinClear { pin: "2468".into() }))
        .unwrap();
    assert_eq!(r["ok"], false);
    assert!(h.dir.path().join("lock.json").exists());
    let r = h
        .call_as(&app, Call::LockClear(PinClear { pin: "1357".into() }))
        .unwrap();
    assert_eq!(r["ok"], true);
    assert!(!h.dir.path().join("lock.json").exists());
    let other = client(&h, ClientKind::DiscordMod);
    assert_eq!(lock_status(&h, &other)["set"], false);
    assert_eq!(lock_status(&h, &other)["unlocked"], true);
    let locks: Vec<bool> = h
        .events()
        .into_iter()
        .filter_map(|e| match e {
            Event::Lock(l) => Some(l.set),
            _ => None,
        })
        .collect();
    assert_eq!(locks, vec![true, true, false], "set, changed, removed");
}

#[test]
fn the_pin_never_leaves_the_engine() {
    let h = Harness::new();
    set_pin(&h, PIN);
    unlock(&h, &h.ctx, "777777", false);
    unlock(&h, &h.ctx, PIN, false);
    let file = std::fs::read_to_string(h.dir.path().join("lock.json")).unwrap();
    assert!(!file.contains(PIN));
    let config = std::fs::read_to_string(h.dir.path().join("config.json")).unwrap_or_default();
    assert!(!config.contains(PIN) && !config.contains("argon2"));
    let mut seen = serde_json::to_string(&lock_status(&h, &h.ctx)).unwrap();
    seen.push_str(&h.call(Call::ConfigExport(e())).unwrap().to_string());
    seen.push_str(&serde_json::to_string(&h.events()).unwrap());
    assert!(!seen.contains(PIN) && !seen.contains("777777"));
    assert!(!seen.contains("hash") && !seen.contains("salt"));
}

#[test]
fn a_damaged_lock_file_keeps_everything_locked() {
    let h = Harness::build(super::RunMode::Normal, |dir| {
        std::fs::write(dir.join("lock.json"), b"{ damaged").unwrap();
    });
    let st = lock_status(&h, &h.ctx);
    assert_eq!(st["set"], true);
    assert_eq!(st["damaged"], true);
    assert_eq!(st["unlocked"], false);
    assert_eq!(
        code(h.call(Call::ConfigSet(ConfigSet {
            config: Config::default()
        }))),
        ErrorCode::Locked
    );
    let err = h
        .call(Call::LockUnlock(PinUnlock {
            pin: PIN.into(),
            discord: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);
    assert!(err.message.contains("lock.json"), "says how to reset it");
    assert_eq!(
        code(h.call(Call::LockSet(PinSet {
            pin: PIN.into(),
            old_pin: None
        }))),
        ErrorCode::Unsupported
    );
}

#[test]
fn hotkeys_that_turn_protection_down_dont_act_while_locked() {
    let h = Harness::new();
    start(&h);
    set_pin(&h, PIN);
    h.events();
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert!(status_off_ms(&h).is_null(), "protection stayed on");
    h.engine.on_hotkey(HotkeyAction::Reveal);
    assert!(h.factory.pipeline().state.lock().picks.is_empty());
    let ev = h.events();
    assert!(!ev.iter().any(|e| matches!(e, Event::Hotkey(_))));
    let codes: Vec<String> = ev
        .iter()
        .filter_map(|e| match e {
            Event::Notice(n) => Some(n.code.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(codes, vec!["hotkey_locked", "hotkey_locked"]);
    // Even with the app unlocked: a key press can't enter a PIN.
    unlock(&h, &h.ctx, PIN, false);
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert!(status_off_ms(&h).is_null());

    // Panic and the other covering hotkeys still work.
    h.engine.on_hotkey(HotkeyAction::Panic);
    assert!(h.factory.pipeline().state.lock().panic);
    // Protection off from the (unlocked) app; the hotkey may turn it back on.
    h.call(Call::ControlProtectionOff(ProtectionOff::default()))
        .unwrap();
    assert!(status_off_ms(&h).is_u64());
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert!(status_off_ms(&h).is_null(), "back on: that's never locked");
}

#[test]
fn a_locked_discord_cant_show_a_dm_until_the_app_unlocks_it() {
    let h = Harness::new();
    let discord = client(&h, ClientKind::DiscordMod);
    h.call_as(
        &discord,
        Call::DiscordAttach(veil_protocol::DiscordAttach {
            hwnd: crate::testutil::DISCORD_HWND.to_string(),
            pid: 4321,
            discord_version: "1.0.9999".into(),
            channel: veil_protocol::DiscordChannel::Stable,
            mod_version: "0.1.0".into(),
            coexisting_mods: vec![],
            self_test: veil_protocol::SelfTestReport::default(),
        }),
    )
    .unwrap();
    start(&h);
    set_pin(&h, PIN);
    h.events();
    let regions = |seq: u64, shown: bool| {
        Call::DiscordRegions(veil_protocol::DiscordRegions {
            seq,
            dpr: 1.0,
            regions: vec![],
            gate: Some(DiscordGate {
                kind: Some(GateKind::Dm),
                shown,
            }),
            theme: None,
        })
    };
    // Shown while locked: not honoured, the mods are told to hide it again.
    h.call_as(&discord, regions(1, true)).unwrap();
    let ev = h.events();
    assert!(ev.iter().any(|e| matches!(e, Event::DiscordHideShown(_))));
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Notice(n) if n.code == "discord_show_locked"))
    );
    assert!(h.call(Call::StatusGet(e())).unwrap()["discordShown"].is_null());
    // The mod hid it.
    h.call_as(&discord, regions(2, false)).unwrap();

    // The app unlocks, for Discord too: now Show works there.
    unlock(&h, &h.ctx, PIN, true);
    assert!(
        h.events()
            .iter()
            .any(|e| matches!(e, Event::Lock(l) if l.set))
    );
    assert_eq!(lock_status(&h, &discord)["unlocked"], true);
    h.call_as(&discord, regions(3, true)).unwrap();
    assert_eq!(h.call(Call::StatusGet(e())).unwrap()["discordShown"], "dm");

    // Lock now: everything locks, and what Discord shows is hidden again.
    h.events();
    h.call(Call::LockLock(e())).unwrap();
    let ev = h.events();
    assert!(ev.iter().any(|e| matches!(e, Event::DiscordHideShown(_))));
    assert!(h.call(Call::StatusGet(e())).unwrap()["discordShown"].is_null());
    assert_eq!(lock_status(&h, &discord)["unlocked"], false);

    // Unlocking only the app leaves Discord locked.
    unlock(&h, &h.ctx, PIN, false);
    assert_eq!(lock_status(&h, &discord)["unlocked"], false);
}

#[test]
fn settings_export_and_import_round_trip_and_import_needs_the_pin() {
    let h = Harness::new();
    let mut config = h.engine.current_config();
    config.strictness = Strictness::Paranoid;
    config.personal_words = vec!["Example Place".into()];
    h.call(Call::ConfigSet(ConfigSet { config })).unwrap();
    let text = h.call(Call::ConfigExport(e())).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(text.contains("\"format\": \"veil-settings\""));

    // Back to defaults, then preview and import the file.
    h.call(Call::ConfigSet(ConfigSet {
        config: Config::default(),
    }))
    .unwrap();
    let preview = h
        .call(Call::ConfigImportPreview(SettingsText {
            text: text.clone(),
        }))
        .unwrap();
    assert_eq!(preview["formatVersion"], 1);
    let keys: Vec<&str> = preview["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert!(keys.contains(&"strictness") && keys.contains(&"personalWords"));
    assert_eq!(
        h.engine.current_config().strictness,
        Strictness::Balanced,
        "a preview changes nothing"
    );

    set_pin(&h, PIN);
    let app = client(&h, ClientKind::App);
    // Previewing is open; importing is locked.
    assert!(
        h.call_as(
            &app,
            Call::ConfigImportPreview(SettingsText { text: text.clone() })
        )
        .is_ok()
    );
    assert_eq!(
        code(h.call_as(
            &app,
            Call::ConfigImport(SettingsText { text: text.clone() })
        )),
        ErrorCode::Locked
    );
    unlock(&h, &app, PIN, false);
    h.events();
    let saved = h
        .call_as(&app, Call::ConfigImport(SettingsText { text }))
        .unwrap();
    assert_eq!(saved["strictness"], "paranoid");
    assert_eq!(
        h.engine.current_config().personal_words,
        vec!["Example Place".to_string()]
    );
    assert!(h.events().iter().any(|e| matches!(e, Event::Config(_))));

    // Not a settings file: a plain error that doesn't echo the file.
    let err = h
        .call_as(
            &app,
            Call::ConfigImportPreview(SettingsText {
                text: "Example Secret Text".into(),
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(!err.message.contains("Example Secret"));
}

#[test]
fn deleting_the_lock_file_is_the_reset() {
    let h = Harness::new();
    set_pin(&h, PIN);
    let app = client(&h, ClientKind::App);
    assert_eq!(lock_status(&h, &app)["unlocked"], false);
    h.events();
    std::fs::remove_file(h.dir.path().join("lock.json")).unwrap();
    h.advance(1_000);
    h.engine.pump();
    let st = lock_status(&h, &app);
    assert_eq!(st["set"], false);
    assert_eq!(st["unlocked"], true);
    assert!(
        h.events()
            .iter()
            .any(|e| matches!(e, Event::Lock(l) if !l.set))
    );
}
