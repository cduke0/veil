//! The safe-start check against fakes: the idle look and its time budget,
//! answers while practising, opaque ids per check, and "Hide it" acting
//! only on windows the latest check offered.

use std::time::{Duration, Instant};

use serde_json::Value;
use veil_core::Rect;
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};
use veil_protocol::{
    Call, ErrorCode, PracticeSet, SafeStartCheck, SafeStartHide, SafeStartReport, SessionStart,
    StreamContext, StreamKind,
};
use veil_sense::SenseUpdate;

use super::ApiResult;
use crate::testutil::{APP_WINDOW, Harness, window_info};

const PASSWORDS: u64 = 700;
const NOTES: u64 = 701;
const TERMINAL: u64 = 702;

fn harness() -> Harness {
    Harness::with_options(|o| {
        o.safe_start_budget_ms = 3_000;
        o.safe_start_settle_ms = 0;
    })
}

fn app(id: u64, exe: &str, rect: Rect, z: u32) -> WindowInfo {
    let mut w = window_info(id, rect);
    w.app.exe = exe.into();
    w.z = z;
    w
}

/// A password manager, an ordinary editor and a terminal, side by side
/// on the first monitor. Titles are made up and must never come out.
fn desktop() -> Vec<WindowInfo> {
    let mut passwords = app(PASSWORDS, "bitwarden.exe", Rect::new(0, 0, 600, 600), 0);
    passwords.app.title = "Vault SYNTHETIC-TITLE-QX".into();
    vec![
        passwords,
        app(NOTES, "notepad.exe", Rect::new(600, 0, 600, 600), 1),
        app(
            TERMINAL,
            "windowsterminal.exe",
            Rect::new(1200, 0, 700, 600),
            2,
        ),
    ]
}

fn key_in_terminal() -> Candidate {
    Candidate {
        rect: Rect::new(1250, 100, 400, 20),
        category: veil_core::Category::ApiKey,
        confidence: 0.99,
        source: CandidateSource::UiaText,
        window: Some(TERMINAL),
    }
}

fn give_pids(h: &Harness) {
    let mut pids = h.platform.pids.lock();
    for id in [PASSWORDS, NOTES, TERMINAL, APP_WINDOW] {
        pids.insert(id, 5_000 + id as u32);
    }
}

fn screen() -> SafeStartCheck {
    SafeStartCheck {
        source_id: Some("screen:0:0".into()),
        display_bounds: None,
    }
}

fn sense_scope(h: &Harness) -> Option<(Option<Rect>, Option<u64>)> {
    h.factory.sense().state.lock().scope
}

