//! Engine tests against fakes (see `testutil`). Every IPC method's happy and
//! error paths, the state machine as seen through the API, orchestration,
//! the watchdog with a manual clock, hotkeys and shutdown.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;
use serde_json::Value;
use veil_capture::{CaptureTarget, PickKind, PickOutcome, PipelineEvent};
use veil_core::config::{AppAction, Config, PanicMode, Strictness};
use veil_core::frame::{AnalysisFrame, CpuImage};
use veil_core::scene::{AppIdentity, Candidate, CandidateSource};
use veil_core::{Category, Rect};
use veil_protocol::{
    Call, Check, ClientKind, ConfigSet, CssRect, DiscordAttach, DiscordChannel, DiscordGate,
    DiscordRegions, DomRegion, Empty, ErrorCode, Event, GateKind, HideFront, HotkeyAction,
    PickHide, PickMode, PracticeSet, SelfTestReport, SessionStart, SessionStop, StreamContext,
    StreamKind, Toggle,
};
use veil_sense::{SenseCheck, SenseUpdate};

use super::{ApiError, RunMode};
use crate::hotkeys::{Hotkey, HotkeyControl};
use crate::testutil::{
    APP_WINDOW, DISCORD_HWND, Harness, OUTPUT_HWND, TOKEN, TempDir, hello, window_info,
};

// -- helpers -------------------------------------------------------------------

fn e() -> Empty {
    Empty {}
}

fn code(r: Result<Value, ApiError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

pub(super) fn start_params(real: &str, output: Option<String>, kind: StreamKind) -> SessionStart {
    SessionStart {
        real_source_id: real.into(),
        source_name: None,
        display_bounds: None,
        output_source_id: output,
        context: StreamContext {
            kind,
            guild_id: None,
            channel_id: None,
        },
    }
}

fn start_standalone(h: &Harness, real: &str) -> Value {
    h.call(Call::SessionStart(start_params(
        real,
        None,
        StreamKind::Standalone,
    )))
    .expect("session.start")
}

fn status(h: &Harness) -> Value {
    h.call(Call::StatusGet(e())).unwrap()
}

fn attach(h: &Harness, ctx: &super::ClientCtx, ok: bool) -> Result<Value, ApiError> {
    h.call_as(
        ctx,
        Call::DiscordAttach(DiscordAttach {
            hwnd: DISCORD_HWND.to_string(),
            pid: 4321,
            discord_version: "1.0.9999".into(),
            channel: DiscordChannel::Canary,
            mod_version: "0.1.0".into(),
            coexisting_mods: vec!["vencord".into()],
            self_test: SelfTestReport {
                checks: vec![Check {
                    id: "flux_interceptor".into(),
                    ok,
                    critical: true,
                    message: String::new(),
                }],
            },
        }),
    )
}

fn discord_ctx(h: &Harness) -> super::ClientCtx {
    let mut ctx = h.engine.connect(Some(4321));
    h.engine
        .authenticate(&mut ctx, &hello(ClientKind::DiscordMod, TOKEN))
        .unwrap();
    ctx
}

fn regions(seq: u64, dpr: f64, rects: &[(f64, f64, f64, f64)]) -> Call {
    gated_regions(seq, dpr, rects, Some(DiscordGate::default()))
}

fn themed_regions(seq: u64, theme: Option<veil_core::config::ColorScheme>) -> Call {
    let Call::DiscordRegions(mut p) = regions(seq, 1.0, &[]) else {
        unreachable!()
    };
    p.theme = theme;
    Call::DiscordRegions(p)
}

fn gated_regions(
    seq: u64,
    dpr: f64,
    rects: &[(f64, f64, f64, f64)],
    gate: Option<DiscordGate>,
) -> Call {
    Call::DiscordRegions(DiscordRegions {
        seq,
        dpr,
        regions: rects
            .iter()
            .enumerate()
            .map(|(i, (x, y, w, h))| DomRegion {
                key: format!("r{i}"),
                rect: CssRect {
                    x: *x,
                    y: *y,
                    w: *w,
                    h: *h,
                },
                category: Category::DiscordDms,
            })
            .collect(),
        gate,
        theme: None,
    })
}

fn notices(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Notice(n) => Some(n.code.clone()),
            _ => None,
        })
        .collect()
}

fn statuses(events: &[Event]) -> Vec<veil_protocol::Status> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Status(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn cand(rect: Rect, category: Category, source: CandidateSource) -> Candidate {
    Candidate {
        rect,
        category,
        confidence: 0.95,
        source,
        window: None,
    }
}

#[derive(Default)]
struct RecordingHotkeys(Mutex<Vec<Vec<(HotkeyAction, Hotkey)>>>);

impl HotkeyControl for RecordingHotkeys {
    fn apply(&self, bindings: Vec<(HotkeyAction, Hotkey)>) {
        self.0.lock().push(bindings);
    }
}

// -- config / status / health ------------------------------------------------------

#[test]
fn config_set_sanitizes_saves_broadcasts_and_applies() {
    let h = Harness::new();
    let hk = Arc::new(RecordingHotkeys::default());
    h.engine.set_hotkey_control(hk.clone());
    let mut cfg = Config {
        strictness: Strictness::Paranoid,
        blocked_sites: vec!["https://www.Bank.example/x".into()],
        ..Default::default()
    };
    cfg.hotkeys.panic = "Ctrl+Alt+P".into();
    cfg.stream.holdback_ms = 5_000;
    let saved: Config =
        serde_json::from_value(h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap())
            .unwrap();
    assert_eq!(saved.blocked_sites, vec!["bank.example".to_string()]);
    assert_eq!(saved.stream.holdback_ms, 1000);

    let got: Config = serde_json::from_value(h.call(Call::ConfigGet(e())).unwrap()).unwrap();
    assert_eq!(got, saved);
    assert!(h.dir.path().join("config.json").exists());
    assert!(
        h.events()
            .iter()
            .any(|ev| matches!(ev, Event::Config(c) if *c == saved))
    );
    // Applied live.
    assert_eq!(
        h.factory
            .sense()
            .state
            .lock()
            .config
            .as_ref()
            .map(|c| c.strictness),
        Some(Strictness::Paranoid)
    );
    let applied = hk.0.lock().last().cloned().unwrap();
    assert!(
        applied
            .iter()
            .any(|(a, k)| *a == HotkeyAction::Panic && k.to_string() == "Ctrl+Alt+P")
    );
}

#[test]
fn config_set_reports_save_failures() {
    // config.json is a folder: every save fails.
    let h = Harness::build(RunMode::Normal, |dir| {
        std::fs::create_dir_all(dir.join("config.json")).unwrap();
    });
    assert_eq!(
        code(h.call(Call::ConfigSet(ConfigSet {
            config: Config::default()
        }))),
        ErrorCode::Internal
    );
    let report = h.call(Call::HealthCheck(e())).unwrap();
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "config" && c["ok"] == false)
    );
}

#[test]
fn outside_config_edits_are_applied_and_broadcast() {
    let h = Harness::new();
    h.call(Call::ConfigSet(ConfigSet {
        config: Config::default(),
    }))
    .unwrap();
    h.events();
    let cfg = Config {
        strictness: Strictness::Relaxed,
        ..Default::default()
    };
    std::fs::write(
        h.dir.path().join("config.json"),
        serde_json::to_vec(&cfg).unwrap(),
    )
    .unwrap();
    h.advance(10);
    h.engine.pump();
    assert!(
        h.events()
            .iter()
            .any(|ev| matches!(ev, Event::Config(c) if c.strictness == Strictness::Relaxed))
    );
    assert_eq!(h.engine.current_config().strictness, Strictness::Relaxed);
}

#[test]
fn status_starts_idle() {
    let h = Harness::new();
    let s = status(&h);
    assert_eq!(s["state"], "idle");
    assert_eq!(s["hiddenCount"], 0);
    assert_eq!(s["failsafe"], false);
    assert!(s["sessionId"].is_null());
}

#[test]
fn health_check_aggregates_components() {
    let h = Harness::new();
    let report = h.call(Call::HealthCheck(e())).unwrap();
    assert_eq!(report["ok"], true);
    let ids: Vec<String> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect();
    assert!(ids.contains(&"capture".to_string()));
    assert!(ids.contains(&"sense".to_string()));
    assert!(ids.contains(&"integration.discord.stable".to_string()));
    assert!(h.events().iter().any(|ev| matches!(ev, Event::Health(_))));

    // Sensing reports per-source health; a failing pipeline makes health bad.
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Health(vec![SenseCheck {
            id: "ocr".into(),
            ok: false,
            message: "OCR language pack missing".into(),
        }]))
        .unwrap();
    h.engine.pump();
    *h.factory.fail_pipeline.lock() = Some("no GPU".into());
    assert_eq!(code(h.call(Call::SessionPrepare(e()))), ErrorCode::NotReady);
    let report = h.call(Call::HealthCheck(e())).unwrap();
    assert_eq!(report["ok"], false);
    let checks = report["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["id"] == "sense.ocr" && c["ok"] == false)
    );
    assert!(checks.iter().any(|c| c["id"] == "capture"
        && c["ok"] == false
        && c["message"].as_str().unwrap().contains("no GPU")));
}

