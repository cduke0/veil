//! How much CPU the real engine uses on typical screen content, and how fast
//! it still hides something that appears.
//!
//! A sandboxed engine (VEIL_HOME) protects a synthetic window that plays one
//! workload at a time: a static page, a blinking caret, a small spinner,
//! video-like motion with a HUD, typing, scrolling, and a game: a moving
//! picture over the whole window with a still HUD and chat box on their own
//! panels. The stage never takes the focus, so game mode (which needs a
//! focused game) doesn't engage here; skipping videos and gameplay does,
//! and `VEIL_PERF_MOTION_MS=2000` reads moving pictures at game mode's
//! pace. For each one the test
//! prints the engine's CPU by thread group, its work counters (frames, OCR
//! megapixels, cache hits) and how long a fake email address that appears
//! takes to be hidden.
//!
//! cargo test --release -p veil-engine --test perf -- --ignored --nocapture --test-threads=1
//!
//! `VEIL_PERF_ONLY=video,typing` runs only those workloads,
//! `VEIL_PERF_SECONDS=10` sets the measured span, `VEIL_PERF_SOURCE=monitor`
//! protects the primary monitor (with whatever else is on it) instead of the
//! window, `VEIL_PERF_HIGHLIGHTS=1` turns the highlight overlay on,
//! `VEIL_PERF_MAX_FPS`, `VEIL_PERF_MOTION_MS` and `VEIL_PERF_OCR_THREADS` set
//! the `performance` settings for the run, `VEIL_PERF_GAME_MODE=0|1` and
//! `VEIL_PERF_SKIP=0|1` set `game.mode` and `game.skipMovingPictures`,
//! `VEIL_PERF_QR=0` turns both QR code categories off (no QR scanning) and
//! `VEIL_PERF_QR=1` turns both on,
//! `VEIL_PERF_PLAIN=1` leaves the drifting boxes out of the moving pictures
//! (every pixel changes, so the whole picture can be proven),
//! `VEIL_PERF_EXE=<path>` measures another build of the engine instead (its
//! work counters print as 0 if it doesn't log them). For a diagnosis run,
//! `VEIL_PERF_LOG=veil_capture=trace` adds log filters and
//! `VEIL_PERF_KEEP_LOGS=<dir>` keeps the engine's log (counts and frame
//! numbers only, like every Veil log).
//! Ignored by default: it shows a window of obviously fake data, and captures
//! and OCRs it (on-device only).

#![cfg(windows)]

use std::collections::BTreeMap;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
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
    }
}

