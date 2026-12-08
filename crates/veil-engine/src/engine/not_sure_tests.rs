//! "Not sure" prompts against fakes: asked by kind, Show is a reveal, Keep
//! hidden sticks, and the prompt waits its turn.

use serde_json::Value;
use veil_core::config::{Config, NotSureMode};
use veil_core::frame::{AnalysisFrame, AnalysisKind, CpuImage};
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};
use veil_core::{Category, Rect};
use veil_protocol::{
    Call, ConfigSet, Empty, ErrorCode, NotSureAnswer, NotSureChoice, SessionStart, SessionStop,
    StreamContext, StreamKind, Toggle,
};
use veil_sense::SenseUpdate;

use crate::not_sure::{GAP_MS, SETTLE_MS, TIMEOUT_MS};
use crate::testutil::{APP_WINDOW, Harness, window_info};

const EMAIL: Rect = Rect::new(200, 200, 160, 16);
const PHONE: Rect = Rect::new(200, 260, 120, 16);
const AREA: Rect = Rect::new(100, 100, 800, 600);

fn e() -> Empty {
    Empty {}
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

fn app_window() -> WindowInfo {
    let mut w = window_info(APP_WINDOW, AREA);
    w.foreground = true;
    w
}

fn status(h: &Harness) -> Value {
    h.call(Call::StatusGet(e())).unwrap()
}

fn prompt(h: &Harness) -> Value {
    status(h)["notSure"].clone()
}

/// A find with this confidence (Balanced: sure from 0.6, not sure from 0.45).
fn find(rect: Rect, category: Category, confidence: f32, source: CandidateSource) -> Candidate {
    Candidate {
        rect,
        category,
        confidence,
        source,
        window: Some(APP_WINDOW),
    }
}

fn unsure(rect: Rect, category: Category) -> Candidate {
    find(rect, category, 0.5, CandidateSource::Ocr)
}

fn sure(rect: Rect, category: Category) -> Candidate {
    find(rect, category, 0.95, CandidateSource::Ocr)
}

/// An OCR result for the app window's whole area.
fn read(h: &Harness, frame: u64, candidates: Vec<Candidate>) {
    h.engine.on_sense_update(SenseUpdate::Ocr {
        frame,
        analyzed: vec![AREA],
        candidates,
    });
    h.advance(20);
    h.engine.maybe_evaluate();
}

/// Let time pass, evaluating and ticking like the engine's threads.
fn wait(h: &Harness, ms: u64) {
    h.advance(ms);
    h.engine.pump();
}

/// Live, with the app window and these finds read; then settled.
fn live_with(h: &Harness, candidates: Vec<Candidate>) {
    start(h);
    h.engine
        .on_sense_update(SenseUpdate::Windows(vec![app_window()]));
    h.engine.pump();
    read(h, 1, candidates);
}

fn covered(h: &Harness, category: Category) -> bool {
    h.factory
        .pipeline()
        .last_snapshot()
        .is_some_and(|s| s.regions.iter().any(|r| r.category == category))
}

fn answer(h: &Harness, id: &str, choice: NotSureChoice) -> Result<Value, super::ApiError> {
    h.call(Call::NotSureAnswer(NotSureAnswer {
        id: id.into(),
        choice,
    }))
}

fn outcome(h: &Harness, id: &str, choice: NotSureChoice) -> String {
    answer(h, id, choice).expect("answered")["outcome"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn prompt_id(h: &Harness) -> String {
    prompt(h)["id"].as_str().expect("a prompt").to_string()
}

fn set_config(h: &Harness, f: impl FnOnce(&mut Config)) {
    let mut cfg = h.engine.current_config();
    f(&mut cfg);
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
}

fn changed(h: &Harness, dirty: Vec<Rect>) {
    h.engine.on_analysis(AnalysisFrame {
        frame: 5,
        captured_ms: 0,
        area: Rect::new(0, 0, 1920, 1080),
        dirty,
        paced: Vec::new(),
        image: std::sync::Arc::new(CpuImage::new(1, 1)),
        kind: AnalysisKind::Changed,
    });
}

#[test]
fn covered_first_then_asked_by_kind_only() {
    let h = Harness::new();
    live_with(
        &h,
        vec![unsure(EMAIL, Category::Email), sure(PHONE, Category::Phone)],
    );
    assert!(
        covered(&h, Category::Email),
        "hidden before anyone is asked"
    );
    assert!(prompt(&h).is_null(), "it settles first");
    wait(&h, SETTLE_MS);
    let p = prompt(&h);
    assert_eq!(p["category"], "email");
    assert_eq!(p["more"], 0);
    // Kind, an opaque id and a count: nothing else about the thing.
    let mut keys: Vec<&String> = p.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["category", "id", "more"]);
    // The sure phone is never asked about.
    assert_eq!(outcome(&h, &prompt_id(&h), NotSureChoice::Keep), "kept");
    wait(&h, GAP_MS * 4);
    assert!(prompt(&h).is_null());
    assert!(covered(&h, Category::Email) && covered(&h, Category::Phone));
}

#[test]
fn show_reveals_that_one_find_until_it_changes() {
    let h = Harness::new();
    live_with(
        &h,
        vec![
            unsure(EMAIL, Category::Email),
            unsure(PHONE, Category::Phone),
        ],
    );
    wait(&h, SETTLE_MS);
    assert_eq!(prompt(&h)["category"], "email");
    assert_eq!(prompt(&h)["more"], 1);
    assert_eq!(outcome(&h, &prompt_id(&h), NotSureChoice::Show), "shown");
    assert!(!covered(&h, Category::Email), "the email shows");
    assert!(covered(&h, Category::Phone), "nothing else does");
    assert_eq!(status(&h)["revealedCount"], 1);
    // Read again unchanged: still shown, and not asked about again.
    read(
        &h,
        6,
        vec![
            unsure(EMAIL, Category::Email),
            unsure(PHONE, Category::Phone),
        ],
    );
    assert!(!covered(&h, Category::Email));
    // The next prompt is the phone, after a short gap.
    wait(&h, GAP_MS);
    assert_eq!(prompt(&h)["category"], "phone");
    assert_eq!(outcome(&h, &prompt_id(&h), NotSureChoice::Keep), "kept");
    // The email's pixels change: covered again at once, like a reveal.
    changed(&h, vec![Rect::new(240, 198, 30, 20)]);
    assert!(covered(&h, Category::Email));
    assert_eq!(status(&h)["revealedCount"], 0);
    // What's there now is a new question.
    read(
        &h,
        7,
        vec![
            unsure(EMAIL, Category::Email),
            unsure(PHONE, Category::Phone),
        ],
    );
    wait(&h, SETTLE_MS + GAP_MS);
    assert_eq!(prompt(&h)["category"], "email");
}

#[test]
fn keep_hidden_sticks_while_it_stays_put() {
    let h = Harness::new();
    live_with(&h, vec![unsure(EMAIL, Category::Email)]);
    wait(&h, SETTLE_MS);
    let id = prompt_id(&h);
    assert_eq!(outcome(&h, &id, NotSureChoice::Keep), "kept");
    assert!(covered(&h, Category::Email));
    // A late or repeated answer does nothing; it stays covered.
    assert_eq!(outcome(&h, &id, NotSureChoice::Show), "gone");
    assert!(covered(&h, Category::Email));
    // Re-read (new find, same spot) and the window moving: not asked again.
    read(&h, 8, vec![unsure(EMAIL, Category::Email)]);
    let mut moved = app_window();
    moved.rect = Rect::new(150, 120, 800, 600);
    h.engine.on_sense_update(SenseUpdate::Windows(vec![moved]));
    for _ in 0..5 {
        wait(&h, TIMEOUT_MS);
        assert!(prompt(&h).is_null());
    }
    assert!(covered(&h, Category::Email));
}

#[test]
fn never_asked_about_what_reveal_refuses_or_what_is_sure_elsewhere() {
    let h = Harness::new();
    live_with(
        &h,
        vec![
            unsure(EMAIL, Category::Email),
            unsure(Rect::new(200, 400, 100, 16), Category::Password),
        ],
    );
    // App text is sure it's an email: not a question.
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::UiaText,
        candidates: vec![find(
            Rect::new(198, 197, 166, 22),
            Category::Email,
            0.9,
            CandidateSource::UiaText,
        )],
    });
    wait(&h, SETTLE_MS * 3);
    assert!(prompt(&h).is_null());
    assert!(covered(&h, Category::Email) && covered(&h, Category::Password));
    // Under a whole-window cover: nothing a Show could lift.
    let h = Harness::new();
    live_with(&h, vec![unsure(EMAIL, Category::Email)]);
    h.engine.on_sense_update(SenseUpdate::Live {
        source: CandidateSource::Window,
        candidates: vec![find(
            AREA,
            Category::ChatMessages,
            1.0,
            CandidateSource::Window,
        )],
    });
    wait(&h, SETTLE_MS * 3);
    assert!(prompt(&h).is_null());
}

