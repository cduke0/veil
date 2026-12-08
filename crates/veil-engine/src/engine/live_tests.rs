//! Live controls against fakes: protection off with a timer, spotlight.

use serde_json::Value;
use veil_capture::{PickKind, PickOutcome, PipelineEvent};
use veil_core::config::{Config, Strictness};
use veil_core::scene::WindowInfo;
use veil_core::scene::{Candidate, CandidateSource};
use veil_core::{Category, Rect};
use veil_protocol::{
    Call, ConfigSet, Empty, ErrorCode, Event, HotkeyAction, PickHide, PickMode, ProtectionOff,
    SessionStart, SessionStop, SpotlightKind, SpotlightParams, StreamContext, StreamKind, Toggle,
};
use veil_sense::SenseUpdate;

use super::ApiError;
use crate::testutil::{APP_WINDOW, Harness, window_info};

fn e() -> Empty {
    Empty {}
}

fn code(r: Result<Value, ApiError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

fn start(h: &Harness) {
    h.call(Call::SessionStart(SessionStart {
        real_source_id: "screen:0:0".into(),
        source_name: None,
        display_bounds: None,
        output_source_id: None,
        context: StreamContext {
            kind: StreamKind::Standalone,
            guild_id: None,
            channel_id: None,
        },
    }))
    .expect("session.start");
}

fn status(h: &Harness) -> Value {
    h.call(Call::StatusGet(e())).unwrap()
}

fn cand(rect: Rect, category: Category) -> Candidate {
    Candidate {
        rect,
        category,
        confidence: 0.99,
        source: CandidateSource::Ocr,
        window: None,
    }
}

/// A session with one email on screen, already evaluated.
fn live_with_email(h: &Harness) {
    start(h);
    let sense = h.factory.sense();
    sense.updates.send(SenseUpdate::Windows(vec![])).unwrap();
    sense
        .updates
        .send(SenseUpdate::Ocr {
            frame: 1,
            analyzed: vec![Rect::new(0, 0, 500, 500)],
            candidates: vec![cand(Rect::new(10, 10, 100, 12), Category::Email)],
        })
        .unwrap();
    h.engine.pump();
}

fn off(h: &Harness, minutes: Option<u32>, confirmed: bool) -> Result<Value, ApiError> {
    h.call(Call::ControlProtectionOff(ProtectionOff {
        minutes,
        confirmed,
    }))
}

fn last_regions(h: &Harness) -> usize {
    h.factory
        .pipeline()
        .last_snapshot()
        .map(|s| s.regions.len() + s.pending_areas.len())
        .unwrap_or(0)
}

fn set_strictness(h: &Harness, s: Strictness) {
    let mut cfg: Config = h.engine.current_config();
    cfg.strictness = s;
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
}

#[test]
fn protection_off_needs_a_session() {
    let h = Harness::new();
    assert_eq!(code(off(&h, Some(5), true)), ErrorCode::NoSession);
    // Back on is always fine.
    assert!(h.call(Call::ControlProtectionOn(e())).is_ok());
}

#[test]
fn protection_off_uncovers_and_counts_down() {
    let h = Harness::new();
    live_with_email(&h);
    assert!(last_regions(&h) > 0);
    assert_eq!(status(&h)["hiddenCount"], 1);

    let r = off(&h, Some(2), false).unwrap();
    assert_eq!(r["remainingMs"], 120_000);
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(snap.regions.is_empty() && snap.pending_areas.is_empty());
    let st = status(&h);
    assert_eq!(st["protectionOffMs"], 120_000);
    assert_eq!(st["hiddenCount"], 0, "nothing is hidden while off");
    let events = h.events();
    assert!(events.iter().any(|ev| matches!(ev,
        Event::Notice(n) if n.code == "protection_off")));

    h.advance(30_000);
    h.beat();
    h.engine.pump();
    assert_eq!(status(&h)["protectionOffMs"], 90_000);
    // New things found while off stay uncovered too.
    let sense = h.factory.sense();
    sense
        .updates
        .send(SenseUpdate::Ocr {
            frame: 2,
            analyzed: vec![Rect::new(0, 0, 500, 500)],
            candidates: vec![cand(Rect::new(10, 40, 100, 12), Category::Phone)],
        })
        .unwrap();
    h.engine.pump();
    assert_eq!(last_regions(&h), 0);
}

#[test]
fn protection_turns_itself_back_on() {
    let h = Harness::new();
    live_with_email(&h);
    off(&h, Some(1), false).unwrap();
    h.events();
    h.advance(59_000);
    h.beat();
    h.engine.pump();
    assert_eq!(last_regions(&h), 0);
    h.advance(1_000);
    h.beat();
    h.engine.tick();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(
        snap.regions.iter().any(|r| r.category == Category::Email),
        "covered again the moment the time is up"
    );
    let st = status(&h);
    assert_eq!(st["protectionOffMs"], Value::Null);
    assert_eq!(st["hiddenCount"], 1);
    let events = h.events();
    assert!(events.iter().any(|ev| matches!(ev,
        Event::Notice(n) if n.code == "protection_on")));
    assert!(events.iter().any(|ev| matches!(ev,
        Event::Status(s) if s.protection_off_ms.is_none())));
}

#[test]
fn capture_gets_its_own_deadline_while_off() {
    use crate::clock::Clock;
    let h = Harness::new();
    live_with_email(&h);
    let start = h.clock.now_ms();
    off(&h, Some(1), false).unwrap();
    let grace = super::Engine::PROTECTION_OFF_GRACE_MS;
    let until = || h.factory.pipeline().state.lock().uncovered_until;
    // Past it, capture blacks out on its own even if the engine is stuck.
    assert_eq!(until(), Some(start + 60_000 + grace));
    h.factory.pipeline().state.lock().log.clear();
    h.advance(60_000);
    h.beat();
    h.engine.tick();
    assert_eq!(until(), None);
    // Cleared only after the snapshot that covers again.
    let log = h.factory.pipeline().state.lock().log.clone();
    let cleared = log.iter().rposition(|l| *l == "uncovered_until").unwrap();
    assert!(log[..cleared].contains(&"submit"));
    // Ending the session clears it too.
    off(&h, Some(5), false).unwrap();
    assert!(until().is_some());
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert_eq!(until(), None);
}

#[test]
fn an_evaluation_after_the_deadline_never_stays_uncovered() {
    let h = Harness::new();
    live_with_email(&h);
    off(&h, Some(1), false).unwrap();
    h.advance(61_000);
    // No watchdog tick yet: the next evaluation itself turns protection on.
    h.engine.on_sense_update(SenseUpdate::Windows(vec![]));
    h.engine.maybe_evaluate();
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(snap.regions.iter().any(|r| r.category == Category::Email));
}

#[test]
fn turning_back_on_by_hand_and_minutes_are_clamped() {
    let h = Harness::new();
    live_with_email(&h);
    let r = off(&h, Some(0), false).unwrap();
    assert_eq!(r["remainingMs"], 60_000, "at least a minute");
    let r = off(&h, Some(10_000), false).unwrap();
    assert_eq!(r["remainingMs"], 120 * 60_000, "at most two hours");
    let r = off(&h, None, false).unwrap();
    assert_eq!(r["remainingMs"], 5 * 60_000, "the configured default");
    h.call(Call::ControlProtectionOn(e())).unwrap();
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    assert!(last_regions(&h) > 0);
}

#[test]
fn it_ends_with_the_session() {
    let h = Harness::new();
    live_with_email(&h);
    off(&h, Some(30), false).unwrap();
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    live_with_email(&h);
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    assert!(last_regions(&h) > 0, "a new session starts protected");
}

#[test]
fn paranoid_needs_a_confirmation() {
    let h = Harness::new();
    live_with_email(&h);
    set_strictness(&h, Strictness::Paranoid);
    assert_eq!(code(off(&h, Some(5), false)), ErrorCode::BadRequest);
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    assert!(off(&h, Some(5), true).is_ok());
    assert_eq!(status(&h)["protectionOffMs"], 300_000);
}

#[test]
fn panic_and_pause_still_work_while_off() {
    let h = Harness::new();
    live_with_email(&h);
    off(&h, Some(5), false).unwrap();
    h.call(Call::ControlPanic(Toggle { on: Some(true) }))
        .unwrap();
    assert!(h.factory.pipeline().state.lock().panic);
    h.call(Call::ControlPause(Toggle { on: Some(true) }))
        .unwrap();
    assert!(h.factory.pipeline().state.lock().paused);
}

#[test]
fn the_hotkey_toggles_and_refuses_under_paranoid() {
    let h = Harness::new();
    live_with_email(&h);
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert_eq!(status(&h)["protectionOffMs"], 300_000);
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    h.events();

    set_strictness(&h, Strictness::Paranoid);
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert_eq!(status(&h)["protectionOffMs"], Value::Null);
    let events = h.events();
    assert!(events.iter().any(|ev| matches!(ev,
        Event::Notice(n) if n.code == "protection_off_needs_confirm")));
    assert!(!events.iter().any(|ev| matches!(ev, Event::Hotkey(_))));
}

#[test]
fn the_paranoid_hotkey_note_is_only_for_a_refusal() {
    // Nothing protected: the hotkey has nothing to turn off, and saying
    // "confirm it in the app" would be wrong.
    let h = Harness::new();
    set_strictness(&h, Strictness::Paranoid);
    h.events();
    h.engine.on_hotkey(HotkeyAction::ProtectionOff);
    assert!(!h.events().iter().any(|ev| matches!(ev,
        Event::Notice(n) if n.code == "protection_off_needs_confirm")));
}

#[test]
fn the_countdown_is_news_once_a_second() {
    use super::status_key;
    let at = |ms: u64| {
        status_key(&veil_protocol::Status {
            protection_off_ms: Some(ms),
            ..Default::default()
        })
    };
    assert_eq!(at(299_950), at(299_001));
    assert_ne!(at(299_001), at(299_000));
    assert_ne!(
        at(1),
        status_key(&veil_protocol::Status::default()),
        "turning back on is news"
    );
}

// -- spotlight --------------------------------------------------------------------

const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);

