//! OCR on synthetic GDI-rendered images of fake data. Skips (passes with a
//! note) when no Windows OCR language is installed.
#![cfg(windows)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use veil_core::Rect;
use veil_core::clock::now_ms;
use veil_core::config::Config;
use veil_core::frame::AnalysisFrame;
use veil_sense::synthetic::{
    self, FAKE_CARD, FAKE_EMAIL, TextSpec, fake_data_image, layout_contains,
};
use veil_sense::{CHECK_OCR, Sense, SenseError, SenseUpdate};

fn ocr_or_skip(
    img: &veil_core::frame::CpuImage,
    origin: (i32, i32),
) -> Option<veil_core::detect::TextLayout> {
    match veil_sense::ocr_image(img, origin) {
        Ok(layout) => Some(layout),
        Err(SenseError::Unsupported(msg)) => {
            eprintln!("skipping OCR test: {msg}");
            None
        }
        Err(e) => panic!("OCR failed: {e}"),
    }
}

#[test]
fn reads_fake_private_data() {
    let (img, _) = fake_data_image(18, false);
    let Some(layout) = ocr_or_skip(&img, (100, 200)) else {
        return;
    };
    assert!(layout_contains(&layout, FAKE_EMAIL), "email not read");
    assert!(layout_contains(&layout, FAKE_CARD), "card number not read");
    // Rects are desktop pixels: offset by the origin and inside the image.
    let area = Rect::new(100, 200, img.width as i32, img.height as i32);
    for w in layout.lines.iter().flat_map(|l| &l.words) {
        assert!(area.contains(&w.rect), "word rect outside the image");
    }
}

#[test]
fn reads_small_ui_text_and_dark_mode() {
    let (img, _) = fake_data_image(13, true);
    let Some(layout) = ocr_or_skip(&img, (0, 0)) else {
        return;
    };
    assert!(
        layout_contains(&layout, FAKE_EMAIL),
        "small dark email not read"
    );
}

#[test]
fn lines_come_out_in_reading_order() {
    let runs = [
        TextSpec::new("alpha bravo", 20, 20, 20),
        TextSpec::new("charlie delta", 20, 60, 20),
        TextSpec::new("echo foxtrot", 20, 100, 20),
    ];
    let img = synthetic::render_text(400, 140, &runs, false);
    let Some(layout) = ocr_or_skip(&img, (0, 0)) else {
        return;
    };
    let lines: Vec<String> = synthetic::layout_lines(&layout)
        .into_iter()
        .map(|l| l.to_lowercase())
        .collect();
    let pos = |needle: &str| lines.iter().position(|l| l.contains(needle));
    let (a, c, e) = (pos("alpha"), pos("charlie"), pos("echo"));
    assert!(a.is_some() && c.is_some() && e.is_some(), "lines missing");
    assert!(a < c && c < e, "lines out of order");
}

#[test]
fn wide_image_is_tiled_and_deduplicated() {
    // Wider than the engine's max dimension: forces column tiles.
    let runs = [
        TextSpec::new(FAKE_EMAIL, 40, 30, 22),
        TextSpec::new("middle marker text", 2300, 30, 22),
        TextSpec::new(FAKE_CARD, 4600, 30, 22),
    ];
    let img = synthetic::render_text(5200, 90, &runs, false);
    let Some(layout) = ocr_or_skip(&img, (0, 0)) else {
        return;
    };
    assert!(layout_contains(&layout, FAKE_EMAIL));
    assert!(layout_contains(&layout, FAKE_CARD));
    let markers = layout
        .lines
        .iter()
        .flat_map(|l| &l.words)
        .filter(|w| w.text.eq_ignore_ascii_case("marker"))
        .count();
    assert_eq!(markers, 1, "overlap word reported {markers} times");
}

#[test]
fn sense_pipeline_reports_analyzed_area() {
    // Only the OCR path: UIA off so other apps aren't touched.
    let mut config = Config::default();
    config.scanning.uia = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");

    // Wait for OCR health.
    let started = Instant::now();
    let mut ocr_ok = None;
    while ocr_ok.is_none() && started.elapsed() < Duration::from_secs(15) {
        if let Ok(SenseUpdate::Health(checks)) = rx.recv_timeout(Duration::from_millis(100))
            && let Some(c) = checks.iter().find(|c| c.id == CHECK_OCR)
        {
            ocr_ok = Some(c.ok);
        }
    }
    if ocr_ok != Some(true) {
        eprintln!("skipping pipeline test: OCR not available");
        sense.stop();
        return;
    }

    let (img, _) = fake_data_image(16, false);
    let area = Rect::new(0, 0, img.width as i32, img.height as i32);
    sense.set_scope(Some(area), None);
    sense.submit_frame(AnalysisFrame {
        frame: 7,
        captured_ms: now_ms(),
        area,
        dirty: Vec::new(),
        paced: Vec::new(),
        image: Arc::new(img),
        kind: Default::default(),
    });

    let started = Instant::now();
    let mut analyzed_area = None;
    while analyzed_area.is_none() && started.elapsed() < Duration::from_secs(20) {
        if let Ok(SenseUpdate::Ocr {
            frame, analyzed, ..
        }) = rx.recv_timeout(Duration::from_millis(100))
        {
            assert_eq!(frame, 7);
            analyzed_area = Some(analyzed);
        }
    }
    let analyzed = analyzed_area.expect("an OCR update for the frame");
    assert_eq!(analyzed, vec![area]);
    assert!(sense.stats().ocr_words > 0);
    let age = now_ms().saturating_sub(sense.heartbeat_ms());
    assert!(age < 2000, "heartbeat stale by {age} ms");
    sense.stop();
}
