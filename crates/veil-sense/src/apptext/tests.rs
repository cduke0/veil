use super::*;
use veil_core::config::AppRule;
use veil_core::scene::AppIdentity;

fn bytes_of(text: &str, needle: &str) -> Range<usize> {
    let s = text.find(needle).expect("needle in text");
    s..s + needle.len()
}

#[test]
fn prepared_plain_ascii_positions() {
    let p = Prepared::new("Email\nalex@example.com\nPhone");
    assert!(!p.mixed_units);
    assert_eq!(p.paragraph_count(), 3);
    let r = bytes_of(&p.text, "alex@example.com");
    for units in [Units::Utf16, Units::Scalars, Units::Clusters] {
        let s = p.span(r.clone(), units).unwrap();
        assert_eq!(s.start, Pos { para: 1, offset: 0 });
        assert_eq!(
            s.end,
            Pos {
                para: 1,
                offset: 16
            }
        );
    }
    assert_eq!(p.slice(r), "alex@example.com");
}

#[test]
fn prepared_line_endings_and_odd_spaces() {
    // \r\n is one break; a bare \r (RichEdit) is one too; NBSP reads as a space.
    let raw = "key:\r\nAKIA\u{a0}X\rlast\u{2029}para";
    let p = Prepared::new(raw);
    assert_eq!(p.text, "key: \nAKIA X\nlast\npara");
    assert_eq!(p.paragraph_count(), 4);
    let s = p.span(bytes_of(&p.text, "AKIA X"), Units::Utf16).unwrap();
    assert_eq!(s.start, Pos { para: 1, offset: 0 });
    assert_eq!(s.end, Pos { para: 1, offset: 6 });
    let s = p.span(bytes_of(&p.text, "para"), Units::Scalars).unwrap();
    assert_eq!(s.start, Pos { para: 3, offset: 0 });
}

#[test]
fn prepared_drops_zero_width_but_keeps_provider_offsets() {
    // A zero-width space inside a token (sites add them as line-break hints).
    let raw = "token ghp_ab\u{200B}cd end";
    let p = Prepared::new(raw);
    assert_eq!(p.text, "token ghp_abcd end");
    let s = p.span(bytes_of(&p.text, "ghp_abcd"), Units::Utf16).unwrap();
    assert_eq!(s.start.offset, 6);
    // 8 visible characters plus the dropped one in the provider's text.
    assert_eq!(s.end.offset, 15);
}

#[test]
fn prepared_counts_astral_and_combining_characters_per_unit() {
    // "👍 " then a cafe with a combining accent, then the match.
    let raw = "\u{1F44D} cafe\u{301} x@y.io";
    let p = Prepared::new(raw);
    assert!(p.mixed_units);
    let r = bytes_of(&p.text, "x@y.io");
    let u16 = p.span(r.clone(), Units::Utf16).unwrap();
    let scalars = p.span(r.clone(), Units::Scalars).unwrap();
    let clusters = p.span(r, Units::Clusters).unwrap();
    // 👍 = 2 units, space, c a f e, U+0301, space -> 9 units before.
    assert_eq!(u16.start.offset, 9);
    assert_eq!(scalars.start.offset, 8);
    // The emoji is one cluster and the accent joins the e.
    assert_eq!(clusters.start.offset, 7);
    assert_eq!(clusters.end.offset - clusters.start.offset, 6);
}

#[test]
fn prepared_emoji_sequences_are_one_cluster() {
    // Family emoji (ZWJ sequence), skin tone, flag (regional pair).
    let raw = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} \u{1F44B}\u{1F3FD} \u{1F1E6}\u{1F1FA} z";
    let p = Prepared::new(raw);
    let s = p.span(bytes_of(&p.text, "z"), Units::Clusters).unwrap();
    // family, space, wave, space, flag, space.
    assert_eq!(s.start.offset, 6);
}