fn app_window(rect: Rect) -> WindowInfo {
    let mut w = window_info(APP_WINDOW, rect);
    w.foreground = true;
    w
}

fn spotlight(h: &Harness, on: Option<bool>, pick: Option<PickMode>) -> Result<Value, ApiError> {
    h.call(Call::ControlSpotlight(SpotlightParams { on, pick }))
}

/// Curtain pieces of the newest snapshot.
fn curtain(h: &Harness) -> Vec<Rect> {
    h.factory
        .pipeline()
        .last_snapshot()
        .map(|s| {
            s.regions
                .iter()
                .filter(|r| r.category == Category::Spotlight)
                .map(|r| r.rect)
                .collect()
        })
        .unwrap_or_default()
}

fn curtained(h: &Harness, x: i32, y: i32) -> bool {
    curtain(h).iter().any(|r| r.contains_point(x, y))
}

fn curtain_area(h: &Harness) -> i64 {
    curtain(h).iter().map(Rect::area).sum()
}

/// A screen share with the app window on it, in front.
fn live_with_window(h: &Harness, rect: Rect) {
    start(h);
    let w = app_window(rect);
    *h.factory.sense().foreground.lock() = Some(w.clone());
    h.engine.on_sense_update(SenseUpdate::Windows(vec![w]));
    h.engine.pump();
}

