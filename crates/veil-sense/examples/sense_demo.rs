//! veil-sense demo. Prints window kinds, counts, candidate categories and
//! rects. Never prints screen text, window titles or URLs.
//!
//! ```text
//! cargo run -p veil-sense --example sense_demo                 # live, 15 s
//! cargo run -p veil-sense --example sense_demo -- --ocr-screen  # live + OCR of the primary screen
//! cargo run -p veil-sense --example sense_demo -- synthetic     # OCR a GDI-rendered image of fake data
//! cargo run -p veil-sense --example sense_demo -- --private     # live, private-window verdicts per browser window
//! ```

fn main() {
    #[cfg(windows)]
    demo::main();
    #[cfg(not(windows))]
    eprintln!("veil-sense needs Windows");
}

#[cfg(windows)]
mod demo {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use veil_core::Rect;
    use veil_core::clock::now_ms;
    use veil_core::config::Config;
    use veil_core::frame::{AnalysisFrame, CpuImage};
    use veil_core::scene::{Candidate, PrivateBrowsing, WindowKind};
    use veil_sense::synthetic::{
        self, FAKE_CARD, FAKE_CARD_ONES, FAKE_EMAIL, FAKE_IP, FAKE_PHONE, TextSpec,
    };
    use veil_sense::{Sense, SenseUpdate};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
        CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SRCCOPY,
        SelectObject,
    };
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    pub fn main() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|a| a == "synthetic") {
            synthetic_mode();
        } else {
            let secs = args
                .iter()
                .find_map(|a| a.strip_prefix("--secs=").and_then(|s| s.parse().ok()))
                .unwrap_or(15);
            live_mode(
                args.iter().any(|a| a == "--ocr-screen"),
                args.iter().any(|a| a == "--private"),
                secs,
            );
        }
    }

    fn categories(c: &[Candidate]) -> String {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for x in c {
            *counts.entry(format!("{:?}", x.category)).or_default() += 1;
        }
        if counts.is_empty() {
            return "none".into();
        }
        counts
            .iter()
            .map(|(k, v)| format!("{k}x{v}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn rects(c: &[Candidate]) -> String {
        c.iter()
            .take(6)
            .map(|x| {
                format!(
                    "{:?}@({},{} {}x{}) conf {:.2}",
                    x.category, x.rect.x, x.rect.y, x.rect.w, x.rect.h, x.confidence
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn print_update(u: &SenseUpdate, t0: Instant) {
        let t = t0.elapsed().as_secs_f32();
        match u {
            SenseUpdate::Windows(list) => {
                let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
                for w in list {
                    *kinds.entry(format!("{:?}", w.kind)).or_default() += 1;
                }
                let verified = list.iter().filter(|w| w.verified).count();
                let urls = list.iter().filter(|w| w.url.is_some()).count();
                let fg = list
                    .iter()
                    .find(|w| w.foreground)
                    .map(|w| format!("{:?} ({})", w.kind, w.app.exe))
                    .unwrap_or_else(|| "none".into());
                println!(
                    "[{t:6.2}s] windows: {} {:?} | verified {verified} | urls known {urls} | foreground {fg}",
                    list.len(),
                    kinds
                );
                for w in list
                    .iter()
                    .filter(|w| w.private_browsing != PrivateBrowsing::No)
                {
                    println!(
                        "           private {:?}: {:?} {} pid {} at ({},{} {}x{})",
                        w.private_browsing,
                        w.kind,
                        w.app.exe,
                        w.pid,
                        w.rect.x,
                        w.rect.y,
                        w.rect.w,
                        w.rect.h
                    );
                }
                for w in list
                    .iter()
                    .filter(|w| !matches!(w.kind, WindowKind::Normal))
                    .take(5)
                {
                    println!(
                        "           {:?} {} class={} at ({},{} {}x{})",
                        w.kind, w.app.exe, w.app.class, w.rect.x, w.rect.y, w.rect.w, w.rect.h
                    );
                }
            }
            SenseUpdate::Live { source, candidates } => {
                println!(
                    "[{t:6.2}s] live {:?}: {} candidates [{}] {}",
                    source,
                    candidates.len(),
                    categories(candidates),
                    rects(candidates)
                );
            }
            SenseUpdate::Ocr {
                frame,
                analyzed,
                candidates,
            } => {
                let area: i64 = analyzed.iter().map(Rect::area).sum();
                println!(
                    "[{t:6.2}s] ocr frame {frame}: {} rects analyzed ({:.2} Mpx), {} candidates [{}] {}",
                    analyzed.len(),
                    area as f64 / 1e6,
                    candidates.len(),
                    categories(candidates),
                    rects(candidates)
                );
            }
            SenseUpdate::Health(checks) => {
                for c in checks {
                    println!(
                        "[{t:6.2}s] health {}: {} ({})",
                        c.id,
                        if c.ok { "ok" } else { "FAIL" },
                        c.message
                    );
                }
            }
            SenseUpdate::Game(game) => {
                println!("[{t:6.2}s] game in front: {}", game.is_some());
            }
            SenseUpdate::VeilWindows(stack) => {
                let veil = stack.iter().filter(|l| l.veil).count();
                println!(
                    "[{t:6.2}s] veil windows: {veil} (+{} above them)",
                    stack.len() - veil
                );
            }
            SenseUpdate::ReadAgain(areas) => {
                println!("[{t:6.2}s] read again: {} areas", areas.len());
            }

            SenseUpdate::SeeThrough(list) => {
                println!("[{t:6.2}s] see-through windows: {}", list.len());
            }
        }
    }

    fn primary_screen() -> Rect {
        unsafe {
            Rect::new(
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
            )
        }
    }

    /// Grab the primary screen with GDI (stand-in for veil-capture).
    fn grab(r: Rect) -> Option<CpuImage> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: r.w,
                    biHeight: -r.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old = SelectObject(dc, bmp.into());
            let ok = BitBlt(
                dc,
                0,
                0,
                r.w,
                r.h,
                Some(screen),
                r.x,
                r.y,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok();
            let mut img = CpuImage::new(r.w as u32, r.h as u32);
            if ok && !bits.is_null() {
                let len = img.data.len();
                img.data
                    .copy_from_slice(std::slice::from_raw_parts(bits as *const u8, len));
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            ok.then_some(img)
        }
    }

    /// 64 px tiles that differ between two grabs, as desktop rects.
    fn dirty_tiles(prev: &CpuImage, cur: &CpuImage, origin: Rect) -> Vec<Rect> {
        const T: u32 = 64;
        let mut out = Vec::new();
        for ty in (0..cur.height).step_by(T as usize) {
            for tx in (0..cur.width).step_by(T as usize) {
                let (w, h) = (T.min(cur.width - tx), T.min(cur.height - ty));
                let changed = (ty..ty + h).any(|y| {
                    let a = (y * cur.stride + tx * 4) as usize;
                    let b = a + (w * 4) as usize;
                    prev.data[a..b] != cur.data[a..b]
                });
                if changed {
                    out.push(Rect::new(
                        origin.x + tx as i32,
                        origin.y + ty as i32,
                        w as i32,
                        h as i32,
                    ));
                }
            }
        }
        out
    }

    fn live_mode(ocr_screen: bool, private: bool, secs: u64) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let config = Config {
            hide_private_windows: private,
            ..Config::default()
        };
        let sense = match Sense::start(config, tx) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("sense failed to start: {e}");
                return;
            }
        };
        let screen = primary_screen();
        sense.set_scope(Some(screen), None);
        println!(
            "live mode for {secs} s, scope = primary screen {}x{}{}",
            screen.w,
            screen.h,
            if ocr_screen {
                ", OCR on (GDI grab every second)"
            } else {
                ""
            }
        );
        let t0 = Instant::now();
        let mut prev: Option<CpuImage> = None;
        let mut next_grab = Instant::now();
        let mut frame_id = 0u64;
        while t0.elapsed() < Duration::from_secs(secs) {
            if ocr_screen && Instant::now() >= next_grab {
                next_grab = Instant::now() + Duration::from_secs(1);
                if let Some(img) = grab(screen) {
                    let dirty = match &prev {
                        Some(p) => dirty_tiles(p, &img, screen),
                        None => Vec::new(),
                    };
                    if prev.is_none() || !dirty.is_empty() {
                        frame_id += 1;
                        sense.submit_frame(AnalysisFrame {
                            frame: frame_id,
                            captured_ms: now_ms(),
                            area: screen,
                            dirty,
                            paced: Vec::new(),
                            image: Arc::new(img.clone()),
                            kind: Default::default(),
                        });
                    }
                    prev = Some(img);
                }
            }
            if let Ok(u) = rx.recv_timeout(Duration::from_millis(50)) {
                print_update(&u, t0);
            }
        }
        let (cx, cy) = (screen.w / 2, screen.h / 2);
        match sense.window_at(cx, cy) {
            Some(w) => println!("window at screen centre: {:?} ({})", w.kind, w.app.exe),
            None => println!("window at screen centre: none"),
        }
        let started = Instant::now();
        match sense.element_rect_at(cx, cy) {
            Some(r) => println!(
                "element at screen centre: ({},{} {}x{}) in {} ms",
                r.x,
                r.y,
                r.w,
                r.h,
                started.elapsed().as_millis()
            ),
            None => println!("element at screen centre: none"),
        }
        match sense.last_foreground(&[std::process::id()]) {
            Some(w) => println!("last foreground: {:?} ({})", w.kind, w.app.exe),
            None => println!("last foreground: none"),
        }
        println!(
            "heartbeat age: {} ms",
            now_ms().saturating_sub(sense.heartbeat_ms())
        );
        println!("stats: {:#?}", sense.stats());
        let stopping = Instant::now();
        sense.stop();
        println!("stopped in {} ms", stopping.elapsed().as_millis());
    }

    fn synthetic_mode() {
        let fakes = [FAKE_EMAIL, FAKE_CARD, FAKE_PHONE, FAKE_IP];
        println!(
            "one-shot OCR of synthetic fake data (found / {}; columns: email card phone ip):",
            fakes.len()
        );
        println!("  px  mode   scale  found  ms   which");
        for px in [11, 12, 14, 16, 20] {
            for dark in [false, true] {
                for scale in [Some(1.0f32), Some(1.5), Some(2.0), None] {
                    let (img, _) = synthetic::fake_data_image(px, dark);
                    let started = Instant::now();
                    match synthetic::ocr_image_at_scale(&img, (0, 0), scale) {
                        Ok(layout) => {
                            let found: Vec<bool> = fakes
                                .iter()
                                .map(|f| synthetic::layout_contains(&layout, f))
                                .collect();
                            println!(
                                "  {px:>2}  {:<5}  {:<5}  {}/{}    {:<4} {}",
                                if dark { "dark" } else { "light" },
                                scale.map(|s| format!("{s:.1}x")).unwrap_or("auto".into()),
                                found.iter().filter(|f| **f).count(),
                                fakes.len(),
                                started.elapsed().as_millis(),
                                found
                                    .iter()
                                    .map(|f| if *f { 'Y' } else { '-' })
                                    .collect::<String>()
                            );
                        }
                        Err(e) => {
                            println!("  OCR unavailable: {e}");
                            return;
                        }
                    }
                }
            }
        }

        // Known engine gap: lines with "1111" runs are dropped by Windows OCR.
        let runs = [TextSpec::new(&format!("Card {FAKE_CARD_ONES}"), 20, 20, 18)];
        let img = synthetic::render_text(500, 70, &runs, false);
        if let Ok(layout) = synthetic::ocr_image_at_scale(&img, (0, 0), None) {
            println!(
                "\nknown gap: line with the 4111 1111... test card read: {} (Windows OCR drops lines with '1111' runs)",
                if synthetic::layout_contains(&layout, FAKE_CARD_ONES) {
                    "yes"
                } else {
                    "no"
                }
            );
        }

        println!("\nend to end through Sense (submit_frame -> SenseUpdate::Ocr):");
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut config = Config::default();
        config.scanning.uia = false;
        let sense = match Sense::start(config, tx) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("sense failed to start: {e}");
                return;
            }
        };
        let (img, _) = synthetic::fake_data_image(14, false);
        let area = Rect::new(0, 0, img.width as i32, img.height as i32);
        sense.set_scope(Some(area), None);
        let t0 = Instant::now();
        let image = Arc::new(img);
        sense.submit_frame(AnalysisFrame {
            frame: 1,
            captured_ms: now_ms(),
            area,
            dirty: Vec::new(),
            paced: Vec::new(),
            image: image.clone(),
            kind: Default::default(),
        });
        // A second frame where only the card line changed.
        let line = (14.0f32 * 1.8).ceil() as i32;
        let card_line = Rect::new(0, 16 + 3 * line, 64, line);
        let mut got = 0;
        let mut sent_second = false;
        while t0.elapsed() < Duration::from_secs(15) && got < 2 {
            let Ok(u) = rx.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            if let SenseUpdate::Ocr { frame, .. } = &u {
                got += 1;
                if *frame == 1 && !sent_second {
                    sent_second = true;
                    sense.submit_frame(AnalysisFrame {
                        frame: 2,
                        captured_ms: now_ms(),
                        area,
                        dirty: vec![card_line],
                        paced: Vec::new(),
                        image: image.clone(),
                        kind: Default::default(),
                    });
                }
            }
            if !matches!(u, SenseUpdate::Windows(_)) {
                print_update(&u, t0);
            }
        }
        let s = sense.stats();
        println!(
            "pipeline: {} rounds, {} tiles, {} words, avg round {:.0} ms, {} candidates",
            s.ocr_rounds, s.ocr_tiles, s.ocr_words, s.ocr_avg_round_ms, s.ocr_candidates
        );
        sense.stop();
    }
}