#[test]
fn prepared_flat_offsets_count_from_the_start() {
    let raw = "ab\r\n\u{1F44D}x@y.io";
    let p = Prepared::new(raw);
    let r = bytes_of(&p.text, "x@y.io");
    assert_eq!(p.flat(r.clone(), Units::Utf16), Some((6, 12)));
    assert_eq!(p.flat(r.clone(), Units::Scalars), Some((5, 11)));
    assert_eq!(p.flat(r.clone(), Units::Clusters), Some((5, 11)));
    assert_eq!(p.utf16_len(r), 6);
}

#[test]
fn prepared_multi_paragraph_span() {
    let raw = "x\r\n-----BEGIN KEY-----\r\nabc\r\n-----END KEY-----\r\ny";
    let p = Prepared::new(raw);
    let r = bytes_of(&p.text, "-----BEGIN KEY----- \nabc \n-----END KEY-----");
    let s = p.span(r, Units::Utf16).unwrap();
    assert_eq!(s.start, Pos { para: 1, offset: 0 });
    assert_eq!(
        s.end,
        Pos {
            para: 3,
            offset: 17
        }
    );
}

#[test]
fn prepared_rejects_empty_and_out_of_range() {
    let p = Prepared::new("abc");
    assert!(p.span(1..1, Units::Utf16).is_none());
    assert!(p.span(5..9, Units::Utf16).is_none());
    assert_eq!(Prepared::new("").paragraph_count(), 0);
}

#[test]
fn same_text_ignores_whitespace_and_invisibles() {
    assert!(same_text("4242 4242\n4242", "4242 4242\r\n4242"));
    assert!(same_text("ghp_abcd", "ghp_ab\u{200B}cd"));
    assert!(!same_text("ghp_abcd", "ghp_abce"));
    assert!(!same_text("  ", "  "));
}

#[test]
fn fingerprint_differs_on_change() {
    assert_eq!(fingerprint("abc"), fingerprint("abc"));
    assert_ne!(fingerprint("abc"), fingerprint("abd"));
    assert_ne!(fingerprint(""), fingerprint("\0"));
}

#[test]
fn rects_from_doubles_rounds_outwards_and_drops_slivers() {
    let v = [
        10.4,
        20.6,
        100.2,
        16.0, // a line
        505.0,
        930.0,
        1.0,
        2.0, // caret at a line break
        f64::NAN,
        0.0,
        10.0,
        10.0, // broken
        0.0,
        0.0,
        2.0e7,
        10.0, // absurd
    ];
    assert_eq!(
        rects_from_doubles(&v),
        vec![Rect::from_ltrb(10, 20, 111, 37)]
    );
    // Trailing partial quadruple ignored.
    assert!(rects_from_doubles(&[1.0, 2.0, 3.0]).is_empty());
}

#[test]
fn merge_lines_joins_pieces_on_a_line() {
    let lines = merge_lines(vec![
        Rect::new(200, 100, 50, 20),
        Rect::new(100, 102, 80, 18),
        Rect::new(100, 130, 300, 20),
        Rect::new(0, 0, 0, 0),
    ]);
    assert_eq!(
        lines,
        vec![
            Rect::from_ltrb(100, 100, 250, 120),
            Rect::new(100, 130, 300, 20)
        ]
    );
}

#[test]
fn cover_rects_pads_and_clips() {
    let visible = Rect::new(0, 0, 500, 300);
    let covers = cover_rects(
        &[
            Rect::new(10, 10, 100, 18),
            Rect::new(10, 295, 100, 18),
            Rect::new(10, 900, 10, 18),
        ],
        visible,
    );
    assert_eq!(covers.len(), 2);
    assert_eq!(covers[0], Rect::new(7, 7, 106, 24));
    // Clipped at the viewport bottom (plus the padding).
    assert_eq!(covers[1].bottom(), 303);
}