fn move_window(h: &Harness, rect: Rect) {
    h.engine
        .on_sense_update(SenseUpdate::Windows(vec![app_window(rect)]));
    h.advance(20);
    h.engine.maybe_evaluate();
}

fn spotlight_events(h: &Harness) -> Vec<Option<SpotlightKind>> {
    h.events()
        .into_iter()
        .filter_map(|e| match e {
            Event::SpotlightResult(r) => Some(r.spotlight),
            _ => None,
        })
        .collect()
}

#[test]
fn spotlight_needs_a_session() {
    let h = Harness::new();
    assert_eq!(code(spotlight(&h, None, None)), ErrorCode::NoSession);
}

#[test]
fn spotlight_curtains_everything_but_the_front_window() {
    let h = Harness::new();
    let rect = Rect::new(100, 100, 800, 600);
    live_with_window(&h, rect);
    assert!(curtain(&h).is_empty());
    let r = spotlight(&h, None, None).unwrap();
    assert_eq!(r["on"], true);
    assert_eq!(r["picking"], false);
    assert_eq!(curtain_area(&h), SCREEN.area() - rect.area());
    assert!(!curtained(&h, 500, 400));
    assert!(curtained(&h, 1500, 900));
    let st = status(&h);
    assert_eq!(st["spotlight"], "window");
    assert_eq!(st["hiddenCount"], 0, "the curtain isn't a hidden thing");
    assert!(
        h.factory
            .sense()
            .state
            .lock()
            .last_exclude
            .contains(&std::process::id()),
        "Veil itself is never the window in front"
    );

    // The same call again ends it.
    let r = spotlight(&h, None, None).unwrap();
    assert_eq!(r["on"], false);
    assert!(curtain(&h).is_empty());
    assert_eq!(status(&h)["spotlight"], Value::Null);
}

#[test]
fn spotlight_follows_the_window_and_settles() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    spotlight(&h, Some(true), None).unwrap();
    // Dragged right by 200 px: while it moves only what stays inside it
    // (x 500..900) shows.
    move_window(&h, Rect::new(300, 100, 800, 600));
    assert!(curtained(&h, 200, 300), "where it was");
    assert!(curtained(&h, 1050, 300), "a step behind the window");
    assert!(!curtained(&h, 600, 300));
    assert_eq!(curtain_area(&h), SCREEN.area() - 400 * 600);
    // Still for a moment: all of it shows again where it is now.
    h.advance(400);
    h.beat();
    h.engine.tick();
    assert_eq!(curtain_area(&h), SCREEN.area() - 800 * 600);
    assert!(!curtained(&h, 1050, 300));
    assert!(curtained(&h, 200, 300));
}

#[test]
fn a_closed_spotlit_window_curtains_everything() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    spotlight(&h, Some(true), None).unwrap();
    h.engine.on_sense_update(SenseUpdate::Windows(vec![]));
    h.advance(20);
    h.engine.maybe_evaluate();
    assert_eq!(curtain_area(&h), SCREEN.area());
    assert_eq!(status(&h)["spotlight"], "window_gone");
    // Back: it shows again.
    move_window(&h, Rect::new(100, 100, 800, 600));
    assert_eq!(status(&h)["spotlight"], "window");
}

#[test]
fn nothing_in_front_is_an_error_and_leaves_it_off() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    *h.factory.sense().foreground.lock() = None;
    assert_eq!(code(spotlight(&h, Some(true), None)), ErrorCode::NotReady);
    assert_eq!(status(&h)["spotlight"], Value::Null);
}