#[test]
fn sources_list_excludes_veils_own_windows() {
    let h = Harness::new();
    h.platform.windows.lock().push(veil_protocol::WindowSource {
        source_id: format!("window:{OUTPUT_HWND}:0"),
        title: "Veil".into(),
        exe: "veil-engine.exe".into(),
        rect: Rect::new(0, 0, 10, 10),
    });
    h.call(Call::SessionPrepare(e())).unwrap();
    let list = h.call(Call::SourcesList(e())).unwrap();
    assert_eq!(list["monitors"].as_array().unwrap().len(), 2);
    let windows = list["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0]["sourceId"], format!("window:{APP_WINDOW}:0"));
}

// -- Discord ---------------------------------------------------------------------------

#[test]
fn discord_attach_validates_and_reports_self_test() {
    let h = Harness::new();
    let ctx = discord_ctx(&h);
    let bad = h.call_as(
        &ctx,
        Call::DiscordAttach(DiscordAttach {
            hwnd: "0x1234".into(),
            pid: 1,
            discord_version: String::new(),
            channel: DiscordChannel::Stable,
            mod_version: String::new(),
            coexisting_mods: vec![],
            self_test: SelfTestReport::default(),
        }),
    );
    assert_eq!(code(bad), ErrorCode::BadRequest);

    attach(&h, &ctx, false).unwrap();
    let ev = h.events();
    assert!(notices(&ev).contains(&"mod_selftest_failed".to_string()));
    let report = h.call(Call::HealthCheck(e())).unwrap();
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "discord.selftest.canary" && c["ok"] == false)
    );

    attach(&h, &ctx, true).unwrap();
    assert!(!notices(&h.events()).contains(&"mod_selftest_failed".to_string()));
}

#[test]
fn restart_notice_is_sticky_until_discord_reattaches() {
    let h = Harness::new();
    h.engine.repair_notice(veil_protocol::Notice {
        level: veil_protocol::NoticeLevel::Warn,
        code: crate::repair::CODE_RESTART_NEEDED.into(),
        message: "Discord updated".into(),
    });
    assert_eq!(h.engine.hub().sticky().len(), 1);
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    assert!(h.engine.hub().sticky().is_empty());
}

