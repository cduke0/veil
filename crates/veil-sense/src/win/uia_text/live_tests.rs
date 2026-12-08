//! Live tests of reading app text through UI Automation. `#[ignore]`d: they
//! open windows on the desktop (Edge with a throwaway profile, native edit
//! controls with fake text). Run them one at a time:
//!
//! ```text
//! cargo test -p veil-sense --lib uia_text -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! Every window is a window share of a test window, so nothing else on the
//! desktop (a real browser, Discord) is read. All text is fake.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use veil_core::config::Config;
use veil_core::scene::{Candidate, CandidateSource, WindowId};
use veil_core::{Category, Rect};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomationScrollPattern, ScrollAmount_NoAmount,
    ScrollAmount_SmallIncrement, TreeScope_Descendants, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_ScrollPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, EnumWindows, GetMessageW, GetWindowRect,
    GetWindowTextW, IsWindowVisible, MSG, PostThreadMessageW, SendMessageW, SetForegroundWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_QUIT, WS_CHILD, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::{Sense, SenseUpdate};

// -- helpers -------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Found {
    prefix: String,
    hwnd: isize,
    title: String,
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    unsafe {
        let f = &mut *(l.0 as *mut Found);
        if !IsWindowVisible(h).as_bool() {
            return true.into();
        }
        let mut buf = [0u16; 2048];
        let n = GetWindowTextW(h, &mut buf);
        let t = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if t.starts_with(&f.prefix) {
            f.hwnd = h.0 as isize;
            f.title = t;
            return false.into();
        }
        true.into()
    }
}

/// A visible top-level window whose title starts with `prefix`.
fn find_window(prefix: &str, timeout: Duration) -> Option<(HWND, String)> {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        let mut f = Found {
            prefix: prefix.to_string(),
            hwnd: 0,
            title: String::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut f as *mut Found as isize));
        }
        if f.hwnd != 0 {
            return Some((HWND(f.hwnd as *mut _), f.title));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    None
}