#[test]
fn spotlight_picks_a_window_or_an_area() {
    let h = Harness::new();
    let rect = Rect::new(100, 100, 800, 600);
    live_with_window(&h, rect);
    h.events();
    let r = spotlight(&h, Some(true), Some(PickMode::Box)).unwrap();
    assert_eq!(r["picking"], true);
    assert_eq!(r["on"], false);
    let p = h.factory.pipeline();
    assert_eq!(p.state.lock().picks, vec![PickKind::Box]);
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Rect(Rect::new(
            1000, 500, 300, 200,
        ))))
        .unwrap();
    h.engine.pump();
    assert_eq!(spotlight_events(&h), vec![Some(SpotlightKind::Area)]);
    assert_eq!(curtain_area(&h), SCREEN.area() - 300 * 200);
    assert!(
        !p.last_snapshot()
            .unwrap()
            .regions
            .iter()
            .any(|r| r.category == Category::Manual),
        "a spotlight pick adds no hide"
    );

    // Click a window instead.
    spotlight(&h, Some(true), Some(PickMode::Click)).unwrap();
    *h.factory.sense().window_at.lock() = Some(app_window(rect));
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Point { x: 300, y: 300 }))
        .unwrap();
    h.engine.pump();
    assert_eq!(spotlight_events(&h), vec![Some(SpotlightKind::Window)]);
    assert_eq!(curtain_area(&h), SCREEN.area() - rect.area());

    // Esc keeps what was there.
    spotlight(&h, Some(true), Some(PickMode::Click)).unwrap();
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Cancelled))
        .unwrap();
    h.engine.pump();
    assert_eq!(spotlight_events(&h), vec![None]);
    assert_eq!(status(&h)["spotlight"], "window");
}

#[test]
fn a_replaced_pick_is_not_reported_and_goes_to_the_newest() {
    let h = Harness::new();
    let rect = Rect::new(100, 100, 800, 600);
    live_with_window(&h, rect);
    h.call(Call::ControlPickHide(PickHide {
        mode: PickMode::Click,
    }))
    .unwrap();
    spotlight(&h, Some(true), Some(PickMode::Click)).unwrap();
    h.events();
    let p = h.factory.pipeline();
    // Capture cancels the hide pick, then the spotlight pick finishes.
    *h.factory.sense().window_at.lock() = Some(app_window(rect));
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Cancelled))
        .unwrap();
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Point { x: 300, y: 300 }))
        .unwrap();
    h.engine.pump();
    let events = h.events();
    assert!(
        !events.iter().any(|e| matches!(e, Event::PickResult(_))),
        "the replaced hide pick says nothing"
    );
    assert!(events.iter().any(|e| matches!(e,
        Event::SpotlightResult(r) if r.spotlight == Some(SpotlightKind::Window))));
}

#[test]
fn the_spotlight_hotkey_toggles_and_it_ends_with_the_session() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    h.engine.on_hotkey(HotkeyAction::Spotlight);
    assert_eq!(status(&h)["spotlight"], "window");
    h.engine.on_hotkey(HotkeyAction::Spotlight);
    assert_eq!(status(&h)["spotlight"], Value::Null);
    h.engine.on_hotkey(HotkeyAction::Spotlight);
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert_eq!(status(&h)["spotlight"], Value::Null);
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    assert_eq!(status(&h)["spotlight"], Value::Null);
    assert!(curtain(&h).is_empty());
}

#[test]
fn protection_off_lifts_the_curtain_too_and_it_comes_back() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    spotlight(&h, Some(true), None).unwrap();
    off(&h, Some(1), false).unwrap();
    assert!(curtain(&h).is_empty());
    h.call(Call::ControlProtectionOn(e())).unwrap();
    assert!(!curtain(&h).is_empty());
}

// -- click to reveal ------------------------------------------------------------

use veil_core::frame::{AnalysisFrame, AnalysisKind, CpuImage};
use veil_protocol::RevealOutcome;

const EMAIL: Rect = Rect::new(200, 200, 160, 16);

fn found(rect: Rect, category: Category, source: CandidateSource) -> Candidate {
    Candidate {
        rect,
        category,
        confidence: 0.99,
        source,
        window: Some(APP_WINDOW),
    }
}

/// A screen share with the app window and an email OCR found in it.
fn live_with_found_email(h: &Harness) {
    live_with_window(h, Rect::new(100, 100, 800, 600));
    read(
        h,
        1,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
}

/// An OCR result for the app window's whole area.
fn read(h: &Harness, frame: u64, candidates: Vec<Candidate>) {
    h.engine.on_sense_update(SenseUpdate::Ocr {
        frame,
        analyzed: vec![Rect::new(100, 100, 800, 600)],
        candidates,
    });
    h.advance(20);
    h.engine.maybe_evaluate();
}

fn reveal_click(h: &Harness, x: i32, y: i32) -> Vec<(RevealOutcome, Option<Category>)> {
    h.call(Call::ControlReveal(e())).unwrap();
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::Pick(PickOutcome::Point { x, y }))
        .unwrap();
    h.engine.pump();
    h.events()
        .into_iter()
        .filter_map(|ev| match ev {
            Event::RevealResult(r) => Some((r.outcome, r.category)),
            _ => None,
        })
        .collect()
}

fn covered(h: &Harness, category: Category) -> bool {
    h.factory
        .pipeline()
        .last_snapshot()
        .is_some_and(|s| s.regions.iter().any(|r| r.category == category))
}

