//! Stream reports, the lifetime counter and the performance meter, against
//! fakes in a temp folder.

use std::sync::Arc;

use serde_json::Value;
use veil_core::config::Config;
use veil_core::frame::{AnalysisFrame, AnalysisKind, CpuImage};
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};
use veil_core::{Category, Rect};
use veil_protocol::{
    Call, ClientKind, ConfigSet, Empty, ErrorCode, Event, LifetimeStats, PracticeSet, ProcessKind,
    ReportId, ReportSummary, SessionStart, SessionStop, StreamContext, StreamKind, StreamReport,
    Toggle,
};
use veil_sense::SenseUpdate;

use crate::clock::MANUAL_UNIX_BASE_MS;
use crate::perf::ProcSample;
use crate::testutil::{Harness, TOKEN, hello, window_info};

fn e() -> Empty {
    Empty {}
}

fn start(h: &Harness, kind: StreamKind) -> String {
    // A Discord stream passes the output it swapped in.
    let output_source_id = (kind != StreamKind::Standalone).then(|| {
        let v = h.call(Call::SessionPrepare(e())).expect("session.prepare");
        v["outputSourceId"].as_str().unwrap().to_string()
    });
    let r = h
        .call(Call::SessionStart(SessionStart {
            real_source_id: "screen:0:0".into(),
            source_name: None,
            display_bounds: None,
            output_source_id,
            context: StreamContext {
                kind,
                guild_id: None,
                channel_id: None,
            },
        }))
        .expect("session.start");
    r["sessionId"].as_str().unwrap().to_string()
}

fn stop(h: &Harness) {
    h.call(Call::SessionStop(SessionStop::default()))
        .expect("session.stop");
}

fn set_config(h: &Harness, f: impl FnOnce(&mut Config)) {
    let mut cfg = h.engine.current_config();
    f(&mut cfg);
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
}

fn ocr(rect: Rect, category: Category) -> Candidate {
    Candidate {
        rect,
        category,
        confidence: 0.99,
        source: CandidateSource::Ocr,
        window: None,
    }
}

/// Hand the engine an analysis frame captured `age_ms` ago.
fn analysis(h: &Harness, id: u64, age_ms: u64, kind: AnalysisKind) {
    let frame = AnalysisFrame {
        frame: id,
        captured_ms: h.clock_now().saturating_sub(age_ms),
        area: Rect::new(0, 0, 1920, 1080),
        dirty: vec![Rect::new(0, 0, 1920, 1080)],
        paced: Vec::new(),
        image: Arc::new(CpuImage::new(4, 4)),
        kind,
    };
    h.factory.pipeline().analysis.try_send(frame).unwrap();
    h.engine.pump();
}

/// Sensing read frame `id` and found these.
fn found(h: &Harness, id: u64, candidates: Vec<Candidate>) {
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Ocr {
            frame: id,
            analyzed: vec![Rect::new(0, 0, 1920, 1080)],
            candidates,
        })
        .unwrap();
    h.engine.pump();
}

