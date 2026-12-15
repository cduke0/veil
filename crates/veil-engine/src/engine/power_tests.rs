//! Turning Veil off (`engine.shutdown`), and how little the engine does
//! while protection is off or nothing is running.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use veil_capture::PipelineEvent;
use veil_core::frame::{AnalysisFrame, CpuImage};
use veil_core::scene::{Candidate, CandidateSource};
use veil_core::{Category, Rect};
use veil_protocol::paths::OffMarker;
use veil_protocol::{Call, ClientKind, Empty, ErrorCode, ProtectionOff, StreamKind};
use veil_sense::SenseUpdate;

use super::tests::start_params;
use super::{ApiError, ClientCtx, RESUME_MAX_MS};
use crate::testutil::{Harness, TOKEN, hello, window_info};

fn e() -> Empty {
    Empty {}
}

fn client(h: &Harness, kind: ClientKind) -> ClientCtx {
    let mut ctx = h.engine.connect(Some(5150));
    h.engine
        .authenticate(&mut ctx, &hello(kind, TOKEN))
        .unwrap();
    ctx
}

fn start_live(h: &Harness) -> Value {
    h.call(Call::SessionStart(start_params(
        "screen:0:0",
        None,
        StreamKind::Standalone,
    )))
    .expect("session.start")
}

fn code(r: Result<Value, ApiError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

/// An exit hook that reports on a channel.
fn exit_hook(h: &Harness) -> crossbeam_channel::Receiver<()> {
    let (tx, rx) = crossbeam_channel::unbounded();
    h.engine.set_exit_hook(Arc::new(move || {
        let _ = tx.send(());
    }));
    rx
}

#[test]
fn turning_veil_off_ends_the_stream_writes_the_marker_and_exits() {
    let h = Harness::new();
    let exited = exit_hook(&h);
    start_live(&h);
    let pipeline = h.factory.pipeline();
    let sense = h.factory.sense();
    let paths = h.engine.options().paths.clone();
    assert!(!super::is_turned_off(&paths));

    let app = client(&h, ClientKind::App);
    assert_eq!(
        h.call_as(&app, Call::EngineShutdown(e())).unwrap(),
        json!({})
    );

    // Off is saved before anything stops.
    assert!(super::is_turned_off(&paths));
    let marker: OffMarker =
        serde_json::from_slice(&std::fs::read(&paths.off_marker).unwrap()).unwrap();
    assert!(marker.since > 0);
    // The stream ended the fail-closed way and everything stopped.
    let s = pipeline.state.lock();
    assert_eq!(s.capturing, None);
    assert_eq!(s.shareable, Some(false));
    drop(s);
    assert!(sense.state.lock().stopped);
    assert!(h.engine.is_shutting_down());
    // Later calls are refused; the process is asked to exit after the reply.
    assert_eq!(code(h.call(Call::StatusGet(e()))), ErrorCode::NotReady);
    exited
        .recv_timeout(Duration::from_secs(5))
        .expect("exit requested");
}

#[test]
fn only_the_app_the_cli_and_tests_turn_veil_off() {
    let h = Harness::new();
    let exited = exit_hook(&h);
    for kind in [
        ClientKind::DiscordMod,
        ClientKind::Setup,
        ClientKind::Browser,
    ] {
        let ctx = client(&h, kind);
        let err = h.call_as(&ctx, Call::EngineShutdown(e())).unwrap_err();
        // The browser extension is refused before the method is looked at.
        assert!(
            matches!(err.code, ErrorCode::Unsupported | ErrorCode::Unauthorized),
            "{kind:?}: {err:?}"
        );
    }
    assert!(!super::is_turned_off(&h.engine.options().paths));
    assert!(!h.engine.is_shutting_down());
    assert!(exited.try_recv().is_err());

    let cli = client(&h, ClientKind::Cli);
    assert!(h.call_as(&cli, Call::EngineShutdown(e())).is_ok());
    assert!(h.engine.is_shutting_down());
}

#[test]
fn veil_stays_on_when_the_marker_cannot_be_saved() {
    let h = Harness::new();
    let exited = exit_hook(&h);
    let paths = h.engine.options().paths.clone();
    // A folder where the marker file should go: writing it fails.
    std::fs::create_dir_all(paths.off_marker.join("blocked")).unwrap();
    let err = h.call(Call::EngineShutdown(e())).unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    assert!(!h.engine.is_shutting_down(), "protection keeps running");
    assert!(exited.try_recv().is_err());
    assert!(h.call(Call::StatusGet(e())).is_ok());
}

// -- protection off: nothing read, nothing kept busy --------------------------------

fn frame(id: u64) -> AnalysisFrame {
    AnalysisFrame {
        frame: id,
        captured_ms: 0,
        area: Rect::new(0, 0, 4, 4),
        dirty: vec![],
        paced: Vec::new(),
        image: Arc::new(CpuImage::new(4, 4)),
        kind: Default::default(),
    }
}

fn off(h: &Harness) {
    h.call(Call::ControlProtectionOff(ProtectionOff {
        minutes: Some(5),
        confirmed: false,
    }))
    .expect("protection off");
}

fn on(h: &Harness) {
    h.call(Call::ControlProtectionOn(e()))
        .expect("protection on");
}

/// What sensing was last told to look at.
fn sense_scope(h: &Harness) -> Option<(Option<Rect>, Option<u64>)> {
    h.factory.sense().state.lock().scope
}

fn session_scope(h: &Harness) -> Option<Rect> {
    h.engine.inner.lock().session.scope
}

fn whole_scope_pending(h: &Harness) -> bool {
    let scope = session_scope(h).expect("a scope");
    h.factory
        .pipeline()
        .last_snapshot()
        .is_some_and(|s| s.pending_areas.contains(&scope))
}

const WINDOW: u64 = 0x5150;

fn windows(h: &Harness, verified: bool) {
    let mut w = window_info(WINDOW, Rect::new(100, 100, 800, 600));
    w.verified = verified;
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![w]))
        .unwrap();
    // Past the evaluation interval, so the new list is evaluated.
    h.advance(20);
    h.beat();
    h.engine.pump();
}