fn window_rect(h: HWND) -> Rect {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

fn scratch_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("veil-uia-text-{name}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Start `Sense` and share one window (so only that window and its own
/// popups are read).
fn sense_on(hwnd: HWND, config: Config) -> (Sense, Receiver<SenseUpdate>) {
    let (tx, rx) = unbounded();
    let sense = Sense::start(config, tx).expect("sense starts");
    let id = hwnd.0 as usize as WindowId;
    sense.set_scope(Some(window_rect(hwnd)), Some(id));
    (sense, rx)
}

/// Latest UIA-text candidates, waiting until `done` says they're enough.
fn wait_for(
    rx: &Receiver<SenseUpdate>,
    timeout: Duration,
    done: impl Fn(&[Candidate]) -> bool,
) -> Vec<Candidate> {
    let end = Instant::now() + timeout;
    let mut latest: Vec<Candidate> = Vec::new();
    while Instant::now() < end {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(SenseUpdate::Live {
                source: CandidateSource::UiaText,
                candidates,
            }) => {
                latest = candidates;
                if done(&latest) {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    latest
}

fn covers(c: &[Candidate], category: Category, text: Rect) -> bool {
    c.iter().any(|c| {
        let hit = c.rect.intersect(&text);
        c.category == category
            && hit.area() * 10 >= text.area() * 7
            && c.rect.area() <= text.inflate(16).area() * 3
    })
}

fn kill_tree(child: &mut Child) {
    let _ = Command::new("taskkill")
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .output();
    let _ = child.wait();
}

fn edge_exe() -> Option<PathBuf> {
    [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// Edge in app mode with a throwaway profile (never the user's browser).
fn open_edge(page: &Path, profile: &Path, x: i32, y: i32, w: i32, h: i32) -> Option<Child> {
    let exe = edge_exe()?;
    let url = format!(
        "file:///{}",
        page.to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    Command::new(exe)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--new-window",
        ])
        .arg(format!("--window-position={x},{y}"))
        .arg(format!("--window-size={w},{h}"))
        .arg(format!("--app={url}"))
        .spawn()
        .ok()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repo root")
        .to_path_buf()
}

/// Screen rect of the web page's viewport (the document element).
fn viewport_origin(hwnd: HWND) -> Option<(i32, i32)> {
    unsafe {
        let automation: IUIAutomation = windows::Win32::System::Com::CoCreateInstance(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
        .ok()?;
        let root = automation.ElementFromHandle(hwnd).ok()?;
        let cond = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
            )
            .ok()?;
        let doc = root.FindFirst(TreeScope_Descendants, &cond).ok()?;
        let r = doc.CurrentBoundingRectangle().ok()?;
        Some((r.left, r.top))
    }
}

// -- Edge: the practice sheet -------------------------------------------------------

/// The practice sheet plus a script that reports, in the window title, where
/// each fake secret's text is drawn (CSS pixels in the viewport).
fn practice_sheet_with_probe(dir: &Path) -> PathBuf {
    let sheet = std::fs::read_to_string(repo_root().join("app/public/practice-sheet.html"))
        .expect("practice sheet");
    let probe = r#"<script>
      function veilReport() {
        var out = [];
        function add(name, el) {
          if (!el) return;
          var r = document.createRange();
          r.selectNodeContents(el);
          var boxes = r.getClientRects();
          for (var i = 0; i < boxes.length; i++) {
            var b = boxes[i];
            if (b.width < 2 || b.height < 2) continue;
            out.push(name + ":" + [b.left, b.top, b.width, b.height].map(Math.round).join(","));
          }
        }
        add("stripe", document.getElementById("stripe"));
        add("github", document.getElementById("github"));
        add("aws", document.getElementById("aws"));
        add("key", document.getElementById("key"));
        var spans = document.querySelectorAll(".row span:last-child");
        for (var i = 0; i < spans.length; i++) {
          var t = spans[i].textContent;
          if (t.indexOf("@") > 0) add("email", spans[i]);
          if (/^\d{4} \d{4} \d{4} \d{4}$/.test(t)) add("card", spans[i]);
        }
        document.title = "VEILTEST|" + window.devicePixelRatio + "|" + out.join(";") + "|" + Math.round(window.scrollY);
      }
      setTimeout(veilReport, 400);
      var veilTimer = 0;
      window.addEventListener("scroll", function () {
        clearTimeout(veilTimer);
        veilTimer = setTimeout(veilReport, 50);
      });
    </script>
  </body>"#;
    let page = sheet.replacen("</body>", probe, 1);
    let path = dir.join("practice-sheet-probe.html");
    std::fs::write(&path, page).expect("write page");
    path
}

/// (name, screen rect) of every text box reported by the probe script.
fn parse_probe(title: &str, origin: (i32, i32)) -> Vec<(String, Rect)> {
    let mut parts = title.split('|');
    let _ = parts.next();
    let dpr: f64 = parts.next().and_then(|d| d.parse().ok()).unwrap_or(1.0);
    let list = parts.next().unwrap_or("");
    list.split(';')
        .filter_map(|item| {
            let (name, nums) = item.split_once(':')?;
            let v: Vec<f64> = nums.split(',').filter_map(|n| n.parse().ok()).collect();
            if v.len() != 4 {
                return None;
            }
            let r = Rect::from_ltrb(
                origin.0 + (v[0] * dpr).floor() as i32,
                origin.1 + (v[1] * dpr).floor() as i32,
                origin.0 + ((v[0] + v[2]) * dpr).ceil() as i32,
                origin.1 + ((v[1] + v[3]) * dpr).ceil() as i32,
            );
            Some((name.to_string(), r))
        })
        .collect()
}

#[test]
#[ignore = "opens Edge on the desktop"]
fn practice_sheet_in_edge() {
    super::super::util::per_monitor_dpi_for_thread();
    let _com = super::super::util::ComGuard::mta().unwrap();
    if edge_exe().is_none() {
        eprintln!("Edge not installed; skipping");
        return;
    }
    let dir = scratch_dir("edge");
    let page = practice_sheet_with_probe(&dir);
    let mut edge = open_edge(&page, &dir.join("profile"), 80, 40, 1000, 900).expect("edge starts");
    let result = std::panic::catch_unwind(|| {
        let (hwnd, title) =
            find_window("VEILTEST|", Duration::from_secs(20)).expect("practice sheet window");
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        // Chromium builds its accessibility tree on first use: retry.
        let end = Instant::now() + Duration::from_secs(15);
        let origin = loop {
            if let Some(o) = viewport_origin(hwnd) {
                break o;
            }
            assert!(Instant::now() < end, "page viewport not found");
            std::thread::sleep(Duration::from_millis(2500));
        };
        let boxes = parse_probe(&title, origin);
        let want = |name: &str| -> Vec<Rect> {
            boxes
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, r)| *r)
                .collect()
        };
        let expected: Vec<(&str, Category)> = vec![
            ("stripe", Category::ApiKey),
            ("github", Category::ApiKey),
            ("aws", Category::ApiKey),
            ("key", Category::PrivateKey),
            ("email", Category::Email),
            ("card", Category::PaymentCard),
        ];
        for (name, _) in &expected {
            assert!(!want(name).is_empty(), "probe found no box for {name}");
        }
        let started = Instant::now();
        let (sense, rx) = sense_on(hwnd, Config::default());
        let all_covered = |c: &[Candidate]| {
            expected
                .iter()
                .all(|(name, cat)| want(name).iter().all(|r| covers(c, *cat, *r)))
        };
        let got = wait_for(&rx, Duration::from_secs(25), all_covered);
        let elapsed = started.elapsed();
        for (name, cat) in &expected {
            for r in want(name) {
                assert!(
                    covers(&got, *cat, r),
                    "{name} ({cat:?}) at {r:?} not covered by UIA text; got {:?}",
                    got.iter().map(|c| (c.category, c.rect)).collect::<Vec<_>>()
                );
            }
        }
        eprintln!(
            "practice sheet: {} UIA text candidates after {:?}",
            got.len(),
            elapsed
        );

        // Scroll: the covers must follow the text, and none may stay behind.
        scroll_steps(hwnd, 4);
        let end = Instant::now() + Duration::from_secs(5);
        let moved = loop {
            let t = window_title(hwnd);
            if t != title && t.starts_with("VEILTEST|") {
                break t;
            }
            assert!(Instant::now() < end, "page didn't scroll");
            std::thread::sleep(Duration::from_millis(50));
        };
        let scrolled_at = Instant::now();
        let boxes = parse_probe(&moved, origin);
        let want = |name: &str| -> Vec<Rect> {
            boxes
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, r)| *r)
                .collect()
        };
        let keys = ["stripe", "github", "aws"];
        let follows = |c: &[Candidate]| {
            expected
                .iter()
                .all(|(name, cat)| want(name).iter().all(|r| covers(c, *cat, *r)))
                && c.iter()
                    .filter(|c| c.category == Category::ApiKey)
                    .all(|c| {
                        keys.iter()
                            .flat_map(|n| want(n))
                            .any(|r| c.rect.intersects(&r))
                    })
        };
        let got = wait_for(&rx, Duration::from_secs(5), follows);
        let stats = sense.stats();
        sense.stop();
        assert!(
            follows(&got),
            "covers didn't follow the scroll; got {:?}",
            got.iter().map(|c| (c.category, c.rect)).collect::<Vec<_>>()
        );
        eprintln!(
            "after scrolling: covers followed in {:?}; reads {} avg {:.1} ms max {} ms, \
             elements {}, events {}, map failures {}",
            scrolled_at.elapsed(),
            stats.uia_text_reads,
            stats.uia_text_avg_read_ms,
            stats.uia_text_max_read_ms,
            stats.uia_text_elements,
            stats.uia_text_events,
            stats.uia_text_map_failures
        );
    });
    kill_tree(&mut edge);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

// -- native edit controls ---------------------------------------------------------

/// Fake data, shaped so secret scanners don't flag it.
fn fake_native_text() -> String {
    let aws = ["AKIA", "IOSFODNN7", "EXAMPLE"].concat();
    let begin = ["-----BEGIN", " OPENSSH PRIVATE KEY-----"].concat();
    let end = ["-----END", " OPENSSH PRIVATE KEY-----"].concat();
    [
        "Meeting notes, nothing private here.".to_string(),
        "Reach me at sam.sample@example.com any time.".to_string(),
        "Card on file: 4242 4242 4242 4242".to_string(),
        format!("aws_access_key_id = {aws}"),
        begin,
        "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW".to_string(),
        "VEIL+PRACTICE+SHEET+THIS+IS+NOT+A+REAL+KEY+NOTHING+TO+SEE+HERE+0000".to_string(),
        end,
        "The end.".to_string(),
    ]
    .join("\r\n")
}

struct NativeWindows {
    thread: std::thread::JoinHandle<()>,
    thread_id: u32,
    /// A top-level EDIT window.
    edit: isize,
    /// A RICHEDIT50W child control and its top-level parent. (A top-level
    /// RichEdit with a caption lays text out vertically: `WS_DLGFRAME` is
    /// `ES_VERTICAL` to RichEdit.)
    rich: isize,
    rich_parent: isize,
}

/// A plain EDIT window and a RICHEDIT50W control with fake text, on a thread
/// pumping messages.
fn open_native(text: &str) -> NativeWindows {
    let (tx, rx) = std::sync::mpsc::channel();
    let text = text.to_string();
    let thread = std::thread::spawn(move || unsafe {
        super::super::util::per_monitor_dpi_for_thread();
        let _ = LoadLibraryW(w!("Msftedit.dll"));
        let body = wide(&text);
        let style = WINDOW_STYLE(
            WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0 | WS_VSCROLL.0 | 0x0004, /* ES_MULTILINE */
        );
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            PCWSTR(body.as_ptr()),
            style,
            120,
            120,
            760,
            420,
            None,
            None,
            None,
            None,
        )
        .expect("edit window");
        let parent = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Veil RichEdit test"),
            WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0),
            180,
            160,
            760,
            420,
            None,
            None,
            None,
            None,
        )
        .expect("richedit parent");
        let rich = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RICHEDIT50W"),
            PCWSTR(body.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_VSCROLL.0 | 0x0004),
            0,
            0,
            720,
            360,
            Some(parent),
            None,
            None,
            None,
        )
        .expect("richedit control");
        tx.send((
            GetCurrentThreadId(),
            edit.0 as isize,
            rich.0 as isize,
            parent.0 as isize,
        ))
        .unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(parent);
        let _ = DestroyWindow(edit);
    });
    let (thread_id, edit, rich, rich_parent) = rx.recv().unwrap();
    NativeWindows {
        thread,
        thread_id,
        edit,
        rich,
        rich_parent,
    }
}