/// Run a check on another thread, like a pipe connection would. `feed`
/// plays sensing once the check has given it something to look at; the
/// engine is pumped (as its orchestrator thread would) until it answers.
fn check_with(h: &Harness, params: SafeStartCheck, feed: impl FnOnce(&Harness)) -> ApiResult {
    let engine = h.engine.clone();
    let ctx = h.ctx.clone();
    let t = std::thread::spawn(move || engine.handle(&ctx, Call::SafeStartCheck(params)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(sense_scope(h), Some((Some(_), _))) && !t.is_finished() {
        assert!(Instant::now() < deadline, "the check never looked");
        std::thread::sleep(Duration::from_millis(2));
    }
    feed(h);
    while !t.is_finished() {
        h.engine.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    h.engine.pump();
    t.join().expect("check thread")
}

fn send(h: &Harness, update: SenseUpdate) {
    h.factory.sense().updates.send(update).expect("send");
}

fn as_report(v: Value) -> SafeStartReport {
    serde_json::from_value(v).expect("a safe-start report")
}

fn hide(h: &Harness, check_id: &str, ids: Option<Vec<String>>) -> ApiResult {
    h.call(Call::SafeStartHide(SafeStartHide {
        check_id: check_id.into(),
        ids,
    }))
}

#[test]
fn an_idle_check_looks_reports_kinds_and_puts_sensing_back() {
    let h = harness();
    give_pids(&h);
    let started = Instant::now();
    let v = check_with(&h, screen(), |h| {
        send(h, SenseUpdate::Windows(desktop()));
        send(
            h,
            SenseUpdate::Live {
                source: CandidateSource::UiaText,
                candidates: vec![key_in_terminal()],
            },
        );
    })
    .expect("check");
    assert!(started.elapsed() < Duration::from_secs(3), "answered early");
    // Kinds, counts and opaque ids only: no title, exe or handle.
    let wire = v.to_string();
    for leak in [
        "SYNTHETIC-TITLE-QX",
        "bitwarden",
        "terminal",
        "\"700\"",
        ":700",
    ] {
        assert!(!wire.contains(leak), "{leak} leaked: {wire}");
    }
    let r = as_report(v);
    assert!(!r.clean);
    assert!(r.complete);
    assert_eq!(r.windows.len(), 1);
    assert_eq!(r.windows[0].category, veil_core::Category::PasswordManager);
    assert_eq!(r.windows[0].count, 1);
    assert_eq!(r.windows[0].ids.len(), 1);
    assert_eq!(r.text.len(), 1);
    assert_eq!(r.text[0].category, veil_core::Category::ApiKey);
    // The look was the first monitor; sensing is idle again and what it
    // saw is forgotten (the next session starts from cold).
    let sense = h.factory.sense();
    assert_eq!(
        sense.state.lock().scope,
        Some((None, None)),
        "sensing went back to idle"
    );
    let inner = h.engine.inner.lock();
    assert!(!inner.scene.primed());
    assert!(inner.scene.candidates().is_empty());
    assert!(!inner.safe_start_look);
}

#[test]
fn a_check_never_waits_longer_than_its_budget() {
    let h = Harness::with_options(|o| {
        o.safe_start_budget_ms = 150;
        o.safe_start_settle_ms = 0;
    });
    let started = Instant::now();
    // Sensing never answers.
    let r = as_report(check_with(&h, screen(), |_| {}).expect("check"));
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(150));
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(!r.complete, "nothing came back in time");
    assert!(r.clean);
    assert_eq!(h.factory.sense().state.lock().scope, Some((None, None)));
}

#[test]
fn it_waits_for_page_addresses_but_not_past_the_budget() {
    let h = Harness::with_options(|o| {
        o.safe_start_budget_ms = 300;
        o.safe_start_settle_ms = 0;
    });
    let mut chrome = app(NOTES, "chrome.exe", Rect::new(0, 0, 800, 600), 0);
    let started = Instant::now();
    let r = as_report(
        check_with(&h, screen(), |h| {
            send(h, SenseUpdate::Windows(vec![chrome.clone()]))
        })
        .expect("check"),
    );
    // No address ever came: it waited the whole budget, then answered.
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(r.complete && r.clean);

    // A banking page whose address arrives: reported.
    chrome.url = Some("https://www.chase.com/accounts".into());
    let r = as_report(
        check_with(&h, screen(), |h| {
            send(h, SenseUpdate::Windows(vec![chrome.clone()]))
        })
        .expect("check"),
    );
    assert_eq!(r.windows[0].category, veil_core::Category::BankingSite);
}

#[test]
fn every_check_hands_out_new_ids_and_hide_takes_only_those() {
    let h = harness();
    give_pids(&h);
    let first = as_report(
        check_with(&h, screen(), |h| send(h, SenseUpdate::Windows(desktop()))).expect("check"),
    );
    let second = as_report(
        check_with(&h, screen(), |h| send(h, SenseUpdate::Windows(desktop()))).expect("check"),
    );
    assert_ne!(first.check_id, second.check_id);
    assert_ne!(first.windows[0].ids, second.windows[0].ids);

    // The older check's ids are gone with it.
    let r = hide(&h, &first.check_id, None);
    assert_eq!(r.expect_err("old check").code, ErrorCode::BadRequest);
    let r = hide(&h, &second.check_id, Some(first.windows[0].ids.clone()));
    assert_eq!(
        r.expect_err("ids of another check").code,
        ErrorCode::BadRequest
    );
    // A made-up id: refused, and nothing else is minimized with it.
    let mut ids = second.windows[0].ids.clone();
    ids.push(format!("{NOTES}"));
    let r = hide(&h, &second.check_id, Some(ids));
    assert_eq!(r.expect_err("made-up id").code, ErrorCode::BadRequest);
    assert!(h.platform.minimized.lock().is_empty());

    // Its own ids: the password manager, and only it, once.
    let v = hide(&h, &second.check_id, None).expect("hide");
    assert_eq!(v["hidden"], 1);
    assert_eq!(*h.platform.minimized.lock(), vec![PASSWORDS]);
    let v = hide(&h, &second.check_id, None).expect("hide again");
    assert_eq!(v["hidden"], 0);
    assert_eq!(*h.platform.minimized.lock(), vec![PASSWORDS]);
}

#[test]
fn a_window_closed_since_the_check_is_never_minimized() {
    let h = harness();
    give_pids(&h);
    let r = as_report(
        check_with(&h, screen(), |h| send(h, SenseUpdate::Windows(desktop()))).expect("check"),
    );
    // The handle now belongs to another process.
    h.platform.pids.lock().insert(PASSWORDS, 9_999);
    let v = hide(&h, &r.check_id, None).expect("hide");
    assert_eq!(v["hidden"], 0);
    assert!(h.platform.minimized.lock().is_empty());
}

#[test]
fn windows_without_a_known_owner_or_veils_own_get_no_id() {
    let h = harness();
    // No owner known for the password manager.
    let r = as_report(
        check_with(&h, screen(), |h| send(h, SenseUpdate::Windows(desktop()))).expect("check"),
    );
    assert_eq!(r.windows[0].count, 1);
    assert!(r.windows[0].ids.is_empty());
    // Owned by the engine's own process.
    h.platform.pids.lock().insert(PASSWORDS, std::process::id());
    let r = as_report(
        check_with(&h, screen(), |h| send(h, SenseUpdate::Windows(desktop()))).expect("check"),
    );
    assert!(r.windows[0].ids.is_empty());
    assert_eq!(hide(&h, &r.check_id, None).expect("hide")["hidden"], 0);
    assert!(h.platform.minimized.lock().is_empty());
}

#[test]
fn hide_without_a_check_is_refused() {
    let h = harness();
    let r = hide(&h, "no-such-check", None);
    assert_eq!(r.expect_err("no check").code, ErrorCode::BadRequest);
}

#[test]
fn while_practising_it_answers_at_once_from_what_sensing_reported() {
    let h = harness();
    give_pids(&h);
    h.call(Call::PracticeSet(PracticeSet {
        enabled: true,
        source_id: Some("screen:0:0".into()),
    }))
    .expect("practice");
    send(&h, SenseUpdate::Windows(desktop()));
    h.engine.pump();
    let scope = sense_scope(&h);
    let started = Instant::now();
    // Same thread: it must not wait for anything.
    let r = as_report(h.call(Call::SafeStartCheck(screen())).expect("check"));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(r.complete);
    assert_eq!(r.windows[0].category, veil_core::Category::PasswordManager);
    // Practice keeps its scope and its scene.
    assert_eq!(sense_scope(&h), scope);
    assert!(h.engine.inner.lock().scene.primed());
}

#[test]
fn a_session_started_during_the_look_keeps_sensing() {
    let h = harness();
    let v = check_with(&h, screen(), |h| {
        h.call(Call::SessionStart(SessionStart {
            real_source_id: "screen:1:0".into(),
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
    })
    .expect("check");
    assert!(as_report(v).clean);
    // The session's scope (the second monitor), not idle.
    assert_eq!(
        sense_scope(&h),
        Some((Some(Rect::new(1920, 0, 2560, 1440)), None))
    );
    assert!(!h.engine.inner.lock().safe_start_look);
}

#[test]
fn sharing_one_window_checks_that_window_and_never_offers_it() {
    let h = harness();
    give_pids(&h);
    h.platform
        .rects
        .lock()
        .insert(PASSWORDS, Rect::new(0, 0, 600, 600));
    let r = as_report(
        check_with(
            &h,
            SafeStartCheck {
                source_id: Some(format!("window:{PASSWORDS}:0")),
                display_bounds: None,
            },
            |h| send(h, SenseUpdate::Windows(desktop())),
        )
        .expect("check"),
    );
    assert_eq!(
        sense_scope(&h),
        Some((None, None)),
        "idle again after the look"
    );
    assert_eq!(r.windows.len(), 1);
    assert_eq!(r.windows[0].count, 1);
    assert!(r.windows[0].ids.is_empty(), "the shared window stays up");
    assert!(r.text.is_empty());
}

#[test]
fn an_unknown_source_checks_every_screen() {
    let h = harness();
    give_pids(&h);
    let r = as_report(
        check_with(
            &h,
            SafeStartCheck {
                source_id: Some("prepicked:screen".into()),
                display_bounds: None,
            },
            |h| send(h, SenseUpdate::Windows(desktop())),
        )
        .expect("check"),
    );
    assert_eq!(r.windows[0].count, 1);
}

#[test]
fn without_sensing_the_check_says_not_ready() {
    let h = harness();
    *h.factory.fail_sense.lock() = Some("no UI Automation here".into());
    h.factory
        .sense()
        .crashed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let r = h.call(Call::SafeStartCheck(screen()));
    assert_eq!(r.expect_err("no sensing").code, ErrorCode::NotReady);
}
