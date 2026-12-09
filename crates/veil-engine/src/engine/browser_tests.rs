//! The browser extension against fakes: who may call what, covers from a
//! page report, the vouch, pacing, the address override, going stale.

use crossbeam_channel::unbounded;
use veil_core::config::Strictness;
use veil_core::games::{BROWSER_CHECK_MS, Pace};
use veil_core::scene::CandidateSource;
use veil_core::{Category, Rect};
use veil_protocol::browser_limits::STALE_MS;
use veil_protocol::{
    BrowserAttach, BrowserGone, BrowserKind, BrowserPage, BrowserPageHit, BrowserPassword,
    BrowserWindow, Call, ClientKind, ConfigSet, CssRect, CssSize, Empty, ErrorCode, Event,
};
use veil_sense::SenseUpdate;

use super::ClientCtx;
use crate::clock::Clock;
use crate::events::Outbound;
use crate::platform::BrowserPageArea;
use crate::testutil::{Harness, TOKEN, hello, window_info};

const PID: u32 = 7_000;
const WINDOW: u64 = 500;
const WIDGET: u64 = 501;
/// The browser window on the second monitor, its page below the toolbar.
const WIN_RECT: Rect = Rect::new(2000, 100, 1200, 900);
const PAGE: Rect = Rect::new(2000, 180, 1200, 820);

fn browser_ctx(h: &Harness) -> (ClientCtx, crossbeam_channel::Receiver<Outbound>) {
    let mut ctx = h.engine.connect(Some(PID));
    h.engine
        .authenticate(&mut ctx, &hello(ClientKind::Browser, TOKEN))
        .unwrap();
    let (tx, rx) = unbounded();
    h.engine.subscribe(ctx.conn, tx);
    (ctx, rx)
}

fn events(rx: &crossbeam_channel::Receiver<Outbound>) -> Vec<String> {
    rx.try_iter()
        .filter_map(|o| match o {
            Outbound::Line(l) => Some(l.to_string()),
            Outbound::Close => None,
        })
        .collect()
}

fn css(x: f64, y: f64, w: f64, h: f64) -> CssRect {
    CssRect { x, y, w, h }
}

/// A report measured 20 ms ago.
fn report(h: &Harness, seq: u64) -> BrowserPage {
    BrowserPage {
        seq,
        measured_at: (h.clock.unix_ms() - 20) as f64,
        window: BrowserWindow {
            id: 3,
            left: 2000.0,
            top: 100.0,
            width: 1200.0,
            height: 900.0,
            focused: true,
            state: "normal".into(),
            incognito: true,
        },
        tab: 55,
        url: Some("https://mail.example.com/inbox".into()),
        ready: true,
        complete: true,
        dpr: 1.25,
        // 1200 x 820 physical at 125%.
        viewport: CssSize { w: 960.0, h: 656.0 },
        hits: vec![BrowserPageHit {
            rect: css(100.0, 40.0, 160.0, 16.0),
            category: Category::Email,
            confidence: 0.9,
        }],
        passwords: vec![BrowserPassword {
            rect: css(100.0, 200.0, 200.0, 24.0),
            revealed: false,
        }],
        media: vec![css(400.0, 300.0, 320.0, 180.0)],
    }
}

/// A protected session on the second monitor with one browser window.
fn setup(h: &Harness) -> (ClientCtx, crossbeam_channel::Receiver<Outbound>) {
    h.call(Call::SessionStart(super::tests::start_params(
        "screen:1:0",
        None,
        veil_protocol::StreamKind::Standalone,
    )))
    .unwrap();
    h.platform.browser_pages.lock().insert(
        PID,
        vec![BrowserPageArea {
            window: WINDOW,
            widget: WIDGET,
            rect: PAGE,
            window_rect: WIN_RECT,
        }],
    );
    h.platform.rects.lock().insert(WINDOW, WIN_RECT);
    let mut w = window_info(WINDOW, WIN_RECT);
    w.pid = PID;
    w.foreground = true;
    w.app.exe = "chrome.exe".into();
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![w]))
        .unwrap();
    h.engine.pump();
    let (ctx, rx) = browser_ctx(h);
    let attached = h
        .call_as(
            &ctx,
            Call::BrowserAttach(BrowserAttach {
                browser: BrowserKind::Chrome,
                browser_pid: PID,
                extension_version: "0.1.0".into(),
            }),
        )
        .unwrap();
    assert_eq!(attached["active"], true);
    (ctx, rx)
}