#[test]
fn discord_regions_map_drop_stale_and_follow_the_window() {
    let h = Harness::new();
    let ctx = discord_ctx(&h);
    // Before attach: ignored.
    h.call_as(&ctx, regions(1, 1.0, &[(0.0, 0.0, 10.0, 10.0)]))
        .unwrap();
    attach(&h, &ctx, true).unwrap();
    start_standalone(&h, "screen:1:0");
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    h.engine.pump();

    h.call_as(&ctx, regions(5, 1.25, &[(0.0, 10.0, 240.0, 600.0)]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    let dm: Vec<_> = snap
        .regions
        .iter()
        .filter(|r| r.category == Category::DiscordDms)
        .collect();
    assert_eq!(dm.len(), 1);
    // client origin (2008,131) + css*1.25 rounded outwards
    assert_eq!(dm[0].rect, Rect::from_ltrb(2008, 143, 2308, 894));
    assert_eq!(dm[0].window, Some(DISCORD_HWND));

    // Out-of-order message is dropped.
    h.call_as(&ctx, regions(4, 1.0, &[])).unwrap();
    h.advance(20);
    h.engine.pump();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert_eq!(
        snap.regions
            .iter()
            .filter(|r| r.category == Category::DiscordDms)
            .count(),
        1
    );

    // Discord window moves: regions follow on the next window update.
    h.platform.origins.lock().insert(DISCORD_HWND, (3008, 131));
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    let dm = snap
        .regions
        .iter()
        .find(|r| r.category == Category::DiscordDms)
        .unwrap();
    assert_eq!(dm.rect.x, 3008);

    // Disconnecting the Discord client forgets its regions; the window is
    // still open, so it stays covered whole until a mod reports again.
    h.engine.disconnect(ctx.conn);
    h.advance(20);
    h.engine.pump();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(
        snap.regions
            .iter()
            .all(|r| r.category != Category::DiscordDms)
    );
    assert!(
        snap.regions
            .iter()
            .any(|r| r.category == Category::Unverified
                && r.window == Some(DISCORD_HWND)
                && r.rect == Rect::new(2000, 100, 1200, 800))
    );
}

/// The Discord window's whole-window "not checked yet" cover, if any.
fn discord_pending(h: &Harness) -> Option<Rect> {
    h.factory
        .pipeline()
        .last_snapshot()
        .unwrap()
        .regions
        .iter()
        .find(|r| r.category == Category::Unverified && r.window == Some(DISCORD_HWND))
        .map(|r| r.rect)
}

fn settle(h: &Harness) {
    h.advance(20);
    h.engine.pump();
}

#[test]
fn a_discord_window_stays_covered_until_its_gate_is_known() {
    let h = Harness::new();
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    start_standalone(&h, "screen:1:0");
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    settle(&h);
    // Just attached: nothing reported yet.
    assert_eq!(discord_pending(&h), Some(Rect::new(2000, 100, 1200, 800)));

    // A report without a gate (not measuring, or an older mod): still covered.
    h.call_as(
        &ctx,
        gated_regions(1, 1.0, &[(0.0, 0.0, 240.0, 600.0)], None),
    )
    .unwrap();
    settle(&h);
    assert!(discord_pending(&h).is_some());

    // The gate is known: only the reported regions remain.
    h.call_as(&ctx, regions(2, 1.0, &[(0.0, 0.0, 240.0, 600.0)]))
        .unwrap();
    settle(&h);
    assert_eq!(discord_pending(&h), None);
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(
        snap.regions
            .iter()
            .any(|r| r.category == Category::DiscordDms)
    );

    // The mod stops measuring (its stream ended): covered again, so the
    // next session starts covered until the mod measures again.
    h.call_as(&ctx, gated_regions(3, 1.0, &[], None)).unwrap();
    settle(&h);
    assert!(discord_pending(&h).is_some());

    // A renderer reload re-attaches: covered until it reports.
    h.call_as(&ctx, regions(4, 1.0, &[])).unwrap();
    settle(&h);
    assert_eq!(discord_pending(&h), None);
    attach(&h, &ctx, true).unwrap();
    settle(&h);
    assert!(discord_pending(&h).is_some());
}

#[test]
fn hide_shown_covers_the_window_until_the_mod_hides_it() {
    let h = Harness::new();
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    start_standalone(&h, "screen:1:0");
    let shown = |kind| {
        Some(DiscordGate {
            kind: Some(kind),
            shown: true,
        })
    };
    h.call_as(&ctx, gated_regions(1, 1.0, &[], shown(GateKind::GroupDm)))
        .unwrap();
    settle(&h);
    assert_eq!(status(&h)["discordShown"], "group_dm");
    assert_eq!(discord_pending(&h), None);
    h.events();

    h.call(Call::DiscordHideShown(e())).unwrap();
    let ev = h.events();
    assert!(ev.iter().any(|e| matches!(e, Event::DiscordHideShown(_))));
    assert!(statuses(&ev).last().unwrap().discord_shown.is_none());
    settle(&h);
    assert!(discord_pending(&h).is_some(), "covered at once");

    // A report sent before the mod heard: it still shows, so still covered,
    // and nothing is reported as on stream.
    h.call_as(&ctx, gated_regions(2, 1.0, &[], shown(GateKind::GroupDm)))
        .unwrap();
    settle(&h);
    assert!(discord_pending(&h).is_some());
    assert!(status(&h)["discordShown"].is_null());

    // The mod hid it.
    h.call_as(
        &ctx,
        gated_regions(
            3,
            1.0,
            &[(0.0, 0.0, 400.0, 400.0)],
            Some(DiscordGate {
                kind: Some(GateKind::GroupDm),
                shown: false,
            }),
        ),
    )
    .unwrap();
    settle(&h);
    assert_eq!(discord_pending(&h), None);
    assert!(status(&h)["discordShown"].is_null());

    // Nothing shown: hiding again is harmless.
    h.call(Call::DiscordHideShown(e())).unwrap();
    settle(&h);
    assert_eq!(discord_pending(&h), None);

    // Idle: nothing is on stream, so nothing is reported as shown.
    h.call_as(&ctx, gated_regions(4, 1.0, &[], shown(GateKind::Dm)))
        .unwrap();
    assert_eq!(status(&h)["discordShown"], "dm");
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert!(status(&h)["discordShown"].is_null());
}

// -- sessions ---------------------------------------------------------------------------

#[test]
fn prepare_creates_the_pipeline_once() {
    let h = Harness::new();
    let a = h.call(Call::SessionPrepare(e())).unwrap();
    let b = h.call(Call::SessionPrepare(e())).unwrap();
    assert_eq!(a, b);
    assert_eq!(a["outputSourceId"], format!("window:{OUTPUT_HWND}:0"));
    assert_eq!(a["outputHwnd"], OUTPUT_HWND.to_string());
    assert_eq!(h.factory.pipelines_created.load(Ordering::SeqCst), 1);
}

#[test]
fn standalone_session_is_shareable_and_fails_closed_from_the_first_frame() {
    let h = Harness::new();
    let r = start_standalone(&h, "screen:1:0");
    let p = h.factory.pipeline();
    assert_eq!(r["outputSourceId"], format!("window:{OUTPUT_HWND}:0"));
    assert_eq!(r["sessionId"].as_str().unwrap().len(), 16);
    {
        let st = p.state.lock();
        assert_eq!(st.shareable, Some(true));
        assert_eq!(
            st.capturing,
            Some(CaptureTarget::Monitor {
                rect: Rect::new(1920, 0, 2560, 1440)
            })
        );
        // First snapshot: everything pending, before capture started.
        assert_eq!(
            st.submitted[0].pending_areas,
            vec![Rect::new(1920, 0, 2560, 1440)]
        );
    }
    // Until sensing reports a window list, the whole scope stays pending.
    let last = p.last_snapshot().unwrap();
    assert!(last.pending_areas.contains(&Rect::new(1920, 0, 2560, 1440)));
    let s = status(&h);
    assert_eq!(s["state"], "live");
    assert_eq!(s["sessionKind"], "standalone");
    assert_eq!(s["outputSourceId"], format!("window:{OUTPUT_HWND}:0"));
    assert_eq!(
        h.factory.sense().state.lock().scope,
        Some((Some(Rect::new(1920, 0, 2560, 1440)), None))
    );
    let states: Vec<_> = statuses(&h.events()).iter().map(|s| s.state).collect();
    assert!(states.contains(&veil_protocol::EngineState::Starting));
    assert_eq!(states.last(), Some(&veil_protocol::EngineState::Live));
}

#[test]
fn labels_and_blocks_follow_discord_during_go_live_else_the_app() {
    use veil_core::config::{ColorScheme, Theme};
    let h = Harness::new();
    set_overlay(&h, |c| {
        c.style.match_theme = true;
        c.app.theme = Theme::Light;
    });
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    h.call_as(&ctx, themed_regions(1, Some(ColorScheme::Dark)))
        .unwrap();
    let prep = h.call_as(&ctx, Call::SessionPrepare(e())).unwrap();
    let p = h.factory.pipeline();
    let scheme = || p.state.lock().options.as_ref().unwrap().scheme;
    // Not streaming yet: the app's theme.
    assert_eq!(scheme(), ColorScheme::Light);
    let out = prep["outputSourceId"].as_str().unwrap().to_string();
    h.call_as(
        &ctx,
        Call::SessionStart(start_params(
            &format!("window:{APP_WINDOW}:0"),
            Some(out),
            StreamKind::GuildVoice,
        )),
    )
    .unwrap();
    // Go Live from this Discord: its theme, and it follows changes.
    assert_eq!(scheme(), ColorScheme::Dark);
    h.call_as(&ctx, themed_regions(2, Some(ColorScheme::Light)))
        .unwrap();
    assert_eq!(scheme(), ColorScheme::Light);
    h.call_as(&ctx, themed_regions(3, Some(ColorScheme::Dark)))
        .unwrap();
    assert_eq!(scheme(), ColorScheme::Dark);
    // Discord can't tell: the app's.
    h.call_as(&ctx, themed_regions(4, None)).unwrap();
    assert_eq!(scheme(), ColorScheme::Light);
    h.call_as(&ctx, themed_regions(5, Some(ColorScheme::Dark)))
        .unwrap();
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert_eq!(scheme(), ColorScheme::Light, "after the stream: the app's");

    // A standalone share ignores Discord; "system" follows Windows.
    *h.platform.scheme.lock() = Some(ColorScheme::Light);
    set_overlay(&h, |c| c.app.theme = Theme::System);
    start_standalone(&h, "screen:0:0");
    h.advance(2_500);
    h.beat();
    h.engine.tick();
    assert_eq!(scheme(), ColorScheme::Light);
    *h.platform.scheme.lock() = Some(ColorScheme::Dark);
    h.advance(2_500);
    h.beat();
    h.engine.tick();
    assert_eq!(scheme(), ColorScheme::Dark);
}

#[test]
fn discord_session_checks_the_swapped_output_id() {
    let h = Harness::new();
    let prep = h.call(Call::SessionPrepare(e())).unwrap();
    let out = prep["outputSourceId"].as_str().unwrap().to_string();
    let wrong = h.call(Call::SessionStart(start_params(
        "screen:0:0",
        Some("window:1:0".into()),
        StreamKind::GuildVoice,
    )));
    assert_eq!(code(wrong), ErrorCode::NotReady);
    assert_eq!(status(&h)["state"], "idle");

    h.call(Call::SessionStart(start_params(
        &format!("window:{APP_WINDOW}:0"),
        Some(out),
        StreamKind::Dm,
    )))
    .unwrap();
    let p = h.factory.pipeline();
    assert_eq!(p.state.lock().shareable, Some(false));
    assert_eq!(
        p.state.lock().capturing,
        Some(CaptureTarget::Window { hwnd: APP_WINDOW })
    );
    let s = status(&h);
    assert_eq!(s["sessionKind"], "dm");
    assert_eq!(
        h.factory.sense().state.lock().scope,
        Some((Some(Rect::new(100, 100, 800, 600)), Some(APP_WINDOW)))
    );
}

#[test]
fn session_start_error_paths() {
    let h = Harness::new();
    assert_eq!(
        code(h.call(Call::SessionStart(start_params(
            "bogus",
            None,
            StreamKind::Standalone
        )))),
        ErrorCode::BadRequest
    );
    assert_eq!(
        code(h.call(Call::SessionStart(start_params(
            "screen:9:0",
            None,
            StreamKind::Standalone
        )))),
        ErrorCode::BadRequest
    );
    assert_eq!(
        code(h.call(Call::SessionStart(start_params(
            "window:777:0",
            None,
            StreamKind::Standalone
        )))),
        ErrorCode::BadRequest,
        "window that doesn't exist"
    );
    h.call(Call::SessionPrepare(e())).unwrap();
    h.platform
        .rects
        .lock()
        .insert(OUTPUT_HWND, Rect::new(-5000, 0, 100, 100));
    assert_eq!(
        code(h.call(Call::SessionStart(start_params(
            &format!("window:{OUTPUT_HWND}:0"),
            None,
            StreamKind::Standalone
        )))),
        ErrorCode::BadRequest,
        "Veil's own output window"
    );

    // Capture refuses: back to idle, output not shareable, error reported.
    *h.factory.pipeline().fail_start.lock() = Some("source vanished".into());
    assert_eq!(
        code(h.call(Call::SessionStart(start_params(
            "screen:0:0",
            None,
            StreamKind::Standalone
        )))),
        ErrorCode::NotReady
    );
    assert_eq!(status(&h)["state"], "idle");
    assert_eq!(h.factory.pipeline().state.lock().shareable, Some(false));
}

#[test]
fn session_start_without_sensing_is_refused() {
    let h = Harness::with_mode(RunMode::Background);
    *h.factory.fail_sense.lock() = Some("UI Automation unavailable".into());
    let err = h
        .call(Call::SessionStart(start_params(
            "screen:0:0",
            None,
            StreamKind::Standalone,
        )))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotReady);
    assert!(err.message.contains("sensing"));
    assert_eq!(status(&h)["state"], "idle");
}

#[test]
fn session_stop_paths_and_switching_sources() {
    let h = Harness::new();
    assert_eq!(
        code(h.call(Call::SessionStop(SessionStop::default()))),
        ErrorCode::NoSession
    );
    let r = start_standalone(&h, "screen:0:0");
    let id = r["sessionId"].as_str().unwrap().to_string();

    // Switching source keeps the session.
    let r2 = start_standalone(&h, "screen:1:0");
    assert_eq!(r2["sessionId"], id.as_str());
    assert_eq!(h.factory.pipeline().state.lock().starts, 2);

    assert_eq!(
        code(h.call(Call::SessionStop(SessionStop {
            session_id: Some("someone-else".into())
        }))),
        ErrorCode::NoSession
    );
    h.call(Call::ControlPanic(Toggle { on: Some(true) }))
        .unwrap();
    h.call(Call::SessionStop(SessionStop {
        session_id: Some(id),
    }))
    .unwrap();
    let p = h.factory.pipeline();
    let st = p.state.lock();
    assert_eq!(st.capturing, None);
    assert_eq!(st.shareable, Some(false));
    assert!(!st.panic, "panic is per session");
    drop(st);
    let s = status(&h);
    assert_eq!(s["state"], "idle");
    assert!(s["sessionId"].is_null());
    assert_eq!(h.factory.sense().state.lock().scope, Some((None, None)));
    // A new session gets a new id.
    let r3 = start_standalone(&h, "screen:0:0");
    assert_ne!(r3["sessionId"], r["sessionId"]);
}

#[test]
fn practice_mode() {
    let h = Harness::new();
    // Off while idle is a no-op.
    h.call(Call::PracticeSet(PracticeSet {
        enabled: false,
        source_id: None,
    }))
    .unwrap();
    // Default source: the monitor Discord is on.
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    h.call(Call::PracticeSet(PracticeSet {
        enabled: true,
        source_id: None,
    }))
    .unwrap();
    let p = h.factory.pipeline();
    {
        let st = p.state.lock();
        assert_eq!(
            st.capturing,
            Some(CaptureTarget::Monitor {
                rect: Rect::new(1920, 0, 2560, 1440)
            })
        );
        assert_eq!(st.shareable, Some(false));
        assert!(
            st.preview && st.highlights,
            "practice shows preview and highlights"
        );
    }
    let s = status(&h);
    assert_eq!(s["state"], "practice");
    assert!(s["sessionId"].is_null());
    assert_eq!(s["preview"], true);
    // Controls work in practice.
    assert_eq!(
        h.call(Call::ControlPanic(Toggle { on: None })).unwrap()["on"],
        true
    );

    // Going live hands over from practice.
    start_standalone(&h, "screen:0:0");
    assert_eq!(status(&h)["state"], "live");
    assert_eq!(
        code(h.call(Call::PracticeSet(PracticeSet {
            enabled: true,
            source_id: None
        }))),
        ErrorCode::NotReady
    );
    h.call(Call::SessionStop(SessionStop::default())).unwrap();

    // Explicit source, then off.
    h.call(Call::PracticeSet(PracticeSet {
        enabled: true,
        source_id: Some(format!("window:{APP_WINDOW}:0")),
    }))
    .unwrap();
    assert_eq!(
        p.state.lock().capturing,
        Some(CaptureTarget::Window { hwnd: APP_WINDOW })
    );
    h.call(Call::PracticeSet(PracticeSet {
        enabled: false,
        source_id: None,
    }))
    .unwrap();
    assert_eq!(status(&h)["state"], "idle");
    assert_eq!(p.state.lock().capturing, None);
    assert!(!p.state.lock().preview);
}

// -- live controls --------------------------------------------------------------------------

#[test]
fn panic_and_pause_toggle_and_need_a_session() {
    let h = Harness::new();
    assert_eq!(
        code(h.call(Call::ControlPanic(Toggle { on: None }))),
        ErrorCode::NoSession
    );
    assert_eq!(
        code(h.call(Call::ControlPause(Toggle { on: None }))),
        ErrorCode::NoSession
    );
    start_standalone(&h, "screen:0:0");
    assert_eq!(
        h.call(Call::ControlPanic(Toggle { on: None })).unwrap()["on"],
        true
    );
    assert!(h.factory.pipeline().state.lock().panic);
    assert_eq!(
        h.call(Call::ControlPanic(Toggle { on: Some(true) }))
            .unwrap()["on"],
        true
    );
    assert_eq!(
        h.call(Call::ControlPanic(Toggle { on: None })).unwrap()["on"],
        false
    );
    assert!(!h.factory.pipeline().state.lock().panic);
    assert_eq!(
        h.call(Call::ControlPause(Toggle { on: None })).unwrap()["on"],
        true
    );
    assert!(h.factory.pipeline().state.lock().paused);
    assert_eq!(status(&h)["paused"], true);
}

#[test]
fn pick_hide_flow() {
    let h = Harness::new();
    assert_eq!(
        code(h.call(Call::ControlPickHide(PickHide {
            mode: PickMode::Click
        }))),
        ErrorCode::NoSession
    );
    start_standalone(&h, "screen:0:0");
    let win = window_info(APP_WINDOW, Rect::new(100, 100, 800, 600));
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![win.clone()]))
        .unwrap();
    h.engine.pump();
    h.call(Call::ControlPickHide(PickHide {
        mode: PickMode::Click,
    }))
    .unwrap();
    h.call(Call::ControlPickHide(PickHide {
        mode: PickMode::Box,
    }))
    .unwrap();
    h.call(Call::ControlPickHide(PickHide {
        mode: PickMode::Click,
    }))
    .unwrap();
    let p = h.factory.pipeline();
    assert_eq!(
        p.state.lock().picks,
        vec![PickKind::Click, PickKind::Box, PickKind::Click]
    );
    h.events();

    // Click on an element inside the window.
    *h.factory.sense().window_at.lock() = Some(win);
    *h.factory.sense().element_at.lock() = Some(Rect::new(150, 160, 100, 20));
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Point { x: 160, y: 165 }))
        .unwrap();
    // Drag a box.
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Rect(Rect::new(
            5, 5, 50, 50,
        ))))
        .unwrap();
    // Esc on the third (each pick gets one answer, in order).
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Cancelled))
        .unwrap();
    h.engine.pump();
    let picks: Vec<Option<String>> = h
        .events()
        .into_iter()
        .filter_map(|e| match e {
            Event::PickResult(r) => Some(r.added),
            _ => None,
        })
        .collect();
    assert_eq!(
        picks,
        vec![Some("element".to_string()), Some("area".to_string()), None]
    );
    let snap = p.last_snapshot().unwrap();
    let manual: Vec<Rect> = snap
        .regions
        .iter()
        .filter(|r| r.category == Category::Manual)
        .map(|r| r.rect)
        .collect();
    assert_eq!(
        manual,
        vec![Rect::new(150, 160, 100, 20), Rect::new(5, 5, 50, 50)]
    );

    // The element hide follows its window.
    let moved = window_info(APP_WINDOW, Rect::new(300, 100, 800, 600));
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![moved]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    let snap = p.last_snapshot().unwrap();
    assert!(
        snap.regions
            .iter()
            .any(|r| r.category == Category::Manual && r.rect == Rect::new(350, 160, 100, 20))
    );

    // clearManual removes them.
    h.call(Call::ControlClearManual(e())).unwrap();
    let snap = p.last_snapshot().unwrap();
    assert!(snap.regions.iter().all(|r| r.category != Category::Manual));
}

