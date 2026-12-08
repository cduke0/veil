//! QR codes end to end through `Sense`: a frame with a synthetic login code
//! gives a `login_qr` candidate in its OCR update, and a frame that carries
//! only part of a code covers its finders and asks for the area again.
//! Skips (passes with a note) when no Windows OCR language is installed:
//! codes are found in the OCR round.
#![cfg(windows)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use qrcode::types::Color;
use qrcode::{EcLevel, QrCode};
use veil_core::clock::now_ms;
use veil_core::config::Config;
use veil_core::frame::{AnalysisFrame, CpuImage};
use veil_core::{Category, Rect};
use veil_sense::{CHECK_OCR, Sense, SenseUpdate};

/// A fake Discord login code: the real prefix, a made-up fingerprint.
const FAKE_LOGIN: &str = "https://discord.com/ra/FAKE-fingerprint_0123456789abcdefghijklmnopq";
const MODULE: u32 = 4;
const QUIET: u32 = 4;

/// A white screen with the code's top-left quiet zone at `at`. Returns the
/// code's own rect.
fn screen_with_code(w: u32, h: u32, at: (u32, u32)) -> (CpuImage, Rect) {
    let code = QrCode::with_error_correction_level(FAKE_LOGIN, EcLevel::M).expect("encode");
    let n = code.width() as u32;
    let colors = code.to_colors();
    let mut img = CpuImage::filled(w, h, [255, 255, 255, 255]);
    for my in 0..n {
        for mx in 0..n {
            if colors[(my * n + mx) as usize] == Color::Dark {
                for y in 0..MODULE {
                    for x in 0..MODULE {
                        let px = at.0 + (QUIET + mx) * MODULE + x;
                        let py = at.1 + (QUIET + my) * MODULE + y;
                        img.set_pixel(px, py, [0, 0, 0, 255]);
                    }
                }
            }
        }
    }
    let side = (n * MODULE) as i32;
    let rect = Rect::new(
        (at.0 + QUIET * MODULE) as i32,
        (at.1 + QUIET * MODULE) as i32,
        side,
        side,
    );
    (img, rect)
}

fn crop(img: &CpuImage, r: Rect) -> CpuImage {
    let mut out = CpuImage::new(r.w as u32, r.h as u32);
    for y in 0..r.h {
        for x in 0..r.w {
            out.set_pixel(
                x as u32,
                y as u32,
                img.pixel((x + r.x) as u32, (y + r.y) as u32),
            );
        }
    }
    out
}

fn frame(id: u64, area: Rect, image: CpuImage) -> AnalysisFrame {
    AnalysisFrame {
        frame: id,
        captured_ms: now_ms(),
        area,
        dirty: Vec::new(),
        paced: Vec::new(),
        image: Arc::new(image),
        kind: Default::default(),
    }
}

/// Updates until `done` says so, or the time runs out.
fn wait_for(
    rx: &crossbeam_channel::Receiver<SenseUpdate>,
    secs: u64,
    mut done: impl FnMut(&SenseUpdate) -> bool,
) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(secs) {
        if let Ok(u) = rx.recv_timeout(Duration::from_millis(100))
            && done(&u)
        {
            return true;
        }
    }
    false
}

#[test]
fn codes_are_found_in_the_ocr_round_and_partial_ones_read_again() {
    // Only the OCR path: UIA off so other apps aren't touched.
    let mut config = Config::default();
    config.scanning.uia = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");
    let mut ocr_ok = None;
    wait_for(&rx, 15, |u| {
        if let SenseUpdate::Health(checks) = u
            && let Some(c) = checks.iter().find(|c| c.id == CHECK_OCR)
        {
            ocr_ok = Some(c.ok);
        }
        ocr_ok.is_some()
    });
    if ocr_ok != Some(true) {
        eprintln!("skipping QR test: OCR not available");
        sense.stop();
        return;
    }

    let (screen, code) = screen_with_code(1000, 700, (300, 150));
    let whole = Rect::new(0, 0, 1000, 700);
    sense.set_scope(Some(whole), None);

    // The whole screen changed: the code is found and read.
    sense.submit_frame(frame(7, whole, screen.clone()));
    let mut found = None;
    assert!(
        wait_for(&rx, 20, |u| {
            if let SenseUpdate::Ocr {
                frame: 7,
                candidates,
                ..
            } = u
            {
                found = Some(candidates.clone());
                true
            } else {
                false
            }
        }),
        "an OCR update for frame 7"
    );
    let found = found.unwrap_or_default();
    let login: Vec<_> = found
        .iter()
        .filter(|c| c.category == Category::LoginQr)
        .collect();
    assert_eq!(login.len(), 1, "{found:?}");
    assert!(login[0].rect.contains(&code));
    assert!(login[0].confidence >= 0.9);
    assert!(sense.stats().qr_codes >= 1);

    // Only a band through the code's top finders came back (a strip a
    // scroll revealed): its finders are covered and the area asked for.
    let band = Rect::new(0, code.y - 20, 1000, 70);
    sense.submit_frame(frame(8, band, crop(&screen, band)));
    let mut checking = Vec::new();
    let mut again = Vec::new();
    wait_for(&rx, 20, |u| {
        match u {
            SenseUpdate::Ocr {
                frame: 8,
                candidates,
                ..
            } => checking.extend(
                candidates
                    .iter()
                    .filter(|c| c.category == Category::Unverified)
                    .map(|c| c.rect),
            ),
            SenseUpdate::ReadAgain(areas) => again.extend(areas.iter().copied()),
            _ => {}
        }
        !again.is_empty()
    });
    assert_eq!(checking.len(), 2, "both top finders: {checking:?}");
    assert_eq!(again.len(), 1);
    assert!(again[0].contains(&code), "{again:?}");
    assert!(whole.contains(&again[0]));
    sense.stop();
}