#[test]
fn prompts_wait_while_paused_and_follow_the_setting() {
    let h = Harness::new();
    live_with(&h, vec![unsure(EMAIL, Category::Email)]);
    h.call(Call::ControlPause(Toggle { on: Some(true) }))
        .unwrap();
    wait(&h, SETTLE_MS * 2);
    assert!(prompt(&h).is_null(), "not while paused");
    h.call(Call::ControlPause(Toggle { on: Some(false) }))
        .unwrap();
    wait(&h, 50);
    assert_eq!(prompt(&h)["category"], "email");
    // Covered quietly: the prompt goes away and never comes back.
    set_config(&h, |c| c.not_sure = NotSureMode::Hide);
    wait(&h, SETTLE_MS * 3);
    assert!(prompt(&h).is_null());
    assert!(covered(&h, Category::Email));
    set_config(&h, |c| c.not_sure = NotSureMode::Ask);
    read(&h, 9, vec![unsure(EMAIL, Category::Email)]);
    wait(&h, SETTLE_MS);
    assert_eq!(prompt(&h)["category"], "email");
    // Sure finds under a stricter level: nothing is "not sure" any more.
    set_config(&h, |c| {
        c.strictness = veil_core::config::Strictness::Paranoid
    });
    wait(&h, 50);
    assert!(prompt(&h).is_null());
}