fn changed(h: &Harness, kind: AnalysisKind, dirty: Vec<Rect>) {
    h.engine.on_analysis(AnalysisFrame {
        frame: 5,
        captured_ms: 0,
        area: Rect::new(0, 0, 1920, 1080),
        dirty,
        paced: Vec::new(),
        image: std::sync::Arc::new(CpuImage::new(1, 1)),
        kind,
    });
}

#[test]
fn reveal_shows_the_one_thing_clicked() {
    let h = Harness::new();
    live_with_found_email(&h);
    read(
        &h,
        2,
        vec![
            found(EMAIL, Category::Email, CandidateSource::Ocr),
            found(
                Rect::new(200, 260, 120, 16),
                Category::Phone,
                CandidateSource::Ocr,
            ),
        ],
    );
    h.events();
    assert!(covered(&h, Category::Email));
    let r = reveal_click(&h, 250, 205);
    assert_eq!(r, vec![(RevealOutcome::Revealed, Some(Category::Email))]);
    assert!(!covered(&h, Category::Email), "the email shows");
    assert!(covered(&h, Category::Phone), "nothing else does");
    let st = status(&h);
    assert_eq!(st["revealedCount"], 1);
    assert_eq!(st["hiddenCount"], 1);
    assert_eq!(
        h.factory.pipeline().state.lock().picks.last(),
        Some(&PickKind::Click)
    );
}

#[test]
fn a_reveal_ends_when_its_pixels_change() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    // A refresh (nothing changed) and a change elsewhere keep it revealed.
    changed(&h, AnalysisKind::Refresh, vec![EMAIL]);
    changed(&h, AnalysisKind::Changed, vec![Rect::new(600, 500, 50, 50)]);
    assert!(!covered(&h, Category::Email));
    // Re-read unchanged: the new find of the same thing stays revealed.
    read(
        &h,
        6,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
    assert!(!covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 1);
    // The pixels under it change: covered again at once, before any read.
    changed(&h, AnalysisKind::Changed, vec![Rect::new(240, 198, 30, 20)]);
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
    // What's read there next is a new thing: covered.
    read(
        &h,
        7,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
    assert!(covered(&h, Category::Email));
}

/// The reveal list capture got last.
fn watched(h: &Harness) -> Vec<veil_capture::RevealWatch> {
    h.factory
        .pipeline()
        .state
        .lock()
        .reveals
        .last()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn capture_watches_what_is_revealed_before_it_shows() {
    let h = Harness::new();
    live_with_found_email(&h);
    h.factory.pipeline().state.lock().log.clear();
    reveal_click(&h, 250, 205);
    let w = watched(&h);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].rect, EMAIL);
    assert_eq!(w[0].category, Category::Email);
    assert_eq!(w[0].since, 1, "the frame its pixels were read at");
    // The watch goes out before the snapshot that lifts the cover.
    let log = h.factory.pipeline().state.lock().log.clone();
    let watch_at = log.iter().position(|l| *l == "reveals").unwrap();
    assert!(log[watch_at..].contains(&"submit"));
    assert!(!log[..watch_at].contains(&"submit"));
    // Covered again by hand: capture is told it's gone.
    h.call(Call::ControlClearReveals(e())).unwrap();
    assert!(watched(&h).is_empty());
}

#[test]
fn capture_covering_a_reveal_again_ends_it() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    let id = watched(&h)[0].id;
    // New content under it while sensing is busy: capture covers it on its
    // own and says so; the engine follows.
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::RevealsChanged(vec![id + 100]))
        .unwrap();
    h.engine.pump();
    assert_eq!(status(&h)["revealedCount"], 1, "another id: still shown");
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::RevealsChanged(vec![id]))
        .unwrap();
    h.engine.pump();
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
    assert!(watched(&h).is_empty());
}

#[test]
fn a_re_read_never_takes_over_a_reveal_capture_saw_change() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    // Read again unchanged: taken over, keeping the frame first read.
    read(
        &h,
        6,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
    assert!(!covered(&h, Category::Email));
    let w = watched(&h);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].since, 1);
    // Capture saw new content there before this read came back (its event
    // not handled yet): the same-looking find is a new thing.
    *h.factory.pipeline().changed_reveals.lock() = Some(vec![w[0].id]);
    read(
        &h,
        7,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
}

#[test]
fn a_re_read_ends_reveals_when_capture_does_not_answer() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    *h.factory.pipeline().changed_reveals.lock() = None;
    read(
        &h,
        6,
        vec![found(EMAIL, Category::Email, CandidateSource::Ocr)],
    );
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
}

#[test]
fn a_reveal_follows_its_find_and_another_window_is_a_new_thing() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    // The window moves: the find (anchored to it) moves along, still shown.
    move_window(&h, Rect::new(150, 120, 800, 600));
    assert!(!covered(&h, Category::Email));
    // The same text in another window is another detection.
    let mut other = found(EMAIL, Category::Email, CandidateSource::Ocr);
    other.window = Some(APP_WINDOW + 1);
    other.rect = Rect::new(1200, 300, 160, 16);
    h.engine.on_sense_update(SenseUpdate::Ocr {
        frame: 9,
        analyzed: vec![Rect::new(1100, 200, 600, 400)],
        candidates: vec![other],
    });
    h.advance(20);
    h.engine.maybe_evaluate();
    assert!(covered(&h, Category::Email));
}