const EM_POSFROMCHAR: u32 = 0x00D6;

/// Screen position of character `index` (UTF-16, as the control counts).
fn char_pos(hwnd: HWND, index: usize, rich: bool) -> Option<(i32, i32)> {
    unsafe {
        let mut p = POINT::default();
        if rich {
            // RichEdit: wParam = POINTL*, lParam = index.
            let _ = SendMessageW(
                hwnd,
                EM_POSFROMCHAR,
                Some(WPARAM(&mut p as *mut POINT as usize)),
                Some(LPARAM(index as isize)),
            );
        } else {
            let r = SendMessageW(hwnd, EM_POSFROMCHAR, Some(WPARAM(index)), None).0 as u32;
            if r == u32::MAX {
                return None;
            }
            p.x = (r & 0xFFFF) as i16 as i32;
            p.y = (r >> 16) as i16 as i32;
        }
        let _ = ClientToScreen(hwnd, &mut p);
        Some((p.x, p.y))
    }
}

/// Is the first and the last character of `needle` inside a candidate of
/// `category`? Positions come from the control itself, not from UIA.
fn native_covered(
    c: &[Candidate],
    hwnd: HWND,
    text: &str,
    needle: &str,
    category: Category,
    rich: bool,
) -> bool {
    let units = |s: &str| -> usize {
        // RichEdit stores line ends as a single \r.
        if rich {
            s.replace("\r\n", "\r").encode_utf16().count()
        } else {
            s.encode_utf16().count()
        }
    };
    let Some(at) = text.find(needle) else {
        return false;
    };
    let first = units(&text[..at]);
    let last_char = needle.chars().last().map_or(0, |ch| ch.len_utf8());
    let last = units(&text[..at + needle.len() - last_char]);
    let (Some((x0, y0)), Some((x1, y1))) =
        (char_pos(hwnd, first, rich), char_pos(hwnd, last, rich))
    else {
        return false;
    };
    let inside = |x: i32, y: i32| {
        c.iter()
            .any(|c| c.category == category && c.rect.contains_point(x + 2, y + 3))
    };
    inside(x0, y0) && inside(x1, y1)
}

