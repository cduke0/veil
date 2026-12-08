//! Spotlight curtain tests with synthetic windows.

use super::*;
use crate::scene::AppIdentity;

const SCOPE: Rect = Rect::new(0, 0, 1920, 1080);

fn win(id: WindowId, rect: Rect, z: u32) -> WindowInfo {
    WindowInfo {
        id,
        pid: id as u32,
        rect,
        z,
        app: AppIdentity {
            exe: "app.exe".into(),
            title: String::new(),
            class: String::new(),
        },
        kind: WindowKind::Normal,
        url: None,
        private_browsing: Default::default(),
        foreground: false,
        verified: true,
        first_seen_ms: 0,
    }
}

fn curtain(windows: &[WindowInfo], shared: Option<WindowId>, spot: Spotlight) -> Vec<Region> {
    curtain_with(windows, shared, spot, &[])
}

fn curtain_with(
    windows: &[WindowInfo],
    shared: Option<WindowId>,
    spot: Spotlight,
    see_through: &[SeeThroughWindow],
) -> Vec<Region> {
    let scope = match shared.and_then(|id| windows.iter().find(|w| w.id == id)) {
        Some(w) => w.rect,
        None => SCOPE,
    };
    let input = PolicyInput {
        frame: 1,
        scope,
        shared_window: shared,
        windows,
        candidates: &[],
        manual: &[],
    };
    spotlight_curtain(&Config::default(), &input, &spot, see_through)
}

fn window(id: WindowId) -> Spotlight {
    Spotlight {
        target: SpotlightTarget::Window(id),
        settling_from: None,
    }
}

fn area(regions: &[Region]) -> i64 {
    regions.iter().map(|r| r.rect.area()).sum()
}

/// Does any curtain piece touch this point?
fn curtained(regions: &[Region], x: i32, y: i32) -> bool {
    regions.iter().any(|r| r.rect.contains_point(x, y))
}

#[test]
fn curtain_is_everything_but_the_window() {
    let w = win(1, Rect::new(100, 100, 800, 600), 0);
    let c = curtain(&[w], None, window(1));
    assert!(c.iter().all(|r| r.category == Category::Spotlight));
    assert!(c.iter().all(|r| r.source == CandidateSource::Window));
    assert_eq!(area(&c), SCOPE.area() - 800 * 600);
    assert!(!curtained(&c, 500, 400));
    assert!(curtained(&c, 50, 50));
    assert!(curtained(&c, 1000, 900));
}

#[test]
fn windows_above_the_spotlit_one_are_curtained() {
    let spotlit = win(1, Rect::new(100, 100, 800, 600), 1);
    let above = win(2, Rect::new(500, 300, 600, 400), 0);
    let c = curtain(&[spotlit, above], None, window(1));
    assert!(
        curtained(&c, 600, 400),
        "the window on top is not the spotlight"
    );
    assert!(!curtained(&c, 200, 200));
}

#[test]
fn its_own_popups_show_but_other_apps_do_not() {
    let spotlit = win(1, Rect::new(100, 100, 800, 600), 2);
    let mut menu = win(2, Rect::new(300, 650, 200, 300), 0);
    menu.pid = 1;
    menu.kind = WindowKind::Popup;
    let mut toast = win(3, Rect::new(1500, 800, 300, 100), 1);
    toast.kind = WindowKind::Toast;
    let c = curtain(&[spotlit, menu, toast], None, window(1));
    assert!(!curtained(&c, 350, 800), "its menu shows");
    assert!(
        curtained(&c, 1600, 850),
        "someone else's toast is curtained"
    );
}

#[test]
fn a_missing_window_curtains_everything() {
    let other = win(2, Rect::new(0, 0, 500, 500), 0);
    let c = curtain(&[other], None, window(9));
    assert_eq!(area(&c), SCOPE.area());
}

#[test]
fn veil_own_windows_are_never_spotlit() {
    let mut own = win(5, Rect::new(0, 0, 500, 500), 0);
    own.kind = WindowKind::VeilOwn;
    let c = curtain(&[own], None, window(5));
    assert_eq!(area(&c), SCOPE.area());
}

#[test]
fn an_area_shows_whatever_is_inside_it() {
    let w = win(1, Rect::new(0, 0, 1920, 1080), 0);
    let spot = Spotlight {
        target: SpotlightTarget::Area(Rect::new(200, 200, 400, 300)),
        settling_from: None,
    };
    let c = curtain(&[w], None, spot);
    assert_eq!(area(&c), SCOPE.area() - 400 * 300);
    assert!(!curtained(&c, 300, 300));
    // Partly outside the shared area: only the inside shows.
    let spot = Spotlight {
        target: SpotlightTarget::Area(Rect::new(1800, 1000, 400, 300)),
        settling_from: None,
    };
    let c = curtain(&[], None, spot);
    assert_eq!(area(&c), SCOPE.area() - 120 * 80);
}

