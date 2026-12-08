//! UI Automation covers in a throwaway Chrome profile: a link that carries a
//! reset token covers the address bar only (`private_link`), and the profile
//! menu is covered whole (`browser_account`). The link is a fake one on
//! 127.0.0.1 (nothing leaves the PC); the profile is a scratch folder,
//! deleted afterwards. Sensing is scoped to that one window, with OCR and
//! app text off.
//!
//! Manual: `cargo test -p veil-sense --test browser_accounts -- --ignored --test-threads=1`.
//! Needs Chrome installed; skipped (passes) when it isn't.
#![cfg(windows)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use veil_core::config::Config;
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};
use veil_core::{Category, Rect};
use veil_sense::{Sense, SenseUpdate};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ClassNamePropertyId,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;
use windows::core::BSTR;

const LINK: &str = "http://127.0.0.1:9/reset-password/FAKEa1b2c3d4e5f6g7h8i9";

fn chrome() -> Option<PathBuf> {
    [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

struct Seen {
    windows: Vec<WindowInfo>,
    uia: Vec<Candidate>,
}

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
                source: CandidateSource::Uia,
                candidates,
            }) => seen.uia = candidates,
            _ => {}
        }
        if ok(seen) {
            return true;
        }
    }
    false
}

fn covers(seen: &Seen, category: Category) -> Vec<Candidate> {
    seen.uia
        .iter()
        .filter(|c| c.category == category)
        .cloned()
        .collect()
}

/// The avatar button's rect, through UI Automation (structure only).
fn avatar_button(window: u64) -> Option<Rect> {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = automation
            .ElementFromHandle(windows::Win32::Foundation::HWND(window as usize as *mut _))
            .ok()?;
        let cond = automation
            .CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &VARIANT::from(BSTR::from("AvatarToolbarButton")),
            )
            .ok()?;
        let button = root.FindFirst(TreeScope_Descendants, &cond).ok()?;
        let r = button.CurrentBoundingRectangle().ok()?;
        Some(Rect::from_ltrb(r.left, r.top, r.right, r.bottom))
    }
}

fn click(x: i32, y: i32) {
    let input = |flags| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        let _ = SetCursorPos(x, y);
        SendInput(
            &[input(MOUSEEVENTF_LEFTDOWN), input(MOUSEEVENTF_LEFTUP)],
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[test]
#[ignore = "opens a throwaway Chrome window and clicks its profile button"]
fn private_link_and_profile_menu_are_covered() {
    let Some(chrome) = chrome() else {
        eprintln!("Chrome isn't installed; skipped");
        return;
    };
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let profile = std::env::temp_dir().join(format!("veil-chrome-test-{}", std::process::id()));
    std::fs::create_dir_all(&profile).expect("scratch profile");

    let mut config = Config::default();
    config.scanning.ocr = false;
    config.scanning.read_app_text = false;
    let (tx, rx) = crossbeam_channel::unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");
    sense.set_scope(Some(Rect::new(-20_000, -20_000, 40_000, 40_000)), None);
    let mut seen = Seen {
        windows: Vec::new(),
        uia: Vec::new(),
    };
    wait_for(&rx, &mut seen, 1_500, |s| !s.windows.is_empty());
    let before: Vec<u64> = seen.windows.iter().map(|w| w.id).collect();

    let mut child = std::process::Command::new(&chrome)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--new-window",
            "--window-position=80,80",
            "--window-size=1000,700",
            LINK,
        ])
        .spawn()
        .expect("chrome starts");

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let is_new_chrome = |w: &WindowInfo| {
            w.app.exe == "chrome.exe" && !before.contains(&w.id) && w.rect.w >= 600
        };
        assert!(
            wait_for(&rx, &mut seen, 20_000, |s| s
                .windows
                .iter()
                .any(is_new_chrome)),
            "the chrome window shows"
        );
        let win = seen
            .windows
            .iter()
            .find(|w| is_new_chrome(w))
            .cloned()
            .expect("window");
        // Only that window (and its process's popups) is looked at.
        sense.set_scope(Some(win.rect), Some(win.id));

        // The link carries a reset token: the address bar is covered, not
        // the page.
        assert!(
            wait_for(&rx, &mut seen, 15_000, |s| !covers(
                s,
                Category::PrivateLink
            )
            .is_empty()),
            "the address bar is covered"
        );
        let bar = covers(&seen, Category::PrivateLink)[0].rect;
        assert!(
            bar.y >= win.rect.y && bar.bottom() <= win.rect.y + 160,
            "in the toolbar"
        );
        assert!(
            bar.h <= 80 && bar.w >= win.rect.w / 4,
            "the bar, not the page: {bar:?}"
        );

        // The profile menu is covered whole.
        let avatar = avatar_button(win.id).expect("avatar button");
        click(avatar.x + avatar.w / 2, avatar.y + avatar.h / 2);
        assert!(
            wait_for(&rx, &mut seen, 10_000, |s| !covers(
                s,
                Category::BrowserAccount
            )
            .is_empty()),
            "the profile menu is covered"
        );
        let menu = covers(&seen, Category::BrowserAccount)[0].clone();
        let popup = seen
            .windows
            .iter()
            .find(|w| Some(w.id) == menu.window)
            .expect("the menu's window");
        assert_eq!(menu.rect, popup.rect, "the whole popup");
        assert_ne!(popup.id, win.id);
    }));

    sense.stop();
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &child.id().to_string()])
        .output();
    let _ = child.wait();
    std::thread::sleep(Duration::from_millis(1500));
    let _ = std::fs::remove_dir_all(&profile);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