fn browser_regions(h: &Harness) -> Vec<(Category, Rect)> {
    let snap = h.factory.pipeline().last_snapshot().unwrap();
    let mut out: Vec<(Category, Rect)> = snap
        .regions
        .iter()
        .filter(|r| r.source == CandidateSource::Browser)
        .map(|r| (r.category, r.rect))
        .collect();
    out.sort_by_key(|(c, r)| (*c as u32, r.y, r.x));
    out
}

#[test]
fn a_browser_connection_can_only_report_and_only_it_can() {
    let h = Harness::new();
    let (ctx, rx) = browser_ctx(&h);
    let refused = h.call_as(&ctx, Call::ConfigGet(Empty {})).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Unauthorized);
    let mut app = h.engine.connect(Some(1));
    h.engine
        .authenticate(&mut app, &hello(ClientKind::App, TOKEN))
        .unwrap();
    let refused = h
        .call_as(&app, Call::BrowserGone(BrowserGone { window: 1 }))
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Unauthorized);
    // Events: only browserActive, and only to browser connections.
    h.engine.tick();
    let got = events(&rx);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("\"browserActive\""));
    assert!(
        !h.events()
            .iter()
            .any(|e| matches!(e, Event::BrowserActive(_)))
    );
    h.engine.notice(veil_protocol::NoticeLevel::Info, "x", "y");
    assert!(events(&rx).is_empty());
}

#[test]
fn a_page_report_covers_vouches_and_paces_its_page() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    let mut cfg = h.engine.current_config();
    cfg.hide_private_windows = true;
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
    h.advance(10);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    h.engine.pump();

    // Covers: page origin + css x 1.25, rounded outwards.
    let regions = browser_regions(&h);
    assert!(
        regions.contains(&(Category::Email, Rect::from_ltrb(2125, 230, 2325, 250))),
        "{regions:?}"
    );
    assert!(regions.contains(&(Category::Password, Rect::from_ltrb(2125, 430, 2375, 460))));
    // The address and private mode come from the report.
    {
        let inner = h.engine.inner.lock();
        let w = inner.scene.window(WINDOW).unwrap();
        assert_eq!(w.url.as_deref(), Some("https://mail.example.com/inbox"));
        assert_eq!(w.private_browsing, veil_core::scene::PrivateBrowsing::Yes);
        assert_eq!(inner.browser_state.extension_windows(), &[WINDOW]);
    }
    assert_eq!(h.factory.sense().state.lock().extension, vec![WINDOW]);

    // The page's text is vouched for, as of a little before the report,
    // but never its pictures or the status strip.
    let p = h.factory.pipeline();
    let (at, rects) = p.state.lock().vouched.last().cloned().expect("vouch");
    assert!(at < h.clock_now());
    let media = Rect::from_ltrb(2500, 555, 2900, 780);
    assert!(rects.iter().all(|r| !r.intersects(&media)), "{rects:?}");
    assert!(rects.iter().all(|r| r.bottom() <= PAGE.bottom() - 32));
    assert!(
        rects
            .iter()
            .any(|r| r.contains(&Rect::new(2100, 300, 100, 100)))
    );
    // And paced while the extension speaks for it.
    let paced = p.state.lock().paced.last().cloned().unwrap();
    assert!(
        paced
            .iter()
            .any(|a| a.pace == Pace::Extension(BROWSER_CHECK_MS))
    );
}