#[test]
fn while_settling_only_what_stays_inside_the_window_shows() {
    // Moved right by 200: last step from x=100 to x=300; the next would go
    // to x=500. Only x in [500, 900) stays inside the window all along.
    let w = win(1, Rect::new(300, 100, 800, 600), 0);
    let spot = Spotlight {
        target: SpotlightTarget::Window(1),
        settling_from: Some(Rect::new(100, 100, 800, 600)),
    };
    let c = curtain(&[w], None, spot);
    assert_eq!(area(&c), SCOPE.area() - 400 * 600);
    assert!(curtained(&c, 200, 300), "where it was");
    assert!(
        curtained(&c, 400, 300),
        "where it is now, but a step behind next"
    );
    assert!(curtained(&c, 1000, 300), "where it just went");
    assert!(!curtained(&c, 600, 300), "inside the window in every place");
    // Shrinking to nothing in one more step: everything curtained.
    let w = win(1, Rect::new(0, 0, 100, 100), 0);
    let spot = Spotlight {
        target: SpotlightTarget::Window(1),
        settling_from: Some(Rect::new(0, 0, 800, 600)),
    };
    assert_eq!(area(&curtain(&[w], None, spot)), SCOPE.area());
}

#[test]
fn a_window_share_only_shows_windows_in_the_share() {
    let shared = win(1, Rect::new(0, 0, 1000, 800), 1);
    let other = win(2, Rect::new(100, 100, 400, 400), 0);
    let c = curtain(&[shared.clone(), other.clone()], Some(1), window(2));
    assert_eq!(area(&c), 1000 * 800, "not part of the share");
    let c = curtain(&[shared, other], Some(1), window(1));
    assert!(c.is_empty(), "the shared window itself shows whole");
}

#[test]
fn the_curtain_is_never_counted() {
    let c = curtain(&[], None, window(1));
    assert!(!c.is_empty());
    assert_eq!(hidden_total(&c), 0);
    assert!(!Category::Spotlight.counts_as_hidden());
    assert!(!Category::Unverified.counts_as_hidden());
    assert!(Category::Email.counts_as_hidden());
    assert!(Category::Spotlight.always_on());
}

/// `n` small windows (30x10) down a staircase, all above z = `n`: each one
/// cuts what's left into three more pieces.
fn scattered(n: u32) -> Vec<WindowInfo> {
    (0..n)
        .map(|i| {
            let step = i as i32;
            win(
                100 + u64::from(i),
                Rect::new(100 + step * 40, 100 + step * 20, 30, 10),
                i,
            )
        })
        .collect()
}

#[test]
fn too_many_windows_on_top_curtain_everything() {
    // A maximized window with a few windows over it: exact.
    let mut windows = scattered(8);
    windows.push(win(1, SCOPE, 8));
    let c = curtain(&windows, None, window(1));
    assert_eq!(area(&c), 8 * 30 * 10);
    // With more on top than can be cut out exactly, nothing of it shows:
    // a window past the limit must never show inside the spotlit one.
    let mut windows = scattered(40);
    windows.push(win(1, SCOPE, 40));
    let c = curtain(&windows, None, window(1));
    assert_eq!(area(&c), SCOPE.area());
    let last = &windows[39].rect;
    assert!(curtained(&c, last.x + 5, last.y + 5));
}

#[test]
fn overlay_apps_over_it_are_curtained() {
    let spotlit = win(1, Rect::new(100, 100, 800, 600), 1);
    let mut overlay = win(2, Rect::new(500, 300, 200, 200), 0);
    overlay.app.exe = r"C:\Program Files\Overwolf\Overwolf.exe".into();
    assert!(crate::apps::is_overlay_app(&overlay.app));
    let c = curtain(&[spotlit, overlay], None, window(1));
    assert!(
        curtained(&c, 600, 400),
        "what the overlay draws isn't the window"
    );
    assert!(!curtained(&c, 200, 200));
}

#[test]
fn see_through_windows_on_top_are_curtained() {
    let spotlit = win(1, Rect::new(100, 100, 800, 600), 1);
    let behind = win(3, Rect::new(0, 0, 1920, 1080), 2);
    let on_top = win(2, Rect::new(1200, 100, 300, 300), 0);
    let windows = [on_top, spotlit, behind];
    let see = |x: i32, below: Option<WindowId>| SeeThroughWindow {
        rect: Rect::new(x, 200, 100, 100),
        below,
    };
    let overlays = [
        // Right on the spotlit window, and above a window that's above it.
        see(150, Some(1)),
        see(300, Some(2)),
        // Under it.
        see(500, Some(3)),
        see(650, None),
        // Over a window that's gone from the list: assume on top.
        see(780, Some(99)),
    ];
    let c = curtain_with(&windows, None, window(1), &overlays);
    assert!(curtained(&c, 160, 210));
    assert!(curtained(&c, 310, 210));
    assert!(!curtained(&c, 510, 210));
    assert!(!curtained(&c, 660, 210));
    assert!(curtained(&c, 790, 210));
    assert!(!curtained(&c, 200, 500));
    // An area spotlight shows whatever is inside it, overlays too.
    let spot = Spotlight {
        target: SpotlightTarget::Area(Rect::new(100, 100, 800, 600)),
        settling_from: None,
    };
    let c = curtain_with(&windows, None, spot, &overlays);
    assert!(!curtained(&c, 160, 210));
}