impl Engine {
    fn start() -> Self {
        let dir = Dir(std::env::temp_dir()
            .join("veil-engine-tests")
            .join(format!("perf-{}", veil_engine::random_hex(6))));
        std::fs::create_dir_all(&dir.0).unwrap();
        let paths = EnginePaths::under(&dir.0);
        // Another build of the engine, to compare under the same conditions.
        let exe = std::env::var("VEIL_PERF_EXE").unwrap_or_else(|_| EXE.to_string());
        // More logging for a diagnosis run, e.g. `veil_capture=trace`.
        let mut level = String::from("info,veil_perf=debug");
        if let Ok(more) = std::env::var("VEIL_PERF_LOG") {
            level = format!("{level},{more}");
        }
        let child = Command::new(exe)
            .args(["--log-level", &level])
            .env("VEIL_HOME", &dir.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn veil-engine");
        let start = Instant::now();
        let info = loop {
            if let Some(info) = std::fs::read(&paths.engine_info)
                .ok()
                .and_then(|b| serde_json::from_slice::<EngineInfo>(&b).ok())
            {
                break info;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "engine.json");
            std::thread::sleep(Duration::from_millis(50));
        };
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

    fn emails_hidden(&mut self) -> u64 {
        let s = self.call("status.get", json!({}));
        s["byCategory"]["email"].as_u64().unwrap_or(0)
    }

    /// The newest work counters the engine logged (cumulative).
    fn counters(&self) -> BTreeMap<String, f64> {
        let mut last = BTreeMap::new();
        let Ok(entries) = std::fs::read_dir(&self.paths.logs) else {
            return last;
        };
        for e in entries.flatten() {
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            if let Some(line) = text.lines().rev().find(|l| l.contains("veil_perf")) {
                for part in line.split_whitespace() {
                    if let Some((k, v)) = part.split_once('=')
                        && let Ok(v) = v.parse::<f64>()
                    {
                        last.insert(k.to_string(), v);
                    }
                }
            }
        }
        last
    }

    fn shutdown(mut self) {
        Event::signal_named(&self.paths.shutdown_event_name()).expect("signal shutdown");
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(20)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Ok(entries) = std::fs::read_dir(&self.paths.logs) {
            for e in entries.flatten() {
                if let Some(keep) = std::env::var_os("VEIL_PERF_KEEP_LOGS") {
                    let _ = std::fs::create_dir_all(&keep);
                    let _ = std::fs::copy(e.path(), PathBuf::from(keep).join(e.file_name()));
                }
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

/// CPU time of another process, per thread group.
mod cpu {
    use std::collections::BTreeMap;
    use std::ffi::c_void;

    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
        TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        GetProcessTimes, GetThreadDescription, GetThreadTimes, OpenThread,
        THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION,
    };

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationThread(
            thread: HANDLE,
            class: u32,
            info: *mut c_void,
            len: u32,
            ret: *mut u32,
        ) -> i32;
    }

    fn ms(t: FILETIME) -> f64 {
        (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) as f64 / 10_000.0
    }

    /// Total CPU (kernel + user) of the process, ms.
    pub fn process_ms(handle: *mut c_void) -> f64 {
        let (mut c, mut e, mut k, mut u) = Default::default();
        unsafe {
            let _ = GetProcessTimes(HANDLE(handle), &mut c, &mut e, &mut k, &mut u);
        }
        ms(k) + ms(u)
    }

    fn modules(pid: u32) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) else {
                return out;
            };
            let mut m = MODULEENTRY32W {
                dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
                ..Default::default()
            };
            if Module32FirstW(snap, &mut m).is_ok() {
                loop {
                    let len = m.szModule.iter().position(|&c| c == 0).unwrap_or(0);
                    out.push((
                        m.modBaseAddr as usize,
                        m.modBaseSize as usize,
                        String::from_utf16_lossy(&m.szModule[..len]).to_lowercase(),
                    ));
                    if Module32NextW(snap, &mut m).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    fn group_of(name: &str, module: &str) -> String {
        if !name.is_empty() {
            let trimmed = name.trim_end_matches(|c: char| c.is_ascii_digit());
            return if trimmed.len() < name.len() && trimmed.ends_with('-') {
                format!("{trimmed}N")
            } else {
                name.to_string()
            };
        }
        match module {
            "shcore.dll" => "(ocr engine)".into(),
            m if m.starts_with("nv") || m.starts_with("ati") || m.starts_with("amd") => {
                "(gpu driver)".into()
            }
            "uiautomationcore.dll" => "(uia core)".into(),
            "" => "(unnamed)".into(),
            m => format!("({m})"),
        }
    }

    /// CPU ms of every thread of `pid`, keyed by thread id, with its group.
    pub fn threads(pid: u32) -> BTreeMap<u32, (String, f64)> {
        let mods = modules(pid);
        let mut out = BTreeMap::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
                return out;
            };
            let mut t = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            if Thread32First(snap, &mut t).is_ok() {
                loop {
                    if t.th32OwnerProcessID == pid
                        && let Ok(h) = OpenThread(
                            THREAD_QUERY_LIMITED_INFORMATION | THREAD_QUERY_INFORMATION,
                            false,
                            t.th32ThreadID,
                        )
                    {
                        let (mut c, mut e, mut k, mut u) = Default::default();
                        let _ = GetThreadTimes(h, &mut c, &mut e, &mut k, &mut u);
                        let name = GetThreadDescription(h)
                            .ok()
                            .map(|p| {
                                let s = p.to_string().unwrap_or_default();
                                let _ = LocalFree(Some(HLOCAL(p.0 as *mut c_void)));
                                s
                            })
                            .unwrap_or_default();
                        let mut start: usize = 0;
                        let _ = NtQueryInformationThread(
                            h,
                            9,
                            &mut start as *mut usize as *mut c_void,
                            std::mem::size_of::<usize>() as u32,
                            std::ptr::null_mut(),
                        );
                        let module = mods
                            .iter()
                            .find(|(base, size, _)| start >= *base && start < base + size)
                            .map(|(_, _, n)| n.as_str())
                            .unwrap_or("");
                        out.insert(t.th32ThreadID, (group_of(&name, module), ms(k) + ms(u)));
                        let _ = CloseHandle(h);
                    }
                    if Thread32Next(snap, &mut t).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    /// CPU ms per group between two samples.
    pub fn diff(
        a: &BTreeMap<u32, (String, f64)>,
        b: &BTreeMap<u32, (String, f64)>,
    ) -> BTreeMap<String, f64> {
        let mut out: BTreeMap<String, f64> = BTreeMap::new();
        for (tid, (group, after)) in b {
            let before = a.get(tid).map(|(_, v)| *v).unwrap_or(0.0);
            *out.entry(group.clone()).or_default() += (after - before).max(0.0);
        }
        out
    }
}

/// The synthetic window: a page of text plus one animated workload.
mod stage {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread::JoinHandle;
    use std::time::Instant;

    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
        DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, FF_DONTCARE, FW_NORMAL, FillRect,
        GdiFlush, GetDC, HDC, HFONT, OUT_DEFAULT_PRECIS, ReleaseDC, SRCCOPY, SelectObject,
        SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassExW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage,
        WM_QUIT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, w};

    pub const MODES: &[&str] = &[
        "static", "caret", "spinner", "video", "typing", "scroll", "game",
    ];

    /// Client size.
    const W: i32 = 1500;
    const H: i32 = 860;
    /// The animated area of the video workload.
    const VIDEO: (i32, i32, i32, i32) = (24, 360, 1100, 470);
    const LINE_H: i32 = 30;
    /// Height of the status bar at the bottom of the page.
    const FOOTER_H: i32 = 34;

    /// Obviously fake text; two items the detectors hide (an example.com
    /// address and a phone number reserved for fiction).
    const PAGE: &[&str] = &[
        "Quarterly notes for the garden club",
        "The seed order arrives on Tuesday and the mulch on Friday.",
        "Contact for deliveries: garden.club@example.com",
        "Phone for the gate: +61 491 570 156",
        "Bring gloves, a trowel and something to kneel on.",
        "Tomatoes go in the south bed, beans along the fence.",
        "Water in the morning; the hose reel is by the shed door.",
        "Next meeting is in the hall at seven, tea afterwards.",
        "Compost bins get turned on the first weekend of the month.",
        "Lost and found: one blue watering can, one left boot.",
    ];

    pub struct Shared {
        pub mode: AtomicU32,
        /// 0 = nothing; n = show the fake address number n. Bit 16 set:
        /// inside the video area, otherwise on the page.
        pub reveal: AtomicU32,
        pub quit: AtomicBool,
        /// Frames drawn since start.
        pub drawn: AtomicU32,
    }

    pub struct Stage {
        pub hwnd: usize,
        pub shared: Arc<Shared>,
        thread: Option<JoinHandle<()>>,
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    struct Canvas {
        dc: HDC,
        bits: *mut u32,
        font: HFONT,
        small: HFONT,
    }

    impl Canvas {
        unsafe fn new(screen: HDC) -> Self {
            unsafe {
                let dc = CreateCompatibleDC(Some(screen));
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: W,
                        biHeight: -H,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
                let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                    .expect("dib");
                SelectObject(dc, bmp.into());
                let make = |px: i32| {
                    CreateFontW(
                        -px,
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
                        &HSTRING::from("Segoe UI"),
                    )
                };
                SetBkMode(dc, TRANSPARENT);
                Self {
                    dc,
                    bits: bits as *mut u32,
                    font: make(20),
                    small: make(16),
                }
            }
        }

        unsafe fn fill(&self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
            unsafe {
                let brush = CreateSolidBrush(COLORREF(rgb));
                let rc = RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                };
                FillRect(self.dc, &rc, brush);
                let _ = DeleteObject(brush.into());
            }
        }

        unsafe fn text(&self, x: i32, y: i32, s: &str, rgb: u32, small: bool) {
            unsafe {
                let old = SelectObject(self.dc, if small { self.small } else { self.font }.into());
                SetTextColor(self.dc, COLORREF(rgb));
                let wide: Vec<u16> = s.encode_utf16().collect();
                let _ = TextOutW(self.dc, x, y, &wide);
                SelectObject(self.dc, old);
            }
        }

        /// Smooth moving colours with a few hard-edged boxes drifting over
        /// them (unless `boxes` is off): every pixel changes every frame,
        /// like a game or a video.
        unsafe fn video(
            &self,
            area: (i32, i32, i32, i32),
            frame: u32,
            table: &[u8; 256],
            boxes: bool,
        ) {
            let (vx, vy, vw, vh) = area;
            let f = frame as i32;
            unsafe {
                let _ = GdiFlush();
                for y in 0..vh {
                    let row = self.bits.add(((vy + y) * W + vx) as usize);
                    let a = table[((y * 3 + f * 2) & 255) as usize] as u32;
                    for x in 0..vw {
                        let b = table[((x * 2 + f * 3) & 255) as usize] as u32;
                        let c = table[((x + y + f * 5) & 255) as usize] as u32;
                        let r = (a + b) / 2;
                        let g = (b + c) / 2;
                        let bl = (a + c) / 2;
                        *row.add(x as usize) = 0xFF00_0000 | (r << 16) | (g << 8) | bl;
                    }
                }
                for i in 0..if boxes { 4i32 } else { 0 } {
                    let bx = vx + (f * (3 + i) + i * 260).rem_euclid(vw - 120);
                    let by = vy + 60 + i * 95;
                    self.fill(bx, by, 120, 60, 0x0030_2010 + (i as u32) * 0x0020_3040);
                }
            }
        }
    }

    fn sine_table() -> [u8; 256] {
        let mut t = [0u8; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let a = i as f32 / 256.0 * std::f32::consts::TAU;
            *v = (128.0 + 100.0 * a.sin()) as u8;
        }
        t
    }

    /// Line `k` of an endless page of made-up sentences. Every line is
    /// different, like a real page: a page that repeats itself would be read
    /// from memory, and gives the scroll tracking nothing to hold on to.
    fn endless_line(k: i32) -> String {
        const WORDS: &[&str] = &[
            "garden",
            "mulch",
            "seed",
            "order",
            "arrives",
            "tuesday",
            "friday",
            "club",
            "notes",
            "quarterly",
            "rake",
            "shed",
            "water",
            "tomato",
            "plot",
            "fence",
            "meeting",
            "agenda",
            "minutes",
            "budget",
            "spring",
            "autumn",
            "harvest",
            "compost",
            "trellis",
            "bulbs",
            "pruning",
            "gloves",
            "hose",
            "barrow",
            "seedlings",
            "greenhouse",
            "volunteers",
        ];
        let mut h = (k as u32).wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
        let mut line = format!("{k:04} ");
        for _ in 0..7 + h % 8 {
            h ^= h << 13;
            h ^= h >> 17;
            h ^= h << 5;
            line.push(' ');
            line.push_str(WORDS[h as usize % WORDS.len()]);
        }
        line
    }

    /// The page at rest (`scroll` = None), or scrolled that many pixels
    /// down the endless page.
    unsafe fn draw_page(c: &Canvas, scroll: Option<i32>) {
        unsafe {
            c.fill(0, 0, W, H, 0x00FF_FFFF);
            let Some(scroll) = scroll else {
                for (i, line) in PAGE.iter().enumerate() {
                    c.text(24, 20 + i as i32 * LINE_H, line, 0x0020_2020, false);
                }
                return;
            };
            // From the line still partly visible at the top: a line that
            // stopped being drawn while its lower half showed would be a
            // change of its own, not part of the scroll.
            let first = scroll / LINE_H - 1;
            for k in first..first + H / LINE_H + 3 {
                let y = 20 + k * LINE_H - scroll;
                c.text(24, y, &endless_line(k), 0x0020_2020, false);
            }
        }
    }

    fn run(shared: Arc<Shared>, tx: mpsc::Sender<usize>) {
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: w!("VeilPerfStage"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("VeilPerfStage"),
                w!("Veil performance test (fake data)"),
                WS_OVERLAPPEDWINDOW,
                60,
                40,
                W + 16,
                H + 39,
                None,
                None,
                None,
                None,
            )
            .expect("stage window");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let screen = GetDC(Some(hwnd));
            let canvas = Canvas::new(screen);
            let table = sine_table();
            let boxes = std::env::var_os("VEIL_PERF_PLAIN").is_none();
            draw_page(&canvas, None);
            let _ = BitBlt(screen, 0, 0, W, H, Some(canvas.dc), 0, 0, SRCCOPY);
            let _ = tx.send(hwnd.0 as usize);

            timeBeginPeriod(1);
            let start = Instant::now();
            let mut frame = 0u32;
            let mut last: (u32, u32, u64) = (u32::MAX, 0, 0);
            let mut msg = MSG::default();
            'outer: loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        break 'outer;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if shared.quit.load(Ordering::SeqCst) {
                    break;
                }
                // 60 drawings a second.
                let due = start.elapsed().as_micros() as u64 / 16_667;
                if due as u32 == frame {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    continue;
                }
                frame = due as u32;
                let ms = start.elapsed().as_millis() as u64;
                let mode = shared.mode.load(Ordering::SeqCst);
                let reveal = shared.reveal.load(Ordering::SeqCst);
                // What this drawing depends on; skip it when nothing would
                // change (a static page must not repaint).
                let phase: u64 = match MODES[mode as usize] {
                    "static" => 0,
                    "caret" => ms / 530,
                    "typing" => ms / 125,
                    _ => frame as u64,
                };
                if (mode, reveal, phase) == last {
                    continue;
                }
                last = (mode, reveal, phase);
                let scroll = (MODES[mode as usize] == "scroll").then(|| ms as i32 * 240 / 1000);
                if MODES[mode as usize] != "game" {
                    draw_page(&canvas, scroll);
                }
                match MODES[mode as usize] {
                    "caret" => {
                        if phase.is_multiple_of(2) {
                            canvas.fill(452, 20 + 2 * LINE_H + 2, 2, 22, 0);
                        }
                    }
                    "spinner" => {
                        // A dot going round a 28 px box, far from any text.
                        let a = frame as f32 * 0.21;
                        let (cx, cy) = (1300.0 + 10.0 * a.cos(), 200.0 + 10.0 * a.sin());
                        canvas.fill(cx as i32 - 3, cy as i32 - 3, 6, 6, 0x00C0_6000);
                    }
                    "game" => {
                        // The game picture fills the window; a HUD and a chat
                        // box sit still on their own panels over it.
                        canvas.video((0, 0, W, H - FOOTER_H), frame, &table, boxes);
                        canvas.fill(16, 16, 420, 44, 0x0018_1410);
                        canvas.text(28, 26, "HP 100   AMMO 30   SCORE 4200", 0x00FF_FFFF, false);
                        canvas.fill(16, H - FOOTER_H - 180, 520, 160, 0x0018_1410);
                        for (i, line) in ["[team] push mid", "[all] gg", "[team] need ammo"]
                            .iter()
                            .enumerate()
                        {
                            canvas.text(
                                28,
                                H - FOOTER_H - 170 + i as i32 * 30,
                                line,
                                0x00E0_E0E0,
                                false,
                            );
                        }
                    }
                    "video" => {
                        canvas.video(VIDEO, frame, &table, boxes);
                        canvas.text(
                            VIDEO.0 + 16,
                            VIDEO.1 + 12,
                            "HP 100   AMMO 30   SCORE 4200",
                            0x00FF_FFFF,
                            false,
                        );
                    }
                    "typing" => {
                        let text =
                            "the quick brown fox jumps over the lazy dog and keeps on typing ";
                        let n = (phase as usize) % text.len();
                        canvas.text(24, 20 + 11 * LINE_H, &text[..n], 0x0020_2020, false);
                    }
                    _ => {}
                }
                if reveal != 0 {
                    let n = reveal & 0xFFFF;
                    let line = format!("Reply to visitor{n}@example.com");
                    if reveal & 0x1_0000 != 0 && MODES[mode as usize] == "game" {
                        // Over the moving game picture, away from its panels.
                        canvas.text(760, 420, &line, 0x00FF_FFFF, false);
                    } else if reveal & 0x1_0000 != 0 {
                        canvas.text(VIDEO.0 + 16, VIDEO.1 + 300, &line, 0x00FF_FFFF, false);
                    } else {
                        // A note pinned over the page: on its own background,
                        // like anything a real app floats over scrolling text.
                        if scroll.is_some() {
                            canvas.fill(808, 12 + 4 * LINE_H, 420, LINE_H + 8, 0x00FF_FFFF);
                        }
                        canvas.text(820, 20 + 4 * LINE_H, &line, 0x0020_2020, false);
                    }
                }
                // A status bar: the page scrolls above it, not through it.
                canvas.fill(0, H - FOOTER_H, W, FOOTER_H, 0x00F0_F0F0);
                canvas.text(
                    24,
                    H - 26,
                    "fake data for a performance test",
                    0x0080_8080,
                    true,
                );
                let _ = BitBlt(screen, 0, 0, W, H, Some(canvas.dc), 0, 0, SRCCOPY);
                shared.drawn.fetch_add(1, Ordering::Relaxed);
            }
            timeEndPeriod(1);
            let _ = DeleteDC(canvas.dc);
            ReleaseDC(Some(hwnd), screen);
            let _ = DestroyWindow(hwnd);
        }
    }

    impl Stage {
        pub fn show() -> Self {
            let shared = Arc::new(Shared {
                mode: AtomicU32::new(0),
                reveal: AtomicU32::new(0),
                quit: AtomicBool::new(false),
                drawn: AtomicU32::new(0),
            });
            let (tx, rx) = mpsc::channel();
            let s = shared.clone();
            let thread = std::thread::spawn(move || run(s, tx));
            let hwnd = rx.recv().expect("stage created");
            std::thread::sleep(std::time::Duration::from_millis(500));
            Self {
                hwnd,
                shared,
                thread: Some(thread),
            }
        }

        pub fn set_mode(&self, name: &str) {
            let i = MODES.iter().position(|m| *m == name).expect("mode");
            self.shared.mode.store(i as u32, Ordering::SeqCst);
        }
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            self.shared.quit.store(true, Ordering::SeqCst);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Show a fake address and time how long the engine takes to count it as
/// hidden (`None`: not within 6 s), then take it away and time how long its
/// cover stays (`None`: still there after 8 s).
fn reveal_latency(
    e: &mut Engine,
    stage: &stage::Stage,
    serial: u32,
    in_video: bool,
) -> (Option<u64>, Option<u64>) {
    use std::sync::atomic::Ordering;
    // Count from a number that has settled: a cover of the address shown
    // before may still be going away.
    let mut base = e.emails_hidden();
    let (mut since, settle) = (Instant::now(), Instant::now());
    while since.elapsed() < Duration::from_millis(500) && settle.elapsed() < Duration::from_secs(8)
    {
        std::thread::sleep(Duration::from_millis(20));
        let now = e.emails_hidden();
        if now != base {
            (base, since) = (now, Instant::now());
        }
    }
    let flag = serial | if in_video { 0x1_0000 } else { 0 };
    let drawn = stage.shared.drawn.load(Ordering::SeqCst);
    stage.shared.reveal.store(flag, Ordering::SeqCst);
    // Count from the drawing that shows it.
    let wait = Instant::now();
    while stage.shared.drawn.load(Ordering::SeqCst) == drawn
        && wait.elapsed() < Duration::from_millis(200)
    {
        std::thread::sleep(Duration::from_millis(1));
    }
    let shown = Instant::now();
    let mut found = None;
    while shown.elapsed() < Duration::from_secs(6) {
        if e.emails_hidden() > base {
            found = Some(shown.elapsed().as_millis() as u64);
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    if found.is_none() && std::env::var_os("VEIL_PERF_DEBUG").is_some() {
        let st = e.call("status.get", json!({}));
        println!("   (not found: base {base}, now {})", st["byCategory"]);
    }
    stage.shared.reveal.store(0, Ordering::SeqCst);
    // Let it go away again before the next one.
    let gone = Instant::now();
    let mut stayed = None;
    while gone.elapsed() < Duration::from_secs(8) {
        if e.emails_hidden() <= base {
            stayed = Some(gone.elapsed().as_millis() as u64);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(400));
    (found, stayed)
}

#[test]
#[ignore = "shows a test window, captures and OCRs it; run by hand"]
fn cpu_and_reaction_time_per_workload() {
    let seconds = env_u64("VEIL_PERF_SECONDS", 8);
    let only: Option<Vec<String>> = std::env::var("VEIL_PERF_ONLY")
        .ok()
        .map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
    let monitor = std::env::var("VEIL_PERF_SOURCE").is_ok_and(|v| v == "monitor");
    let highlights = std::env::var("VEIL_PERF_HIGHLIGHTS").is_ok_and(|v| v == "1");
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;

    let stage = stage::Stage::show();
    let mut e = Engine::start();
    let pid = e.child.id();
    let handle = e.child.as_raw_handle();

    let mut config = e.call("config.get", json!({}));
    config["viewer"]["preview"] = json!(false);
    config["viewer"]["highlights"] = json!(highlights);
    for (var, key) in [
        ("VEIL_PERF_MAX_FPS", "maxFps"),
        ("VEIL_PERF_MOTION_MS", "motionCheckMs"),
        ("VEIL_PERF_OCR_THREADS", "ocrThreads"),
    ] {
        if let Some(v) = std::env::var(var).ok().and_then(|v| v.parse::<u64>().ok()) {
            config["performance"][key] = json!(v);
        }
    }
    for (var, key) in [
        ("VEIL_PERF_GAME_MODE", "mode"),
        ("VEIL_PERF_SKIP", "skipMovingPictures"),
    ] {
        if let Ok(v) = std::env::var(var) {
            config["game"][key] = json!(v == "1");
        }
    }
    if let Ok(v) = std::env::var("VEIL_PERF_QR") {
        for c in ["login_qr", "qr_code"] {
            config["categories"][c] = json!(v == "1");
        }
    }
    e.call("config.set", json!({ "config": config }));

    // The engine with no session.
    std::thread::sleep(Duration::from_millis(1500));
    let (c0, t0) = (cpu::process_ms(handle), Instant::now());
    std::thread::sleep(Duration::from_secs(3));
    let idle = (cpu::process_ms(handle) - c0) / t0.elapsed().as_millis() as f64 * 100.0;
    println!("no session: {idle:.2}% of one core");

    let source_id = if monitor {
        "screen:0:0".to_string()
    } else {
        format!("window:{}:0", stage.hwnd)
    };
    e.call(
        "session.start",
        json!({"realSourceId": source_id, "context": {"kind": "standalone"}}),
    );
    // First read of everything.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) && e.emails_hidden() == 0 {
        std::thread::sleep(Duration::from_millis(100));
    }
    println!(
        "first detection after {} ms ({} logical processors; share of one core below)",
        start.elapsed().as_millis(),
        cores
    );
    std::thread::sleep(Duration::from_secs(4));

    let mut serial = 0u32;
    for mode in stage::MODES {
        if only.as_ref().is_some_and(|o| !o.iter().any(|m| m == mode)) {
            continue;
        }
        stage.set_mode(mode);
        let (p0, th0, k0, t0) = (
            cpu::process_ms(handle),
            cpu::threads(pid),
            e.counters(),
            Instant::now(),
        );
        std::thread::sleep(Duration::from_secs(seconds));
        let wall = t0.elapsed().as_millis() as f64;
        let (p1, th1, k1) = (cpu::process_ms(handle), cpu::threads(pid), e.counters());
        let total = (p1 - p0) / wall * 100.0;
        println!(
            "\n== {mode}: {total:.1}% of one core ({:.2}% of the machine)",
            total / cores
        );
        let mut groups: Vec<(String, f64)> = cpu::diff(&th0, &th1).into_iter().collect();
        groups.sort_by(|a, b| b.1.total_cmp(&a.1));
        let line: Vec<String> = groups
            .iter()
            .filter(|(_, ms)| *ms / wall >= 0.001)
            .map(|(g, ms)| format!("{g} {:.1}%", ms / wall * 100.0))
            .collect();
        println!("   threads: {}", line.join(", "));
        let per_s = |k: &str| {
            (k1.get(k).copied().unwrap_or(0.0) - k0.get(k).copied().unwrap_or(0.0)) / wall * 1000.0
        };
        println!(
            "   per second: {:.0} frames ({:.0} skipped), {:.0} composed, {:.0} loops, {:.0} overlay draws",
            per_s("frames"),
            per_s("skipped"),
            per_s("composed"),
            per_s("loops"),
            per_s("overlay"),
        );
        println!(
            "   read back per second: changed {:.1} ({:.2} MP), recheck {:.1} ({:.2} MP), refresh {:.1} ({:.2} MP)",
            per_s("an_changed"),
            per_s("an_px_changed") / 1e6,
            per_s("an_recheck"),
            per_s("an_px_recheck") / 1e6,
            per_s("an_refresh"),
            per_s("an_px_refresh") / 1e6,
        );
        println!(
            "   changes per second: {:.0} comparisons ({:.0} scrolled), {:.0} tiles changed, {:.0} pointer only, {:.0} to read ({:.0} in moving content, {:.0} proven pictures, {:.1} with something new at rest); tiles sent: {:.0} ordinary, {:.0} moving, {:.0} come to rest",
            per_s("diffs"),
            per_s("diffs_moved"),
            per_s("tiles_changed"),
            per_s("tiles_pointer"),
            per_s("tiles_to_read"),
            per_s("tiles_animated"),
            per_s("tiles_picture"),
            per_s("tiles_fresh"),
            per_s("sent_plain"),
            per_s("sent_moving"),
            per_s("sent_rested"),
        );
        println!(
            "   OCR per second: {:.1} rounds, {:.1} engine calls ({:.2} MP, {:.0} ms of engine time; closer second reads: {:.1} calls, {:.2} MP, {:.1} remembered), {:.0} words, {:.1} answered from cache, {:.1} not needed; UIA scans {:.1}, text reads {:.1}",
            per_s("ocr_rounds"),
            per_s("ocr_calls"),
            per_s("ocr_kpx") / 1000.0,
            per_s("ocr_engine_ms"),
            per_s("ocr_refine_calls"),
            per_s("ocr_refine_kpx") / 1000.0,
            per_s("ocr_refine_cached"),
            per_s("ocr_words"),
            per_s("ocr_hits"),
            per_s("ocr_skipped"),
            per_s("uia_scans"),
            per_s("text_reads"),
        );
        println!(
            "   QR per second: {:.1} scans ({:.2} MP, {:.1} ms), {:.1} codes",
            per_s("qr_scans"),
            per_s("qr_kpx") / 1000.0,
            per_s("qr_ms"),
            per_s("qr_codes"),
        );
        let st = e.call("status.get", json!({}));
        println!(
            "   game in front {}, highlights {}",
            st["gameInFront"], st["highlights"]
        );
        let (mut times, mut gone) = (Vec::new(), Vec::new());
        for _ in 0..3 {
            serial += 1;
            let in_picture = matches!(*mode, "video" | "game");
            let (found, stayed) = reveal_latency(&mut e, &stage, serial, in_picture);
            times.push(found);
            gone.push(stayed);
        }
        let shown: Vec<String> = times
            .iter()
            .map(|t| t.map_or("not hidden in 6 s".into(), |ms| format!("{ms} ms")))
            .collect();
        println!("   new address hidden after: {}", shown.join(", "));
        let left: Vec<String> = gone
            .iter()
            .map(|t| t.map_or("still there after 8 s".into(), |ms| format!("{ms} ms")))
            .collect();
        println!("   its cover gone after: {}", left.join(", "));
    }

    let status = e.call("status.get", json!({}));
    println!(
        "\nstatus: state={} failsafe={} fps={:.0}",
        status["state"],
        status["failsafe"],
        status["fps"].as_f64().unwrap_or(0.0)
    );
    e.call("session.stop", json!({}));
    std::thread::sleep(Duration::from_millis(1500));
    let (c0, t0) = (cpu::process_ms(handle), Instant::now());
    std::thread::sleep(Duration::from_secs(3));
    let idle = (cpu::process_ms(handle) - c0) / t0.elapsed().as_millis() as f64 * 100.0;
    println!("after the session: {idle:.2}% of one core");
    e.shutdown();
    drop(stage);
}
