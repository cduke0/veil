//! Table-driven policy tests with synthetic windows and candidates.

use super::*;
use crate::config::{AppRule, NotSureMode};
use crate::scene::AppIdentity;

const SCOPE: Rect = Rect::new(0, 0, 1920, 1080);

#[derive(Clone)]
struct W(WindowInfo);

fn win(id: WindowId, rect: Rect, z: u32) -> W {
    W(WindowInfo {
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
    })
}

impl W {
    fn exe(mut self, exe: &str) -> Self {
        self.0.app.exe = exe.into();
        self
    }
    fn title(mut self, t: &str) -> Self {
        self.0.app.title = t.into();
        self
    }
    fn kind(mut self, k: WindowKind) -> Self {
        self.0.kind = k;
        self
    }
    fn url(mut self, u: &str) -> Self {
        self.0.url = Some(u.into());
        self
    }
    fn pid(mut self, p: u32) -> Self {
        self.0.pid = p;
        self
    }
    fn unverified(mut self) -> Self {
        self.0.verified = false;
        self
    }
    fn private(mut self, p: PrivateBrowsing) -> Self {
        self.0.private_browsing = p;
        self
    }
}

fn cand(rect: Rect, category: Category, confidence: f32, window: Option<WindowId>) -> Candidate {
    Candidate {
        rect,
        category,
        confidence,
        source: CandidateSource::Ocr,
        window,
    }
}

struct Case {
    config: Config,
    scope: Rect,
    shared: Option<WindowId>,
    windows: Vec<WindowInfo>,
    candidates: Vec<Candidate>,
    manual: Vec<ManualHide>,
}

impl Case {
    fn new(windows: Vec<W>) -> Self {
        Self {
            config: Config::default(),
            scope: SCOPE,
            shared: None,
            windows: windows.into_iter().map(|w| w.0).collect(),
            candidates: Vec::new(),
            manual: Vec::new(),
        }
    }
    fn cands(mut self, c: Vec<Candidate>) -> Self {
        self.candidates = c;
        self
    }
    fn config(mut self, f: impl FnOnce(&mut Config)) -> Self {
        f(&mut self.config);
        self
    }
    fn share(mut self, id: WindowId, scope: Rect) -> Self {
        self.shared = Some(id);
        self.scope = scope;
        self
    }
    fn manual(mut self, m: Vec<ManualHide>) -> Self {
        self.manual = m;
        self
    }
    fn run(&self) -> RegionSnapshot {
        let mut windows = self.windows.clone();
        windows.sort_by_key(|w| w.z);
        Policy::new(self.config.clone()).evaluate(&PolicyInput {
            frame: 7,
            scope: self.scope,
            shared_window: self.shared,
            windows: &windows,
            candidates: &self.candidates,
            manual: &self.manual,
        })
    }
}

fn rule(exe: &str, action: AppAction) -> AppRule {
    AppRule {
        exe: exe.into(),
        action,
    }
}

fn categories(s: &RegionSnapshot) -> Vec<Category> {
    let mut v: Vec<Category> = s.regions.iter().map(|r| r.category).collect();
    v.sort();
    v.dedup();
    v
}

/// Total area covered by `regions` (rects may overlap; counted once).
fn covered_area(rects: &[Rect], within: Rect) -> i64 {
    let mut area = 0;
    for y in within.y..within.bottom() {
        for x in within.x..within.right() {
            if rects.iter().any(|r| r.contains_point(x, y)) {
                area += 1;
            }
        }
    }
    area
}

const EMAIL_RECT: Rect = Rect::new(100, 100, 200, 20);

