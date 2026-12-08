//! Safe-start check on synthetic windows and candidates (no real titles,
//! URLs or text: made-up names and example domains only).

use super::*;
use crate::config::{AppAction, AppRule};
use crate::scene::{AppIdentity, PrivateBrowsing};

const SCOPE: Rect = Rect::new(0, 0, 1920, 1080);

fn win(id: WindowId, exe: &str, rect: Rect, z: u32) -> WindowInfo {
    WindowInfo {
        id,
        pid: 1000 + id as u32,
        rect,
        z,
        app: AppIdentity {
            exe: exe.into(),
            title: String::new(),
            class: String::new(),
        },
        kind: WindowKind::Normal,
        url: None,
        private_browsing: PrivateBrowsing::No,
        foreground: false,
        verified: true,
        first_seen_ms: 0,
    }
}

fn browser(id: WindowId, rect: Rect, z: u32, url: Option<&str>) -> WindowInfo {
    let mut w = win(id, "chrome.exe", rect, z);
    w.url = url.map(str::to_string);
    w
}

fn found(
    category: Category,
    rect: Rect,
    source: CandidateSource,
    window: Option<WindowId>,
) -> Candidate {
    Candidate {
        rect,
        category,
        confidence: 0.99,
        source,
        window,
    }
}

fn run(config: &Config, windows: &[WindowInfo], candidates: &[Candidate]) -> Findings {
    check(
        config,
        &CheckInput {
            scope: SCOPE,
            shared_window: None,
            windows,
            candidates,
        },
    )
}

fn window_kinds(f: &Findings) -> Vec<(Category, usize)> {
    f.windows
        .iter()
        .map(|w| (w.category, w.windows.len()))
        .collect()
}

fn text_kinds(f: &Findings) -> Vec<(Category, u32)> {
    f.text.iter().map(|t| (t.category, t.count)).collect()
}

#[test]
fn an_ordinary_desktop_is_clean() {
    let windows = [
        win(1, "notepad.exe", Rect::new(0, 0, 800, 600), 0),
        browser(
            2,
            Rect::new(800, 0, 1120, 1080),
            1,
            Some("https://example.com/docs"),
        ),
    ];
    let f = run(&Config::default(), &windows, &[]);
    assert!(f.is_clean(), "{f:?}");
}

#[test]
fn private_windows_are_reported_by_kind_and_can_be_hidden() {
    let windows = [
        win(10, "bitwarden.exe", Rect::new(0, 0, 600, 500), 0),
        browser(
            11,
            Rect::new(600, 0, 700, 800),
            1,
            Some("https://www.chase.com/accounts"),
        ),
        win(12, "whatsapp.exe", Rect::new(1300, 0, 300, 500), 2),
        win(13, "telegram.exe", Rect::new(1600, 0, 320, 500), 3),
    ];
    let f = run(&Config::default(), &windows, &[]);
    assert_eq!(
        window_kinds(&f),
        vec![
            (Category::PasswordManager, 1),
            (Category::BankingSite, 1),
            (Category::ChatMessages, 2),
        ]
    );
    // Two chat apps side by side stay two windows (the stream's regions
    // may merge them; the check doesn't).
    assert_eq!(f.windows[2].windows, vec![12, 13]);
    assert_eq!(f.windows[2].hideable, vec![12, 13]);
    assert!(f.text.is_empty());
}

#[test]
fn windows_that_dont_show_are_left_out() {
    let windows = [
        // Topmost, covering the password manager completely.
        win(1, "notepad.exe", Rect::new(0, 0, 1000, 1000), 0),
        win(2, "bitwarden.exe", Rect::new(100, 100, 400, 400), 1),
        // On the other monitor.
        win(3, "keepassxc.exe", Rect::new(2000, 0, 600, 400), 2),
    ];
    assert!(run(&Config::default(), &windows, &[]).is_clean());
}

