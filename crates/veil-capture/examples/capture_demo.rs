//! Manual check of the capture pipeline on the primary monitor.
//!
//! ```text
//! cargo run -p veil-capture --example capture_demo --release -- [--seconds 20] [--pick] [--shareable]
//! ```
//!
//! Protects the primary monitor for ~20 s with a couple of fake regions (one
//! moving), a pending area and a fake "OCR" that verifies whatever it is sent
//! after a short delay. Shows the viewer preview (bottom right) and the
//! highlight outlines. The output window itself is off-screen; the preview
//! shows exactly what it shows. Panic and pause are exercised half way.
//! `--pick` also starts pick mode once (click, drag or Esc).
//!
//! Prints stats and events only, never pixels.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use veil_capture::source::monitors;
use veil_capture::{CaptureTarget, PickKind, Pipeline, PipelineEvent, PipelineOptions};
use veil_core::scene::{CandidateSource, Region, RegionSnapshot};
use veil_core::{Category, Rect};

fn main() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().collect();
    let seconds = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(20)
        .clamp(3, 600);
    let pick = args.iter().any(|a| a == "--pick");
    let shareable = args.iter().any(|a| a == "--shareable");

    let Some(mon) = monitors().into_iter().find(|m| m.primary) else {
        eprintln!("no monitor found");
        return;
    };
    let m = mon.rect;
    eprintln!("primary monitor {}x{} at ({}, {})", m.w, m.h, m.x, m.y);

    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, an_rx) = crossbeam_channel::bounded(1);
    let options = PipelineOptions {
        holdback_ms: 100,
        show_preview: true,
        show_highlights: true,
        ..PipelineOptions::default()
    };
    let pipeline = match Pipeline::new(options, ev_tx, an_tx) {
        Ok(p) => Arc::new(p),
        Err(e) => {
            eprintln!("pipeline: {e}");
            return;
        }
    };
    pipeline.set_output_shareable(shareable);
    eprintln!(
        "output window {} (off-screen), own windows: {}",
        pipeline.output_source_id(),
        pipeline.own_windows().len()
    );
    if let Err(e) = pipeline.start_capture(CaptureTarget::Monitor { rect: m }) {
        eprintln!("start_capture: {e}");
        return;
    }

    // Fake OCR: "reads" each analysis frame for 40 ms, then verifies it.
    let ocr_pipeline = pipeline.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let ocr_stop = stop.clone();
    let ocr = std::thread::spawn(move || {
        let mut frames = 0u64;
        let mut pixels = 0u64;
        while !ocr_stop.load(Ordering::SeqCst) {
            let Ok(a) = an_rx.recv_timeout(Duration::from_millis(100)) else {
                continue;
            };
            frames += 1;
            pixels += a.area.area() as u64;
            std::thread::sleep(Duration::from_millis(40));
            let rects = if a.dirty.is_empty() {
                vec![a.area]
            } else {
                a.dirty.clone()
            };
            ocr_pipeline.mark_verified(a.frame, &rects);
        }
        (frames, pixels)
    });

    let start = Instant::now();
    let mut last_report = Instant::now();
    let mut panicked = false;
    let mut paused = false;
    let mut picked = false;
    let half = seconds as f32 / 2.0;
    while start.elapsed() < Duration::from_secs(seconds) {
        let t = start.elapsed().as_secs_f32();
        // Static "email" near the top-left, a "password" sliding left/right.
        let fixed = Rect::new(m.x + m.w / 20, m.y + m.h / 10, m.w / 4, m.h / 18);
        let phase = (t * 0.6).sin() * 0.5 + 0.5;
        let moving = Rect::new(
            m.x + (phase * (m.w as f32 * 0.6)) as i32 + m.w / 20,
            m.y + m.h / 3,
            m.w / 5,
            m.h / 22,
        );
        // The right third is a "terminal": changes there stay covered until verified.
        let pending = Rect::new(
            m.x + m.w * 2 / 3,
            m.y + m.h / 6,
            m.w / 3 - m.w / 40,
            m.h / 2,
        );
        pipeline.submit_regions(RegionSnapshot {
            frame: pipeline.latest_frame_id(),
            regions: vec![
                Region {
                    rect: fixed,
                    category: Category::Email,
                    source: CandidateSource::Ocr,
                    window: None,
                },
                Region {
                    rect: moving,
                    category: Category::Password,
                    source: CandidateSource::Uia,
                    window: None,
                },
            ],
            pending_areas: vec![pending],
        });

        if !panicked && t > half - 2.0 {
            panicked = true;
            eprintln!("[{t:5.1}s] panic on (freeze) for 1 s");
            pipeline.set_panic(true);
        }
        if panicked && t > half - 1.0 && t < half {
            pipeline.set_panic(false);
        }
        if !paused && t > half {
            paused = true;
            eprintln!("[{t:5.1}s] pause on for 1.5 s");
            pipeline.set_paused(true);
        }
        if paused && t > half + 1.5 {
            pipeline.set_paused(false);
        }
        if pick && !picked && t > 3.0 {
            picked = true;
            eprintln!("[{t:5.1}s] pick mode: click, drag a box or press Esc");
            pipeline.begin_pick(PickKind::Box);
        }

        for e in ev_rx.try_iter() {
            match e {
                PipelineEvent::Pick(o) => eprintln!("[{t:5.1}s] pick: {o:?}"),
                PipelineEvent::SourceMoved(r) => eprintln!("[{t:5.1}s] source moved: {r:?}"),
                PipelineEvent::SourceLost => eprintln!("[{t:5.1}s] source lost"),
                PipelineEvent::FailSafe { engaged, reason } => {
                    eprintln!("[{t:5.1}s] fail-safe engaged={engaged}: {reason}")
                }
                PipelineEvent::RevealsChanged(ids) => {
                    eprintln!("[{t:5.1}s] reveals covered again: {}", ids.len())
                }
                PipelineEvent::Error(msg) => eprintln!("[{t:5.1}s] error: {msg}"),
            }
        }
        if last_report.elapsed() >= Duration::from_secs(2) {
            last_report = Instant::now();
            let s = pipeline.stats();
            eprintln!(
                "[{t:5.1}s] fps {:5.1}  latency {:5.1} ms  dropped {}  frame #{}",
                s.fps,
                s.latency_ms,
                s.dropped_frames,
                pipeline.latest_frame_id()
            );
        }
        std::thread::sleep(Duration::from_millis(33));
    }

    let stats = pipeline.stats();
    eprintln!("final: {stats:?}");
    stop.store(true, Ordering::SeqCst);
    match ocr.join() {
        Ok((frames, px)) => eprintln!("fake OCR got {frames} analysis frames, {px} pixels total"),
        Err(_) => eprintln!("fake OCR thread panicked"),
    }
    // Last handle: stops the threads and closes every Veil window.
    drop(pipeline);
    eprintln!("done; all Veil windows closed");
}