#[test]
#[ignore = "opens native windows on the desktop"]
fn native_edit_and_richedit() {
    super::super::util::per_monitor_dpi_for_thread();
    let text = fake_native_text();
    let native = open_native(&text);
    let result = std::panic::catch_unwind(|| {
        let aws = ["AKIA", "IOSFODNN7", "EXAMPLE"].concat();
        let key_first = ["-----BEGIN", " OPENSSH PRIVATE KEY-----"].concat();
        let key_last = ["-----END", " OPENSSH PRIVATE KEY-----"].concat();
        let checks: Vec<(&str, Category)> = vec![
            ("sam.sample@example.com", Category::Email),
            ("4242 4242 4242 4242", Category::PaymentCard),
            (aws.as_str(), Category::ApiKey),
            (key_first.as_str(), Category::PrivateKey),
            (key_last.as_str(), Category::PrivateKey),
        ];
        let cases = [
            (native.edit, native.edit, false, "EDIT"),
            (native.rich_parent, native.rich, true, "RichEdit"),
        ];
        for (top, control, rich, name) in cases {
            let top = HWND(top as *mut _);
            let hwnd = HWND(control as *mut _);
            unsafe {
                let _ = SetForegroundWindow(top);
            }
            let started = Instant::now();
            let (sense, rx) = sense_on(top, Config::default());
            let ok = |c: &[Candidate]| {
                checks
                    .iter()
                    .all(|(n, cat)| native_covered(c, hwnd, &text, n, *cat, rich))
            };
            let got = wait_for(&rx, Duration::from_secs(15), ok);
            let stats = sense.stats();
            sense.stop();
            for (n, cat) in &checks {
                assert!(
                    native_covered(&got, hwnd, &text, n, *cat, rich),
                    "{name}: {cat:?} not covered at its characters; got {:?}",
                    got.iter().map(|c| (c.category, c.rect)).collect::<Vec<_>>()
                );
            }
            eprintln!(
                "{name}: {} candidates after {:?}; reads {} avg {:.1} ms, elements {}",
                got.len(),
                started.elapsed(),
                stats.uia_text_reads,
                stats.uia_text_avg_read_ms,
                stats.uia_text_elements
            );
        }
    });
    unsafe {
        let _ = PostThreadMessageW(native.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = native.thread.join();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

#[test]
#[ignore = "opens native windows on the desktop"]
fn setting_off_reports_nothing() {
    super::super::util::per_monitor_dpi_for_thread();
    let text = fake_native_text();
    let native = open_native(&text);
    let hwnd = HWND(native.edit as *mut _);
    let mut config = Config::default();
    config.scanning.read_app_text = false;
    let (sense, rx) = sense_on(hwnd, config);
    let got = wait_for(&rx, Duration::from_secs(4), |_| false);
    let health = sense.health();
    sense.stop();
    unsafe {
        let _ = PostThreadMessageW(native.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    let _ = native.thread.join();
    assert!(got.is_empty(), "reading is off but candidates came in");
    let check = health
        .iter()
        .find(|c| c.id == crate::CHECK_UIA_TEXT)
        .expect("uia_text health check");
    assert!(check.ok);
}

// -- cost --------------------------------------------------------------------

/// Total CPU time (ms) of every process with this exe name. Run the cost
/// tests with no other Edge or VS Code open, so only the test's instance
/// counts.
fn cpu_ms(exe: &str) -> u64 {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {exe}"), "/FO", "CSV", "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let mut total = 0u64;
    for line in out.lines() {
        let cols: Vec<&str> = line.split("\",\"").collect();
        let Some(pid) = cols
            .get(1)
            .and_then(|p| p.trim_matches('"').parse::<u32>().ok())
        else {
            continue;
        };
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                continue;
            };
            let (mut c, mut e, mut k, mut u) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
                total += (t(k) + t(u)) / 10_000;
            }
            let _ = windows::Win32::Foundation::CloseHandle(h);
        }
    }
    total
}

fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 2048];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Scroll the page's document down by `steps` small increments.
fn scroll_steps(hwnd: HWND, steps: usize) {
    unsafe {
        let automation: IUIAutomation = windows::Win32::System::Com::CoCreateInstance(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
        .expect("automation");
        let root = automation.ElementFromHandle(hwnd).expect("root");
        let cond = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
            )
            .expect("condition");
        let doc = root
            .FindFirst(TreeScope_Descendants, &cond)
            .expect("document");
        let scroll: IUIAutomationScrollPattern = doc
            .GetCurrentPatternAs(UIA_ScrollPatternId)
            .expect("scroll pattern");
        for _ in 0..steps {
            let _ = scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement);
        }
    }
}

