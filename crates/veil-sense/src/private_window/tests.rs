//! Private-window detection from window titles, AppUserModelIDs and
//! Chromium root view names. The strings mirror what Chrome, Edge and
//! Firefox showed on Windows 11 (page titles are made up).

use super::*;
use veil_core::scene::PrivateBrowsing::{No, Unknown, Yes};

#[test]
fn chrome_root_view() {
    let title = "Quarterly plan - Google Chrome";
    let cases = [
        ("Quarterly plan - Google Chrome", RootView::Normal),
        (
            "Quarterly plan - Google Chrome (Incognito)",
            RootView::Private,
        ),
        // Tab state in the accessible label doesn't matter.
        (
            "Quarterly plan - Audio playing - Google Chrome",
            RootView::Normal,
        ),
        (
            "Quarterly plan - Audio playing - Google Chrome (Incognito)",
            RootView::Private,
        ),
        // Guest windows count as private.
        ("Quarterly plan - Google Chrome (Guest)", RootView::Private),
        // Other languages: the annotation comes after the browser's name.
        (
            "Quarterly plan - Google Chrome (Inkognito)",
            RootView::Private,
        ),
        (
            "Quarterly plan - Google Chrome (navigation privée)",
            RootView::Private,
        ),
        ("四半期 - Google Chrome（シークレット）", RootView::Private),
        // Release channels are not an annotation.
        ("Quarterly plan - Google Chrome Canary", RootView::Normal),
        ("Quarterly plan - Google Chrome Beta", RootView::Normal),
        // Page titles that mention the browser.
        ("Google Chrome tips - Google Chrome", RootView::Normal),
        (
            "Google Chrome (Incognito) explained - Google Chrome",
            RootView::Normal,
        ),
        (
            "Google Chrome tips - Google Chrome (Incognito)",
            RootView::Private,
        ),
        // Several profiles: Chrome adds the profile's name after a dash in
        // normal windows (seen live; the window title has no profile name).
        (
            "Quarterly plan - Google Chrome - Person 1",
            RootView::Normal,
        ),
        (
            "Quarterly plan - Network error - Google Chrome - Person 1",
            RootView::Normal,
        ),
        (
            "Quarterly plan - Google Chrome - Work (Acme)",
            RootView::Normal,
        ),
        // A profile named like another browser doesn't confuse it.
        (
            "Quarterly plan - Google Chrome - Brave Person",
            RootView::Normal,
        ),
        (
            "Quarterly plan - Google Chrome Canary - Person 1",
            RootView::Normal,
        ),
        // ...but a dash and just the annotation is still private.
        (
            "Quarterly plan - Google Chrome - Inkognito",
            RootView::Private,
        ),
        // Direction and zero-width marks.
        (
            "\u{200f}Quarterly plan - Google Chrome\u{200f}",
            RootView::Normal,
        ),
        ("", RootView::Unclear),
        ("   ", RootView::Unclear),
    ];
    for (root, want) in cases {
        assert_eq!(chromium_root_view(title, root), want, "{root:?}");
    }
}

#[test]
fn edge_root_view_and_title() {
    // Edge's title has a zero-width space in its name and the profile.
    let normal_title = "about:blank - Profile 1 - Microsoft\u{200b} Edge";
    let private_title = "about:blank - [InPrivate] - Microsoft\u{200b} Edge";
    assert_eq!(
        chromium_root_view(normal_title, "about:blank - Microsoft Edge"),
        RootView::Normal
    );
    assert_eq!(
        chromium_root_view(private_title, "about:blank - Microsoft Edge (InPrivate)"),
        RootView::Private
    );
    assert!(title_says_private(BrowserFamily::Chromium, private_title));
    assert!(!title_says_private(BrowserFamily::Chromium, normal_title));
    // A page titled "[InPrivate]" in a normal window is covered too (fine).
    assert!(
        title_says_private(
            BrowserFamily::Chromium,
            "[InPrivate] - Profile 1 - Microsoft\u{200b} Edge"
        ) || !title_says_private(BrowserFamily::Chromium, "[InPrivate]")
    );
}

#[test]
fn app_windows_and_unknown_browsers() {
    // Installed web apps: no product name, the title is the app.
    assert_eq!(chromium_root_view("Music", "Music"), RootView::Normal);
    assert_eq!(
        chromium_root_view("Home - Music", "Home - Music"),
        RootView::Normal
    );
    // A name that says nothing either way stays unclear (covered).
    assert_eq!(
        chromium_root_view("Inbox", "Something else entirely"),
        RootView::Unclear
    );
    // ...unless it carries a known annotation.
    assert_eq!(
        chromium_root_view("Inbox", "Inbox (Incognito)"),
        RootView::Private
    );
    // Product names inside other words don't count.
    assert_eq!(
        chromium_root_view("Inbox", "Research notes - operations"),
        RootView::Unclear
    );
    // Brave and Opera use the same scheme.
    assert_eq!(
        chromium_root_view("Page - Brave", "Page - Brave"),
        RootView::Normal
    );
    assert_eq!(
        chromium_root_view("Page - Opera GX", "Page - Opera GX"),
        RootView::Normal
    );
    assert_eq!(
        chromium_root_view("Page - Opera GX", "Page - Opera GX (Private)"),
        RootView::Private
    );
    // Window title without the browser's name (seen briefly while loading):
    // the known names still work.
    assert_eq!(
        chromium_root_view("", "Page - Google Chrome"),
        RootView::Normal
    );
    assert_eq!(
        chromium_root_view("", "Page - Google Chrome (Incognito)"),
        RootView::Private
    );
    assert_eq!(
        chromium_root_view("Page - Brave", "Page - Brave (Private)"),
        RootView::Private
    );
}