#[test]
fn a_private_link_covers_the_toolbar() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    let mut r = report(&h, 1);
    r.url = Some("https://example.com/reset?token=abcdefghijklmnop0123456789".into());
    h.call_as(&ctx, Call::BrowserPage(r)).unwrap();
    h.engine.pump();
    let regions = browser_regions(&h);
    assert!(
        regions.contains(&(Category::PrivateLink, Rect::from_ltrb(2000, 100, 3200, 180))),
        "{regions:?}"
    );
}

#[test]
fn paranoid_only_takes_the_covers() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    let mut cfg = h.engine.current_config();
    cfg.strictness = Strictness::Paranoid;
    h.call(Call::ConfigSet(ConfigSet { config: cfg })).unwrap();
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    h.engine.pump();
    assert!(!browser_regions(&h).is_empty());
    let p = h.factory.pipeline();
    assert!(p.state.lock().vouched.is_empty());
    assert!(h.factory.sense().state.lock().extension.is_empty());
}

#[test]
fn reports_that_stop_go_stale_then_go() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    h.engine.pump();
    assert_eq!(h.factory.sense().state.lock().extension, vec![WINDOW]);
    // An older report is dropped.
    let mut old = report(&h, 0);
    old.hits.clear();
    h.call_as(&ctx, Call::BrowserPage(old)).unwrap();
    h.engine.pump();
    assert_eq!(browser_regions(&h).len(), 2);

    // Stale: read from the outside again, covers kept.
    h.advance(STALE_MS + 300);
    h.engine.tick();
    h.engine.pump();
    assert!(h.factory.sense().state.lock().extension.is_empty());
    assert_eq!(browser_regions(&h).len(), 2);
    // Long gone: the covers go too.
    h.advance(STALE_MS);
    h.engine.tick();
    h.engine.pump();
    assert!(browser_regions(&h).is_empty());
}

#[test]
fn a_report_that_fits_no_window_covers_nothing_and_closing_clears() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    let mut r = report(&h, 1);
    r.viewport = CssSize { w: 500.0, h: 300.0 };
    h.call_as(&ctx, Call::BrowserPage(r)).unwrap();
    h.engine.pump();
    assert!(browser_regions(&h).is_empty());
    h.call_as(&ctx, Call::BrowserPage(report(&h, 2))).unwrap();
    h.engine.pump();
    assert!(!browser_regions(&h).is_empty());
    h.call_as(&ctx, Call::BrowserGone(BrowserGone { window: 3 }))
        .unwrap();
    h.engine.pump();
    assert!(browser_regions(&h).is_empty());
    // The connection going away clears everything it said.
    h.call_as(&ctx, Call::BrowserPage(report(&h, 3))).unwrap();
    h.engine.pump();
    assert!(!browser_regions(&h).is_empty());
    let linked = |h: &Harness| {
        let report = h.call(Call::HealthCheck(veil_protocol::Empty {})).unwrap();
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "browser.chrome" && c["ok"] == true)
    };
    assert!(linked(&h));
    h.engine.disconnect(ctx.conn);
    h.engine.pump();
    assert!(browser_regions(&h).is_empty());
    assert!(h.factory.sense().state.lock().extension.is_empty());
    assert!(!linked(&h));
}

fn vouches(h: &Harness) -> Vec<(u64, Vec<Rect>)> {
    h.factory.pipeline().state.lock().vouched.clone()
}

fn paced_by_extension(h: &Harness) -> bool {
    h.factory
        .pipeline()
        .state
        .lock()
        .paced
        .last()
        .is_some_and(|a| a.iter().any(|a| matches!(a.pace, Pace::Extension(_))))
}