/// A live stream with one verified window and an email read on it.
fn live_and_read(h: &Harness) {
    start_live(h);
    windows(h, true);
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Ocr {
            frame: 1,
            analyzed: vec![Rect::new(100, 100, 800, 600)],
            candidates: vec![Candidate {
                rect: Rect::new(110, 110, 100, 12),
                category: Category::Email,
                confidence: 0.99,
                source: CandidateSource::Ocr,
                window: Some(WINDOW),
            }],
        })
        .unwrap();
    h.engine.pump();
    assert!(!whole_scope_pending(h));
}

#[test]
fn protection_off_idles_sensing_and_stops_taking_frames() {
    let h = Harness::new();
    live_and_read(&h);
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    assert_eq!(sense_scope(&h), Some((session_scope(&h), None)));
    p.analysis.try_send(frame(1)).unwrap();
    h.engine.pump();
    assert_eq!(sense.state.lock().frames, vec![1]);

    off(&h);
    // Nothing is covered, so nothing is read: no OCR, no UI Automation.
    assert_eq!(sense_scope(&h), Some((None, None)));
    assert!(h.engine.inner.lock().paced.is_empty());
    // And no frames are taken, so capture stops reading pixels back.
    p.analysis.try_send(frame(2)).unwrap();
    h.beat();
    h.engine.pump();
    assert_eq!(sense.state.lock().frames, vec![1]);
    assert!(
        p.analysis.try_send(frame(3)).is_err(),
        "capture's channel stays full"
    );
    let snap = p.last_snapshot().unwrap();
    assert!(snap.regions.is_empty() && snap.pending_areas.is_empty());
}

#[test]
fn back_on_covers_what_changed_until_it_is_read_again() {
    let h = Harness::new();
    live_and_read(&h);
    let p = h.factory.pipeline();
    let sense = h.factory.sense();
    off(&h);
    p.analysis.try_send(frame(2)).unwrap();
    h.engine.pump();
    let rechecks = p.state.lock().rechecks;

    on(&h);
    // Sensing looks again, everything gets a second look, and meanwhile
    // the whole scope counts as unchecked (what it read before still covers).
    assert_eq!(sense_scope(&h), Some((session_scope(&h), None)));
    assert_eq!(p.state.lock().rechecks, rechecks + 1);
    assert!(whole_scope_pending(&h));
    let snap = p.last_snapshot().unwrap();
    assert!(snap.regions.iter().any(|r| r.category == Category::Email));
    h.engine.pump();
    assert_eq!(sense.state.lock().frames, vec![2], "frames flow again");

    // A fresh window list that isn't read yet: still all covered.
    windows(&h, false);
    assert!(whole_scope_pending(&h));
    // Read again: back to the strictness's own pending areas.
    windows(&h, true);
    assert!(!whole_scope_pending(&h));
    assert!(h.engine.inner.lock().resume_since.is_none());
}

#[test]
fn back_on_stops_waiting_after_a_while() {
    let h = Harness::new();
    live_and_read(&h);
    off(&h);
    on(&h);
    windows(&h, false);
    assert!(whole_scope_pending(&h));
    h.advance(RESUME_MAX_MS - 40);
    h.beat();
    h.engine.pump();
    h.engine.pump();
    assert!(whole_scope_pending(&h));
    // Nothing changes on screen, yet it looks again when the wait is over.
    h.advance(20);
    h.beat();
    h.engine.pump();
    h.engine.pump();
    assert!(!whole_scope_pending(&h));
}

