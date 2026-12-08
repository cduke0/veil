use std::cell::Cell;

use veil_core::Rect;

use super::*;

#[test]
fn picker_ids_parse() {
    assert_eq!(parse_id("screen:0:0"), Some(Source::Screen(0)));
    assert_eq!(parse_id("screen:2:0"), Some(Source::Screen(2)));
    assert_eq!(parse_id("screen:1"), Some(Source::Screen(1)));
    assert_eq!(parse_id("window:131330:0"), Some(Source::Window(131330)));
    assert_eq!(parse_id("window:131330"), Some(Source::Window(131330)));
    assert_eq!(parse_id("window:131330:-1"), Some(Source::Window(131330)));
}

#[test]
fn anything_else_is_refused() {
    for bad in [
        "",
        "screen",
        "screen:",
        "screen:x:0",
        "screen:-1:0",
        "screen:0:x",
        "screen:0:0:0",
        "window:0:0",
        "window:12 :0",
        "screen-handle:65537",
        "monitor:0:0",
        "WINDOW:5:0",
        "window:99999999999999999999999:0",
    ] {
        assert_eq!(parse_id(bad), None, "{bad:?}");
    }
    let long = format!("window:{}:0", "1".repeat(80));
    assert_eq!(parse_id(&long), None);
}

#[test]
fn the_box_is_the_cards_shape_within_bounds() {
    assert_eq!(thumb_box(384), (384, 216));
    assert_eq!(thumb_box(320), (320, 180));
    assert_eq!(thumb_box(0), (MIN_WIDTH, MIN_WIDTH * 9 / 16));
    assert_eq!(thumb_box(10_000), (MAX_WIDTH, MAX_WIDTH * 9 / 16));
}

#[test]
fn pictures_shrink_to_fit_and_keep_their_shape() {
    // 16:9 screens fill the box.
    assert_eq!(fit_within(3840, 2160, 384, 216), (384, 216));
    assert_eq!(fit_within(2560, 1440, 384, 216), (384, 216));
    // Wider than 16:9: width-bound.
    assert_eq!(fit_within(3440, 1440, 384, 216), (384, 161));
    // Portrait: height-bound.
    assert_eq!(fit_within(1080, 1920, 384, 216), (122, 216));
    // Small windows are never blown up.
    assert_eq!(fit_within(300, 200, 384, 216), (300, 200));
    // Degenerate sizes still give a picture.
    assert_eq!(fit_within(0, 0, 384, 216), (1, 1));
    assert_eq!(fit_within(100_000, 1, 384, 216), (384, 1));
    assert_eq!(fit_within(1, 100_000, 384, 216), (1, 216));
}

#[test]
fn the_visible_window_is_cropped_out_of_the_drawn_one() {
    // Windows 11: 7 px invisible borders left, right and bottom.
    let window = Rect::new(93, 50, 1214, 807);
    let frame = Rect::new(100, 50, 1200, 800);
    assert_eq!(
        visible_part(window, frame),
        Some(Rect::new(7, 0, 1200, 800))
    );
    // No DWM frame: the whole window.
    assert_eq!(
        visible_part(window, window),
        Some(Rect::new(0, 0, 1214, 807))
    );
    // A frame poking outside is clamped to what was drawn.
    let wide = Rect::new(80, 40, 1300, 900);
    assert_eq!(visible_part(window, wide), Some(Rect::new(0, 0, 1214, 807)));
    // Negative desktop coordinates (a monitor left of the main one).
    let left = Rect::new(-1927, 100, 1934, 1047);
    let left_frame = Rect::new(-1920, 100, 1920, 1040);
    assert_eq!(
        visible_part(left, left_frame),
        Some(Rect::new(7, 0, 1920, 1040))
    );
    // Nothing in common.
    assert_eq!(visible_part(window, Rect::new(5000, 0, 10, 10)), None);
    assert_eq!(visible_part(window, Rect::new(100, 50, 0, 800)), None);
}

#[test]
fn one_flat_colour_is_blank() {
    assert!(looks_blank(&[]));
    assert!(looks_blank(&[0, 0, 0, 0].repeat(64)));
    assert!(looks_blank(&[0, 0, 0, 255].repeat(64)));
    // The 4th byte doesn't count.
    let mut px = [10u8, 20, 30, 0].repeat(64);
    px[7] = 255;
    assert!(looks_blank(&px));
    // One pixel off is a picture.
    let mut px = [0u8, 0, 0, 0].repeat(64);
    px[200] = 1;
    assert!(!looks_blank(&px));
}