#[test]
fn only_a_fresh_report_with_no_window_change_just_before_vouches() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    // Measured long ago (a report sent again): covers and pacing, no vouch.
    let mut old = report(&h, 1);
    old.measured_at -= 2_000.0;
    h.call_as(&ctx, Call::BrowserPage(old)).unwrap();
    h.engine.pump();
    assert!(!browser_regions(&h).is_empty());
    assert!(paced_by_extension(&h));
    assert!(vouches(&h).is_empty());
    // From the future (the clocks disagree), or with no time at all.
    let mut future = report(&h, 2);
    future.measured_at += 1_000.0;
    h.call_as(&ctx, Call::BrowserPage(future)).unwrap();
    let mut untimed = report(&h, 3);
    untimed.measured_at = 0.0;
    h.call_as(&ctx, Call::BrowserPage(untimed)).unwrap();
    assert!(vouches(&h).is_empty());

    // A window moved a moment before the frames it would speak for.
    let sense = h.factory.sense();
    sense.state.lock().last_window_change_ms = h.clock_now() - 30;
    h.call_as(&ctx, Call::BrowserPage(report(&h, 4))).unwrap();
    assert!(vouches(&h).is_empty());
    // Not known (the hooks aren't in place).
    sense.state.lock().last_window_change_ms = u64::MAX;
    h.call_as(&ctx, Call::BrowserPage(report(&h, 5))).unwrap();
    assert!(vouches(&h).is_empty());
    // Long enough before: vouched, for frames from before the measure.
    sense.state.lock().last_window_change_ms = h.clock_now() - 1_000;
    h.call_as(&ctx, Call::BrowserPage(report(&h, 6))).unwrap();
    let v = vouches(&h);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].0, h.clock_now() - 20 - super::browser::VOUCH_MARGIN_MS);
}

#[test]
fn what_is_above_the_browser_now_decides_the_vouch() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    let spot = Rect::new(2100, 300, 300, 200);
    // The browser's own popup over the page (an autofill list, not listed
    // by sensing yet): no vouch.
    h.platform.above.lock().insert(WINDOW, vec![(spot, PID)]);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    assert!(vouches(&h).is_empty());
    // Another app's window over part of it: vouched around it.
    h.platform.above.lock().insert(WINDOW, vec![(spot, 999)]);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 2))).unwrap();
    let v = vouches(&h);
    assert_eq!(v.len(), 1);
    assert!(!v[0].1.is_empty());
    assert!(v[0].1.iter().all(|r| !r.intersects(&spot)), "{:?}", v[0].1);
    // Can't tell what's above: nothing.
    h.platform.above_unknown.lock().push(WINDOW);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 3))).unwrap();
    assert_eq!(vouches(&h).len(), 1);
}

#[test]
fn a_listed_popup_of_the_browser_over_the_page_stops_pacing() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    h.engine.pump();
    assert!(paced_by_extension(&h));
    let mut browser = window_info(WINDOW, WIN_RECT);
    browser.pid = PID;
    browser.z = 1;
    let mut popup = window_info(600, Rect::new(2100, 300, 300, 200));
    popup.pid = PID;
    popup.kind = veil_core::scene::WindowKind::Popup;
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![popup, browser.clone()]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    assert!(!paced_by_extension(&h));
    // Gone again: paced again.
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![browser]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    assert!(paced_by_extension(&h));
}

#[test]
fn covers_follow_the_browser_window() {
    let h = Harness::new();
    let (ctx, _rx) = setup(&h);
    h.call_as(&ctx, Call::BrowserPage(report(&h, 1))).unwrap();
    h.engine.pump();
    assert!(
        browser_regions(&h).contains(&(Category::Email, Rect::from_ltrb(2125, 230, 2325, 250)))
    );
    // The window moves 100 px left; sensing says windows changed.
    h.platform.browser_pages.lock().insert(
        PID,
        vec![BrowserPageArea {
            window: WINDOW,
            widget: WIDGET,
            rect: Rect::new(1900, 180, 1200, 820),
            window_rect: Rect::new(1900, 100, 1200, 900),
        }],
    );
    let mut w = window_info(WINDOW, Rect::new(1900, 100, 1200, 900));
    w.pid = PID;
    h.factory
        .sense()
        .updates
        .send(SenseUpdate::Windows(vec![w]))
        .unwrap();
    h.advance(20);
    h.engine.pump();
    let regions = browser_regions(&h);
    assert!(
        regions.contains(&(Category::Email, Rect::from_ltrb(2025, 230, 2225, 250))),
        "{regions:?}"
    );
}