/// Scroll the page's document a little every 250 ms for `duration`.
fn scroll_for(hwnd: HWND, duration: Duration) {
    unsafe {
        let Ok(automation) = windows::Win32::System::Com::CoCreateInstance::<_, IUIAutomation>(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        ) else {
            return;
        };
        let Ok(root) = automation.ElementFromHandle(hwnd) else {
            return;
        };
        let Ok(cond) = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
        ) else {
            return;
        };
        let Ok(doc) = root.FindFirst(TreeScope_Descendants, &cond) else {
            return;
        };
        let Ok(scroll) = doc.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
        else {
            return;
        };
        let end = Instant::now() + duration;
        while Instant::now() < end {
            let _ = scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement);
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

fn big_page(dir: &Path) -> PathBuf {
    let words = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
        "juliet", "kilo", "lima", "mike", "the", "of", "and", "to", "in", "is",
    ];
    let mut body = String::from("<h1>Big fake page</h1>");
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize
    };
    for i in 0..1200 {
        body.push_str("<p>");
        let n = 20 + next() % 40;
        for _ in 0..n {
            body.push_str(words[next() % words.len()]);
            body.push(' ');
        }
        if i % 37 == 5 {
            body.push_str(&format!("contact person{i}@example.com "));
        }
        if i % 3 == 0 {
            body.push_str("<b>bold</b> <a href='#'>link</a>");
        }
        body.push_str("</p>");
    }
    let html = format!(
        "<!doctype html><html><head><meta charset=utf-8><title>VEILBIG</title>\
         <style>body{{font:12px/1.35 Segoe UI,sans-serif;margin:8px}}p{{margin:2px 0}}</style>\
         </head><body>{body}</body></html>"
    );
    let path = dir.join("big.html");
    std::fs::write(&path, html).unwrap();
    path
}

