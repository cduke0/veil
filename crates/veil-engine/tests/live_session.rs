//! End-to-end runs of the real engine with real capture and sensing,
//! sandboxed with VEIL_HOME. Ignored by default because they capture and OCR
//! this desktop (on-device only), briefly hold the global hotkeys, and the
//! detection test shows a small window of obviously fake data on screen.
//!
//! cargo test -p veil-engine --test live_session -- --ignored --nocapture --test-threads=1

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use veil_engine::ipc::pipe::PipeClient;
use veil_engine::paths::EnginePaths;
use veil_engine::winutil::Event;
use veil_protocol::EngineInfo;

const EXE: &str = env!("CARGO_BIN_EXE_veil-engine");

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A sandboxed engine plus a connected, authenticated client. Kills the
/// engine if a test fails half-way.
struct Engine {
    child: Child,
    paths: EnginePaths,
    pipe: PipeClient,
    next: u64,
    _dir: Dir,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // VEIL_TEST_KEEP_LOGS=<dir>: keep the engine's logs (no screen
        // content in them) for a closer look.
        if let Some(keep) = std::env::var_os("VEIL_TEST_KEEP_LOGS")
            && let Ok(entries) = std::fs::read_dir(&self.paths.logs)
        {
            let _ = std::fs::create_dir_all(&keep);
            for e in entries.flatten() {
                let _ = std::fs::copy(e.path(), Path::new(&keep).join(e.file_name()));
            }
        }
    }
}