#[test]
fn jpegs_become_data_urls() {
    let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0xFF, 0xD9];
    let url = data_url(&jpeg);
    let b64 = url.strip_prefix("data:image/jpeg;base64,").unwrap();
    assert_eq!(b64, "/9j/4AAQ/9k=");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap(),
        jpeg
    );
    assert_eq!(data_url(&[]), "data:image/jpeg;base64,");
}

#[test]
fn ids_are_deduplicated_trimmed_and_capped() {
    let ids = vec![
        "screen:0:0".to_string(),
        " ".to_string(),
        "window:5:0".to_string(),
        "screen:0:0".to_string(),
        " window:5:0 ".to_string(),
        "window:6:0".to_string(),
    ];
    assert_eq!(
        normalize_ids(ids),
        vec!["screen:0:0", "window:5:0", "window:6:0"]
    );
    let many: Vec<String> = (1..=200).map(|i| format!("window:{i}:0")).collect();
    let kept = normalize_ids(many);
    assert_eq!(kept.len(), MAX_IDS);
    assert_eq!(kept[0], "window:1:0");
}

/// Answers from a script and records what it was asked.
struct Fake {
    asked: Vec<(Source, (u32, u32))>,
}

impl Grabber for Fake {
    fn grab(&mut self, source: Source, max: (u32, u32)) -> Result<Vec<u8>, Miss> {
        self.asked.push((source, max));
        match source {
            Source::Screen(0) => Ok(vec![1, 2, 3]),
            Source::Screen(_) => Err(Miss::Gone),
            Source::Window(1) => Err(Miss::Minimized),
            Source::Window(2) => Err(Miss::Hidden),
            Source::Window(3) => Err(Miss::Protected),
            Source::Window(4) => Err(Miss::Blank),
            Source::Window(_) => Ok(vec![9]),
        }
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn every_id_gets_a_picture_or_null() {
    let mut fake = Fake { asked: Vec::new() };
    let asked = ids(&[
        "screen:0:0",
        "window:1:0",
        "window:2:0",
        "window:3:0",
        "window:4:0",
        "window:7:0",
        "screen:9:0",
        "nonsense",
    ]);
    let (thumbs, stats) = run(&asked, 384, &mut fake, || false);
    let got: Vec<(&str, bool)> = thumbs
        .iter()
        .map(|t| (t.id.as_str(), t.image.is_some()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("screen:0:0", true),
            ("window:1:0", false),
            ("window:2:0", false),
            ("window:3:0", false),
            ("window:4:0", false),
            ("window:7:0", true),
            ("screen:9:0", false),
            ("nonsense", false),
        ]
    );
    assert_eq!(
        thumbs[0].image.as_deref(),
        Some("data:image/jpeg;base64,AQID")
    );
    assert_eq!(
        stats,
        Stats {
            made: 2,
            missed: 6,
            skipped: 0,
            minimized: 1,
            hidden: 1,
            protected: 1,
            failed: 1,
        }
    );
    // Unknown ids never reach the grabber; the rest get the card-shaped box.
    assert_eq!(fake.asked.len(), 7);
    assert!(fake.asked.iter().all(|(_, max)| *max == (384, 216)));
}

#[test]
fn a_call_stops_when_its_time_is_up() {
    let mut fake = Fake { asked: Vec::new() };
    let asked = ids(&["window:7:0", "window:8:0", "window:9:0", "window:10:0"]);
    let calls = Cell::new(0);
    let (thumbs, stats) = run(&asked, 384, &mut fake, || {
        calls.set(calls.get() + 1);
        calls.get() > 2
    });
    // Two made; the other two are left out, so the picker keeps theirs.
    assert_eq!(
        thumbs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec!["window:7:0", "window:8:0"]
    );
    assert_eq!(stats.made, 2);
    assert_eq!(stats.skipped, 2);
    assert_eq!(fake.asked.len(), 2);
}

#[test]
fn debug_output_never_shows_the_picture() {
    let t = Thumbnail {
        id: "window:7:0".into(),
        image: Some("data:image/jpeg;base64,SECRETPIXELS".into()),
    };
    let shown = format!("{t:?}");
    assert!(!shown.contains("SECRETPIXELS"), "{shown}");
    assert!(shown.contains("image_len"));
}

#[test]
fn only_one_call_runs_at_a_time() {
    let first = BusyGuard::take().expect("free at first");
    assert!(BusyGuard::take().is_none());
    drop(first);
    assert!(BusyGuard::take().is_some());
}

#[test]
fn nothing_asked_is_nothing_done() {
    assert_eq!(capture(Vec::new(), 384), Ok(Vec::new()));
    assert_eq!(capture(ids(&["", "  "]), 384), Ok(Vec::new()));
}