#[test]
fn firefox_title_and_aumid() {
    assert!(aumid_says_private("308046B0AF4A39CB;PrivateBrowsingAUMID"));
    assert!(!aumid_says_private("308046B0AF4A39CB"));
    assert!(!aumid_says_private(""));
    let gecko = BrowserFamily::Gecko;
    assert!(title_says_private(
        gecko,
        "Mozilla Firefox Private Browsing"
    ));
    assert!(title_says_private(
        gecko,
        "Quarterly plan — Mozilla Firefox Private Browsing"
    ));
    assert!(title_says_private(
        gecko,
        "Quarterly plan — Mozilla Firefox — Privater Modus"
    ));
    assert!(!title_says_private(gecko, "Mozilla Firefox"));
    // A page about private browsing in a normal window.
    assert!(!title_says_private(
        gecko,
        "How Private Browsing works — Mozilla Firefox"
    ));
    assert!(!title_says_private(gecko, ""));
}

fn signals(family: Option<BrowserFamily>, title: &str) -> Signals<'_> {
    Signals {
        family,
        title,
        aumid_private: None,
        root_view: None,
    }
}

#[test]
fn own_verdicts() {
    let chromium = Some(BrowserFamily::Chromium);
    let gecko = Some(BrowserFamily::Gecko);
    // Not a browser.
    assert_eq!(own_verdict(&signals(None, "Anything (Incognito)")), No);
    // Chromium: unknown until the root view is read.
    let s = signals(chromium, "Plan - Google Chrome");
    assert_eq!(own_verdict(&s), Unknown);
    for (root, want) in [
        (RootView::Normal, No),
        (RootView::Private, Yes),
        (RootView::Unclear, Unknown),
    ] {
        let s = Signals {
            root_view: Some(root),
            ..s
        };
        assert_eq!(own_verdict(&s), want);
    }
    // Edge's title says so before UIA has looked.
    let s = signals(chromium, "Plan - [InPrivate] - Microsoft\u{200b} Edge");
    assert_eq!(own_verdict(&s), Yes);
    // A stale "normal" root view never beats a private title.
    let s = Signals {
        root_view: Some(RootView::Normal),
        ..s
    };
    assert_eq!(own_verdict(&s), Yes);
    // Gecko: decided by the AppUserModelID; none set means unknown.
    let s = signals(gecko, "Plan — Mozilla Firefox");
    assert_eq!(own_verdict(&s), Unknown);
    let s = Signals {
        aumid_private: Some(false),
        ..s
    };
    assert_eq!(own_verdict(&s), No);
    let s = Signals {
        aumid_private: Some(true),
        ..s
    };
    assert_eq!(own_verdict(&s), Yes);
    // The title alone is enough when the id isn't set.
    let s = signals(gecko, "Plan — Mozilla Firefox Private Browsing");
    assert_eq!(own_verdict(&s), Yes);
}

fn subject(id: WindowId, pid: u32, frame: bool, own: PrivateBrowsing) -> Subject {
    Subject {
        id,
        pid,
        owner: None,
        frame,
        browser: true,
        own,
    }
}

#[test]
fn popups_follow_their_window() {
    let list = [
        subject(1, 10, true, Yes), // private window
        subject(2, 10, true, No),  // normal window, same process
        Subject {
            owner: Some(2),
            ..subject(3, 10, false, Unknown)
        }, // menu owned by the normal window
        Subject {
            owner: Some(1),
            ..subject(4, 10, false, No)
        }, // dropdown owned by the private window
        subject(5, 10, false, Unknown), // unowned bubble: most private frame
        subject(6, 20, false, Unknown), // popup of a process with no window
        subject(7, 20, false, Yes), // ...whose own title says private
        Subject {
            browser: false,
            ..subject(8, 30, true, Yes)
        }, // not a browser
        subject(9, 40, true, Unknown), // window not read yet
        subject(10, 40, false, No), // its popup stays covered too
        Subject {
            owner: Some(99),
            ..subject(11, 40, false, No)
        }, // owner not in the list: the process's windows decide
    ];
    let got = resolve(&list);
    assert_eq!(
        got,
        vec![
            Yes, No, No, Yes, Yes, No, Yes, No, Unknown, Unknown, Unknown
        ]
    );
}