#[test]
fn hide_front_app_adds_sites_and_apps_and_skips_discord() {
    let h = Harness::new();
    let sense = h.factory.sense();
    // Nothing in front.
    let r = h
        .call(Call::ControlHideFrontApp(HideFront::default()))
        .unwrap();
    assert!(r["added"].is_null());
    assert!(
        sense
            .state
            .lock()
            .last_exclude
            .contains(&std::process::id())
    );

    // A browser on a web page: the site.
    let mut browser = window_info(7, Rect::new(0, 0, 100, 100));
    browser.app = AppIdentity {
        exe: "chrome.exe".into(),
        title: String::new(),
        class: "Chrome_WidgetWin_1".into(),
    };
    browser.url = Some("https://www.Bank.example/accounts?id=1".into());
    *sense.foreground.lock() = Some(browser.clone());
    let r = h
        .call(Call::ControlHideFrontApp(HideFront::default()))
        .unwrap();
    assert_eq!(r["added"]["kind"], "site");
    assert_eq!(r["added"]["value"], "bank.example");
    let cfg = h.engine.current_config();
    assert_eq!(cfg.blocked_sites, vec!["bank.example".to_string()]);
    assert!(h.events().iter().any(|ev| matches!(ev, Event::Config(_))));
    // Saved to disk.
    let on_disk: Config =
        serde_json::from_slice(&std::fs::read(h.dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(on_disk.blocked_sites, cfg.blocked_sites);
    // Repeating doesn't duplicate.
    h.call(Call::ControlHideFrontApp(HideFront::default()))
        .unwrap();
    assert_eq!(h.engine.current_config().blocked_sites.len(), 1);

    // A browser-internal page: the app.
    browser.url = Some("chrome://settings/passwords".into());
    *sense.foreground.lock() = Some(browser);
    let r = h
        .call(Call::ControlHideFrontApp(HideFront::default()))
        .unwrap();
    assert_eq!(r["added"]["kind"], "app");
    assert_eq!(r["added"]["value"], "chrome.exe");
    let rules = h.engine.current_config().app_rules;
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].action, AppAction::AlwaysHide);

    // Discord's own window (by pid from discord.attach) is never picked.
    let ctx = discord_ctx(&h);
    attach(&h, &ctx, true).unwrap();
    let mut discord = window_info(DISCORD_HWND, Rect::new(0, 0, 10, 10));
    discord.pid = 4321;
    discord.app.exe = "discord.exe".into();
    *sense.foreground.lock() = Some(discord);
    let r = h
        .call(Call::ControlHideFrontApp(HideFront::default()))
        .unwrap();
    assert!(r["added"].is_null());
    assert!(sense.state.lock().last_exclude.contains(&4321));
}