fn ready(events: &[Event]) -> Vec<ReportSummary> {
    events
        .iter()
        .filter_map(|ev| match ev {
            Event::ReportReady(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn lifetimes(events: &[Event]) -> Vec<LifetimeStats> {
    events
        .iter()
        .filter_map(|ev| match ev {
            Event::Lifetime(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn list(h: &Harness) -> Vec<ReportSummary> {
    let v = h.call(Call::ReportsList(e())).unwrap();
    serde_json::from_value(v["reports"].clone()).unwrap()
}

fn get(h: &Harness, id: &str) -> Result<StreamReport, ErrorCode> {
    h.call(Call::ReportsGet(ReportId { id: id.into() }))
        .map(|v| serde_json::from_value(v).unwrap())
        .map_err(|e| e.code)
}

fn lifetime(h: &Harness) -> LifetimeStats {
    serde_json::from_value(h.call(Call::LifetimeGet(e())).unwrap()).unwrap()
}

/// A stream with an email caught in the hold-back, a phone number covered
/// 200 ms late, a panic of 2 s and 700 ms of "checking" covers.
fn eventful_stream(h: &Harness) -> String {
    let session = start(h, StreamKind::GuildVoice);
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    h.engine.pump();
    // Read 40 ms after capture, hold-back 100 ms: caught in time.
    analysis(h, 1, 40, AnalysisKind::Changed);
    found(h, 1, vec![ocr(Rect::new(10, 10, 100, 12), Category::Email)]);

    h.advance(1_000);
    h.beat();
    // Read 300 ms after capture: 200 ms past the hold-back, in the open.
    analysis(h, 2, 300, AnalysisKind::Changed);
    found(
        h,
        2,
        vec![
            ocr(Rect::new(10, 10, 100, 12), Category::Email),
            ocr(Rect::new(10, 400, 100, 12), Category::Phone),
        ],
    );
    h.factory.pipeline().stats.lock().checking_ms = 700;
    h.engine.pump();

    h.call(Call::ControlPanic(Toggle { on: Some(true) }))
        .unwrap();
    h.advance(2_000);
    h.beat();
    h.engine.pump();
    h.call(Call::ControlPanic(Toggle { on: Some(false) }))
        .unwrap();
    h.advance(57_000);
    h.beat();
    h.engine.pump();
    session
}

#[test]
fn a_stream_leaves_a_report_and_adds_to_the_lifetime_counter() {
    let h = Harness::new();
    let session = eventful_stream(&h);
    h.events();
    stop(&h);

    let events = h.events();
    let summaries = ready(&events);
    assert_eq!(summaries.len(), 1, "one reportReady");
    let s = &summaries[0];
    assert_eq!(s.session_id, session);
    assert_eq!(s.id, format!("{}-{session}", MANUAL_UNIX_BASE_MS + 10_000));
    assert_eq!(s.session_kind, StreamKind::GuildVoice);
    assert_eq!(s.duration_ms, 60_000);
    assert_eq!(s.hidden_total, 2);
    assert_eq!((s.held_back, s.late), (1, 1));
    // Saved after the idle status went out.
    let idle_at = events
        .iter()
        .rposition(
            |ev| matches!(ev, Event::Status(st) if st.state == veil_protocol::EngineState::Idle),
        )
        .unwrap();
    let ready_at = events
        .iter()
        .position(|ev| matches!(ev, Event::ReportReady(_)))
        .unwrap();
    assert!(ready_at > idle_at);

    let r = get(&h, &s.id).unwrap();
    assert_eq!(r.by_category.get(&Category::Email), Some(&1));
    assert_eq!(r.by_category.get(&Category::Phone), Some(&1));
    let n = &r.near_misses;
    assert_eq!(n.held_back_by_category.get(&Category::Email), Some(&1));
    assert_eq!(n.late_by_category.get(&Category::Phone), Some(&1));
    assert_eq!(n.late_max_ms, 200);
    assert_eq!(n.checking_ms, 700);
    assert_eq!((n.panic.count, n.panic.total_ms), (1, 2_000));
    assert_eq!(r.spans.len(), 1);
    assert_eq!(r.spans[0].start_ms, 1_000);
    assert_eq!(r.holdback_ms, 100);
    assert_eq!(r.timeline.bucket_ms, 10_000);
    assert_eq!(r.timeline.buckets.len(), 6);

    assert_eq!(list(&h), vec![s.clone()]);
    let l = lifetime(&h);
    assert_eq!((l.hidden_total, l.streams, l.held_back), (2, 1, 1));
    assert_eq!(l.protected_ms, 60_000);
    assert_eq!(lifetimes(&events), vec![l.clone()]);
    assert!(
        h.dir
            .path()
            .join("reports")
            .join(format!("{}.json", s.id))
            .exists()
    );
    assert!(h.dir.path().join("lifetime.json").exists());

    // A second stream adds up.
    start(&h, StreamKind::Standalone);
    stop(&h);
    let l = lifetime(&h);
    assert_eq!((l.hidden_total, l.streams), (2, 2));
    let all = list(&h);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].id, s.id, "newest first");
    assert_eq!(all[0].session_kind, StreamKind::Standalone);
}

#[test]
fn nothing_is_late_while_viewers_see_a_frozen_frame() {
    let h = Harness::new();
    start(&h, StreamKind::Standalone);
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![]))
        .unwrap();
    h.engine.pump();
    h.call(Call::ControlPanic(Toggle { on: Some(true) }))
        .unwrap();
    analysis(&h, 1, 900, AnalysisKind::Changed);
    found(&h, 1, vec![ocr(Rect::new(0, 0, 50, 10), Category::ApiKey)]);
    // A refresh read says nothing about timing either.
    h.call(Call::ControlPanic(Toggle { on: Some(false) }))
        .unwrap();
    analysis(&h, 2, 900, AnalysisKind::Refresh);
    found(
        &h,
        2,
        vec![
            ocr(Rect::new(0, 0, 50, 10), Category::ApiKey),
            ocr(Rect::new(0, 500, 50, 10), Category::Email),
        ],
    );
    stop(&h);
    let s = &ready(&h.events())[0];
    assert_eq!(s.hidden_total, 2);
    assert_eq!((s.held_back, s.late), (0, 0));
}

#[test]
fn practice_leaves_no_report() {
    let h = Harness::new();
    h.call(Call::PracticeSet(PracticeSet {
        enabled: true,
        source_id: None,
    }))
    .unwrap();
    found(&h, 1, vec![ocr(Rect::new(0, 0, 50, 10), Category::Email)]);
    h.call(Call::PracticeSet(PracticeSet {
        enabled: false,
        source_id: None,
    }))
    .unwrap();
    let events = h.events();
    assert!(ready(&events).is_empty());
    assert!(lifetimes(&events).is_empty());
    assert!(list(&h).is_empty());
    assert_eq!(lifetime(&h), LifetimeStats::default());
}

#[test]
fn reports_and_the_counter_follow_their_switches() {
    let h = Harness::new();
    set_config(&h, |c| c.reports.enabled = false);
    eventful_stream(&h);
    stop(&h);
    let events = h.events();
    assert!(ready(&events).is_empty(), "no report while reports are off");
    assert!(list(&h).is_empty());
    assert!(!h.dir.path().join("reports").exists());
    assert_eq!(lifetime(&h).hidden_total, 2, "the counter still counts");
    assert_eq!(lifetimes(&events).len(), 1);

    set_config(&h, |c| {
        c.reports.enabled = true;
        c.reports.lifetime = false;
    });
    eventful_stream(&h);
    stop(&h);
    let events = h.events();
    assert_eq!(ready(&events).len(), 1);
    assert!(lifetimes(&events).is_empty());
    assert_eq!(lifetime(&h).hidden_total, 2, "unchanged while off");
}

#[test]
fn only_the_newest_reports_are_kept() {
    let h = Harness::new();
    set_config(&h, |c| c.reports.keep = 3);
    for _ in 0..4 {
        start(&h, StreamKind::Standalone);
        h.advance(1_000);
        stop(&h);
    }
    let kept = list(&h);
    assert_eq!(kept.len(), 3);
    assert!(kept.windows(2).all(|w| w[0].started_at > w[1].started_at));
    // Lowering the setting deletes the oldest at once.
    set_config(&h, |c| c.reports.keep = 1);
    assert_eq!(list(&h), vec![kept[0].clone()]);
    // Raising it brings nothing back, and deletes nothing.
    set_config(&h, |c| c.reports.keep = 50);
    assert_eq!(list(&h).len(), 1);
}

#[test]
fn delete_clear_and_reset() {
    let h = Harness::new();
    eventful_stream(&h);
    stop(&h);
    start(&h, StreamKind::Standalone);
    stop(&h);
    let all = list(&h);
    assert_eq!(all.len(), 2);
    // Files next to the reports that a bad id might point at.
    std::fs::write(h.dir.path().join("config.json"), "{}").unwrap();
    std::fs::write(h.dir.path().join("reports").join("notes.txt"), "x").unwrap();

    for bad in ["../config", "..\\engine", "", "1-ZZ", "config.json"] {
        assert_eq!(get(&h, bad).unwrap_err(), ErrorCode::BadRequest, "{bad}");
        let v = h
            .call(Call::ReportsDelete(ReportId { id: bad.into() }))
            .unwrap();
        assert_eq!(v["deleted"], false);
    }
    assert!(h.dir.path().join("config.json").exists());
    assert!(h.dir.path().join("reports").join("notes.txt").exists());

    let v = h
        .call(Call::ReportsDelete(ReportId {
            id: all[0].id.clone(),
        }))
        .unwrap();
    assert_eq!(v["deleted"], true);
    assert_eq!(get(&h, &all[0].id).unwrap_err(), ErrorCode::BadRequest);
    assert_eq!(list(&h).len(), 1);
    let v = h.call(Call::ReportsClear(e())).unwrap();
    assert_eq!(v["deleted"], 1);
    assert!(list(&h).is_empty());
    assert!(
        h.dir.path().join("reports").join("notes.txt").exists(),
        "clear deletes reports only"
    );
    assert_eq!(
        lifetime(&h).streams,
        2,
        "deleting reports leaves the counter"
    );

    h.events();
    let v = h.call(Call::LifetimeReset(e())).unwrap();
    assert_eq!(v["hiddenTotal"], 0);
    let since = v["since"].as_u64().unwrap();
    assert_eq!(since, MANUAL_UNIX_BASE_MS + h.clock_now());
    let l = lifetime(&h);
    assert_eq!((l.hidden_total, l.streams, l.since), (0, 0, Some(since)));
    assert_eq!(lifetimes(&h.events()), vec![l]);
}

#[test]
fn a_stream_that_ends_by_failing_to_switch_or_by_shutdown_still_gets_its_report() {
    let h = Harness::new();
    start(&h, StreamKind::Standalone);
    *h.factory.pipeline().fail_start.lock() = Some("source gone".into());
    let r = h.call(Call::SessionStart(SessionStart {
        real_source_id: "screen:1:0".into(),
        source_name: None,
        display_bounds: None,
        output_source_id: None,
        context: StreamContext {
            kind: StreamKind::Standalone,
            guild_id: None,
            channel_id: None,
        },
    }));
    assert!(r.is_err());
    assert_eq!(ready(&h.events()).len(), 1);

    *h.factory.pipeline().fail_start.lock() = None;
    start(&h, StreamKind::Standalone);
    h.advance(5_000);
    h.engine.shutdown();
    let summaries = ready(&h.events());
    assert_eq!(summaries.len(), 1, "saved on the way out");
    assert_eq!(summaries[0].duration_ms, 5_000);
    // The engine answers nothing any more: read the files.
    let store = crate::report::ReportStore::new(
        h.dir.path().join("reports"),
        h.dir.path().join("lifetime.json"),
    );
    assert_eq!(store.lifetime().streams, 2);
    assert_eq!(store.list().unwrap().len(), 2);
}

#[test]
fn reports_never_hold_screen_content() {
    let h = Harness::new();
    start(&h, StreamKind::Standalone);
    let mut w: WindowInfo = window_info(7, Rect::new(0, 0, 800, 600));
    w.app.title = "Synthetic Secret Title FAKE".into();
    w.app.exe = "fakesecretapp.exe".into();
    w.url = Some("https://bank.example/account/FAKE-123".into());
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![w]))
        .unwrap();
    h.engine.pump();
    analysis(&h, 1, 10, AnalysisKind::Changed);
    let mut c = ocr(Rect::new(10, 10, 100, 12), Category::Email);
    c.window = Some(7);
    found(&h, 1, vec![c]);
    stop(&h);
    let id = list(&h)[0].id.clone();
    let file =
        std::fs::read_to_string(h.dir.path().join("reports").join(format!("{id}.json"))).unwrap();
    for secret in ["Synthetic", "fakesecretapp", "bank.example", "FAKE-123"] {
        assert!(!file.contains(secret), "{secret} in the report");
    }
    let summary = serde_json::to_string(&ready(&h.events())).unwrap();
    assert!(!summary.contains("Synthetic"));
}

#[test]
fn perf_get_measures_veils_processes_once_a_second() {
    let h = Harness::new();
    // The Veil app connects with its own pid.
    let mut app = h.engine.connect(Some(4_321));
    h.engine
        .authenticate(&mut app, &hello(ClientKind::App, TOKEN))
        .unwrap();
    let me = std::process::id();
    let procs = |engine_cpu: u64, app_cpu: u64| {
        vec![
            ProcSample {
                kind: ProcessKind::Engine,
                pid: me,
                created: 1,
                cpu_us: engine_cpu,
                working_set: 50 << 20,
            },
            ProcSample {
                kind: ProcessKind::App,
                pid: 4_321,
                created: 1,
                cpu_us: app_cpu,
                working_set: 150 << 20,
            },
        ]
    };
    *h.platform.procs.lock() = procs(1_000_000, 1_000_000);
    let first: Value = h.call(Call::PerfGet(e())).unwrap();
    assert_eq!(first["intervalMs"], 0);
    assert_eq!(first["memoryBytes"], 200u64 << 20);
    assert_eq!(first["capturing"], false);
    assert_eq!(
        *h.platform.proc_roots.lock(),
        vec![(ProcessKind::Engine, me), (ProcessKind::App, 4_321)]
    );

    // Within a second: the same sample, the platform isn't asked again.
    *h.platform.procs.lock() = procs(9_000_000, 9_000_000);
    h.advance(500);
    assert_eq!(h.call(Call::PerfGet(e())).unwrap(), first);

    h.advance(500);
    let cpus = crate::perf::logical_cpus() as f64;
    let second: Value = h.call(Call::PerfGet(e())).unwrap();
    assert_eq!(second["intervalMs"], 1_000);
    let engine_pct = second["processes"][0]["cpuPercent"].as_f64().unwrap();
    assert!(
        (engine_pct - (800.0 / cpus).min(100.0)).abs() < 0.01,
        "{engine_pct}"
    );
    assert_eq!(second["processes"][1]["kind"], "app");

    // While protecting, the frame figures come from capture.
    start(&h, StreamKind::Standalone);
    {
        let p = h.factory.pipeline();
        let mut st = p.stats.lock();
        st.work.frames = 120;
        st.work.presents = 118;
        st.dropped_frames = 4;
        st.compose_us.p95_us = 3_000;
    }
    h.advance(1_000);
    h.beat();
    h.engine.pump();
    let live: Value = h.call(Call::PerfGet(e())).unwrap();
    assert_eq!(live["capturing"], true);
    assert_eq!(live["captureFps"], 120.0);
    assert_eq!(live["composeMs"]["p95"], 3.0);
    assert_eq!(live["droppedFrames"], 4);
}