#[test]
fn candidates_drop_duplicates_and_contained() {
    let a = Found {
        category: Category::Email,
        confidence: 0.9,
        rects: vec![Rect::new(10, 10, 100, 20)],
    };
    let dup = Found {
        category: Category::Email,
        confidence: 0.95,
        rects: vec![Rect::new(10, 10, 100, 20), Rect::new(20, 12, 10, 10)],
    };
    let other = Found {
        category: Category::ApiKey,
        confidence: 0.8,
        rects: vec![Rect::new(20, 12, 10, 10)],
    };
    let c = candidates(&[(1, &a), (1, &dup), (1, &other), (2, &a)]);
    assert_eq!(c.len(), 3);
    assert!(c.iter().all(|c| c.source == CandidateSource::UiaText));
    let email1 = c
        .iter()
        .find(|c| c.window == Some(1) && c.category == Category::Email)
        .unwrap();
    assert_eq!(email1.confidence, 0.95);
    assert!(c.iter().any(|c| c.category == Category::ApiKey));
    assert!(c.iter().any(|c| c.window == Some(2)));
}

#[test]
fn follow_and_shift() {
    let a = Rect::new(0, 0, 800, 600);
    assert_eq!(follow(a, a), Follow::Same);
    assert_eq!(follow(a, Rect::new(5, -3, 800, 600)), Follow::Moved(5, -3));
    assert_eq!(follow(a, Rect::new(0, 0, 801, 600)), Follow::Resized);
    let mut f = vec![Found {
        category: Category::Email,
        confidence: 0.9,
        rects: vec![Rect::new(10, 10, 5, 5)],
    }];
    shift(&mut f, 5, -3);
    assert_eq!(f[0].rects[0], Rect::new(15, 7, 5, 5));
}

#[test]
fn results_expire_when_unconfirmed() {
    assert!(still_trusted(1_000, 1_000 + MAX_UNCONFIRMED_MS));
    assert!(!still_trusted(1_000, 1_001 + MAX_UNCONFIRMED_MS));
}