#[test]
fn hide_this_page_adds_a_blocked_link() {
    let h = Harness::new();
    let sense = h.factory.sense();
    let page = HideFront { page: true };
    // Nothing in front.
    let r = h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert!(r["added"].is_null());

    let mut browser = window_info(7, Rect::new(0, 0, 100, 100));
    browser.app = AppIdentity {
        exe: "msedge.exe".into(),
        title: String::new(),
        class: "Chrome_WidgetWin_1".into(),
    };
    browser.url = Some("https://www.Mail.example.com/mail/u/1/#inbox/FMfcgzQx?utm_source=x".into());
    *sense.foreground.lock() = Some(browser.clone());
    let r = h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert_eq!(r["added"]["kind"], "link");
    assert_eq!(
        r["added"]["value"],
        "mail.example.com/mail/u/1#inbox/FMfcgzQx?utm_source=x"
    );
    let cfg = h.engine.current_config();
    assert_eq!(cfg.blocked_links.len(), 1);
    assert!(cfg.blocked_sites.is_empty());
    assert!(h.events().iter().any(|ev| matches!(ev, Event::Config(_))));
    // Repeating (any spelling) doesn't duplicate.
    browser.url = Some("https://MAIL.example.com/mail/u/1/#inbox/FMfcgzQx?utm_source=x".into());
    *sense.foreground.lock() = Some(browser.clone());
    h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert_eq!(h.engine.current_config().blocked_links.len(), 1);

    // Tracking parameters are left out of the rule.
    browser.url = Some("https://video.example/watch?v=AbC123&t=42s&utm_campaign=x".into());
    *sense.foreground.lock() = Some(browser.clone());
    let r = h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert_eq!(r["added"]["value"], "video.example/watch?v=AbC123");

    // Not a web page: nothing (the whole app is the other button).
    browser.url = Some("edge://settings/passwords".into());
    *sense.foreground.lock() = Some(browser.clone());
    let r = h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert!(r["added"].is_null());
    browser.url = None;
    *sense.foreground.lock() = Some(browser);
    let r = h.call(Call::ControlHideFrontApp(page)).unwrap();
    assert!(r["added"].is_null());
    assert_eq!(h.engine.current_config().blocked_links.len(), 2);
    assert!(h.engine.current_config().app_rules.is_empty());
}

#[test]
fn rule_for_page_cases() {
    use super::calls::rule_for_page;
    let mut w = window_info(1, Rect::new(0, 0, 1, 1));
    w.app.exe = "chrome.exe".into();
    w.url = Some("github.example/org/private-repo/".into());
    assert_eq!(
        rule_for_page(&w).unwrap().value,
        "github.example/org/private-repo"
    );
    w.url = Some("https://example.com/".into());
    assert_eq!(rule_for_page(&w).unwrap().value, "example.com");
    w.url = Some("about:blank".into());
    assert!(rule_for_page(&w).is_none());
    w.url = Some("file:///C:/Users/Someone/notes.txt".into());
    assert!(rule_for_page(&w).is_none());
    w.url = Some("https://localhost/admin".into());
    assert!(rule_for_page(&w).is_none());
    w.app.exe = "discord.exe".into();
    w.url = Some("https://example.com/x".into());
    assert!(rule_for_page(&w).is_none());
}

#[test]
fn rule_for_window_cases() {
    use super::calls::rule_for_window;
    let mut w = window_info(1, Rect::new(0, 0, 1, 1));
    w.app.exe = "Notepad.EXE".into();
    assert_eq!(rule_for_window(&w).unwrap().value, "notepad.exe");
    w.url = Some("example.org/path".into());
    assert_eq!(rule_for_window(&w).unwrap().value, "example.org");
    w.url = Some("about:blank".into());
    assert_eq!(rule_for_window(&w).unwrap().value, "notepad.exe");
    w.app.exe = "veil.exe".into();
    w.url = None;
    assert!(rule_for_window(&w).is_none());
    w.app.exe = String::new();
    assert!(rule_for_window(&w).is_none());
}

#[test]
fn preview_and_highlights_toggle() {
    let h = Harness::new();
    // Defaults come from the config (on).
    assert_eq!(
        h.call(Call::ControlPreview(Toggle { on: None })).unwrap()["on"],
        false
    );
    assert_eq!(
        h.call(Call::ControlPreview(Toggle { on: Some(true) }))
            .unwrap()["on"],
        true
    );
    assert_eq!(
        h.call(Call::ControlHighlights(Toggle { on: Some(false) }))
            .unwrap()["on"],
        false
    );
    start_standalone(&h, "screen:0:0");
    // A new session starts from the config again.
    let p = h.factory.pipeline();
    assert!(p.state.lock().preview);
    assert!(p.state.lock().highlights);
    h.call(Call::ControlHighlights(Toggle { on: Some(false) }))
        .unwrap();
    assert!(!p.state.lock().highlights);
    assert_eq!(status(&h)["highlights"], false);
}

fn set_overlay(h: &Harness, f: impl FnOnce(&mut Config)) {
    let mut cfg: Config = serde_json::from_value(h.call(Call::ConfigGet(e())).unwrap()).unwrap();
    f(&mut cfg);
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
}

#[test]
fn overlay_visibility_follows_show_and_the_highlights_switch() {
    use veil_core::config::OverlayShow;
    let h = Harness::new();
    let practice = |on: bool| {
        h.call(Call::PracticeSet(PracticeSet {
            enabled: on,
            source_id: None,
        }))
        .unwrap();
    };

    // "Never": practice respects it, and so does a protected session.
    set_overlay(&h, |c| c.viewer.overlay.show = OverlayShow::Never);
    assert_eq!(
        status(&h)["highlights"],
        false,
        "idle says what would start"
    );
    practice(true);
    let p = h.factory.pipeline();
    assert!(!p.state.lock().highlights, "practice respects never");
    assert!(p.state.lock().preview, "practice still shows the preview");
    // The hotkey still flips it for this practice run.
    assert_eq!(
        h.call(Call::ControlHighlights(Toggle { on: None }))
            .unwrap()["on"],
        true
    );
    assert!(p.state.lock().highlights);
    practice(false);
    assert!(!p.state.lock().highlights, "off outside a session");
    start_standalone(&h, "screen:0:0");
    assert!(!p.state.lock().highlights);
    h.call(Call::SessionStop(SessionStop::default())).unwrap();

    // "Practice only": on in practice, off while protecting.
    set_overlay(&h, |c| c.viewer.overlay.show = OverlayShow::PracticeOnly);
    practice(true);
    assert!(p.state.lock().highlights);
    assert_eq!(status(&h)["highlights"], true);
    practice(false);
    start_standalone(&h, "screen:0:0");
    assert!(!p.state.lock().highlights);
    assert_eq!(status(&h)["highlights"], false);

    // Changing the setting mid-session applies at once.
    set_overlay(&h, |c| {
        c.viewer.overlay.show = OverlayShow::Always;
        c.viewer.highlights = true;
    });
    assert!(p.state.lock().highlights);
    // A hotkey toggle survives unrelated edits...
    h.call(Call::ControlHighlights(Toggle { on: Some(false) }))
        .unwrap();
    set_overlay(&h, |c| c.viewer.overlay.thickness = 5);
    assert!(!p.state.lock().highlights);
    // ...and the look reaches the pipeline live.
    let opts = p.state.lock().options.clone().unwrap();
    assert_eq!(opts.overlay.thickness, 5);
    // The older switch alone still turns highlights off for sessions.
    set_overlay(&h, |c| c.viewer.highlights = false);
    assert!(!p.state.lock().highlights);
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    practice(true);
    assert!(p.state.lock().highlights, "practice keeps them");
}