#[test]
fn app_text_finds_of_the_same_thing_are_revealed_too() {
    let h = Harness::new();
    live_with_found_email(&h);
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::UiaText,
        candidates: vec![found(
            Rect::new(198, 197, 166, 22),
            Category::Email,
            CandidateSource::UiaText,
        )],
    });
    h.advance(20);
    h.engine.maybe_evaluate();
    assert_eq!(
        reveal_click(&h, 250, 205),
        vec![(RevealOutcome::Revealed, Some(Category::Email))]
    );
    assert!(!covered(&h, Category::Email));
}

#[test]
fn an_app_text_box_holding_more_stays_covered() {
    // Two emails OCR found, and the app's text box holding both as one
    // cover: revealing one would lift the box, and with it the other.
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    let second = Rect::new(200, 230, 120, 16);
    read(
        &h,
        1,
        vec![
            found(EMAIL, Category::Email, CandidateSource::Ocr),
            found(second, Category::Email, CandidateSource::Ocr),
        ],
    );
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::UiaText,
        candidates: vec![found(
            Rect::new(196, 196, 170, 54),
            Category::Email,
            CandidateSource::UiaText,
        )],
    });
    h.advance(20);
    h.engine.maybe_evaluate();
    h.events();
    assert_eq!(
        reveal_click(&h, 250, 205),
        vec![(RevealOutcome::Unsupported, Some(Category::Email))]
    );
    assert_eq!(status(&h)["revealedCount"], 0);
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    assert!(
        snap.regions.iter().any(|r| r.rect.contains(&second)),
        "the second email stays covered"
    );
}

#[test]
fn a_wider_re_read_does_not_take_a_reveal_over() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    assert!(!covered(&h, Category::Email));
    // Read again as one find reaching well past it: something else is in
    // it now, so it's a new thing and covered.
    read(
        &h,
        6,
        vec![found(
            Rect::new(200, 200, 320, 16),
            Category::Email,
            CandidateSource::Ocr,
        )],
    );
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
}

#[test]
fn passwords_and_always_hidden_things_are_never_revealed() {
    let h = Harness::new();
    live_with_window(&h, Rect::new(100, 100, 800, 600));
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::Uia,
        candidates: vec![found(
            Rect::new(200, 300, 200, 24),
            Category::Password,
            CandidateSource::Uia,
        )],
    });
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::Window,
        candidates: vec![found(
            Rect::new(500, 400, 300, 200),
            Category::BlockedApp,
            CandidateSource::Window,
        )],
    });
    read(
        &h,
        2,
        vec![
            found(
                Rect::new(210, 304, 100, 16),
                Category::Email,
                CandidateSource::Ocr,
            ),
            found(
                Rect::new(520, 420, 100, 16),
                Category::Email,
                CandidateSource::Ocr,
            ),
            found(
                Rect::new(120, 120, 200, 16),
                Category::PasswordManager,
                CandidateSource::Ocr,
            ),
        ],
    );
    h.events();
    assert_eq!(
        reveal_click(&h, 220, 310),
        vec![(RevealOutcome::NotAllowed, Some(Category::Password))],
        "an email inside a password field"
    );
    assert_eq!(
        reveal_click(&h, 530, 425),
        vec![(RevealOutcome::NotAllowed, Some(Category::BlockedApp))]
    );
    assert_eq!(
        reveal_click(&h, 150, 125),
        vec![(RevealOutcome::NotAllowed, Some(Category::PasswordManager))]
    );
    assert_eq!(status(&h)["revealedCount"], 0);
}

#[test]
fn other_covers_and_empty_spots_are_not_revealed() {
    let h = Harness::new();
    live_with_found_email(&h);
    h.events();
    assert_eq!(
        reveal_click(&h, 700, 600),
        vec![(RevealOutcome::Nothing, None)]
    );
    // Something only found in the app's text has no pixels to follow.
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::UiaText,
        candidates: vec![found(
            Rect::new(400, 500, 100, 16),
            Category::Phone,
            CandidateSource::UiaText,
        )],
    });
    h.advance(20);
    h.engine.maybe_evaluate();
    assert_eq!(
        reveal_click(&h, 420, 505),
        vec![(RevealOutcome::Unsupported, Some(Category::Phone))]
    );
    // Under the Spotlight curtain.
    spotlight(&h, Some(true), Some(PickMode::Box)).unwrap();
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::Pick(PickOutcome::Rect(Rect::new(
            0, 0, 50, 50,
        ))))
        .unwrap();
    h.engine.pump();
    h.events();
    assert_eq!(
        reveal_click(&h, 250, 205),
        vec![(RevealOutcome::Unsupported, Some(Category::Spotlight))]
    );
    // Esc.
    h.call(Call::ControlReveal(e())).unwrap();
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::Pick(PickOutcome::Cancelled))
        .unwrap();
    h.engine.pump();
    assert!(h.events().iter().any(|ev| matches!(ev,
        Event::RevealResult(r) if r.outcome == RevealOutcome::Cancelled)));
}