fn window(exe: &str, title: &str) -> WindowInfo {
    WindowInfo {
        id: 7,
        pid: 1,
        rect: Rect::new(0, 0, 800, 600),
        z: 0,
        app: AppIdentity {
            exe: exe.into(),
            title: title.into(),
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

#[test]
fn should_read_skips_whole_covered_and_own_windows() {
    let cfg = Config::default();
    assert!(should_read(
        &window("notepad.exe", "notes.txt - Notepad"),
        &cfg
    ));
    assert!(!should_read(&window("veil-engine.exe", ""), &cfg));
    assert!(!should_read(&window("bitwarden.exe", "Bitwarden"), &cfg));
    assert!(!should_read(&window("code.exe", ".env - project"), &cfg));
    let mut toast = window("notepad.exe", "x");
    toast.kind = WindowKind::Toast;
    assert!(!should_read(&toast, &cfg));
    let mut empty = window("notepad.exe", "x");
    empty.rect = Rect::default();
    assert!(!should_read(&empty, &cfg));

    let mut bank = window("chrome.exe", "Bank");
    bank.url = Some("https://www.paypal.com/myaccount".into());
    assert!(!should_read(&bank, &cfg));
    bank.url = Some("https://example.com/".into());
    assert!(should_read(&bank, &cfg));

    let cfg = Config {
        blocked_sites: vec!["example.com".into()],
        ..Config::default()
    };
    assert!(!should_read(&bank, &cfg));

    // Blocked links: only the blocked page is skipped.
    let cfg = Config {
        blocked_links: vec!["example.com/private".into()],
        ..Config::default()
    };
    assert!(should_read(&bank, &cfg));
    bank.url = Some("https://example.com/Private/page".into());
    assert!(!should_read(&bank, &cfg));

    // Private windows, and windows not known yet, while the option is on.
    let mut incognito = window("chrome.exe", "Plan - Google Chrome");
    incognito.private_browsing = veil_core::scene::PrivateBrowsing::Yes;
    assert!(should_read(&incognito, &Config::default()));
    let cfg = Config {
        hide_private_windows: true,
        ..Config::default()
    };
    assert!(!should_read(&incognito, &cfg));
    incognito.private_browsing = veil_core::scene::PrivateBrowsing::Unknown;
    assert!(!should_read(&incognito, &cfg));
    incognito.private_browsing = veil_core::scene::PrivateBrowsing::No;
    assert!(should_read(&incognito, &cfg));

    let cfg = Config {
        app_rules: vec![AppRule {
            exe: "notepad.exe".into(),
            action: AppAction::NeverTouch,
        }],
        ..Config::default()
    };
    assert!(!should_read(&window("notepad.exe", "x"), &cfg));

    // A password manager whose category is off is read like any app.
    let mut cfg = Config::default();
    cfg.categories.insert(Category::PasswordManager, false);
    assert!(should_read(&window("bitwarden.exe", "Bitwarden"), &cfg));
}

#[test]
fn in_scope_follows_the_share() {
    let mut a = window("a.exe", "");
    a.id = 1;
    a.pid = 10;
    let mut popup = window("a.exe", "");
    popup.id = 2;
    popup.pid = 10;
    popup.kind = WindowKind::Popup;
    let mut other = window("b.exe", "");
    other.id = 3;
    other.pid = 11;
    let mut far = window("c.exe", "");
    far.id = 4;
    far.rect = Rect::new(5000, 0, 100, 100);
    let mut toast = window("d.exe", "");
    toast.id = 5;
    toast.kind = WindowKind::Toast;
    let all = vec![a, popup, other, far, toast];
    let screen = Rect::new(0, 0, 1920, 1080);
    let ids = |v: Vec<WindowInfo>| v.iter().map(|w| w.id).collect::<Vec<_>>();
    assert_eq!(ids(in_scope(&all, screen, None)), vec![1, 2, 3]);
    assert_eq!(
        ids(in_scope(&all, Rect::new(0, 0, 800, 600), Some(1))),
        vec![1, 2]
    );
}

#[test]
fn units_order_by_framework() {
    assert_eq!(units_order("Chrome")[0], Units::Clusters);
    assert_eq!(units_order("Gecko")[0], Units::Clusters);
    assert_eq!(units_order("Win32")[0], Units::Utf16);
    assert_eq!(units_order("")[0], Units::Utf16);
}

#[test]
fn order_puts_foreground_first_then_biggest() {
    let mut small = window("a.exe", "");
    small.id = 1;
    small.rect = Rect::new(0, 0, 100, 100);
    let mut big = window("b.exe", "");
    big.id = 2;
    big.rect = Rect::new(0, 0, 1000, 1000);
    let mut fg = window("c.exe", "");
    fg.id = 3;
    fg.rect = Rect::new(0, 0, 50, 50);
    fg.foreground = true;
    let ids: Vec<u64> = order_targets(vec![small, big, fg])
        .iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(ids, vec![3, 2, 1]);
}

#[test]
fn clock_reads_periodically_and_backs_off() {
    let mut c = Clock::new(1_000);
    assert!(c.read_due(1_000) && c.discover_due(1_000));
    c.discovered(1_000, true);
    c.read_done(1_000, 10, true);
    assert!(!c.read_due(1_500));
    assert!(c.read_due(1_000 + FOREGROUND_READ_MS));
    // A slow read pushes the next one out.
    c.read_done(5_000, 500, false);
    assert_eq!(c.next_read, 5_000 + 500 * SLOW_FACTOR);
    c.read_done(5_000, 60_000, false);
    assert_eq!(c.next_read, 5_000 + MAX_READ_INTERVAL_MS);
}

#[test]
fn clock_debounces_events() {
    let mut c = Clock::new(0);
    c.discovered(0, true);
    c.read_done(0, 5, true);
    c.on_change(Change::Scroll, 100);
    assert!(!c.read_due(150));
    assert!(c.read_due(100 + EVENT_QUIET_MS));
    // A steady stream of events still reads within the max delay.
    c.read_done(300, 5, true);
    for t in (400..2_000).step_by(50) {
        c.on_change(Change::Text, t);
        if c.read_due(t) {
            assert!(t <= 400 + EVENT_MAX_DELAY_MS);
            c.read_done(t, 5, true);
            break;
        }
    }
    assert!(c.pending.is_none());
}

#[test]
fn clock_structure_changes_rediscover_at_a_limited_rate() {
    let mut c = Clock::new(0);
    c.discovered(10_000, true);
    c.read_done(10_000, 5, true);
    c.on_change(Change::Structure, 10_100);
    assert!(!c.discover_due(10_100 + EVENT_QUIET_MS));
    assert!(c.discover_due(10_000 + STRUCTURE_REDISCOVER_MS));
    assert!(c.next_due() <= 10_000 + STRUCTURE_REDISCOVER_MS);
    // Scroll and text changes don't rediscover.
    let mut c = Clock::new(0);
    c.discovered(0, true);
    c.on_change(Change::Scroll, 3_000);
    assert!(!c.discover_due(3_000 + STRUCTURE_REDISCOVER_MS));
}

#[test]
fn clock_cool_down_blocks_everything() {
    let mut c = Clock::new(0);
    c.cool_down(1_000, 30_000);
    c.on_change(Change::Text, 2_000);
    assert!(!c.read_due(5_000) && !c.discover_due(5_000));
    assert!(c.read_due(31_000) && c.discover_due(31_000));
    assert!(c.next_due() >= 31_000);
}

#[test]
fn budget() {
    let b = Budget::new(100, 50);
    assert!(!b.exhausted(149));
    assert!(b.exhausted(150));
}

#[test]
fn sample_points_cover_the_view() {
    assert!(sample_points(Rect::new(0, 0, 4, 100)).is_empty());
    let pts = sample_points(Rect::new(100, 200, 800, 300));
    assert_eq!(pts.len(), 6);
    assert!(
        pts.iter()
            .all(|&(x, y)| Rect::new(100, 200, 800, 300).contains_point(x, y))
    );
    assert_eq!(pts[0], (104, 204));
    assert_eq!(pts[5], (895, 495));
}

#[test]
fn should_read_skips_everyday_apps_and_sites_covered_whole() {
    let cfg = Config::default();
    assert!(!should_read(&window("Telegram.exe", "Telegram"), &cfg));
    assert!(!should_read(
        &window("OUTLOOK.EXE", "Inbox - Outlook"),
        &cfg
    ));
    assert!(!should_read(
        &window("PhoneExperienceHost.exe", "Phone Link"),
        &cfg
    ));
    assert!(!should_read(
        &window("Battle.net.exe", "Battle.net Login"),
        &cfg
    ));
    // The launcher itself is read like any other app.
    assert!(should_read(&window("steamwebhelper.exe", "Steam"), &cfg));

    let mut page = window("chrome.exe", "x");
    for url in [
        "https://web.whatsapp.com/",
        "https://mail.google.com/mail/u/0/",
        "https://account.riotgames.com/",
        "https://accounts.google.com/AccountChooser",
        "https://shop.example.com/checkout",
    ] {
        page.url = Some(url.into());
        assert!(!should_read(&page, &cfg), "{url}");
    }
    // Switched off: read like any page, so the detectors still run there.
    let mut cfg = Config::default();
    cfg.categories
        .insert(veil_core::Category::ChatMessages, false);
    page.url = Some("https://web.whatsapp.com/".into());
    assert!(should_read(&page, &cfg));
    assert!(should_read(&window("Telegram.exe", "Telegram"), &cfg));
}
