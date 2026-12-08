//! End to end: real Windows OCR, layout and detectors over renders of the
//! practice sheet (`app/public/practice-sheet.html`, all fake data) and over
//! made-up prose. Every private item must be covered and nothing else.
//! Skips (passes with a note) when no Windows OCR language is installed.
//!
//! The fixtures are grayscale browser screenshots of the sheet: light at
//! 1280 px wide, dark at 900 px, and light at 1280 px with 125% scaling
//! (1600 px). Re-render them when the sheet's layout changes.
#![cfg(windows)]

use veil_core::config::Config;
use veil_core::detect::{DetectorSet, LayoutDetection, TextContext, TextLayout, TextOrigin};
use veil_core::frame::CpuImage;
use veil_core::{Category, Rect};
use veil_sense::SenseError;
use veil_sense::synthetic::{self, TextSpec};

fn ocr_or_skip(img: &CpuImage) -> Option<TextLayout> {
    match veil_sense::ocr_image(img, (0, 0)) {
        Ok(layout) => Some(layout),
        Err(SenseError::Unsupported(msg)) => {
            eprintln!("skipping OCR test: {msg}");
            None
        }
        Err(e) => panic!("OCR failed: {e}"),
    }
}

fn detect(layout: &TextLayout) -> Vec<LayoutDetection> {
    let ctx = TextContext {
        origin: TextOrigin::Ocr,
        app: None,
        code_like: false,
    };
    DetectorSet::new(&Config::default()).scan_layout(layout, &ctx)
}