#[test]
fn back_on_when_the_time_is_up_looks_again_too() {
    let h = Harness::new();
    live_and_read(&h);
    off(&h);
    h.advance(5 * 60_000);
    h.beat();
    h.engine.tick();
    assert_eq!(h.engine.inner.lock().session.protection_off_until, None);
    assert_eq!(sense_scope(&h), Some((session_scope(&h), None)));
    assert!(whole_scope_pending(&h));
}

#[test]
fn sensing_stays_idle_while_off_whatever_happens() {
    let h = Harness::new();
    live_and_read(&h);
    off(&h);
    let p = h.factory.pipeline();

    // The shared screen moves.
    p.events
        .send(PipelineEvent::SourceMoved(Rect::new(0, 0, 1920, 1080)))
        .unwrap();
    h.engine.pump();
    assert_eq!(session_scope(&h), Some(Rect::new(0, 0, 1920, 1080)));
    assert_eq!(sense_scope(&h), Some((None, None)));

    // The stream switches to another source (protection stays off).
    h.call(Call::SessionStart(start_params(
        "screen:0:0",
        None,
        StreamKind::Standalone,
    )))
    .unwrap();
    assert!(h.engine.inner.lock().session.protection_off_until.is_some());
    assert_eq!(sense_scope(&h), Some((None, None)));

    // Sensing restarts after a crash.
    let started = h
        .factory
        .senses_started
        .load(std::sync::atomic::Ordering::SeqCst);
    h.factory
        .sense()
        .crashed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    h.beat();
    h.engine.tick();
    assert_eq!(
        h.factory
            .senses_started
            .load(std::sync::atomic::Ordering::SeqCst),
        started + 1
    );
    assert_eq!(sense_scope(&h), Some((None, None)));

    // Back on: it looks at the current scope.
    on(&h);
    assert_eq!(sense_scope(&h), Some((session_scope(&h), None)));
}

#[test]
fn a_new_stream_after_protection_off_starts_normally() {
    let h = Harness::new();
    live_and_read(&h);
    off(&h);
    h.call(Call::SessionStop(veil_protocol::SessionStop::default()))
        .unwrap();
    assert_eq!(sense_scope(&h), Some((None, None)));
    start_live(&h);
    assert!(h.engine.inner.lock().session.protection_off_until.is_none());
    assert!(h.engine.inner.lock().resume_since.is_none());
    assert_eq!(sense_scope(&h), Some((session_scope(&h), None)));
}

// -- capture lets go when nothing needs it --------------------------------------------

fn has_capture(h: &Harness) -> bool {
    h.engine.inner.lock().pipeline.is_some()
}

fn idle_for(h: &Harness, ms: u64) {
    h.advance(ms);
    h.beat();
    h.engine.tick();
}

fn created(h: &Harness) -> usize {
    h.factory
        .pipelines_created
        .load(std::sync::atomic::Ordering::SeqCst)
}

#[test]
fn capture_is_released_a_while_after_the_stream_ends() {
    let h = Harness::new();
    start_live(&h);
    // Never while capturing, however long.
    idle_for(&h, 60_000);
    assert!(has_capture(&h));

    h.call(Call::SessionStop(veil_protocol::SessionStop::default()))
        .unwrap();
    idle_for(&h, 0);
    idle_for(&h, super::UNUSED_CAPTURE_MS - 1);
    assert!(has_capture(&h), "not at once: a new stream may follow");
    idle_for(&h, 1);
    assert!(!has_capture(&h), "released");

    // The next stream builds it again.
    let before = created(&h);
    start_live(&h);
    assert!(has_capture(&h));
    assert_eq!(created(&h), before + 1);
}

#[test]
fn capture_stays_while_discord_keeps_its_window_id() {
    let h = Harness::new();
    let discord = client(&h, ClientKind::DiscordMod);
    h.call_as(&discord, Call::SessionPrepare(e())).unwrap();
    idle_for(&h, 0);
    idle_for(&h, 10 * super::UNUSED_CAPTURE_MS);
    assert!(has_capture(&h), "Discord's cached output id stays valid");

    // Discord quits: capture goes after the same wait.
    h.engine.disconnect(discord.conn);
    idle_for(&h, 0);
    idle_for(&h, super::UNUSED_CAPTURE_MS);
    assert!(!has_capture(&h));
}

#[test]
fn practice_keeps_capture_and_releases_it_after() {
    let h = Harness::new();
    h.call(Call::PracticeSet(veil_protocol::PracticeSet {
        enabled: true,
        source_id: None,
    }))
    .unwrap();
    idle_for(&h, 0);
    idle_for(&h, 2 * super::UNUSED_CAPTURE_MS);
    assert!(has_capture(&h));
    h.call(Call::PracticeSet(veil_protocol::PracticeSet {
        enabled: false,
        source_id: None,
    }))
    .unwrap();
    idle_for(&h, 0);
    idle_for(&h, super::UNUSED_CAPTURE_MS);
    assert!(!has_capture(&h));
}