fn game_window(id: u64, rect: Rect, z: u32) -> veil_core::scene::WindowInfo {
    let mut w = window_info(id, rect);
    w.app.exe = "cs2.exe".into();
    w.z = z;
    w.foreground = true;
    w
}

#[test]
fn game_mode_paces_the_game_and_pauses_highlights() {
    use veil_core::games::{GAME_CHECK_MS, Pace};
    let h = Harness::new();
    set_overlay(&h, |c| c.game.mode = true);
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    let screen = Rect::new(0, 0, 1920, 1080);
    let chat = window_info(APP_WINDOW, Rect::new(1500, 100, 300, 400));
    let game = game_window(77, screen, 1);
    sense
        .updates
        .send(SenseUpdate::Windows(vec![chat.clone(), game.clone()]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    assert!(p.state.lock().highlights);
    assert!(p.state.lock().paced.last().is_none_or(|a| a.is_empty()));
    assert_eq!(status(&h)["gameInFront"], false);

    // The game comes to the front: its picture minus the chat window is
    // read on game mode's clock, and the highlights pause.
    sense.updates.send(SenseUpdate::Game(Some(77))).unwrap();
    h.engine.pump();
    let areas = p.state.lock().paced.last().cloned().unwrap();
    assert!(!areas.is_empty());
    assert!(areas.iter().all(|a| a.pace == Pace::Every(GAME_CHECK_MS)));
    assert!(areas.iter().all(|a| !a.rect.intersects(&chat.rect)));
    assert_eq!(
        areas.iter().map(|a| a.rect.area()).sum::<i64>(),
        screen.area() - chat.rect.area()
    );
    assert!(
        !p.state.lock().highlights,
        "paused while the game is in front"
    );
    assert_eq!(status(&h)["highlights"], true, "the session's toggle stays");
    assert_eq!(status(&h)["gameInFront"], true);

    // Skip videos and gameplay: the game isn't read while it moves.
    set_overlay(&h, |c| c.game.skip_moving_pictures = true);
    let areas = p.state.lock().paced.last().cloned().unwrap();
    assert!(areas.iter().any(|a| a.pace == Pace::AtRest));
    assert!(
        areas.iter().any(|a| a.pace == Pace::VideoAtRest),
        "the chat window may play video"
    );

    // Paranoid: nothing is paced, everything stays covered until checked.
    set_overlay(&h, |c| c.strictness = Strictness::Paranoid);
    assert!(p.state.lock().paced.last().unwrap().is_empty());
    set_overlay(&h, |c| c.strictness = Strictness::Balanced);
    assert!(!p.state.lock().paced.last().unwrap().is_empty());

    // Highlights can stay on over games.
    set_overlay(&h, |c| c.game.hide_highlights = false);
    assert!(p.state.lock().highlights);
    set_overlay(&h, |c| c.game.hide_highlights = true);
    assert!(!p.state.lock().highlights);

    // The game leaves the front: everything back to normal.
    sense.updates.send(SenseUpdate::Game(None)).unwrap();
    h.engine.pump();
    assert!(p.state.lock().highlights);
    assert_eq!(status(&h)["gameInFront"], false);
    let areas = p.state.lock().paced.last().cloned().unwrap();
    assert!(areas.iter().all(|a| a.pace == Pace::VideoAtRest));

    // A stalled sensing covers everything that changes: nothing is paced.
    h.advance(1_200);
    p.heartbeat.store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], true);
    assert!(p.state.lock().paced.last().unwrap().is_empty());
    h.beat();
    h.engine.pump();
    assert!(!p.state.lock().paced.last().unwrap().is_empty());

    // The session ends: no areas, no game.
    sense.updates.send(SenseUpdate::Game(Some(77))).unwrap();
    h.engine.pump();
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert!(p.state.lock().paced.last().unwrap().is_empty());
    assert_eq!(status(&h)["gameInFront"], false);
}

#[test]
fn by_default_a_game_only_pauses_the_highlights() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense
        .updates
        .send(SenseUpdate::Windows(vec![game_window(
            77,
            Rect::new(0, 0, 1920, 1080),
            0,
        )]))
        .unwrap();
    sense.updates.send(SenseUpdate::Game(Some(77))).unwrap();
    h.advance(20);
    h.engine.pump();
    assert!(!p.state.lock().highlights, "paused over the game");
    assert!(
        p.state.lock().paced.iter().all(|a| a.is_empty()),
        "nothing is read less"
    );
    assert_eq!(status(&h)["gameInFront"], true);
    // Without the pause: nothing changes at all.
    set_overlay(&h, |c| c.game.hide_highlights = false);
    assert!(p.state.lock().highlights);
    assert!(p.state.lock().paced.iter().all(|a| a.is_empty()));
}

#[test]
fn hello_is_not_a_method_after_auth() {
    let h = Harness::new();
    assert_eq!(
        code(h.call(Call::Hello(hello(ClientKind::Test, TOKEN)))),
        ErrorCode::BadRequest
    );
}

// -- orchestration -------------------------------------------------------------------------

#[test]
fn ocr_regions_are_submitted_before_tiles_are_marked_verified() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    p.frame.store(12, Ordering::SeqCst);
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    h.engine.pump();
    p.state.lock().log.clear();
    sense
        .updates
        .send(SenseUpdate::Ocr {
            frame: 10,
            analyzed: vec![Rect::new(0, 0, 500, 500)],
            candidates: vec![cand(
                Rect::new(10, 10, 100, 12),
                Category::Email,
                CandidateSource::Ocr,
            )],
        })
        .unwrap();
    h.engine.pump();
    let st = p.state.lock();
    assert_eq!(&st.log[..2], &["submit", "verify"]);
    assert_eq!(st.verified, vec![(10, vec![Rect::new(0, 0, 500, 500)])]);
    let snap = st.submitted.last().unwrap();
    assert!(snap.regions.iter().any(|r| r.category == Category::Email));
    assert!(
        snap.frame >= 12,
        "stamped with the newest input (windows at frame 12)"
    );
}

#[test]
fn evaluation_is_rate_limited_and_counts_are_reported() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    h.advance(20);
    h.engine.pump();
    let before = p.state.lock().submitted.len();
    h.advance(20);
    for i in 0..5 {
        sense
            .updates
            .send(SenseUpdate::Live {
                source: CandidateSource::Uia,
                candidates: vec![cand(
                    Rect::new(i * 100, 0, 50, 10),
                    Category::Password,
                    CandidateSource::Uia,
                )],
            })
            .unwrap();
        h.engine.pump(); // same instant: at most one evaluation
    }
    assert_eq!(p.state.lock().submitted.len(), before + 1);
    h.advance(16);
    h.engine.pump();
    assert_eq!(p.state.lock().submitted.len(), before + 2);
    let s = status(&h);
    assert_eq!(s["hiddenCount"], 1);
    assert_eq!(s["byCategory"]["password"], 1);
    assert!(s["sessionHiddenTotal"].as_u64().unwrap() >= 2);
}

#[test]
fn analysis_frames_go_to_sensing_only_when_it_is_ready() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    let frame = |id| AnalysisFrame {
        frame: id,
        captured_ms: 0,
        area: Rect::new(0, 0, 4, 4),
        dirty: vec![],
        paced: Vec::new(),
        image: Arc::new(CpuImage::new(4, 4)),
        kind: Default::default(),
    };
    sense.ready.store(false, Ordering::SeqCst);
    p.analysis.try_send(frame(1)).unwrap();
    h.engine.pump();
    assert!(sense.state.lock().frames.is_empty());
    assert!(
        p.analysis.try_send(frame(2)).is_err(),
        "capture keeps accumulating"
    );
    sense.ready.store(true, Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(sense.state.lock().frames, vec![1]);
}

#[test]
fn source_moves_update_the_scope() {
    let h = Harness::new();
    h.call(Call::SessionPrepare(e())).unwrap();
    let out = format!("window:{OUTPUT_HWND}:0");
    h.call(Call::SessionStart(start_params(
        &format!("window:{APP_WINDOW}:0"),
        Some(out),
        StreamKind::GuildVoice,
    )))
    .unwrap();
    let p = h.factory.pipeline();
    p.events
        .send(PipelineEvent::SourceMoved(Rect::new(400, 300, 800, 600)))
        .unwrap();
    p.events.send(PipelineEvent::SourceLost).unwrap();
    h.engine.pump();
    assert_eq!(
        h.factory.sense().state.lock().scope,
        Some((Some(Rect::new(400, 300, 800, 600)), Some(APP_WINDOW)))
    );
    assert!(notices(&h.events()).contains(&"source_lost".to_string()));
}