#[test]
fn candidate_filtering_table() {
    let base = || Case::new(vec![win(1, Rect::new(0, 0, 1000, 800), 0)]);
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "kept",
            base().cands(vec![cand(EMAIL_RECT, Category::Email, 0.9, Some(1))]),
            vec![Category::Email],
        ),
        (
            "below balanced threshold, not sure: covered",
            base().cands(vec![cand(EMAIL_RECT, Category::Email, 0.5, Some(1))]),
            vec![Category::Email],
        ),
        (
            "below the not-sure band",
            base().cands(vec![cand(EMAIL_RECT, Category::Email, 0.44, Some(1))]),
            vec![],
        ),
        (
            "not sure off: dropped as before",
            base()
                .config(|c| c.not_sure = NotSureMode::Off)
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.5, Some(1))]),
            vec![],
        ),
        (
            "not sure, covered quietly",
            base()
                .config(|c| c.not_sure = NotSureMode::Hide)
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.5, Some(1))]),
            vec![Category::Email],
        ),
        (
            "app text in the band is covered too",
            base().cands(vec![Candidate {
                source: CandidateSource::UiaText,
                ..cand(EMAIL_RECT, Category::Email, 0.5, Some(1))
            }]),
            vec![Category::Email],
        ),
        (
            "the band is for text finds only",
            base().cands(vec![Candidate {
                source: CandidateSource::Window,
                ..cand(EMAIL_RECT, Category::SystemNotification, 0.5, Some(1))
            }]),
            vec![],
        ),
        (
            "paranoid band",
            base()
                .config(|c| c.strictness = Strictness::Paranoid)
                .cands(vec![
                    cand(EMAIL_RECT, Category::Email, 0.3, Some(1)),
                    cand(Rect::new(100, 400, 200, 20), Category::Phone, 0.2, Some(1)),
                ]),
            vec![Category::Email],
        ),
        (
            "relaxed has no band",
            base()
                .config(|c| c.strictness = Strictness::Relaxed)
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.75, Some(1))]),
            vec![],
        ),
        (
            "paranoid keeps low confidence",
            base()
                .config(|c| c.strictness = Strictness::Paranoid)
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.5, Some(1))]),
            vec![Category::Email],
        ),
        (
            "relaxed drops medium confidence",
            base()
                .config(|c| c.strictness = Strictness::Relaxed)
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.8, Some(1))]),
            vec![],
        ),
        (
            "disabled category",
            base()
                .config(|c| {
                    c.categories.insert(Category::Email, false);
                })
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.9, Some(1))]),
            vec![],
        ),
        (
            "manual ignores threshold and toggles",
            base()
                .config(|c| {
                    c.categories.insert(Category::Manual, false);
                })
                .cands(vec![Candidate {
                    source: CandidateSource::Manual,
                    ..cand(EMAIL_RECT, Category::Manual, 0.0, Some(1))
                }]),
            vec![Category::Manual],
        ),
        (
            "NaN confidence fails closed",
            base().cands(vec![cand(EMAIL_RECT, Category::Email, f32::NAN, Some(1))]),
            vec![Category::Email],
        ),
        (
            "outside scope",
            base().cands(vec![cand(
                Rect::new(3000, 100, 50, 20),
                Category::Email,
                0.9,
                Some(1),
            )]),
            vec![],
        ),
        (
            "unknown window kept",
            base().cands(vec![cand(EMAIL_RECT, Category::Email, 0.9, Some(99))]),
            vec![Category::Email],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn qr_codes_by_category_and_strictness() {
    const QR: Rect = Rect::new(200, 200, 180, 180);
    let base = || Case::new(vec![win(1, Rect::new(0, 0, 1000, 800), 0)]);
    let login = || vec![cand(QR, Category::LoginQr, 0.95, Some(1))];
    let other = || vec![cand(QR, Category::QrCode, 0.9, Some(1))];
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "login codes on by default",
            base().cands(login()),
            vec![Category::LoginQr],
        ),
        ("other codes off by default", base().cands(other()), vec![]),
        (
            "other codes on under paranoid",
            base()
                .config(|c| c.strictness = Strictness::Paranoid)
                .cands(other()),
            vec![Category::QrCode],
        ),
        (
            "other codes switched on",
            base()
                .config(|c| {
                    c.categories.insert(Category::QrCode, true);
                })
                .cands(other()),
            vec![Category::QrCode],
        ),
        (
            "a login code with login codes off is still a code",
            base()
                .config(|c| {
                    c.categories.insert(Category::LoginQr, false);
                    c.categories.insert(Category::QrCode, true);
                })
                .cands(login()),
            vec![Category::QrCode],
        ),
        (
            "both off",
            base()
                .config(|c| {
                    c.categories.insert(Category::LoginQr, false);
                })
                .cands(login()),
            vec![],
        ),
        (
            "relaxed still hides a code that couldn't be read",
            base()
                .config(|c| {
                    c.strictness = Strictness::Relaxed;
                    c.categories.insert(Category::QrCode, true);
                })
                .cands(other()),
            vec![Category::QrCode],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn candidates_are_clipped_to_scope() {
    let s = Case::new(vec![win(1, SCOPE, 0)])
        .cands(vec![cand(
            Rect::new(1900, 1070, 100, 50),
            Category::Email,
            0.9,
            Some(1),
        )])
        .run();
    assert_eq!(s.regions[0].rect, Rect::new(1900, 1070, 20, 10));
    assert_eq!(s.frame, 7);
}

#[test]
fn app_rules_table() {
    let app = || win(1, Rect::new(0, 0, 800, 600), 1).exe("Game.exe");
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "never touch drops detections",
            Case::new(vec![app()])
                .config(|c| c.app_rules.push(rule("game.exe", AppAction::NeverTouch)))
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.99, Some(1))]),
            vec![],
        ),
        (
            "never touch keeps manual",
            Case::new(vec![app()])
                .config(|c| c.app_rules.push(rule("game.exe", AppAction::NeverTouch)))
                .manual(vec![ManualHide::Window { window: 1 }]),
            vec![Category::Manual],
        ),
        (
            "never touch beats password manager",
            Case::new(vec![app().exe("Bitwarden.exe")]).config(|c| {
                c.app_rules
                    .push(rule("bitwarden.exe", AppAction::NeverTouch))
            }),
            vec![],
        ),
        (
            "always hide covers the window",
            Case::new(vec![app()])
                .config(|c| c.app_rules.push(rule("game.exe", AppAction::AlwaysHide))),
            vec![Category::BlockedApp],
        ),
        (
            "notifications only drops normal-window detections",
            Case::new(vec![app()])
                .config(|c| {
                    c.app_rules
                        .push(rule("game.exe", AppAction::NotificationsOnly))
                })
                .cands(vec![cand(EMAIL_RECT, Category::Email, 0.99, Some(1))]),
            vec![],
        ),
        (
            "notifications only hides its popups",
            Case::new(vec![
                app(),
                win(2, Rect::new(100, 100, 200, 100), 0)
                    .exe("game.exe")
                    .kind(WindowKind::Popup),
            ])
            .config(|c| {
                c.app_rules
                    .push(rule("game.exe", AppAction::NotificationsOnly))
            }),
            vec![Category::SystemNotification],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn whole_window_covers_table() {
    let browser = |url: &str| {
        win(1, Rect::new(0, 0, 1200, 900), 0)
            .exe("chrome.exe")
            .url(url)
    };
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "password manager",
            Case::new(vec![win(1, SCOPE, 0).exe("1Password.exe")]),
            vec![Category::PasswordManager],
        ),
        (
            "authenticator",
            Case::new(vec![win(1, SCOPE, 0).exe("WinAuth.exe")]),
            vec![Category::TwoFactorCode],
        ),
        (
            "banking site",
            Case::new(vec![browser("https://www.paypal.com/myaccount")]),
            vec![Category::BankingSite],
        ),
        (
            "password page",
            Case::new(vec![browser("chrome://password-manager/passwords")]),
            vec![Category::PasswordManager],
        ),
        (
            "blocked site wins over banking",
            Case::new(vec![browser("https://www.paypal.com/myaccount")])
                .config(|c| c.blocked_sites.push("https://PayPal.com/".into())),
            vec![Category::BlockedSite],
        ),
        (
            "banking disabled",
            Case::new(vec![browser("https://www.paypal.com/myaccount")]).config(|c| {
                c.categories.insert(Category::BankingSite, false);
            }),
            vec![],
        ),
        (
            "ordinary page",
            Case::new(vec![browser("https://github.com/")]),
            vec![],
        ),
        (
            "credential file in editor",
            Case::new(vec![
                win(1, SCOPE, 0)
                    .exe("Code.exe")
                    .title("● .env - api - Visual Studio Code"),
            ]),
            vec![Category::CredentialFile],
        ),
        (
            "ordinary file in editor",
            Case::new(vec![
                win(1, SCOPE, 0)
                    .exe("Code.exe")
                    .title("main.rs - api - Visual Studio Code"),
            ]),
            vec![],
        ),
        (
            "toast",
            Case::new(vec![
                win(1, Rect::new(1500, 900, 400, 120), 0)
                    .exe("ShellExperienceHost.exe")
                    .kind(WindowKind::Toast),
            ]),
            vec![Category::SystemNotification],
        ),
        (
            "autofill popup",
            Case::new(vec![
                win(1, Rect::new(200, 200, 300, 200), 0)
                    .exe("chrome.exe")
                    .kind(WindowKind::AutofillPopup),
            ]),
            vec![Category::AutofillPopup],
        ),
        (
            "veil's own windows are ignored",
            Case::new(vec![
                win(1, SCOPE, 0)
                    .exe("bitwarden.exe")
                    .kind(WindowKind::VeilOwn),
                win(2, SCOPE, 1).exe("Veil.exe"),
            ]),
            vec![],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn blocked_links_table() {
    let browser = |url: &str| {
        win(1, Rect::new(0, 0, 1200, 900), 0)
            .exe("chrome.exe")
            .url(url)
    };
    let links = |list: &[&str]| {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        move |c: &mut Config| c.blocked_links = list
    };
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "blocked page",
            Case::new(vec![browser(
                "https://github.example/org/private-repo/issues",
            )])
            .config(links(&["github.example/org/private-repo"])),
            vec![Category::BlockedSite],
        ),
        (
            "other page of the same site",
            Case::new(vec![browser("https://github.example/org/public-repo")])
                .config(links(&["github.example/org/private-repo"])),
            vec![],
        ),
        (
            "dodged by case and encoding",
            Case::new(vec![browser("github.example/ORG/private%2Drepo/")])
                .config(links(&["https://github.example/org/private-repo"])),
            vec![Category::BlockedSite],
        ),
        (
            "blocked page wins over banking",
            Case::new(vec![browser("https://www.paypal.com/myaccount/summary")])
                .config(links(&["paypal.com/myaccount"])),
            vec![Category::BlockedSite],
        ),
        (
            "blocked link even when banking is off",
            Case::new(vec![browser("https://docs.example.com/d/1AbC/edit")]).config(|c| {
                c.blocked_links = vec!["docs.example.com/d/1AbC".into()];
                c.categories.insert(Category::BankingSite, false);
                c.categories.insert(Category::BlockedSite, false);
            }),
            vec![Category::BlockedSite],
        ),
        (
            "never-touch browser wins, as for sites",
            Case::new(vec![browser("https://github.example/org/private-repo")]).config(|c| {
                c.blocked_links = vec!["github.example/org/private-repo".into()];
                c.app_rules.push(rule("chrome.exe", AppAction::NeverTouch));
            }),
            vec![],
        ),
        (
            "no url yet: nothing to match",
            Case::new(vec![
                win(1, Rect::new(0, 0, 1200, 900), 0).exe("chrome.exe"),
            ])
            .config(links(&["github.example/org/private-repo"])),
            vec![],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn config_changes_recompile_links() {
    let w = win(1, Rect::new(0, 0, 800, 600), 0)
        .exe("msedge.exe")
        .url("https://mail.example.com/mail/u/1/#inbox");
    let windows = vec![w.0];
    let input = PolicyInput {
        frame: 1,
        scope: SCOPE,
        shared_window: None,
        windows: &windows,
        candidates: &[],
        manual: &[],
    };
    let mut policy = Policy::new(Config::default());
    assert!(policy.evaluate(&input).regions.is_empty());
    let mut cfg = Config::default();
    cfg.blocked_links.push("mail.example.com/mail/u/1".into());
    policy.set_config(cfg);
    assert_eq!(
        categories(&policy.evaluate(&input)),
        vec![Category::BlockedSite]
    );
    policy.set_config(Config::default());
    assert!(policy.evaluate(&input).regions.is_empty());
}

#[test]
fn private_windows_table() {
    let browser = |p: PrivateBrowsing| {
        win(1, Rect::new(0, 0, 1200, 900), 0)
            .exe("chrome.exe")
            .private(p)
    };
    let on = |c: &mut Config| c.hide_private_windows = true;
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "private window",
            Case::new(vec![browser(PrivateBrowsing::Yes)]).config(on),
            vec![Category::PrivateWindow],
        ),
        (
            "not known yet: covered until it is",
            Case::new(vec![browser(PrivateBrowsing::Unknown)]).config(on),
            vec![Category::Unverified],
        ),
        (
            "normal window",
            Case::new(vec![browser(PrivateBrowsing::No)]).config(on),
            vec![],
        ),
        (
            "option off",
            Case::new(vec![
                browser(PrivateBrowsing::Yes),
                win(2, Rect::new(1200, 0, 700, 900), 1)
                    .exe("firefox.exe")
                    .private(PrivateBrowsing::Unknown),
            ]),
            vec![],
        ),
        (
            "unknown in relaxed mode is still covered",
            Case::new(vec![browser(PrivateBrowsing::Unknown)]).config(|c| {
                on(c);
                c.strictness = Strictness::Relaxed;
            }),
            vec![Category::Unverified],
        ),
        (
            "blocked site label wins",
            Case::new(vec![
                browser(PrivateBrowsing::Yes).url("https://github.example/org/private-repo"),
            ])
            .config(|c| {
                on(c);
                c.blocked_sites.push("github.example".into());
            }),
            vec![Category::BlockedSite],
        ),
        (
            "private wins over banking",
            Case::new(vec![
                browser(PrivateBrowsing::Yes).url("https://www.paypal.com/"),
            ])
            .config(on),
            vec![Category::PrivateWindow],
        ),
        (
            "never-touch browser",
            Case::new(vec![browser(PrivateBrowsing::Yes)]).config(|c| {
                on(c);
                c.app_rules.push(rule("chrome.exe", AppAction::NeverTouch));
            }),
            vec![],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}

#[test]
fn private_window_cover_is_whole_and_not_pending() {
    let s = Case::new(vec![
        win(1, Rect::new(0, 0, 1000, 800), 1)
            .exe("chrome.exe")
            .private(PrivateBrowsing::Unknown)
            .unverified(),
        win(2, Rect::new(1000, 0, 900, 800), 2)
            .exe("chrome.exe")
            .private(PrivateBrowsing::Yes),
    ])
    .config(|c| c.hide_private_windows = true)
    .run();
    let regions: Vec<Rect> = s.regions.iter().map(|r| r.rect).collect();
    assert_eq!(
        covered_area(&regions, Rect::new(0, 0, 1000, 800)),
        1000 * 800
    );
    assert_eq!(
        covered_area(&regions, Rect::new(1000, 0, 900, 800)),
        900 * 800
    );
    // Covered whole by a region, so not left to the pending-area rules
    // (which stop covering once OCR has read a tile).
    assert_eq!(
        covered_area(&s.pending_areas, Rect::new(0, 0, 1000, 800)),
        0
    );
    // Only the known private window counts as a hidden thing.
    let counts = hidden_counts(&s.regions);
    assert_eq!(counts.get(&Category::PrivateWindow), Some(&1));
    assert_eq!(counts.get(&Category::Unverified), None);
}

#[test]
fn whole_window_cover_is_clipped_to_visible_parts() {
    let bank = win(1, Rect::new(0, 0, 1000, 800), 1)
        .exe("msedge.exe")
        .url("https://wise.com/home");
    let top = win(2, Rect::new(200, 200, 300, 300), 0);
    let s = Case::new(vec![bank, top]).run();
    let pieces: Vec<Rect> = s
        .regions
        .iter()
        .filter(|r| r.category == Category::BankingSite)
        .map(|r| r.rect)
        .collect();
    assert!(pieces.len() > 1);
    let hole = Rect::new(200, 200, 300, 300);
    assert!(pieces.iter().all(|p| !p.intersects(&hole)), "{pieces:?}");
    // Everything else of the bank window is covered.
    let total: i64 = pieces.iter().map(Rect::area).sum();
    assert_eq!(total, 1000 * 800 - 300 * 300);
    // Still one hidden thing for the badge.
    assert_eq!(
        hidden_counts(&s.regions).get(&Category::BankingSite),
        Some(&1)
    );
}

#[test]
fn occlusion_table() {
    let lower = || win(1, Rect::new(0, 0, 1000, 800), 2);
    let cases: Vec<(&str, Vec<W>, bool)> = vec![
        (
            "fully covered by higher window",
            vec![lower(), win(2, Rect::new(50, 50, 400, 200), 0)],
            false,
        ),
        (
            "partly covered",
            vec![lower(), win(2, Rect::new(50, 50, 150, 200), 0)],
            true,
        ),
        (
            "covered by two windows together",
            vec![
                lower(),
                win(2, Rect::new(50, 50, 150, 200), 0),
                win(3, Rect::new(200, 50, 200, 200), 1),
            ],
            false,
        ),
        (
            "transparent overlay never occludes",
            vec![lower(), win(2, SCOPE, 0).exe("NVIDIA Overlay.exe")],
            true,
        ),
        (
            "veil window never occludes",
            vec![lower(), win(2, SCOPE, 0).kind(WindowKind::VeilOwn)],
            true,
        ),
        (
            "lower window does not occlude",
            vec![lower(), win(2, SCOPE, 5)],
            true,
        ),
    ];
    for (name, windows, kept) in cases {
        let s = Case::new(windows)
            .cands(vec![cand(EMAIL_RECT, Category::Email, 0.9, Some(1))])
            .run();
        assert_eq!(
            s.regions.iter().any(|r| r.category == Category::Email),
            kept,
            "{name}"
        );
    }
}

#[test]
fn window_share_scope() {
    let shared = Rect::new(100, 100, 800, 600);
    let windows = || {
        vec![
            win(1, shared, 3).pid(10).exe("chrome.exe"),
            // Another app's window on top of the shared one: not in the stream.
            win(2, Rect::new(0, 0, 1920, 1080), 0).pid(20),
            // The shared window's context menu, partly outside it.
            win(3, Rect::new(850, 300, 200, 300), 1)
                .pid(10)
                .kind(WindowKind::Popup),
            // Same-process popup far away but directly above in z.
            win(4, Rect::new(1500, 900, 100, 100), 2)
                .pid(10)
                .kind(WindowKind::Popup),
            // Another process's popup near the window.
            win(5, Rect::new(150, 150, 100, 100), 0)
                .pid(30)
                .kind(WindowKind::Popup),
            // A toast: never part of a window capture.
            win(6, Rect::new(500, 500, 300, 100), 0)
                .pid(40)
                .kind(WindowKind::Toast),
        ]
    };
    let cands = vec![
        cand(Rect::new(200, 200, 100, 20), Category::Email, 0.9, Some(1)),
        cand(Rect::new(300, 300, 100, 20), Category::Phone, 0.9, Some(2)),
        cand(
            Rect::new(860, 320, 100, 20),
            Category::IpAddress,
            0.9,
            Some(3),
        ),
        cand(
            Rect::new(160, 160, 50, 20),
            Category::PersonalWord,
            0.9,
            Some(5),
        ),
    ];
    let s = Case::new(windows()).cands(cands).share(1, shared).run();
    let cats = categories(&s);
    // Kept although window 2 covers it on the desktop: window capture sees through.
    assert!(cats.contains(&Category::Email));
    // The popup's candidate is in scope (clipped to the window bounds).
    assert!(cats.contains(&Category::IpAddress));
    assert!(!cats.contains(&Category::Phone));
    assert!(!cats.contains(&Category::PersonalWord));
    assert!(!cats.contains(&Category::SystemNotification));
    assert!(s.regions.iter().all(|r| shared.contains(&r.rect)));

    // Pending areas (Balanced): the shared window's popups, never other apps.
    assert!(s.pending_areas.iter().all(|p| shared.contains(p)));
    let popup = Rect::new(850, 300, 200, 300).intersect(&shared);
    assert!(s.pending_areas.iter().any(|p| p.contains(&popup)));
}

#[test]
fn pending_areas_per_strictness() {
    let windows = || {
        vec![
            win(1, Rect::new(0, 0, 900, 1080), 3), // verified normal window
            win(2, Rect::new(900, 0, 1020, 500), 2).unverified(), // new window
            win(3, Rect::new(900, 500, 1020, 580), 4).exe("pwsh.exe"), // terminal
            win(4, Rect::new(100, 100, 200, 300), 0).kind(WindowKind::Popup), // menu over window 1
            win(5, Rect::new(10, 600, 100, 100), 1).exe("game.exe"), // never touch
        ]
    };
    let run = |s: Strictness| {
        Case::new(windows())
            .config(|c| {
                c.strictness = s;
                c.app_rules.push(rule("game.exe", AppAction::NeverTouch));
            })
            .run()
            .pending_areas
    };
    let area = |rects: &[Rect], r: Rect| covered_area(rects, r);

    let paranoid = run(Strictness::Paranoid);
    let full = SCOPE.area() - Rect::new(10, 600, 100, 100).area();
    assert_eq!(area(&paranoid, SCOPE), full);
    assert_eq!(area(&paranoid, Rect::new(10, 600, 100, 100)), 0);

    let balanced = run(Strictness::Balanced);
    assert_eq!(
        area(&balanced, Rect::new(900, 0, 1020, 500)),
        1020 * 500,
        "new window"
    );
    assert_eq!(
        area(&balanced, Rect::new(900, 500, 1020, 580)),
        1020 * 580,
        "terminal"
    );
    assert_eq!(
        area(&balanced, Rect::new(100, 100, 200, 300)),
        200 * 300,
        "popup"
    );
    assert_eq!(
        area(&balanced, Rect::new(400, 400, 100, 100)),
        0,
        "verified window"
    );
    assert_eq!(
        area(&balanced, Rect::new(10, 600, 100, 100)),
        0,
        "never touch"
    );

    let relaxed = run(Strictness::Relaxed);
    assert_eq!(
        area(&relaxed, Rect::new(100, 100, 200, 300)),
        200 * 300,
        "popup"
    );
    assert_eq!(
        area(&relaxed, Rect::new(900, 0, 1020, 500)),
        0,
        "new window"
    );
    assert_eq!(
        area(&relaxed, Rect::new(900, 500, 1020, 580)),
        0,
        "terminal"
    );
}

#[test]
fn pending_area_excludes_occluded_parts_and_covered_windows() {
    let s = Case::new(vec![
        win(1, Rect::new(0, 0, 1000, 800), 1).unverified(),
        win(2, Rect::new(0, 0, 500, 800), 0),
        win(3, Rect::new(1000, 0, 500, 500), 2)
            .exe("keepass.exe")
            .unverified(),
    ])
    .run();
    assert_eq!(covered_area(&s.pending_areas, Rect::new(0, 0, 500, 800)), 0);
    assert_eq!(
        covered_area(&s.pending_areas, Rect::new(500, 0, 500, 800)),
        500 * 800
    );
    // The password manager is covered whole, so it needs no pending area.
    assert_eq!(
        covered_area(&s.pending_areas, Rect::new(1000, 0, 500, 500)),
        0
    );
}

#[test]
fn paranoid_keeps_too_finely_cut_never_touch_apps_pending() {
    // A "never touch" app with a few windows over it: only those are pending.
    let never = |n: u32| {
        // A staircase: each window cuts what's left into three more pieces.
        let mut windows: Vec<W> = (0..n)
            .map(|i| {
                let step = i as i32;
                win(
                    100 + u64::from(i),
                    Rect::new(100 + step * 40, 100 + step * 20, 30, 10),
                    i,
                )
            })
            .collect();
        windows.push(win(1, SCOPE, n).exe("game.exe"));
        Case::new(windows)
            .config(|c| {
                c.strictness = Strictness::Paranoid;
                c.app_rules.push(rule("game.exe", AppAction::NeverTouch));
            })
            .run()
    };
    let pending = |s: &RegionSnapshot| s.pending_areas.iter().map(|r| r.area()).sum::<i64>();
    assert_eq!(pending(&never(8)), 8 * 30 * 10);
    // Too many to cut out exactly: everything stays pending rather than
    // letting windows past the limit through.
    assert_eq!(pending(&never(40)), SCOPE.area());
}

#[test]
fn manual_hides() {
    let moved = Rect::new(300, 200, 400, 300);
    let s = Case::new(vec![win(1, moved, 0), win(2, Rect::new(0, 0, 50, 50), 1)])
        .manual(vec![
            ManualHide::Window { window: 1 },
            ManualHide::Rect {
                rect: Rect::new(1800, 1000, 500, 500),
            },
            ManualHide::Element {
                window: 1,
                offset: Rect::new(10, 20, 30, 40),
            },
            ManualHide::Window { window: 99 },
        ])
        .run();
    let rects: Vec<Rect> = s
        .regions
        .iter()
        .filter(|r| r.category == Category::Manual)
        .map(|r| r.rect)
        .collect();
    // The window hide follows the window's current rect; the element inside it
    // is merged away (contained); the box is clipped to the scope.
    assert!(rects.contains(&moved));
    assert!(rects.contains(&Rect::new(1800, 1000, 120, 80)));
    assert_eq!(rects.len(), 2);

    // Element alone follows the window too.
    let s = Case::new(vec![win(1, moved, 0)])
        .manual(vec![ManualHide::Element {
            window: 1,
            offset: Rect::new(10, 20, 30, 40),
        }])
        .run();
    assert_eq!(s.regions[0].rect, Rect::new(310, 220, 30, 40));

    // Window shares: manual hides on other windows are not in the stream.
    let s = Case::new(vec![win(1, moved, 1), win(2, Rect::new(0, 0, 800, 800), 0)])
        .share(1, moved)
        .manual(vec![ManualHide::Window { window: 2 }])
        .run();
    assert!(s.regions.is_empty());
}

#[test]
fn merging_table() {
    let w = || vec![win(1, SCOPE, 0)];
    let cases: Vec<(&str, Vec<Candidate>, usize)> = vec![
        (
            "same line, overlapping, same category",
            vec![
                cand(Rect::new(100, 100, 200, 20), Category::Email, 0.9, Some(1)),
                cand(Rect::new(250, 100, 200, 20), Category::Email, 0.9, Some(1)),
            ],
            1,
        ),
        (
            "different categories stay separate",
            vec![
                cand(Rect::new(100, 100, 200, 20), Category::Email, 0.9, Some(1)),
                cand(Rect::new(250, 100, 200, 20), Category::Phone, 0.9, Some(1)),
            ],
            2,
        ),
        (
            "contained in another region",
            vec![
                cand(
                    Rect::new(100, 100, 400, 200),
                    Category::PrivateKey,
                    0.9,
                    Some(1),
                ),
                cand(Rect::new(150, 150, 50, 20), Category::Email, 0.9, Some(1)),
            ],
            1,
        ),
        (
            "diagonal overlap would over-cover: kept apart",
            vec![
                cand(Rect::new(0, 0, 300, 300), Category::Email, 0.9, Some(1)),
                cand(Rect::new(290, 290, 300, 300), Category::Email, 0.9, Some(1)),
            ],
            2,
        ),
        (
            "touching but not overlapping",
            vec![
                cand(Rect::new(0, 0, 100, 20), Category::Email, 0.9, Some(1)),
                cand(Rect::new(100, 0, 100, 20), Category::Email, 0.9, Some(1)),
            ],
            2,
        ),
    ];
    for (name, cands, n) in cases {
        let s = Case::new(w()).cands(cands.clone()).run();
        assert_eq!(s.regions.len(), n, "{name}: {:?}", s.regions);
        // Merging never uncovers anything.
        let before: Vec<Rect> = cands.iter().map(|c| c.rect).collect();
        let after: Vec<Rect> = s.regions.iter().map(|r| r.rect).collect();
        for r in &before {
            assert_eq!(covered_area(&after, *r), r.area(), "{name}");
        }
    }
}

#[test]
fn hidden_counts_per_category() {
    let region = |rect: Rect, category: Category| Region {
        rect,
        category,
        source: CandidateSource::Ocr,
        window: None,
    };
    let regions = vec![
        region(Rect::new(0, 0, 100, 20), Category::Email),
        region(Rect::new(0, 100, 100, 20), Category::Email),
        // Two pieces of one clipped window.
        region(Rect::new(500, 0, 100, 50), Category::BankingSite),
        region(Rect::new(500, 50, 40, 50), Category::BankingSite),
        region(Rect::new(0, 500, 100, 100), Category::Unverified),
    ];
    let counts = hidden_counts(&regions);
    assert_eq!(counts.get(&Category::Email), Some(&2));
    assert_eq!(counts.get(&Category::BankingSite), Some(&1));
    assert_eq!(counts.get(&Category::Unverified), None);
    assert_eq!(hidden_total(&regions), 3);
    assert_eq!(hidden_total(&[]), 0);
}

#[test]
fn subtract_never_loses_coverage_when_capped() {
    let base = Rect::new(0, 0, 1000, 1000);
    // Many tiny holes: pieces exceed the cap and the rest is kept covered.
    let holes: Vec<Rect> = (0..200)
        .map(|i| Rect::new((i % 20) * 50, (i / 20) * 50, 10, 10))
        .collect();
    let pieces = subtract(base, holes.iter().copied());
    assert!(!pieces.is_empty());
    let mut area: i64 = pieces.iter().map(Rect::area).sum();
    // Pieces are disjoint, and never cover less than base minus all holes.
    area += holes.iter().map(Rect::area).sum::<i64>();
    assert!(area >= base.area());
}

#[test]
fn everyday_apps_and_sites_table() {
    let browser = |url: &str| {
        win(1, Rect::new(0, 0, 1200, 900), 0)
            .exe("chrome.exe")
            .url(url)
    };
    let app = |exe: &str, title: &str| win(1, SCOPE, 0).exe(exe).title(title);
    let cases: Vec<(&str, Case, Vec<Category>)> = vec![
        (
            "whatsapp web",
            Case::new(vec![browser("https://web.whatsapp.com/")]),
            vec![Category::ChatMessages],
        ),
        (
            "instagram dms, not the feed",
            Case::new(vec![browser("https://www.instagram.com/direct/inbox/")]),
            vec![Category::ChatMessages],
        ),
        (
            "instagram feed",
            Case::new(vec![browser("https://www.instagram.com/")]),
            vec![],
        ),
        (
            "telegram desktop",
            Case::new(vec![app("Telegram.exe", "Telegram")]),
            vec![Category::ChatMessages],
        ),
        (
            "signal desktop",
            Case::new(vec![app("Signal.exe", "Signal")]),
            vec![Category::ChatMessages],
        ),
        (
            "gmail",
            Case::new(vec![browser("https://mail.google.com/mail/u/0/#inbox")]),
            vec![Category::EmailInbox],
        ),
        (
            "outlook on the web, not its calendar",
            Case::new(vec![browser(
                "https://outlook.live.com/calendar/0/view/week",
            )]),
            vec![],
        ),
        (
            "classic and new outlook, thunderbird",
            Case::new(vec![
                app("OUTLOOK.EXE", "Inbox - Outlook"),
                win(2, SCOPE, 1).exe("olk.exe"),
                win(3, SCOPE, 2).exe("thunderbird.exe"),
            ]),
            vec![Category::EmailInbox],
        ),
        (
            "gmail installed as an app: no address bar, title only",
            Case::new(vec![
                win(1, SCOPE, 0)
                    .exe("chrome.exe")
                    .title("Inbox (4) - someone@example.com - Gmail"),
            ]),
            vec![Category::EmailInbox],
        ),
        (
            "a page about gmail with a known url",
            Case::new(vec![
                browser("https://example.com/gmail-tips").title("Inbox - x - Gmail"),
            ]),
            vec![],
        ),
        (
            "phone link",
            Case::new(vec![app("PhoneExperienceHost.exe", "Phone Link")]),
            vec![Category::PhoneMirror],
        ),
        (
            "authenticator mirrored by phone link stays a 2fa code",
            Case::new(vec![app(
                "PhoneExperienceHost.exe",
                "Microsoft Authenticator",
            )]),
            vec![Category::TwoFactorCode],
        ),
        (
            "steam main window stays visible",
            Case::new(vec![app("steamwebhelper.exe", "Steam")]),
            vec![],
        ),
        (
            "battle.net login window",
            Case::new(vec![app("Battle.net.exe", "Battle.net Login")]),
            vec![Category::GameAccount],
        ),
        (
            "steam guard stays a 2fa code",
            Case::new(vec![app(
                "steam.exe",
                "Steam Guard - Computer Authorization",
            )]),
            vec![Category::TwoFactorCode],
        ),
        (
            "riot account page",
            Case::new(vec![browser("https://account.riotgames.com/")]),
            vec![Category::GameAccount],
        ),
        (
            "steam account details",
            Case::new(vec![browser("https://store.steampowered.com/account/")]),
            vec![Category::GameAccount],
        ),
        (
            "steam store page",
            Case::new(vec![browser("https://store.steampowered.com/app/570/")]),
            vec![],
        ),
        (
            "hosted checkout",
            Case::new(vec![browser("https://checkout.stripe.com/c/pay/cs_test_x")]),
            vec![Category::CheckoutPage],
        ),
        (
            "any shop's checkout",
            Case::new(vec![browser("https://shop.example.com/checkout/payment")]),
            vec![Category::CheckoutPage],
        ),
        (
            "paypal checkout is banking first, checkout when banking is off",
            Case::new(vec![browser("https://www.paypal.com/checkoutnow?token=x")]).config(|c| {
                c.categories.insert(Category::BankingSite, false);
            }),
            vec![Category::CheckoutPage],
        ),
        (
            "google account chooser",
            Case::new(vec![browser(
                "https://accounts.google.com/v3/signin/accountchooser",
            )]),
            vec![Category::BrowserAccount],
        ),
        (
            "chrome profile page",
            Case::new(vec![browser("chrome://settings/people")]),
            vec![Category::BrowserAccount],
        ),
        (
            "earlier covers win: a blocked chat site",
            Case::new(vec![browser("https://web.whatsapp.com/")])
                .config(|c| c.blocked_sites.push("whatsapp.com".into())),
            vec![Category::BlockedSite],
        ),
        (
            "switched off",
            Case::new(vec![
                browser("https://web.whatsapp.com/"),
                win(2, Rect::new(1200, 0, 700, 900), 1).exe("OUTLOOK.EXE"),
            ])
            .config(|c| {
                c.categories.insert(Category::ChatMessages, false);
                c.categories.insert(Category::EmailInbox, false);
            }),
            vec![],
        ),
        (
            "never touch wins",
            Case::new(vec![app("Telegram.exe", "Telegram")]).config(|c| {
                c.app_rules
                    .push(rule("telegram.exe", AppAction::NeverTouch))
            }),
            vec![],
        ),
    ];
    for (name, case, want) in cases {
        assert_eq!(categories(&case.run()), want, "{name}");
    }
}