#[test]
fn kinds_switched_off_are_not_covered_so_not_reported() {
    let mut config = Config::default();
    config.categories.insert(Category::ChatMessages, false);
    let windows = [win(1, "whatsapp.exe", Rect::new(0, 0, 600, 600), 0)];
    assert!(run(&config, &windows, &[]).is_clean());
}

#[test]
fn always_hidden_apps_count() {
    let mut config = Config::default();
    config.app_rules.push(AppRule {
        exe: "spotify.exe".into(),
        action: AppAction::AlwaysHide,
    });
    let windows = [win(1, "spotify.exe", Rect::new(0, 0, 600, 600), 0)];
    let f = run(&config, &windows, &[]);
    assert_eq!(window_kinds(&f), vec![(Category::BlockedApp, 1)]);
}

#[test]
fn the_shared_window_is_reported_but_never_minimized() {
    let windows = [
        win(5, "bitwarden.exe", Rect::new(0, 0, 600, 500), 0),
        win(6, "1password.exe", Rect::new(700, 0, 600, 500), 1),
    ];
    let f = check(
        &Config::default(),
        &CheckInput {
            scope: Rect::new(0, 0, 600, 500),
            shared_window: Some(5),
            windows: &windows,
            candidates: &[],
        },
    );
    // Only the shared window is on stream; it can't be minimized away.
    assert_eq!(f.windows.len(), 1);
    assert_eq!(f.windows[0].windows, vec![5]);
    assert!(f.windows[0].hideable.is_empty());
}

#[test]
fn discord_and_popups_are_not_this_checks_business() {
    let mut config = Config::default();
    config.app_rules.push(AppRule {
        exe: "discord.exe".into(),
        action: AppAction::AlwaysHide,
    });
    let mut toast = win(2, "explorer.exe", Rect::new(1500, 900, 400, 120), 0);
    toast.kind = WindowKind::Toast;
    let windows = [toast, win(1, "discord.exe", Rect::new(0, 0, 1200, 800), 1)];
    let candidates = [
        found(
            Category::DiscordDms,
            Rect::new(0, 0, 200, 800),
            CandidateSource::DiscordDom,
            Some(1),
        ),
        found(
            Category::ApiKey,
            Rect::new(300, 300, 200, 20),
            CandidateSource::Ocr,
            Some(1),
        ),
        found(
            Category::SystemNotification,
            Rect::new(1500, 900, 400, 120),
            CandidateSource::Window,
            Some(2),
        ),
        found(
            Category::Manual,
            Rect::new(10, 10, 50, 50),
            CandidateSource::Manual,
            None,
        ),
    ];
    let f = run(&config, &windows, &candidates);
    assert!(f.is_clean(), "{f:?}");
}

#[test]
fn text_finds_count_the_windows_they_are_in() {
    let windows = [
        win(1, "windowsterminal.exe", Rect::new(0, 0, 900, 1080), 0),
        win(2, "notepad.exe", Rect::new(900, 0, 1020, 1080), 1),
    ];
    let candidates = [
        found(
            Category::ApiKey,
            Rect::new(10, 10, 300, 20),
            CandidateSource::Ocr,
            Some(1),
        ),
        found(
            Category::ApiKey,
            Rect::new(10, 400, 300, 20),
            CandidateSource::Ocr,
            Some(1),
        ),
        found(
            Category::ApiKey,
            Rect::new(950, 10, 300, 20),
            CandidateSource::UiaText,
            Some(2),
        ),
        found(
            Category::SeedPhrase,
            Rect::new(950, 300, 600, 60),
            CandidateSource::Ocr,
            Some(2),
        ),
        // Covered, but too everyday to warn about.
        found(
            Category::Email,
            Rect::new(10, 600, 200, 20),
            CandidateSource::Ocr,
            Some(1),
        ),
        found(
            Category::IpAddress,
            Rect::new(10, 700, 100, 20),
            CandidateSource::Ocr,
            Some(1),
        ),
    ];
    let f = run(&Config::default(), &windows, &candidates);
    assert!(f.windows.is_empty());
    assert_eq!(
        text_kinds(&f),
        vec![(Category::SeedPhrase, 1), (Category::ApiKey, 2)]
    );
}