#[test]
fn periodic_status_while_live_only() {
    let h = Harness::new();
    h.engine.pump();
    h.events();
    h.advance(1_000);
    h.engine.pump();
    assert!(statuses(&h.events()).is_empty(), "idle: no periodic status");
    start_standalone(&h, "screen:0:0");
    h.events();
    let mut sent = 0;
    for _ in 0..8 {
        h.advance(125);
        h.beat();
        h.engine.pump();
        sent += statuses(&h.events()).len();
    }
    // 1 s of live time at ~4 Hz.
    assert!((3..=6).contains(&sent), "got {sent}");
}

// -- watchdog ------------------------------------------------------------------------------------

#[test]
fn sense_stall_fails_closed_and_releases() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let scope = Rect::new(0, 0, 1920, 1080);
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert!(!p.last_snapshot().unwrap().pending_areas.contains(&scope));
    h.events();

    // Balanced: 1 s without sensing progress.
    h.advance(900);
    p.heartbeat.store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], false);
    h.advance(200);
    p.heartbeat.store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], true);
    assert!(p.last_snapshot().unwrap().pending_areas.contains(&scope));
    let ev = h.events();
    assert!(notices(&ev).contains(&"failsafe_engaged".to_string()));
    assert!(statuses(&ev).iter().any(|s| s.failsafe));
    // Every snapshot while stalled keeps the whole scope pending.
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Live {
            source: CandidateSource::Uia,
            candidates: vec![],
        })
        .unwrap();
    h.advance(20);
    p.heartbeat.store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert!(p.last_snapshot().unwrap().pending_areas.contains(&scope));
    let report = h.call(Call::HealthCheck(e())).unwrap();
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "sense.heartbeat" && c["ok"] == false)
    );

    // Sensing catches up.
    h.beat();
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], false);
    assert!(!p.last_snapshot().unwrap().pending_areas.contains(&scope));
    assert!(notices(&h.events()).contains(&"failsafe_released".to_string()));
}

#[test]
fn paranoid_stalls_after_300ms() {
    let h = Harness::new();
    let cfg = Config {
        strictness: Strictness::Paranoid,
        ..Default::default()
    };
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
    start_standalone(&h, "screen:0:0");
    h.beat();
    h.advance(250);
    h.factory
        .pipeline()
        .heartbeat
        .store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], false);
    h.advance(100);
    h.factory
        .pipeline()
        .heartbeat
        .store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    assert_eq!(status(&h)["failsafe"], true);
}

#[test]
fn pipeline_stall_forces_black_panic_then_recovers() {
    let h = Harness::new();
    // The user picked Freeze, so recovery has to hand back their choice.
    let mut cfg = Config::default();
    cfg.stream.panic_mode = PanicMode::Freeze;
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    h.advance(1_600);
    h.factory
        .sense()
        .heartbeat
        .store(h.clock_now(), Ordering::SeqCst);
    h.engine.pump();
    {
        let st = p.state.lock();
        assert!(st.panic);
        assert_eq!(st.options.as_ref().unwrap().panic_mode, PanicMode::Black);
    }
    assert!(notices(&h.events()).contains(&"pipeline_stalled".to_string()));
    assert_eq!(
        status(&h)["panic"],
        false,
        "the user's panic flag is separate"
    );
    h.beat();
    h.engine.pump();
    let st = p.state.lock();
    assert!(!st.panic);
    assert_eq!(st.options.as_ref().unwrap().panic_mode, PanicMode::Freeze);
}

#[test]
fn crashes_fail_closed_and_sensing_restarts() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    // Sensing crashes: it is restarted and gets the session scope back.
    h.factory.sense().crashed.store(true, Ordering::SeqCst);
    h.beat();
    h.engine.pump();
    assert_eq!(h.factory.senses_started.load(Ordering::SeqCst), 2);
    assert_eq!(
        h.factory.sense().state.lock().scope,
        Some((Some(Rect::new(0, 0, 1920, 1080)), None))
    );
    // Capture crashes: the stream is blacked out until restarted.
    p.crashed.store(true, Ordering::SeqCst);
    h.beat();
    h.engine.pump();
    {
        let st = p.state.lock();
        assert!(st.panic);
        assert_eq!(st.options.as_ref().unwrap().panic_mode, PanicMode::Black);
    }
    assert!(notices(&h.events()).contains(&"component_crashed".to_string()));
    assert_eq!(status(&h)["failsafe"], true);
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    // Next prepare builds a fresh pipeline.
    h.call(Call::SessionPrepare(e())).unwrap();
    assert_eq!(h.factory.pipelines_created.load(Ordering::SeqCst), 2);
}

#[test]
fn engine_thread_panic_fails_closed() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    h.engine.crash_failclosed("test");
    let p = h.factory.pipeline();
    assert!(p.state.lock().panic);
    assert_eq!(
        p.state.lock().options.as_ref().unwrap().panic_mode,
        PanicMode::Black
    );
    // While crashed, snapshots keep the whole scope pending.
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert!(
        p.last_snapshot()
            .unwrap()
            .pending_areas
            .contains(&Rect::new(0, 0, 1920, 1080))
    );
}

// -- modes, hotkeys, shutdown ------------------------------------------------------------------------

#[test]
fn background_mode_idles_until_the_app_connects() {
    let h = Harness::with_mode(RunMode::Background);
    let hk = Arc::new(RecordingHotkeys::default());
    h.engine.set_hotkey_control(hk.clone());
    h.advance(60_000);
    h.engine.pump();
    assert_eq!(h.factory.senses_started.load(Ordering::SeqCst), 0);
    assert!(hk.0.lock().is_empty());
    // A CLI connection doesn't wake it; the app does.
    let mut cli = h.engine.connect(None);
    h.engine
        .authenticate(&mut cli, &hello(ClientKind::Cli, TOKEN))
        .unwrap();
    assert_eq!(h.factory.senses_started.load(Ordering::SeqCst), 0);
    let mut app = h.engine.connect(None);
    h.engine
        .authenticate(&mut app, &hello(ClientKind::App, TOKEN))
        .unwrap();
    assert_eq!(h.factory.senses_started.load(Ordering::SeqCst), 1);
    assert_eq!(hk.0.lock().len(), 1);
    // The default hotkeys: panic, pause and pick-to-hide.
    assert_eq!(hk.0.lock()[0].len(), 3);
}

#[test]
fn wrong_token_is_unauthorized() {
    let h = Harness::new();
    let mut ctx = h.engine.connect(None);
    assert_eq!(
        h.engine
            .authenticate(&mut ctx, &hello(ClientKind::App, "nope"))
            .unwrap_err()
            .code,
        ErrorCode::Unauthorized
    );
}

#[test]
fn hotkeys_run_the_same_actions_and_emit_events() {
    let h = Harness::new();
    h.engine.on_hotkey(HotkeyAction::Panic);
    assert!(
        h.events().iter().all(|e| !matches!(e, Event::Hotkey(_))),
        "idle: nothing to panic"
    );
    start_standalone(&h, "screen:0:0");
    h.events();
    h.engine.on_hotkey(HotkeyAction::Panic);
    assert!(h.factory.pipeline().state.lock().panic);
    h.engine.on_hotkey(HotkeyAction::PickHide);
    assert_eq!(
        h.factory.pipeline().state.lock().picks,
        vec![PickKind::Click]
    );
    let hk: Vec<HotkeyAction> = h
        .events()
        .into_iter()
        .filter_map(|e| match e {
            Event::Hotkey(k) => Some(k.action),
            _ => None,
        })
        .collect();
    assert_eq!(hk, vec![HotkeyAction::Panic, HotkeyAction::PickHide]);
}

#[test]
fn hotkey_problems_show_in_health() {
    let h = Harness::new();
    let mut cfg = Config::default();
    cfg.hotkeys.pause = cfg.hotkeys.panic.clone();
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
    h.engine.on_hotkeys_registered(vec![Check {
        id: "hotkey.panic".into(),
        ok: false,
        critical: false,
        message: "Ctrl+Shift+F12 is already used by another app".into(),
    }]);
    let report = h.call(Call::HealthCheck(e())).unwrap();
    let checks = report["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["id"] == "hotkey.pause" && c["ok"] == false)
    );
    assert!(
        checks
            .iter()
            .any(|c| c["id"] == "hotkey.panic" && c["ok"] == false)
    );
    assert_eq!(report["ok"], true, "hotkeys aren't critical");
}

#[test]
fn shutdown_returns_output_to_standby_and_stops_sensing() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let s = h.factory.sense();
    h.engine.shutdown();
    assert_eq!(p.state.lock().capturing, None);
    assert_eq!(p.state.lock().shareable, Some(false));
    assert!(s.state.lock().stopped);
    assert_eq!(code(h.call(Call::StatusGet(e()))), ErrorCode::NotReady);
    h.engine.shutdown(); // idempotent
}