#[test]
fn a_click_on_the_viewer_preview_reveals_what_it_shows() {
    let h = Harness::new();
    live_with_found_email(&h);
    // The preview shows the 1920x1080 screen at 480x270, at (2000, 50).
    *h.factory.pipeline().preview.lock() =
        Some((Rect::new(2000, 50, 480, 270), Rect::new(0, 0, 1920, 1080)));
    h.events();
    // (250, 205) on screen is (2062, 101) on the preview.
    assert_eq!(
        reveal_click(&h, 2062, 101),
        vec![(RevealOutcome::Revealed, Some(Category::Email))]
    );
    assert!(!covered(&h, Category::Email));
}

#[test]
fn a_click_on_the_preview_over_nothing_it_shows_is_cancelled() {
    let h = Harness::new();
    live_with_found_email(&h);
    // A 480x300 preview of the 16:9 screen: bars 15 px high top and bottom.
    *h.factory.pipeline().preview.lock() =
        Some((Rect::new(2000, 50, 480, 300), Rect::new(0, 0, 1920, 1080)));
    h.events();
    // On the bar: the desktop behind the preview isn't what the user saw.
    assert_eq!(
        reveal_click(&h, 2100, 55),
        vec![(RevealOutcome::Cancelled, None)]
    );
    assert!(covered(&h, Category::Email));
    // A box from the screen onto the preview: cancelled too.
    spotlight(&h, Some(true), Some(PickMode::Box)).unwrap();
    h.events();
    h.factory
        .pipeline()
        .events
        .send(PipelineEvent::Pick(PickOutcome::Rect(Rect::new(
            1800, 100, 400, 100,
        ))))
        .unwrap();
    h.engine.pump();
    assert!(h.events().iter().any(|e| matches!(e,
        Event::SpotlightResult(r) if r.spotlight.is_none())));
    assert!(status(&h)["spotlight"].is_null());
}

#[test]
fn a_pick_capture_cant_place_is_cancelled() {
    let h = Harness::new();
    live_with_found_email(&h);
    *h.factory.pipeline().preview_silent.lock() = true;
    h.events();
    assert_eq!(
        reveal_click(&h, 250, 205),
        vec![(RevealOutcome::Cancelled, None)]
    );
    assert!(covered(&h, Category::Email));
}

#[test]
fn a_pick_answered_after_another_started_keeps_its_purpose() {
    let h = Harness::new();
    live_with_found_email(&h);
    let p = h.factory.pipeline();
    // A hide click, then click to reveal before capture's answer to the
    // hide click is handled.
    h.call(Call::ControlPickHide(PickHide {
        mode: PickMode::Click,
    }))
    .unwrap();
    h.call(Call::ControlReveal(e())).unwrap();
    h.events();
    *h.factory.sense().window_at.lock() = Some(app_window(Rect::new(100, 100, 800, 600)));
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Point { x: 250, y: 205 }))
        .unwrap();
    h.engine.pump();
    let events = h.events();
    assert!(
        events.iter().any(|e| matches!(e, Event::PickResult(_))),
        "the hide click is a hide"
    );
    assert!(
        !events.iter().any(|e| matches!(e, Event::RevealResult(_))),
        "not a reveal at the hide spot"
    );
    assert_eq!(status(&h)["revealedCount"], 0);
    // The reveal pick's own answer is a reveal.
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Cancelled))
        .unwrap();
    h.engine.pump();
    assert!(h.events().iter().any(|e| matches!(e,
        Event::RevealResult(r) if r.outcome == RevealOutcome::Cancelled)));
    // An answer with no pick waiting does nothing.
    p.events
        .send(PipelineEvent::Pick(PickOutcome::Point { x: 250, y: 205 }))
        .unwrap();
    h.engine.pump();
    let events = h.events();
    assert!(!events.iter().any(|e| matches!(
        e,
        Event::PickResult(_) | Event::RevealResult(_) | Event::SpotlightResult(_)
    )));
}

#[test]
fn reveals_are_covered_again_by_hand_and_end_with_the_session() {
    let h = Harness::new();
    live_with_found_email(&h);
    reveal_click(&h, 250, 205);
    h.call(Call::ControlClearReveals(e())).unwrap();
    assert!(covered(&h, Category::Email));
    reveal_click(&h, 250, 205);
    assert_eq!(status(&h)["revealedCount"], 1);
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    live_with_found_email(&h);
    assert_eq!(status(&h)["revealedCount"], 0);
    assert!(covered(&h, Category::Email));
}

#[test]
fn the_reveal_hotkey_starts_a_click() {
    let h = Harness::new();
    live_with_found_email(&h);
    h.engine.on_hotkey(HotkeyAction::Reveal);
    assert_eq!(
        h.factory.pipeline().state.lock().picks.last(),
        Some(&PickKind::Click)
    );
}

// ---- pause picture ---------------------------------------------------------

#[cfg(windows)]
mod pause_picture {
    use super::*;
    use crate::pause_picture::{base64_decode, base64_encode};
    use veil_capture::pause_image::{self, PauseImage};
    use veil_protocol::PauseImageData;