/// CPU time (ms) of this test process (the UIA client side).
fn own_cpu_ms() -> u64 {
    unsafe {
        let (mut c, mut e, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let h = windows::Win32::System::Threading::GetCurrentProcess();
        if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_err() {
            return 0;
        }
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        (t(k) + t(u)) / 10_000
    }
}

/// CPU per second spent by the app (all its processes) and by this process
/// in each phase.
fn measure(exe: &str, hwnd: HWND, label: &str) {
    let phase = |secs: u64, scroll: bool| -> (f64, f64) {
        let before = cpu_ms(exe);
        let own_before = own_cpu_ms();
        let t = Instant::now();
        if scroll {
            scroll_for(hwnd, Duration::from_secs(secs));
        } else {
            std::thread::sleep(Duration::from_secs(secs));
        }
        let used = cpu_ms(exe).saturating_sub(before);
        let own = own_cpu_ms().saturating_sub(own_before);
        let s = t.elapsed().as_secs_f64();
        (used as f64 / s, own as f64 / s)
    };
    let (idle, _) = phase(6, false);
    eprintln!("{label} idle, no UIA client at all: app {idle:.1} ms CPU/s");
    // Sensing on (password scans, address bars) with app text off, then on,
    // alternating to average out the app's own background work: the
    // difference is what reading app text costs.
    let mut off = Config::default();
    off.scanning.read_app_text = false;
    let (sense, _rx) = sense_on(hwnd, off.clone());
    let (warm, _) = phase(8, true);
    eprintln!("{label} warm-up (accessibility tree built): app {warm:.1} ms CPU/s");
    for scroll in [false, true] {
        let (mut app_off, mut app_on, mut own_off, mut own_on) = (0.0, 0.0, 0.0, 0.0);
        let rounds = 3;
        for _ in 0..rounds {
            sense.set_config(off.clone());
            std::thread::sleep(Duration::from_millis(2500));
            let (a, o) = phase(6, scroll);
            app_off += a / rounds as f64;
            own_off += o / rounds as f64;
            sense.set_config(Config::default());
            std::thread::sleep(Duration::from_millis(2500));
            let (a, o) = phase(6, scroll);
            app_on += a / rounds as f64;
            own_on += o / rounds as f64;
        }
        eprintln!(
            "{label} {}: app {app_off:.1} -> {app_on:.1} ms CPU/s with app text on \
             ({:+.1}); sensing process {own_off:.1} -> {own_on:.1} ms CPU/s ({:+.1})",
            if scroll { "scrolling" } else { "idle" },
            app_on - app_off,
            own_on - own_off
        );
    }
    let s = sense.stats();
    sense.stop();
    eprintln!(
        "{label} reader: reads {} avg {:.1} ms max {} ms last {} ms; elements {}; \
         candidates {}; events {}; units read {}; timeouts {}; map failures {}",
        s.uia_text_reads,
        s.uia_text_avg_read_ms,
        s.uia_text_max_read_ms,
        s.uia_text_last_read_ms,
        s.uia_text_elements,
        s.uia_text_candidates,
        s.uia_text_events,
        s.uia_text_units,
        s.uia_text_timeouts,
        s.uia_text_map_failures
    );
}

#[test]
#[ignore = "opens Edge on the desktop; measures cost"]
fn cost_in_edge_on_a_big_page() {
    super::super::util::per_monitor_dpi_for_thread();
    let _com = super::super::util::ComGuard::mta().unwrap();
    if edge_exe().is_none() {
        return;
    }
    let dir = scratch_dir("edge-cost");
    // A reused throwaway profile keeps Edge's first-run work out of it.
    let profile = std::env::temp_dir().join("veil-uia-text-cost-profile");
    let page = big_page(&dir);
    let mut edge = open_edge(&page, &profile, 60, 30, 1400, 1000).expect("edge");
    let result = std::panic::catch_unwind(|| {
        let (hwnd, _) = find_window("VEILBIG", Duration::from_secs(20)).expect("window");
        std::thread::sleep(Duration::from_secs(10));
        measure("msedge.exe", hwnd, "Edge");
    });
    kill_tree(&mut edge);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// Idle cost in sequence: no client, sensing without app text, with it, and
/// without it again (does Chromium stay in a costlier mode once text ranges
/// were used?). A reused throwaway profile keeps first-run work out of it.
#[test]
#[ignore = "opens Edge on the desktop; measures cost"]
fn cost_sequence_in_edge() {
    super::super::util::per_monitor_dpi_for_thread();
    let _com = super::super::util::ComGuard::mta().unwrap();
    if edge_exe().is_none() {
        return;
    }
    let dir = scratch_dir("edge-seq");
    let profile = std::env::temp_dir().join("veil-uia-text-cost-profile");
    let page = big_page(&dir);
    let mut edge = open_edge(&page, &profile, 60, 30, 1400, 1000).expect("edge");
    let result = std::panic::catch_unwind(|| {
        let (hwnd, _) = find_window("VEILBIG", Duration::from_secs(20)).expect("window");
        std::thread::sleep(Duration::from_secs(15));
        idle_sequence("msedge.exe", hwnd, "Edge");
    });
    kill_tree(&mut edge);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// The app's CPU while idle, in 20 s spans: no UIA client, sensing without
/// app text, with it, without it again, sensing stopped.
fn idle_sequence(exe: &str, hwnd: HWND, label: &str) {
    let span = |secs: u64| {
        let before = cpu_ms(exe);
        let t = Instant::now();
        std::thread::sleep(Duration::from_secs(secs));
        cpu_ms(exe).saturating_sub(before) as f64 / t.elapsed().as_secs_f64()
    };
    eprintln!("{label} idle, no UIA client: {:.1} ms CPU/s", span(20));
    let mut off = Config::default();
    off.scanning.read_app_text = false;
    let (sense, _rx) = sense_on(hwnd, off.clone());
    std::thread::sleep(Duration::from_secs(10));
    eprintln!(
        "{label} idle, sensing without app text: {:.1} ms CPU/s",
        span(20)
    );
    sense.set_config(Config::default());
    std::thread::sleep(Duration::from_secs(5));
    eprintln!(
        "{label} idle, sensing with app text: {:.1} ms CPU/s",
        span(20)
    );
    sense.set_config(off);
    std::thread::sleep(Duration::from_secs(5));
    eprintln!("{label} idle, app text off again: {:.1} ms CPU/s", span(20));
    let s = sense.stats();
    sense.stop();
    std::thread::sleep(Duration::from_secs(5));
    eprintln!("{label} idle, sensing stopped: {:.1} ms CPU/s", span(20));
    eprintln!(
        "{label} reader: reads {} avg {:.1} ms; elements {}; candidates {}; units read {}",
        s.uia_text_reads,
        s.uia_text_avg_read_ms,
        s.uia_text_elements,
        s.uia_text_candidates,
        s.uia_text_units
    );
}

/// An Electron app: VS Code with a throwaway profile and a big fake file.
#[test]
#[ignore = "opens VS Code on the desktop; measures cost"]
fn cost_in_vscode_on_a_big_file() {
    super::super::util::per_monitor_dpi_for_thread();
    let _com = super::super::util::ComGuard::mta().unwrap();
    let Some(code) = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join(r"Programs\Microsoft VS Code\Code.exe"))
        .filter(|p| p.exists())
    else {
        eprintln!("VS Code not installed; skipping");
        return;
    };
    let dir = scratch_dir("vscode");
    // A reused throwaway profile with updates and telemetry off, so VS Code's
    // own background work stays out of the numbers.
    let user = std::env::temp_dir().join("veil-uia-text-vscode-profile");
    let _ = std::fs::create_dir_all(user.join("User"));
    let _ = std::fs::write(
        user.join("User").join("settings.json"),
        r#"{"update.mode":"none","telemetry.telemetryLevel":"off","workbench.startupEditor":"none","extensions.autoCheckUpdates":false,"extensions.autoUpdate":false,"workbench.enableExperiments":false}"#,
    );
    let file = dir.join("veil-big-notes.txt");
    let mut text = String::new();
    for i in 0..5000 {
        text.push_str(&format!(
            "line {i}: alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo\n"
        ));
        if i % 40 == 7 {
            text.push_str(&format!("contact person{i}@example.com\n"));
        }
    }
    std::fs::write(&file, text).unwrap();
    let mut child = Command::new(code)
        .arg("--user-data-dir")
        .arg(&user)
        .arg("--extensions-dir")
        .arg(user.join("ext"))
        .args([
            "--disable-workspace-trust",
            "--new-window",
            "--skip-welcome",
        ])
        .arg(&file)
        .spawn()
        .expect("vs code starts");
    let result = std::panic::catch_unwind(|| {
        let (hwnd, _) = find_window("veil-big-notes.txt", Duration::from_secs(30)).expect("window");
        std::thread::sleep(Duration::from_secs(3));
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
        std::thread::sleep(Duration::from_secs(10));
        idle_sequence("Code.exe", hwnd, "VS Code");
    });
    kill_tree(&mut child);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// Edge CPU and wall time per read of the visible text on a big page, with
/// the reader's own calls (no events, no timers), to price one read.
#[test]
#[ignore = "opens Edge on the desktop; measures cost"]
fn cost_per_read_in_edge() {
    use windows::Win32::UI::Accessibility::{IUIAutomationTextPattern, UIA_TextPatternId};
    super::super::util::per_monitor_dpi_for_thread();
    let _com = super::super::util::ComGuard::mta().unwrap();
    if edge_exe().is_none() {
        return;
    }
    let dir = scratch_dir("edge-read");
    let page = big_page(&dir);
    let mut edge = open_edge(&page, &dir.join("profile"), 60, 30, 1400, 1000).expect("edge");
    let result = std::panic::catch_unwind(|| unsafe {
        let (hwnd, _) = find_window("VEILBIG", Duration::from_secs(20)).expect("window");
        let automation: IUIAutomation = windows::Win32::System::Com::CoCreateInstance(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
        .unwrap();
        let cond = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
            )
            .unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        let doc = loop {
            let root = automation.ElementFromHandle(hwnd).unwrap();
            if let Ok(d) = root.FindFirst(TreeScope_Descendants, &cond) {
                break d;
            }
            assert!(Instant::now() < end, "no document");
            std::thread::sleep(Duration::from_millis(2500));
        };
        let pattern: IUIAutomationTextPattern = doc.GetCurrentPatternAs(UIA_TextPatternId).unwrap();
        let r = doc.CurrentBoundingRectangle().unwrap();
        let visible = Rect::from_ltrb(r.left, r.top, r.right, r.bottom);
        // Warm up.
        for _ in 0..5 {
            let _ = super::points_range(&pattern, visible);
        }
        std::thread::sleep(Duration::from_secs(2));
        let idle_before = cpu_ms("msedge.exe");
        std::thread::sleep(Duration::from_secs(5));
        let idle = (cpu_ms("msedge.exe") - idle_before) as f64 / 5.0;
        let n = 40;
        let before = cpu_ms("msedge.exe");
        let t = Instant::now();
        let mut units = 0;
        for _ in 0..n {
            if let Ok(Some(range)) = super::points_range(&pattern, visible) {
                units += range
                    .0
                    .GetText(super::MAX_TEXT_UNITS)
                    .map(|b| b.len())
                    .unwrap_or(0);
            }
        }
        let wall = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        let edge_ms = (cpu_ms("msedge.exe") - before) as f64 - idle * t.elapsed().as_secs_f64();
        eprintln!(
            "Edge, big page: one visible-text read takes {wall:.1} ms and costs Edge about \
             {:.1} ms CPU ({} UTF-16 units each; Edge idle {idle:.0} ms CPU/s)",
            edge_ms / n as f64,
            units / n
        );
        // The pieces.
        use windows::Win32::UI::Accessibility::{
            TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Line,
        };
        let price = |name: &str, count: usize, f: &mut dyn FnMut()| {
            let before = cpu_ms("msedge.exe");
            let t = Instant::now();
            f();
            let el = t.elapsed();
            eprintln!(
                "  {name}: {:.2} ms each, Edge {:.2} ms CPU each",
                el.as_secs_f64() * 1000.0 / count as f64,
                ((cpu_ms("msedge.exe") - before) as f64 - idle * el.as_secs_f64()) / count as f64
            );
        };
        let pts = crate::apptext::sample_points(visible);
        let mut hits = Vec::new();
        price("RangeFromPoint", n * pts.len(), &mut || {
            for _ in 0..n {
                hits.clear();
                for &(x, y) in &pts {
                    if let Ok(h) = pattern.RangeFromPoint(POINT { x, y }) {
                        hits.push(h);
                    }
                }
            }
        });
        price("ExpandToEnclosingUnit(Line)", n, &mut || {
            for _ in 0..n {
                let u = hits[0].Clone().unwrap();
                let _ = u.ExpandToEnclosingUnit(TextUnit_Line);
            }
        });
        price("MoveEndpointByUnit(End, Line, 1)", n, &mut || {
            for _ in 0..n {
                let u = hits[hits.len() - 1].Clone().unwrap();
                let _ = u.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Line, 1);
            }
        });
        price("CompareEndpoints", n, &mut || {
            for _ in 0..n {
                let _ = hits[0].CompareEndpoints(
                    TextPatternRangeEndpoint_Start,
                    &hits[1],
                    TextPatternRangeEndpoint_Start,
                );
            }
        });
        // A periodic re-read of an unchanged view: two hit tests, then the
        // cached range's text.
        let (union, first, last) = super::points_range(&pattern, visible).unwrap().unwrap();
        let bound = super::Bound {
            union: super::Mta(union),
            first: super::Mta(first),
            last: super::Mta(last),
            visible,
            at_ms: 0,
        };
        price(
            "unchanged view re-read (same_view + GetText)",
            n,
            &mut || {
                for _ in 0..n {
                    assert!(matches!(super::same_view(&pattern, &bound), Ok(true)));
                    let _ = bound.union.0.GetText(super::MAX_TEXT_UNITS);
                }
            },
        );
    });
    kill_tree(&mut edge);
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