#[test]
fn an_unanswered_prompt_closes_and_the_find_stays_covered() {
    let h = Harness::new();
    live_with(
        &h,
        vec![
            unsure(EMAIL, Category::Email),
            unsure(PHONE, Category::Phone),
        ],
    );
    wait(&h, SETTLE_MS);
    let first = prompt_id(&h);
    wait(&h, TIMEOUT_MS);
    assert!(prompt(&h).is_null(), "closed");
    assert_eq!(outcome(&h, &first, NotSureChoice::Show), "gone");
    assert!(covered(&h, Category::Email));
    // The next one waits a quiet while, not a short gap.
    wait(&h, GAP_MS * 2);
    assert!(prompt(&h).is_null());
}

#[test]
fn covered_again_by_hand_is_not_asked_again_and_it_ends_with_the_session() {
    let h = Harness::new();
    live_with(&h, vec![unsure(EMAIL, Category::Email)]);
    wait(&h, SETTLE_MS);
    assert_eq!(outcome(&h, &prompt_id(&h), NotSureChoice::Show), "shown");
    h.call(Call::ControlClearReveals(e())).unwrap();
    assert!(covered(&h, Category::Email));
    wait(&h, SETTLE_MS * 3);
    assert!(prompt(&h).is_null());
    // A new session asks again; outside one there's nothing to answer.
    h.call(Call::SessionStop(SessionStop::default())).unwrap();
    assert!(prompt(&h).is_null());
    assert_eq!(
        answer(&h, "x", NotSureChoice::Keep)
            .expect_err("no session")
            .code,
        ErrorCode::NoSession
    );
    live_with(&h, vec![unsure(EMAIL, Category::Email)]);
    wait(&h, SETTLE_MS);
    assert_eq!(prompt(&h)["category"], "email");
}