#[test]
fn temp_dirs_are_isolated() {
    let a = TempDir::new();
    let b = TempDir::new();
    assert_ne!(a.path(), b.path());
    let h = Harness::new();
    assert!(h.engine.options().paths.config.starts_with(h.dir.path()));
}

#[test]
fn app_text_candidates_add_to_ocr_and_password_fields() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    p.frame.store(20, Ordering::SeqCst);
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    sense
        .updates
        .send(SenseUpdate::Ocr {
            frame: 18,
            analyzed: vec![Rect::new(0, 0, 500, 500)],
            candidates: vec![cand(
                Rect::new(10, 10, 100, 12),
                Category::Email,
                CandidateSource::Ocr,
            )],
        })
        .unwrap();
    for (source, rect, category) in [
        (
            CandidateSource::Uia,
            Rect::new(10, 100, 100, 20),
            Category::Password,
        ),
        (
            CandidateSource::UiaText,
            Rect::new(10, 200, 200, 14),
            Category::ApiKey,
        ),
    ] {
        sense
            .updates
            .send(SenseUpdate::Live {
                source,
                candidates: vec![cand(rect, category, source)],
            })
            .unwrap();
    }
    // OCR evaluates at once; the live updates on the next (rate-limited) pass.
    h.engine.pump();
    h.advance(20);
    h.engine.pump();
    let has = |c: Category| {
        p.last_snapshot()
            .unwrap()
            .regions
            .iter()
            .any(|r| r.category == c)
    };
    assert!(has(Category::Email) && has(Category::Password) && has(Category::ApiKey));
    assert!(
        p.last_snapshot().unwrap().frame >= 20,
        "live input stamped on arrival"
    );

    // App text withdrawing its candidates leaves OCR's and the password field's.
    sense
        .updates
        .send(SenseUpdate::Live {
            source: CandidateSource::UiaText,
            candidates: vec![],
        })
        .unwrap();
    h.advance(20);
    h.engine.pump();
    assert!(has(Category::Email) && has(Category::Password));
    assert!(!has(Category::ApiKey));
}

// -- heads-up notes and Veil's own windows -------------------------------------------------------

fn password_manager_window(window: u64) -> SenseUpdate {
    SenseUpdate::Live {
        source: CandidateSource::Window,
        candidates: vec![Candidate {
            window: Some(window),
            ..cand(
                Rect::new(200, 100, 900, 700),
                Category::PasswordManager,
                CandidateSource::Window,
            )
        }],
    }
}

#[test]
fn heads_up_notes_come_once_per_new_thing_and_follow_the_setting() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert!(p.state.lock().notes.is_empty());

    sense.updates.send(password_manager_window(77)).unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    let notes = p.state.lock().notes.clone();
    assert_eq!(notes.len(), 1, "one note");
    assert_eq!(
        notes[0].title,
        "Your password manager is open. It's hidden."
    );
    assert_eq!(notes[0].near, Some(Rect::new(200, 100, 900, 700)));
    // It stays open: no more notes.
    for _ in 0..10 {
        h.advance(500);
        h.beat();
        h.engine.pump();
    }
    assert_eq!(p.state.lock().notes.len(), 1);

    // Switched off: a new thing gets no note.
    set_overlay(&h, |c| c.viewer.heads_up = false);
    sense
        .updates
        .send(SenseUpdate::Live {
            source: CandidateSource::Window,
            candidates: vec![Candidate {
                window: Some(78),
                ..cand(
                    Rect::new(0, 0, 300, 80),
                    Category::SystemNotification,
                    CandidateSource::Window,
                )
            }],
        })
        .unwrap();
    for _ in 0..4 {
        h.advance(500);
        h.beat();
        h.engine.pump();
    }
    assert_eq!(p.state.lock().notes.len(), 1);
}

#[test]
fn heads_up_notes_stay_off_a_game_in_front() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    sense.updates.send(SenseUpdate::Game(Some(90))).unwrap();
    sense.updates.send(password_manager_window(77)).unwrap();
    for _ in 0..4 {
        h.advance(500);
        h.beat();
        h.engine.pump();
    }
    assert!(p.state.lock().notes.is_empty(), "no notes over a game");

    // Highlights left on over games: notes come as usual.
    set_overlay(&h, |c| c.game.hide_highlights = false);
    sense
        .updates
        .send(SenseUpdate::Live {
            source: CandidateSource::Window,
            candidates: vec![Candidate {
                window: Some(78),
                ..cand(
                    Rect::new(0, 0, 300, 80),
                    Category::SystemNotification,
                    CandidateSource::Window,
                )
            }],
        })
        .unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert_eq!(p.state.lock().notes.len(), 1);
}

#[test]
fn heads_up_notes_wait_while_paused_and_restart_with_a_session() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    h.call(Call::ControlPause(Toggle { on: Some(true) }))
        .unwrap();
    sense.updates.send(password_manager_window(77)).unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert!(p.state.lock().notes.is_empty(), "no notes while paused");

    // A new session: what's on screen is new again.
    h.call(Call::SessionStop(SessionStop { session_id: None }))
        .unwrap();
    start_standalone(&h, "screen:0:0");
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    sense.updates.send(password_manager_window(77)).unwrap();
    h.advance(20);
    h.beat();
    h.engine.pump();
    assert_eq!(p.state.lock().notes.len(), 1);
}

#[test]
fn a_login_qr_code_gets_a_warning_note_while_protecting_or_practising() {
    let code = |category| SenseUpdate::Ocr {
        frame: 10,
        analyzed: vec![Rect::new(0, 0, 800, 600)],
        candidates: vec![cand(
            Rect::new(300, 200, 180, 180),
            category,
            CandidateSource::Ocr,
        )],
    };
    let settle = |h: &Harness| {
        for _ in 0..3 {
            h.advance(200);
            h.beat();
            h.engine.pump();
        }
    };
    for practice in [false, true] {
        let h = Harness::new();
        if practice {
            h.call(Call::PracticeSet(PracticeSet {
                enabled: true,
                source_id: Some("screen:0:0".into()),
            }))
            .unwrap();
        } else {
            start_standalone(&h, "screen:0:0");
        }
        let p = h.factory.pipeline();
        let sense = h.factory.sense();
        sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
        // Any other QR code (switched on): hidden, but no note.
        set_overlay(&h, |c| {
            c.categories.insert(Category::QrCode, true);
        });
        sense.updates.send(code(Category::QrCode)).unwrap();
        settle(&h);
        assert!(p.state.lock().notes.is_empty(), "practice={practice}");
        // A login code: one note, with the warning.
        sense.updates.send(code(Category::LoginQr)).unwrap();
        settle(&h);
        let notes = p.state.lock().notes.clone();
        assert_eq!(notes.len(), 1, "practice={practice}");
        assert_eq!(notes[0].title, "A login QR code is on screen. It's hidden.");
        assert!(notes[0].detail.contains("Never scan a login code"));
        let snap = p.state.lock().submitted.last().cloned().unwrap();
        assert!(snap.regions.iter().any(|r| r.category == Category::LoginQr));
    }
}

#[test]
fn a_qr_code_seen_in_part_is_covered_and_read_again() {
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    // Sensing covers the finders it saw as "checking", then asks for the
    // area to be read again whole.
    let finder = Rect::new(300, 560, 40, 40);
    sense
        .updates
        .send(SenseUpdate::Ocr {
            frame: 10,
            analyzed: vec![Rect::new(0, 540, 1920, 64)],
            candidates: vec![Candidate {
                confidence: 1.0,
                ..cand(finder, Category::Unverified, CandidateSource::Ocr)
            }],
        })
        .unwrap();
    let area = Rect::new(0, 200, 800, 800);
    sense
        .updates
        .send(SenseUpdate::ReadAgain(vec![area]))
        .unwrap();
    h.engine.pump();
    let st = p.state.lock();
    assert_eq!(st.read_again, vec![area]);
    let snap = st.submitted.last().unwrap();
    assert!(
        snap.regions
            .iter()
            .any(|r| r.category == Category::Unverified && r.rect.contains(&finder)),
        "{:?}",
        snap.regions
    );
}

#[test]
fn veil_window_stack_goes_to_the_pipeline() {
    use veil_core::scene::ScreenLayer;
    let h = Harness::new();
    start_standalone(&h, "screen:0:0");
    let p = h.factory.pipeline();
    let stack = vec![
        ScreenLayer {
            id: 5,
            rect: Rect::new(0, 0, 400, 400),
            veil: false,
        },
        ScreenLayer {
            id: 9,
            rect: Rect::new(100, 100, 800, 600),
            veil: true,
        },
    ];
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::VeilWindows(stack.clone()))
        .unwrap();
    h.engine.pump();
    assert_eq!(p.state.lock().veil_windows, stack);
}