fn load_png(name: &str) -> CpuImage {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let file = std::fs::File::open(&path).expect("fixture");
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().expect("png header");
    let mut buf = vec![0; reader.output_buffer_size().expect("png size")];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let channels = info.color_type.samples();
    let mut img = CpuImage::new(info.width, info.height);
    for y in 0..info.height as usize {
        for x in 0..info.width as usize {
            let s = &buf[y * info.line_size + x * channels..];
            let (r, g, b) = match channels {
                1 | 2 => (s[0], s[0], s[0]),
                _ => (s[0], s[1], s[2]),
            };
            let d = y * img.stride as usize + x * 4;
            img.data[d..d + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    img
}

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// What the sheet shows, as word boxes in the light 1280 px render.
fn private_items() -> Vec<(&'static str, Category, Vec<Rect>)> {
    use Category::*;
    vec![
        ("email", Email, vec![r(792, 207, 193, 14)]),
        (
            "phone",
            Phone,
            vec![
                r(865, 244, 13, 11),
                r(885, 244, 33, 13),
                r(923, 244, 62, 11),
            ],
        ),
        (
            "address, through the town and postcode",
            StreetAddress,
            vec![
                r(716, 282, 24, 11),
                r(745, 282, 67, 14),
                r(816, 282, 52, 13),
                r(873, 281, 74, 15),
                r(952, 282, 33, 11),
            ],
        ),
        (
            "card number",
            PaymentCard,
            vec![
                r(463, 400, 34, 11),
                r(501, 400, 34, 11),
                r(539, 400, 34, 11),
                r(577, 400, 34, 11),
            ],
        ),
        ("card expiry", PaymentCard, vec![r(574, 438, 37, 12)]),
        ("CVV", PaymentCard, vec![r(588, 475, 23, 11)]),
        ("BSB", BankAccount, vec![r(929, 400, 56, 11)]),
        (
            "account number",
            BankAccount,
            vec![r(917, 438, 31, 11), r(953, 438, 32, 11)],
        ),
        ("IBAN", BankAccount, vec![r(775, 475, 210, 11)]),
        ("Stripe key", ApiKey, vec![r(742, 591, 244, 12)]),
        ("GitHub token", ApiKey, vec![r(680, 627, 306, 15)]),
        ("AWS key id", ApiKey, vec![r(832, 664, 154, 11)]),
        (
            "OpenSSH key, header to footer",
            PrivateKey,
            vec![
                r(307, 716, 220, 10),
                r(307, 734, 493, 14),
                r(306, 754, 473, 10),
                r(307, 773, 206, 10),
            ],
        ),
        (
            "recovery phrase, all twelve words",
            SeedPhrase,
            vec![
                r(317, 886, 52, 10),
                r(425, 885, 54, 15),
                r(535, 885, 31, 12),
                r(317, 913, 37, 10),
                r(426, 913, 37, 10),
                r(535, 913, 45, 10),
                r(317, 940, 45, 10),
                r(426, 940, 60, 10),
                r(535, 940, 45, 10),
                r(324, 967, 38, 10),
                r(434, 967, 44, 10),
                r(543, 967, 60, 10),
            ],
        ),
        (
            "sign-in code",
            TwoFactorCode,
            vec![r(831, 893, 22, 11), r(859, 893, 25, 11)],
        ),
        ("IP address", IpAddress, vec![r(714, 931, 92, 11)]),
    ]
}

/// Prose, headings and form labels: nothing may cover them.
fn plain_text() -> Vec<(&'static str, Rect)> {
    vec![
        ("title", r(328, 24, 153, 18)),
        ("subtitle", r(329, 50, 611, 14)),
        ("CONTACT CARD", r(295, 134, 101, 8)),
        ("Name label", r(296, 169, 36, 10)),
        ("Email label", r(296, 206, 31, 11)),
        ("Phone label", r(296, 244, 38, 10)),
        ("Home label", r(296, 282, 37, 10)),
        ("CARD", r(295, 365, 36, 8)),
        ("Number label", r(296, 400, 50, 10)),
        ("Expires label", r(296, 437, 42, 14)),
        ("CVV label", r(295, 475, 26, 10)),
        ("BANK", r(670, 365, 35, 8)),
        ("BSB label", r(669, 399, 24, 12)),
        ("Account label", r(669, 438, 51, 10)),
        ("IBAN label", r(670, 475, 29, 10)),
        ("KEYS AND TOKENS", r(296, 559, 120, 8)),
        ("Stripe label", r(296, 593, 35, 14)),
        ("GitHub label", r(295, 629, 43, 11)),
        ("AWS label", r(295, 666, 29, 10)),
        ("RECOVERY PHRASE", r(296, 860, 121, 8)),
        ("SIGN-IN CODE", r(669, 860, 92, 8)),
        ("Your verification code is", r(669, 893, 155, 11)),
        ("Server label", r(669, 930, 42, 12)),
        ("NOTIFICATIONS", r(295, 1042, 102, 10)),
        ("notifications hint", r(296, 1070, 681, 14)),
        ("TRY YOUR OWN WORDS", r(295, 1154, 156, 8)),
        ("try-it prose", r(295, 1182, 413, 13)),
        ("input placeholder", r(308, 1220, 64, 14)),
    ]
}

fn center(r: &Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// OCR and scan one render. `dx` and `scale` map the 1280 px light layout
/// onto it.
fn check_sheet(name: &str, dx: i32, scale: f32) {
    let img = load_png(name);
    let Some(layout) = ocr_or_skip(&img) else {
        return;
    };
    let found = detect(&layout);
    let map = |b: &Rect| {
        let s = |v: i32| (v as f32 * scale).round() as i32;
        Rect::new(s(b.x + dx), s(b.y), s(b.w), s(b.h))
    };
    let items = private_items();
    let mut missing = Vec::new();
    for (what, category, boxes) in &items {
        let covered = |b: &Rect| {
            let (x, y) = center(&map(b));
            found
                .iter()
                .filter(|d| d.category == *category)
                .any(|d| d.rects.iter().any(|r| r.contains_point(x, y)))
        };
        let uncovered = boxes.iter().filter(|b| !covered(b)).count();
        if uncovered > 0 {
            missing.push(format!("{what} ({uncovered} of {} words)", boxes.len()));
        }
    }
    let summary: Vec<String> = found
        .iter()
        .map(|d| format!("{:?} {} {:.2}", d.category, d.detector, d.confidence))
        .collect();
    assert!(
        missing.is_empty(),
        "{name}: missed {missing:?}; found {summary:?}"
    );

    // Nothing over prose, headings or labels.
    for (what, b) in plain_text() {
        let b = map(&b);
        let hit: Vec<String> = found
            .iter()
            .filter(|d| d.rects.iter().any(|r| r.intersects(&b)))
            .map(|d| format!("{:?} {}", d.category, d.detector))
            .collect();
        assert!(hit.is_empty(), "{name}: {what} covered by {hit:?}");
    }
    // And no detection anywhere else.
    for d in &found {
        for rect in &d.rects {
            let expected = items.iter().any(|(_, category, boxes)| {
                *category == d.category && boxes.iter().any(|b| map(b).intersects(rect))
            });
            assert!(
                expected,
                "{name}: unexpected {:?} {} at {rect:?}",
                d.category, d.detector
            );
        }
    }
}

#[test]
fn practice_sheet_light_1280() {
    check_sheet("practice-sheet-1280.png", 0, 1.0);
}

#[test]
fn practice_sheet_dark_900() {
    check_sheet("practice-sheet-dark-900.png", -190, 1.0);
}

#[test]
fn practice_sheet_at_125_percent() {
    check_sheet("practice-sheet-1280-125pct.png", 0, 1.25);
}

#[test]
fn prose_ui_and_code_stay_clear() {
    let sans = [
        "We went live this evening and the test suite passed everywhere.",
        "Rotate the cw dial by 90 degrees, then press Begin to start.",
        "Your private key never leaves this computer, so keep a backup.",
        "Recovery phrase words are shown once; write them on paper.",
        "Call us on weekdays between 9 and 5 about your account.",
        "The meeting moved to room 203 on level 4 at 10:30 tomorrow.",
        "Version 2.0.1 shipped on 12 March with 34 fixes and a new logo.",
        "Click Account, then Settings, then Security to manage your keys.",
        "Evergreen Terrace is where the family in the cartoon lives.",
        "A able about above absent: the dictionary starts like this.",
    ];
    let mono = [
        "fn test_live_reload() { let gh = github_client(); }",
        "const SK_LIVE_PREFIX = 'sk_live_'; // never log keys",
        "if begin < end { private_key_path = None; }",
    ];
    let mut runs = Vec::new();
    let mut y = 16;
    for (i, line) in sans.iter().enumerate() {
        runs.push(TextSpec::new(line, 20, y, if i % 2 == 0 { 15 } else { 13 }));
        y += 28;
    }
    for line in mono {
        runs.push(TextSpec::new(line, 20, y, 14).mono());
        y += 28;
    }
    // Form rows with a big gap between label and value, like settings
    // pages.
    for (label, value) in [
        ("Password", "Last changed 3 days ago"),
        ("Recovery phrase", "Not set up"),
        ("Two-factor code", "Use an authenticator app"),
        ("Private key", "Stored in your keychain"),
    ] {
        runs.push(TextSpec::new(label, 20, y, 14));
        runs.push(TextSpec::new(value, 520, y, 14));
        y += 28;
    }
    for dark in [false, true] {
        let img = synthetic::render_text(820, y as u32 + 16, &runs, dark);
        let Some(layout) = ocr_or_skip(&img) else {
            return;
        };
        let found: Vec<String> = detect(&layout)
            .iter()
            .map(|d| format!("{:?} {} {:.2}", d.category, d.detector, d.confidence))
            .collect();
        assert!(found.is_empty(), "dark={dark}: {found:?}");
    }
}

#[test]
fn underscored_code_lines_are_read() {
    // Windows OCR drops whole lines of Cascadia Mono with two or more
    // underscores; the refinement pass reads them with the underscores
    // painted out and puts them back.
    let lines = [
        "my_variable_name = load_config()",
        "STRIPE_SECRET_KEY=from_the_vault",
    ];
    let runs: Vec<TextSpec> = lines
        .iter()
        .enumerate()
        .map(|(i, t)| TextSpec {
            font: "Cascadia Mono",
            ..TextSpec::new(t, 20, 20 + i as i32 * 30, 14)
        })
        .collect();
    let img = synthetic::render_text(420, 90, &runs, false);
    let Some(layout) = ocr_or_skip(&img) else {
        return;
    };
    for t in lines {
        let first = t.split(' ').next().unwrap_or(t);
        let first = first.split('=').next().unwrap_or(first);
        assert!(
            synthetic::layout_contains(&layout, first),
            "{first} not read"
        );
    }
}