    /// A synthetic gradient as a PNG file.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i % 251) as u8, (i % 7) as u8 * 30, 200, 255])
            .collect();
        let img = PauseImage::from_premultiplied_bgra(w, h, px).unwrap();
        pause_image::encode_png(&img, w, h).unwrap()
    }

    fn set(h: &Harness, bytes: &[u8]) -> Result<Value, ApiError> {
        h.call(Call::PauseSetImage(PauseImageData {
            data: base64_encode(bytes),
        }))
    }

    fn piped_picture(h: &Harness) -> Option<(u32, u32)> {
        h.factory
            .pipeline()
            .state
            .lock()
            .options
            .as_ref()
            .and_then(|o| o.pause_image.as_ref().map(|i| (i.width(), i.height())))
    }

    #[test]
    fn a_picture_is_stored_switched_on_and_handed_to_the_pipeline() {
        let h = Harness::new();
        start(&h);
        assert_eq!(piped_picture(&h), None);
        let r = set(&h, &png(320, 180)).unwrap();
        assert_eq!(
            (r["width"].as_u64(), r["height"].as_u64()),
            (Some(320), Some(180))
        );
        assert!(h.dir.path().join("pause-image.png").exists());
        assert!(h.engine.current_config().stream.pause_image);
        assert!(
            h.events()
                .iter()
                .any(|ev| matches!(ev, Event::Config(c) if c.stream.pause_image))
        );
        assert_eq!(piped_picture(&h), Some((320, 180)));

        // Switched off in settings: kept, but not used.
        let mut cfg = h.engine.current_config();
        cfg.stream.pause_image = false;
        h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
        assert_eq!(piped_picture(&h), None);
        let preview = h.call(Call::PauseGetImage(e())).unwrap();
        assert_eq!(preview["width"], 320);
    }

    #[test]
    fn previews_are_small() {
        let h = Harness::new();
        set(&h, &png(960, 480)).unwrap();
        let preview = h.call(Call::PauseGetImage(e())).unwrap();
        assert_eq!(
            (preview["width"].as_u64(), preview["height"].as_u64()),
            (Some(960), Some(480))
        );
        let thumb = base64_decode(preview["image"].as_str().unwrap()).unwrap();
        let thumb = pause_image::decode(&thumb, thumb.len()).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (480, 240));
    }

    #[test]
    fn bad_pictures_are_refused_and_change_nothing() {
        let h = Harness::new();
        let bad = |data: String| h.call(Call::PauseSetImage(PauseImageData { data }));
        assert_eq!(code(bad("not base64!".into())), ErrorCode::BadRequest);
        assert_eq!(
            code(bad(base64_encode(b"just some text"))),
            ErrorCode::BadRequest
        );
        assert_eq!(
            code(bad(base64_encode(b"\x89PNG\r\n\x1a\nbroken"))),
            ErrorCode::BadRequest
        );
        let huge = "A".repeat(veil_protocol::PAUSE_IMAGE_MAX_BYTES / 3 * 4 + 400);
        let err = bad(huge).expect_err("too large");
        assert_eq!(err.code, ErrorCode::BadRequest);
        assert!(err.message.contains("too large"));
        assert!(!h.dir.path().join("pause-image.png").exists());
        assert!(!h.engine.current_config().stream.pause_image);
        assert!(h.call(Call::PauseGetImage(e())).unwrap()["image"].is_null());
    }

    #[test]
    fn clearing_forgets_the_picture() {
        let h = Harness::new();
        start(&h);
        set(&h, &png(64, 64)).unwrap();
        h.call(Call::PauseClearImage(e())).unwrap();
        assert!(!h.dir.path().join("pause-image.png").exists());
        assert!(!h.engine.current_config().stream.pause_image);
        assert_eq!(piped_picture(&h), None);
        assert!(h.call(Call::PauseGetImage(e())).unwrap()["image"].is_null());
        // Clearing twice is fine.
        h.call(Call::PauseClearImage(e())).unwrap();
    }

    #[test]
    fn the_stored_picture_is_loaded_at_start() {
        let file = png(100, 50);
        let h = Harness::build(crate::engine::RunMode::Normal, |dir| {
            std::fs::write(dir.join("pause-image.png"), &file).unwrap();
            let mut cfg = Config::default();
            cfg.stream.pause_image = true;
            std::fs::write(dir.join("config.json"), serde_json::to_vec(&cfg).unwrap()).unwrap();
        });
        start(&h);
        assert_eq!(piped_picture(&h), Some((100, 50)));
    }

    #[test]
    fn a_broken_stored_picture_is_skipped() {
        let h = Harness::build(crate::engine::RunMode::Normal, |dir| {
            std::fs::write(dir.join("pause-image.png"), b"\x89PNG\r\n\x1a\nbroken").unwrap();
            let mut cfg = Config::default();
            cfg.stream.pause_image = true;
            std::fs::write(dir.join("config.json"), serde_json::to_vec(&cfg).unwrap()).unwrap();
        });
        start(&h);
        assert_eq!(piped_picture(&h), None);
    }
}