#[test]
fn masked_password_boxes_are_not_a_warning_but_plain_passwords_are() {
    let windows = [browser(
        1,
        Rect::new(0, 0, 1200, 900),
        0,
        Some("https://example.com/login"),
    )];
    let boxes = [found(
        Category::Password,
        Rect::new(100, 100, 300, 30),
        CandidateSource::Uia,
        Some(1),
    )];
    assert!(run(&Config::default(), &windows, &boxes).is_clean());
    let plain = [found(
        Category::Password,
        Rect::new(100, 300, 300, 20),
        CandidateSource::Ocr,
        Some(1),
    )];
    assert_eq!(
        text_kinds(&run(&Config::default(), &windows, &plain)),
        vec![(Category::Password, 1)]
    );
}

#[test]
fn text_inside_a_window_covered_whole_is_only_the_window() {
    let windows = [win(1, "bitwarden.exe", Rect::new(0, 0, 800, 800), 0)];
    let candidates = [found(
        Category::Password,
        Rect::new(100, 100, 200, 20),
        CandidateSource::Ocr,
        Some(1),
    )];
    let f = run(&Config::default(), &windows, &candidates);
    assert_eq!(window_kinds(&f), vec![(Category::PasswordManager, 1)]);
    assert!(f.text.is_empty());
}

#[test]
fn a_launcher_sign_in_found_by_ui_automation_is_a_window() {
    let windows = [win(1, "steam.exe", Rect::new(0, 0, 700, 500), 0)];
    let candidates = [found(
        Category::GameAccount,
        Rect::new(0, 0, 700, 500),
        CandidateSource::Uia,
        Some(1),
    )];
    let f = run(&Config::default(), &windows, &candidates);
    assert_eq!(window_kinds(&f), vec![(Category::GameAccount, 1)]);
    assert_eq!(f.windows[0].hideable, vec![1]);
}

#[test]
fn private_links_in_the_address_bar_are_text_finds() {
    let windows = [browser(
        1,
        Rect::new(0, 0, 1200, 900),
        0,
        Some("https://example.com/"),
    )];
    let candidates = [found(
        Category::PrivateLink,
        Rect::new(100, 10, 600, 30),
        CandidateSource::Uia,
        Some(1),
    )];
    assert_eq!(
        text_kinds(&run(&Config::default(), &windows, &candidates)),
        vec![(Category::PrivateLink, 1)]
    );
}

#[test]
fn findings_carry_no_words() {
    let mut w = win(1, "bitwarden.exe", Rect::new(0, 0, 600, 600), 0);
    w.app.title = "Vault - synthetic-title-XYZZY".into();
    let f = run(&Config::default(), &[w], &[]);
    let printed = format!("{f:?}");
    assert!(!printed.contains("XYZZY"));
    assert!(!printed.contains("bitwarden"));
}

#[test]
fn urls_known_waits_only_for_browsers_on_the_shared_area() {
    let config = Config::default();
    let mut windows = vec![
        win(1, "notepad.exe", Rect::new(0, 0, 800, 600), 0),
        browser(2, Rect::new(2000, 0, 800, 600), 1, None),
    ];
    // The browser without an address is on another monitor.
    assert!(urls_known(&config, SCOPE, None, &windows));
    windows.push(browser(3, Rect::new(100, 100, 800, 600), 2, None));
    assert!(!urls_known(&config, SCOPE, None, &windows));
    // Sharing only the notepad window: the browser doesn't matter.
    assert!(urls_known(&config, SCOPE, Some(1), &windows));
    windows[2].url = Some("https://example.com/".into());
    assert!(urls_known(&config, SCOPE, None, &windows));
    // With UI Automation off no address ever comes: don't wait for one.
    windows[2].url = None;
    let mut no_uia = Config::default();
    no_uia.scanning.uia = false;
    assert!(urls_known(&no_uia, SCOPE, None, &windows));
}
