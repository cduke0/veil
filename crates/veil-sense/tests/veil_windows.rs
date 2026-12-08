//! The window tracker reports Veil's own windows and the windows above them
//! (`SenseUpdate::VeilWindows`), for the highlight overlay. Real windows on
//! the desktop for a moment; synthetic, empty windows only.
//!
//! Manual: `cargo test -p veil-sense --test veil_windows -- --ignored`.
#![cfg(windows)]

use std::time::{Duration, Instant};

use veil_core::Rect;
use veil_core::config::Config;
use veil_core::scene::ScreenLayer;
use veil_sense::{Sense, SenseUpdate};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_HIDE,
    SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

fn window(r: Rect) -> HWND {
    unsafe {
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Veil stack test"),
            WS_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            None,
            None,
            None,
            None,
        )
        .expect("window");
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        h
    }
}

fn id(h: HWND) -> u64 {
    h.0 as usize as u64
}

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The first stack report that satisfies `ok`, within `ms`.
fn wait_for(
    rx: &crossbeam_channel::Receiver<SenseUpdate>,
    ms: u64,
    ok: impl Fn(&[ScreenLayer]) -> bool,
) -> Option<Vec<ScreenLayer>> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        pump();
        if let Ok(SenseUpdate::VeilWindows(stack)) = rx.recv_timeout(Duration::from_millis(20))
            && ok(&stack)
        {
            return Some(stack);
        }
    }
    None
}

#[test]
#[ignore = "opens windows on the desktop for a moment"]
fn tracker_reports_veil_windows_and_what_covers_them() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // A stand-in for one of Veil's windows, a window above it that hides
    // part of it, and one above it elsewhere that doesn't matter.
    let veil_at = Rect::new(120, 140, 320, 200);
    let veil = window(veil_at);
    let over = window(Rect::new(360, 200, 200, 100));
    let far = window(Rect::new(900, 600, 120, 80));
    pump();

    let mut config = Config::default();
    config.scanning.uia = false;
    config.scanning.ocr = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");
    // Veil's own windows are the engine's to say (here: the stand-in).
    sense.set_own_windows(vec![id(veil)]);
    sense.set_scope(Some(Rect::new(0, 0, 1920, 1080)), None);

    let stack = wait_for(&rx, 3_000, |s| s.iter().any(|l| l.id == id(veil)))
        .expect("a stack with the Veil window");
    let pos = |h: HWND| stack.iter().position(|l| l.id == id(h));
    let v = pos(veil).expect("listed");
    assert!(stack[v].veil, "marked as Veil's");
    assert_eq!(stack[v].rect, veil_at, "its visible bounds");
    let o = pos(over).expect("the window over it is listed");
    assert!(!stack[o].veil);
    assert!(o < v, "topmost first");
    assert_eq!(pos(far), None, "windows that don't overlap it are left out");

    // Hidden: it drops out (own-process changes are seen at the next
    // resync, about a second).
    unsafe {
        let _ = ShowWindow(veil, SW_HIDE);
    }
    assert!(
        wait_for(&rx, 3_000, |s| !s.iter().any(|l| l.id == id(veil))).is_some(),
        "a hidden Veil window leaves the stack"
    );

    sense.stop();
    unsafe {
        let _ = DestroyWindow(veil);
        let _ = DestroyWindow(over);
        let _ = DestroyWindow(far);
    }
}