fn read_info(path: &Path, timeout: Duration) -> Option<EngineInfo> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(info) = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<EngineInfo>(&b).ok())
        {
            return Some(info);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

impl Engine {
    fn start(tag: &str) -> Self {
        let dir = Dir(std::env::temp_dir()
            .join("veil-engine-tests")
            .join(format!("{tag}-{}", veil_engine::random_hex(6))));
        std::fs::create_dir_all(&dir.0).unwrap();
        let paths = EnginePaths::under(&dir.0);
        // VEIL_TEST_LOG_LEVEL: e.g. "info,veil_sense=trace".
        let level = std::env::var("VEIL_TEST_LOG_LEVEL").unwrap_or_else(|_| "info".into());
        let child = Command::new(EXE)
            .args(["--log-level", &level])
            .env("VEIL_HOME", &dir.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn veil-engine");
        let info = read_info(&paths.engine_info, Duration::from_secs(20)).expect("engine.json");
        let mut engine = Engine {
            child,
            paths,
            pipe: PipeClient::connect(&info.pipe).expect("connect"),
            next: 0,
            _dir: dir,
        };
        engine.call(
            "hello",
            json!({"token": info.token, "client": "test", "clientVersion": "0", "protocolVersion": 1}),
        );
        engine
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.pipe
            .send_line(&json!({"id": id, "method": method, "params": params}).to_string())
            .unwrap();
        loop {
            let line = self
                .pipe
                .recv_line(Duration::from_secs(20))
                .expect("response");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id {
                assert_eq!(v["ok"], true, "{method} failed: {}", v["error"]);
                return v["result"].clone();
            }
        }
    }

    fn status_line(status: &Value) -> String {
        format!(
            "state={} failsafe={} fps={:.0} latencyMs={:.0} hidden={} byCategory={}",
            status["state"],
            status["failsafe"],
            status["fps"].as_f64().unwrap_or(0.0),
            status["latencyMs"].as_f64().unwrap_or(0.0),
            status["hiddenCount"],
            status["byCategory"]
        )
    }

    /// Clean shutdown, then print the log's warnings and errors (logs never
    /// carry screen content).
    fn shutdown(mut self) {
        Event::signal_named(&self.paths.shutdown_event_name()).expect("signal shutdown");
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(20)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let status = self.child.try_wait().unwrap().expect("engine exited");
        assert!(status.success());
        if let Ok(entries) = std::fs::read_dir(&self.paths.logs) {
            for e in entries.flatten() {
                let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                for line in text
                    .lines()
                    .filter(|l| l.contains("WARN") || l.contains("ERROR"))
                {
                    println!("log: {line}");
                }
            }
        }
    }
}

#[test]
#[ignore = "captures and OCRs this desktop; run by hand"]
fn standalone_session_on_primary_monitor() {
    let mut e = Engine::start("live");
    let sources = e.call("sources.list", json!({}));
    let monitors = sources["monitors"].as_array().expect("monitors");
    let primary = monitors
        .iter()
        .find(|m| m["primary"] == true)
        .or(monitors.first())
        .expect("a monitor");
    let source_id = primary["sourceId"].as_str().unwrap().to_string();
    println!(
        "sources: {} monitors, {} windows; sharing {source_id}",
        monitors.len(),
        sources["windows"].as_array().map_or(0, Vec::len)
    );

    let started = e.call(
        "session.start",
        json!({"realSourceId": source_id, "context": {"kind": "standalone"}}),
    );
    assert!(started["sessionId"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(
        started["outputSourceId"]
            .as_str()
            .is_some_and(|s| s.starts_with("window:"))
    );
    println!("started: output {}", started["outputSourceId"]);

    // Let capture, sensing and the policy run for a while.
    let mut last = Value::Null;
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(750));
        last = e.call("status.get", json!({}));
        println!("status: {}", Engine::status_line(&last));
    }
    assert_eq!(last["state"], "live");
    assert_eq!(
        last["failsafe"], false,
        "watchdog engaged during a quiet run"
    );
    assert_eq!(last["sessionKind"], "standalone");

    let health = e.call("health.check", json!({}));
    for check in health["checks"].as_array().unwrap() {
        println!(
            "health: {} ok={} {}",
            check["id"], check["ok"], check["message"]
        );
    }

    e.call("session.stop", json!({}));
    assert_eq!(e.call("status.get", json!({}))["state"], "idle");
    e.shutdown();
}

/// Shows a small window with fake private data, shares exactly that window,
/// and checks the engine finds and hides it.
#[test]
#[ignore = "shows a test window and OCRs it; run by hand"]
fn hides_fake_private_data_in_a_shared_window() {
    let window = fake_window::FakeWindow::show();
    let mut e = Engine::start("detect");
    let source_id = format!("window:{}:0", window.hwnd);
    let started = e.call(
        "session.start",
        json!({"realSourceId": source_id, "context": {"kind": "standalone"}}),
    );
    println!("started: output {}", started["outputSourceId"]);

    let mut last = Value::Null;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        std::thread::sleep(Duration::from_millis(750));
        last = e.call("status.get", json!({}));
        println!("status: {}", Engine::status_line(&last));
        let cats = &last["byCategory"];
        if !cats["email"].is_null() && !cats["payment_card"].is_null() && !cats["phone"].is_null() {
            break;
        }
    }
    assert_eq!(last["state"], "live");
    let cats = &last["byCategory"];
    for cat in ["email", "payment_card", "phone"] {
        assert!(
            cats[cat].as_u64().is_some_and(|n| n > 0),
            "expected {cat} to be hidden, got {cats}"
        );
    }
    e.call("session.stop", json!({}));
    e.shutdown();
    drop(window);
}

/// A plain top-level window that paints fake private data with GDI.
mod fake_window {
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
        DEFAULT_CHARSET, DEFAULT_PITCH, DeleteObject, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        TextOutW,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, MSG,
        PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE, ShowWindow,
        TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
        WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, w};

    /// Obviously fake: an example.com address, a Visa test number and a
    /// phone number reserved for fiction. (Windows OCR drops lines of "1111"
    /// runs, so the 4111 test card isn't used.)
    const LINES: &[&str] = &[
        "Contact",
        "test.user@example.com",
        "Card number",
        "4012 8888 8888 1881",
        "Phone",
        "+61 491 570 156",
    ];

    pub struct FakeWindow {
        pub hwnd: usize,
        thread: Option<JoinHandle<()>>,
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    let brush = CreateSolidBrush(COLORREF(0x00FF_FFFF));
                    FillRect(dc, &rc, brush);
                    let _ = DeleteObject(brush.into());
                    SetBkMode(dc, TRANSPARENT);
                    SetTextColor(dc, COLORREF(0x0020_2020));
                    let face = HSTRING::from("Segoe UI");
                    let font = CreateFontW(
                        -28,
                        0,
                        0,
                        0,
                        FW_NORMAL.0 as i32,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET,
                        OUT_DEFAULT_PRECIS,
                        CLIP_DEFAULT_PRECIS,
                        CLEARTYPE_QUALITY,
                        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                        &face,
                    );
                    let old = SelectObject(dc, font.into());
                    for (i, line) in LINES.iter().enumerate() {
                        let wide: Vec<u16> = line.encode_utf16().collect();
                        let _ = TextOutW(dc, 32, 24 + i as i32 * 50, &wide);
                    }
                    SelectObject(dc, old);
                    let _ = DeleteObject(font.into());
                    let _ = EndPaint(hwnd, &ps);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }

    impl FakeWindow {
        pub fn show() -> Self {
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::spawn(move || unsafe {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                    lpszClassName: w!("VeilLiveTestData"),
                    ..Default::default()
                };
                RegisterClassExW(&wc);
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    w!("VeilLiveTestData"),
                    w!("Veil live test (fake data)"),
                    WS_OVERLAPPEDWINDOW,
                    120,
                    120,
                    640,
                    380,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("test window");
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = tx.send(hwnd.0 as usize);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
            let hwnd = rx.recv().expect("window created");
            // Let it paint and the window tracker see it.
            std::thread::sleep(std::time::Duration::from_millis(500));
            Self {
                hwnd,
                thread: Some(thread),
            }
        }
    }

    impl Drop for FakeWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// Scrolls a window of fake text (with fake private data) and measures, on
/// Veil's real output, whether the covers stay on the private text while it
/// moves and how long they take to line up again once it stops.
///
/// Each output frame is grabbed with Windows.Graphics.Capture. The window
/// paints its scroll offset as a small binary marker in a fixed header, so
/// every output frame says which content position it shows; the test knows
/// where each private item's ink is at that position and counts how much of
/// it is covered (solid magenta covers, no labels).
#[test]
#[ignore = "shows a scrolling test window and OCRs it; run by hand"]
fn covers_follow_scrolling_text_and_settle_after_it_stops() {
    use scroller::{Analysis, Scroller};

    let window = Scroller::show();
    let mut e = Engine::start("scroll");
    let mut config = e.call("config.get", json!({}));
    config["style"]["kind"] = json!("solid");
    config["style"]["color"] = json!("#ff00ff");
    config["style"]["label"] = json!(false);
    config["viewer"]["preview"] = json!(false);
    config["viewer"]["highlights"] = json!(false);
    e.call("config.set", json!({ "config": config }));

    let source_id = format!("window:{}:0", window.hwnd());
    let started = e.call(
        "session.start",
        json!({"realSourceId": source_id, "context": {"kind": "standalone"}}),
    );
    let output: u64 = started["outputHwnd"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .expect("outputHwnd");
    let mut grab = veil_capture::testkit::WindowGrabber::new(output).expect("grab output");
    let a = Analysis::new(&window);
    window.set_blink(true);

    // Initial detection: every visible private item covered.
    let start = Instant::now();
    let mut ready = false;
    let (mut frames, mut decoded) = (0, 0);
    let mut last = None;
    while start.elapsed() < Duration::from_secs(20) && !ready {
        std::thread::sleep(Duration::from_millis(20));
        for f in grab.frames().unwrap() {
            frames += 1;
            if let Some(m) = a.measure(&f.image) {
                decoded += 1;
                ready = m.offset == 0 && !m.cover.is_empty() && m.all_covered();
                last = Some(m);
            }
        }
    }
    assert!(
        ready,
        "private items were never all covered at rest ({frames} frames, {decoded} decoded, last {last:?})"
    );
    println!("initial detection after {} ms", start.elapsed().as_millis());

    // (from, to, px per frame, caret blinking) at ~60 frames a second, then
    // a quiet hold. The last one leaves the screen fully static afterwards.
    let moves = [(0, 480, 6, true), (480, 120, 9, true), (120, 360, 3, false)];
    let mut ok = true;
    let mut moving_ok = true;
    for (from, to, step, blink) in moves {
        window.set_blink(blink);
        let mut samples = Vec::new();
        let mut offset = from;
        let mut next = Instant::now();
        while offset != to {
            offset = if to > from {
                (offset + step).min(to)
            } else {
                (offset - step).max(to)
            };
            window.set_offset(offset);
            next += Duration::from_micros(16_667);
            while Instant::now() < next {
                for f in grab.frames().unwrap() {
                    if let Some(m) = a.measure(&f.image) {
                        samples.push((f.at, m));
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let stopped = Instant::now();
        while stopped.elapsed() < Duration::from_millis(3000) {
            for f in grab.frames().unwrap() {
                if let Some(m) = a.measure(&f.image) {
                    samples.push((f.at, m));
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let report = scroller::report(&samples, from, to, stopped);
        println!(
            "scroll {from}->{to} by {step}px/frame ({}): {report}",
            if blink {
                "caret blinking"
            } else {
                "static after"
            }
        );
        ok &= report.settled_ms.is_some_and(|ms| ms <= 1500);
        // Covers follow the text while it moves (only lines scrolling into
        // view haven't been read yet). Without motion tracking this was
        // 2-28%.
        moving_ok &= report.frames_moving == 0 || report.moving_mean_cover >= 0.6;
    }

    let status = e.call("status.get", json!({}));
    println!("status: {}", Engine::status_line(&status));
    e.call("session.stop", json!({}));
    drop(grab);
    e.shutdown();
    drop(window);
    assert!(
        ok,
        "covers did not line up with the text soon after scrolling stopped"
    );
    assert!(
        moving_ok,
        "covers did not follow the text while it scrolled"
    );
}

/// A window of fake text that scrolls on request (see the scroll test).
mod scroller {
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::Instant;

    use veil_core::Rect;
    use veil_core::frame::CpuImage;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CLEARTYPE_QUALITY,
        CLIP_DEFAULT_PRECIS, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
        CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect, HDC,
        HFONT, IntersectClipRect, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY,
        SelectClipRgn, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
        GetMessageW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE,
        ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WNDCLASSEXW,
        WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, w};

    pub const CLIENT_W: i32 = 820;
    pub const CLIENT_H: i32 = 600;
    /// Fixed header with the offset marker; text scrolls below it.
    pub const VIEW_TOP: i32 = 48;
    const LINE_H: i32 = 44;
    const TEXT_X: i32 = 28;
    const FONT_PX: i32 = 26;
    const MARK_BITS: usize = 12;

    /// Filler plus obviously fake private data (example addresses, card test
    /// numbers, phone numbers reserved for fiction).
    const LINES: &[&str] = &[
        "Release notes for the spring update",
        "The garden path was quiet in the morning",
        "test.user@example.com",
        "Remember to water the tomatoes twice",
        "Bring the blue folder to the meeting",
        "4012 8888 8888 1881",
        "The train left a little after nine",
        "Lunch is at the corner bakery today",
        "+61 491 570 156",
        "The river was calm and the sky was grey",
        "Chapter three covers the second draft",
        "jane.doe@example.org",
        "Plant the seeds after the last frost",
        "The library closes early on Fridays",
        "4242 4242 4242 4242",
        "A short walk helps after a long call",
        "Pack a spare charger for the trip",
        "+61 491 570 159",
        "The bus was late again this morning",
        "Water boils faster with the lid on",
        "sam.smith@example.net",
        "Sort the photos by month and year",
        "The cat slept on the warm windowsill",
        "4012 8888 8888 1881",
        "Fold the towels before the guests arrive",
        "Check the tyre pressure on Sunday",
        "test.user@example.com",
        "The bakery sells bread until noon",
        "Call the plumber about the kitchen tap",
        "+61 491 570 156",
        "The museum is free on the first Monday",
        "Return the library books by Thursday",
        "jane.doe@example.org",
        "The concert starts at half past seven",
        "Buy stamps on the way to the station",
        "The end of the sample text",
    ];

    fn is_private(line: &str) -> bool {
        line.contains('@') || line.chars().filter(|c| c.is_ascii_digit()).count() >= 9
    }

    static OFFSET: AtomicI32 = AtomicI32::new(0);
    /// A caret-like bar in the header that blinks while enabled, so the
    /// screen is never fully static (like a text field with focus).
    static BLINK: AtomicBool = AtomicBool::new(false);
    static BLINK_ON: AtomicBool = AtomicBool::new(false);

    fn font() -> HFONT {
        let face = HSTRING::from("Segoe UI");
        unsafe {
            CreateFontW(
                -FONT_PX,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                &face,
            )
        }
    }

    fn text(dc: HDC, x: i32, y: i32, s: &str) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let _ = TextOutW(dc, x, y, &wide);
        }
    }

    fn fill(dc: HDC, r: RECT, rgb: u32) {
        unsafe {
            let b = CreateSolidBrush(COLORREF(rgb));
            FillRect(dc, &r, b);
            let _ = DeleteObject(b.into());
        }
    }

    /// Paint everything for `offset` into `dc` (client coordinates).
    fn paint(dc: HDC, offset: i32) {
        unsafe {
            fill(
                dc,
                RECT {
                    left: 0,
                    top: 0,
                    right: CLIENT_W,
                    bottom: CLIENT_H,
                },
                0x00FF_FFFF,
            );
            // Marker: sync square, 12 offset bits, sync square.
            for i in 0..MARK_BITS + 2 {
                let on = i == 0 || i == MARK_BITS + 1 || (offset >> (i - 1)) & 1 == 1;
                if on {
                    let x = 12 + i as i32 * 14;
                    fill(
                        dc,
                        RECT {
                            left: x,
                            top: 16,
                            right: x + 10,
                            bottom: 26,
                        },
                        0,
                    );
                }
            }
            if BLINK_ON.load(Ordering::SeqCst) {
                fill(
                    dc,
                    RECT {
                        left: 600,
                        top: 14,
                        right: 602,
                        bottom: 30,
                    },
                    0,
                );
            }
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x0020_2020));
            let f = font();
            let old = SelectObject(dc, f.into());
            IntersectClipRect(dc, 0, VIEW_TOP, CLIENT_W, CLIENT_H);
            for (i, line) in LINES.iter().enumerate() {
                let y = VIEW_TOP + 8 + i as i32 * LINE_H - offset;
                if y > -LINE_H && y < CLIENT_H {
                    text(dc, TEXT_X, y, line);
                }
            }
            SelectClipRgn(dc, None);
            SelectObject(dc, old);
            let _ = DeleteObject(f.into());
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                WM_ERASEBKGND => LRESULT(1),
                WM_PAINT => {
                    // Double buffered: every frame shows one whole offset.
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut ps);
                    let mem = CreateCompatibleDC(Some(dc));
                    let bmp = CreateCompatibleBitmap(dc, CLIENT_W, CLIENT_H);
                    let old = SelectObject(mem, bmp.into());
                    paint(mem, OFFSET.load(Ordering::SeqCst));
                    let _ = BitBlt(dc, 0, 0, CLIENT_W, CLIENT_H, Some(mem), 0, 0, SRCCOPY);
                    SelectObject(mem, old);
                    let _ = DeleteObject(bmp.into());
                    let _ = DeleteDC(mem);
                    let _ = EndPaint(hwnd, &ps);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
    }

    /// Ink box (client coordinates at offset 0) of every private line.
    fn private_ink() -> Vec<Rect> {
        let (w, h) = (CLIENT_W, LINE_H);
        let mut out = Vec::new();
        unsafe {
            let mem = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp =
                CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).expect("dib");
            let old = SelectObject(mem, bmp.into());
            let f = font();
            let oldf = SelectObject(mem, f.into());
            SetBkMode(mem, TRANSPARENT);
            SetTextColor(mem, COLORREF(0x0020_2020));
            for (i, line) in LINES.iter().enumerate() {
                if !is_private(line) {
                    continue;
                }
                fill(
                    mem,
                    RECT {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    },
                    0x00FF_FFFF,
                );
                text(mem, TEXT_X, 8, line);
                let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
                let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                for y in 0..h {
                    for x in 0..w {
                        let p = &px[((y * w + x) * 4) as usize..][..3];
                        if p.iter().any(|&c| c < 160) {
                            x0 = x0.min(x);
                            y0 = y0.min(y);
                            x1 = x1.max(x + 1);
                            y1 = y1.max(y + 1);
                        }
                    }
                }
                if x1 > x0 {
                    let top = VIEW_TOP + i as i32 * LINE_H;
                    out.push(Rect::from_ltrb(x0, top + y0, x1, top + y1));
                }
            }
            SelectObject(mem, oldf);
            let _ = DeleteObject(f.into());
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
        }
        out
    }

    pub struct Scroller {
        hwnd: usize,
        thread: Option<JoinHandle<()>>,
        /// Client origin inside the captured window image.
        client_in_frame: (i32, i32),
    }

    impl Scroller {
        pub fn show() -> Self {
            OFFSET.store(0, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::spawn(move || unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                    lpszClassName: w!("VeilLiveScrollData"),
                    ..Default::default()
                };
                RegisterClassExW(&wc);
                let mut r = RECT {
                    left: 0,
                    top: 0,
                    right: CLIENT_W,
                    bottom: CLIENT_H,
                };
                let _ = AdjustWindowRectEx(
                    &mut r,
                    WS_OVERLAPPEDWINDOW,
                    false,
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                );
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    w!("VeilLiveScrollData"),
                    w!("Veil scroll test (fake data)"),
                    WS_OVERLAPPEDWINDOW,
                    140,
                    100,
                    r.right - r.left,
                    r.bottom - r.top,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("test window");
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = tx.send(hwnd.0 as usize);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
            let hwnd = rx.recv().expect("window created");
            std::thread::sleep(std::time::Duration::from_millis(500));
            let client_in_frame = unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                let h = HWND(hwnd as *mut _);
                let mut frame = RECT::default();
                let _ = DwmGetWindowAttribute(
                    h,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    &mut frame as *mut RECT as *mut core::ffi::c_void,
                    std::mem::size_of::<RECT>() as u32,
                );
                let mut origin = POINT::default();
                let _ = ClientToScreen(h, &mut origin);
                let mut client = RECT::default();
                let _ = GetClientRect(h, &mut client);
                assert_eq!(
                    (client.right, client.bottom),
                    (CLIENT_W, CLIENT_H),
                    "test window client size (DPI awareness?)"
                );
                (origin.x - frame.left, origin.y - frame.top)
            };
            Self {
                hwnd,
                thread: Some(thread),
                client_in_frame,
            }
        }

        pub fn hwnd(&self) -> usize {
            self.hwnd
        }

        pub fn set_offset(&self, offset: i32) {
            OFFSET.store(offset, Ordering::SeqCst);
            self.repaint();
        }

        fn repaint(&self) {
            unsafe {
                let _ = InvalidateRect(Some(HWND(self.hwnd as *mut _)), None, false);
            }
        }

        /// Blink a caret in the header every 250 ms (or stop and hide it).
        pub fn set_blink(&self, on: bool) {
            let was = BLINK.swap(on, Ordering::SeqCst);
            if on && !was {
                let hwnd = self.hwnd;
                std::thread::spawn(move || {
                    while BLINK.load(Ordering::SeqCst) {
                        BLINK_ON.fetch_xor(true, Ordering::SeqCst);
                        unsafe {
                            let _ = InvalidateRect(Some(HWND(hwnd as *mut _)), None, false);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
            }
            if !on && was {
                std::thread::sleep(std::time::Duration::from_millis(300));
                BLINK_ON.store(false, Ordering::SeqCst);
                self.repaint();
            }
        }
    }

    impl Drop for Scroller {
        fn drop(&mut self) {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// What one output frame shows.
    #[derive(Debug, Clone)]
    pub struct Measure {
        pub offset: i32,
        /// Covered fraction of each fully visible private item's ink.
        pub cover: Vec<f32>,
        /// Ink rows of visible private items left uncovered (worst item).
        pub worst_rows: i32,
    }

    impl Measure {
        pub fn all_covered(&self) -> bool {
            self.cover.iter().all(|c| *c >= 0.99)
        }
    }

    pub struct Analysis {
        ink: Vec<Rect>,
        origin: (i32, i32),
    }

    fn magenta(p: [u8; 4]) -> bool {
        p[2] > 200 && p[1] < 70 && p[0] > 200
    }

    impl Analysis {
        pub fn new(s: &Scroller) -> Self {
            Self {
                ink: private_ink(),
                origin: s.client_in_frame,
            }
        }

        fn decode(&self, img: &CpuImage) -> Option<i32> {
            let mut v = 0;
            for i in 0..MARK_BITS + 2 {
                let x = self.origin.0 + 12 + i as i32 * 14 + 5;
                let y = self.origin.1 + 21;
                if x < 0 || y < 0 || x as u32 >= img.width || y as u32 >= img.height {
                    return None;
                }
                let p = img.pixel(x as u32, y as u32);
                let max = p[..3].iter().copied().max().unwrap_or(0);
                let min = p[..3].iter().copied().min().unwrap_or(0);
                let bit = if max < 90 {
                    1
                } else if min > 170 {
                    0
                } else {
                    return None;
                };
                if i == 0 || i == MARK_BITS + 1 {
                    if bit != 1 {
                        return None;
                    }
                } else {
                    v |= bit << (i - 1);
                }
            }
            Some(v)
        }

        pub fn measure(&self, img: &CpuImage) -> Option<Measure> {
            let offset = self.decode(img)?;
            let mut cover = Vec::new();
            let mut worst_rows = 0;
            for ink in &self.ink {
                let r = ink.offset(0, -offset);
                if r.y < VIEW_TOP || r.bottom() > CLIENT_H {
                    continue;
                }
                let r = r.offset(self.origin.0, self.origin.1);
                if r.x < 0
                    || r.y < 0
                    || r.right() as u32 > img.width
                    || r.bottom() as u32 > img.height
                {
                    continue;
                }
                let mut hit = 0usize;
                let mut rows = 0;
                for y in r.y..r.bottom() {
                    let mut row_ok = true;
                    for x in r.x..r.right() {
                        if magenta(img.pixel(x as u32, y as u32)) {
                            hit += 1;
                        } else {
                            row_ok = false;
                        }
                    }
                    if !row_ok {
                        rows += 1;
                    }
                }
                worst_rows = worst_rows.max(rows);
                cover.push(hit as f32 / r.area().max(1) as f32);
            }
            Some(Measure {
                offset,
                cover,
                worst_rows,
            })
        }
    }

    pub struct Report {
        pub frames_moving: usize,
        pub moving_fully_covered: f32,
        pub moving_mean_cover: f32,
        pub moving_worst_rows: i32,
        pub settled_ms: Option<u64>,
        pub settled_after_stop_ms: Option<u64>,
        /// Coverage of each visible private item in the last frame.
        pub last: Vec<f32>,
    }

    impl std::fmt::Display for Report {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let ms = |v: Option<u64>| v.map_or("never".to_string(), |v| format!("{v} ms"));
            write!(
                f,
                "while moving: {} frames, {:.1}% of visible private items fully covered, \
                 mean coverage {:.1}%, worst {} ink rows showing; after stopping: lined up {} \
                 after the final position reached the output ({} after the scroll stopped); \
                 last frame coverage {:?}",
                self.frames_moving,
                self.moving_fully_covered * 100.0,
                self.moving_mean_cover * 100.0,
                self.moving_worst_rows,
                ms(self.settled_ms),
                ms(self.settled_after_stop_ms),
                self.last
                    .iter()
                    .map(|c| (c * 100.0).round() as i32)
                    .collect::<Vec<_>>(),
            )
        }
    }

    pub fn report(samples: &[(Instant, Measure)], from: i32, to: i32, stopped: Instant) -> Report {
        let (lo, hi) = (from.min(to), from.max(to));
        let moving: Vec<&Measure> = samples
            .iter()
            .map(|(_, m)| m)
            .filter(|m| m.offset > lo && m.offset < hi)
            .collect();
        let pairs: Vec<f32> = moving
            .iter()
            .flat_map(|m| m.cover.iter().copied())
            .collect();
        let full = pairs.iter().filter(|c| **c >= 0.99).count();
        let first_final = samples.iter().position(|(_, m)| m.offset == to);
        // Settled from the first frame after which every frame at the final
        // position has all private items covered.
        let mut settled: Option<(Instant, Instant)> = None;
        if let Some(first) = first_final {
            let mut candidate = None;
            for (t, m) in samples.iter().skip(first) {
                if m.offset != to {
                    continue;
                }
                if m.all_covered() {
                    candidate.get_or_insert(*t);
                } else {
                    candidate = None;
                }
            }
            settled = candidate.map(|t| (t, samples[first].0));
        }
        let mean = |v: &[f32]| {
            if v.is_empty() {
                0.0
            } else {
                v.iter().sum::<f32>() / v.len() as f32
            }
        };
        Report {
            frames_moving: moving.len(),
            moving_fully_covered: if pairs.is_empty() {
                0.0
            } else {
                full as f32 / pairs.len() as f32
            },
            moving_mean_cover: mean(&pairs),
            moving_worst_rows: moving.iter().map(|m| m.worst_rows).max().unwrap_or(0),
            settled_ms: settled
                .map(|(t, first)| t.saturating_duration_since(first).as_millis() as u64),
            settled_after_stop_ms: settled
                .map(|(t, _)| t.saturating_duration_since(stopped).as_millis() as u64),
            last: samples
                .last()
                .map(|(_, m)| m.cover.clone())
                .unwrap_or_default(),
        }
    }
}
