//! File Explorer's folder paths and recent files (`file_paths`): the window
//! tracker covers the band above the content (tabs, address bar, search box)
//! and Home's recent files. Opens Explorer on an empty scratch folder and on
//! Home for a moment, then closes both windows. Nothing on screen is read:
//! only window classes and rects.
//!
//! Manual: `cargo test -p veil-sense --test explorer_paths -- --ignored --test-threads=1`.
#![cfg(windows)]

use std::time::{Duration, Instant};

use veil_core::config::Config;
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};
use veil_core::{Category, Rect};
use veil_sense::{Sense, SenseUpdate};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

const HOME: &str = "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}";

struct Seen {
    windows: Vec<WindowInfo>,
    live: Vec<Candidate>,
}

/// Read updates until `ok` holds for the latest window list and window
/// candidates, within `ms`.
fn wait_for(
    rx: &crossbeam_channel::Receiver<SenseUpdate>,
    seen: &mut Seen,
    ms: u64,
    ok: impl Fn(&Seen) -> bool,
) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(SenseUpdate::Windows(list)) => seen.windows = list,
            Ok(SenseUpdate::Live {
                source: CandidateSource::Window,
                candidates,
            }) => seen.live = candidates,
            _ => {}
        }
        if ok(seen) {
            return true;
        }
    }
    false
}

fn explorer_windows(seen: &Seen) -> Vec<&WindowInfo> {
    seen.windows
        .iter()
        .filter(|w| w.app.exe == "explorer.exe" && w.app.class == "CabinetWClass")
        .collect()
}

fn path_covers(seen: &Seen, id: u64) -> Vec<Rect> {
    seen.live
        .iter()
        .filter(|c| c.window == Some(id) && c.category == Category::FilePaths)
        .map(|c| c.rect)
        .collect()
}

fn close(id: u64) {
    unsafe {
        let _ = PostMessageW(
            Some(HWND(id as usize as *mut _)),
            WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Open `target` in Explorer and return the new window, once the tracker
/// lists it with its path covers.
fn open(
    rx: &crossbeam_channel::Receiver<SenseUpdate>,
    seen: &mut Seen,
    target: &str,
    want_covers: usize,
) -> (WindowInfo, Vec<Rect>) {
    let before: Vec<u64> = explorer_windows(seen).iter().map(|w| w.id).collect();
    // The launcher hands the folder to the running shell and exits (with
    // exit code 1 even when it worked).
    let _ = std::process::Command::new("explorer.exe")
        .arg(target)
        .status();
    let found = wait_for(rx, seen, 15_000, |s| {
        explorer_windows(s)
            .iter()
            .any(|w| !before.contains(&w.id) && path_covers(s, w.id).len() >= want_covers)
    });
    let w = explorer_windows(seen)
        .into_iter()
        .find(|w| !before.contains(&w.id))
        .cloned();
    if let Some(w) = &w {
        // Settle: the first snapshot may come before the window's children.
        std::thread::sleep(Duration::from_millis(800));
        wait_for(rx, seen, 500, |_| false);
        let covers = path_covers(seen, w.id);
        assert!(found, "explorer window covered ({} covers)", covers.len());
        return (w.clone(), covers);
    }
    panic!("no new explorer window");
}

#[test]
#[ignore = "opens File Explorer windows on the desktop for a moment"]
fn explorer_paths_and_home_are_covered() {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let folder = std::env::temp_dir().join(format!("Veil path test {}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("scratch folder");

    let mut config = Config::default();
    config.scanning.uia = false;
    config.scanning.ocr = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");
    sense.set_scope(Some(Rect::new(-20_000, -20_000, 40_000, 40_000)), None);
    let mut seen = Seen {
        windows: Vec::new(),
        live: Vec::new(),
    };
    wait_for(&rx, &mut seen, 1_500, |s| !s.windows.is_empty());

    // A folder: one band from the window's top down to the content.
    let (w, covers) = open(&rx, &mut seen, &folder.to_string_lossy(), 1);
    close(w.id);
    assert_eq!(covers.len(), 1, "a folder gets the path band only");
    let band = covers[0];
    assert_eq!((band.x, band.y, band.w), (w.rect.x, w.rect.y, w.rect.w));
    assert!(
        band.h >= 40 && band.h <= w.rect.h / 2,
        "band height {} in a {} px window",
        band.h,
        w.rect.h
    );

    // Home: the band and the recent files.
    let (home, covers) = open(&rx, &mut seen, HOME, 2);
    close(home.id);
    assert!(covers.len() >= 2, "home gets the band and its content");
    let content = covers[1];
    assert!(content.y >= covers[0].bottom(), "content below the band");
    assert!(content.area() > home.rect.area() / 4, "most of the window");

    sense.stop();
    let _ = std::fs::remove_dir(&folder);
}
