//! End-to-end Windows integration test: a synthetic source window goes
//! through the real pipeline, and the test captures Veil's off-screen output
//! window with Windows.Graphics.Capture and checks the pixels.
//!
//! Manual: `cargo test -p veil-capture -- --ignored --nocapture end_to_end`.
//! Uses only synthetic content; every window is off-screen except the
//! (hidden) preview.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISwapChain1,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassExW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

use veil_core::clock::now_ms;
use veil_core::config::{HideStyle, PanicMode};
use veil_core::frame::CpuImage;
use veil_core::scene::{CandidateSource, Region, RegionSnapshot};
use veil_core::{Category, Rect};

use super::capture::{Source, WgcCapture, frame_texture};
use super::device::Gpu;
use super::monitors::{set_thread_per_monitor_v2, virtual_desktop};
use super::util::{Event, hwnd_u64};
use crate::coords::offscreen_origin;
use crate::{CaptureTarget, Pipeline, PipelineEvent, PipelineOptions};

const W: u32 = 320;
const H: u32 = 240;

unsafe extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Synthetic content: top-left quadrant a 4 px black/white checkerboard,
/// top-right green, bottom-left blue, bottom-right white.
fn pattern() -> Vec<u8> {
    let mut px = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let bgra = match (x < W / 2, y < H / 2) {
                (true, true) => {
                    if ((x / 4) + (y / 4)) % 2 == 0 {
                        [0, 0, 0, 255]
                    } else {
                        [255, 255, 255, 255]
                    }
                }
                (false, true) => [0, 255, 0, 255],
                (true, false) => [255, 0, 0, 255],
                (false, false) => [255, 255, 255, 255],
            };
            let i = ((y * W + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&bgra);
        }
    }
    px
}

struct Synthetic {
    hwnd: HWND,
    chain: IDXGISwapChain1,
    content: ID3D11Texture2D,
    rect: Rect,
}

impl Synthetic {
    fn new(gpu: &Gpu) -> Self {
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: w!("VeilTestSource"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let vd = virtual_desktop();
            // Off-screen below the spike's spot; WGC captures swapchain windows there.
            let (x, y) = offscreen_origin(&vd, W as i32, H as i32, 64);
            let y = y + 600;
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("VeilTestSource"),
                w!("Veil test source"),
                WS_POPUP,
                x,
                y,
                W as i32,
                H as i32,
                None,
                None,
                None,
                None,
            )
            .expect("source window");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: W,
                Height: H,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let chain = gpu
                .dxgi_factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
                .expect("source swapchain");
            let data = pattern();
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: data.as_ptr() as *const _,
                SysMemPitch: W * 4,
                SysMemSlicePitch: 0,
            };
            let tdesc = D3D11_TEXTURE2D_DESC {
                Width: W,
                Height: H,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                ..Default::default()
            };
            let mut content = None;
            gpu.device
                .CreateTexture2D(&tdesc, Some(&init), Some(&mut content))
                .expect("pattern texture");
            Self {
                hwnd,
                chain,
                content: content.unwrap(),
                rect: Rect::new(x, y, W as i32, H as i32),
            }
        }
    }

    fn present(&self, gpu: &Gpu) {
        unsafe {
            let buf: ID3D11Texture2D = self.chain.GetBuffer(0).expect("buffer");
            gpu.context.CopyResource(&buf, &self.content);
            let _ = self.chain.Present(0, DXGI_PRESENT(0));
        }
    }

    /// Paint `r` (window pixels) one colour (BGRA) in the content; shows at
    /// the next `present`.
    fn fill(&self, gpu: &Gpu, r: Rect, bgra: [u8; 4]) {
        let data = bgra.repeat((r.w * r.h) as usize);
        let b = D3D11_BOX {
            left: r.x as u32,
            top: r.y as u32,
            front: 0,
            right: r.right() as u32,
            bottom: r.bottom() as u32,
            back: 1,
        };
        unsafe {
            gpu.context.UpdateSubresource(
                &self.content,
                0,
                Some(&b),
                data.as_ptr() as *const _,
                (r.w * 4) as u32,
                0,
            );
        }
    }
}

fn read_frame(gpu: &Gpu, frame: &windows::Graphics::Capture::Direct3D11CaptureFrame) -> CpuImage {
    unsafe {
        let tex = frame_texture(frame).expect("texture");
        let size = frame.ContentSize().expect("size");
        let (w, h) = (size.Width as u32, size.Height as u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        gpu.device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .expect("staging");
        let staging = staging.unwrap();
        let b = windows::Win32::Graphics::Direct3D11::D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: w,
            bottom: h,
            back: 1,
        };
        gpu.context
            .CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex, 0, Some(&b));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .expect("map");
        let mut img = CpuImage::new(w, h);
        for y in 0..h as usize {
            let src = (map.pData as *const u8).add(y * map.RowPitch as usize);
            std::ptr::copy_nonoverlapping(
                src,
                img.data.as_mut_ptr().add(y * img.stride as usize),
                (w * 4) as usize,
            );
        }
        gpu.context.Unmap(&staging, 0);
        img
    }
}

/// Pixel at a fractional position of the image (robust to size changes).
fn at(img: &CpuImage, fx: f32, fy: f32) -> [u8; 4] {
    let x = ((img.width as f32 * fx) as u32).min(img.width - 1);
    let y = ((img.height as f32 * fy) as u32).min(img.height - 1);
    img.pixel(x, y)
}

fn close(a: [u8; 4], b: [u8; 3]) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= 3)
}

/// Capture the output until `pred` holds for a frame (or time runs out).
fn wait_output(
    gpu: &Gpu,
    cap: &WgcCapture,
    src: &Synthetic,
    timeout_ms: u64,
    pred: impl Fn(&CpuImage) -> bool,
) -> Option<CpuImage> {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last = None;
    while Instant::now() < end {
        src.present(gpu);
        pump(20);
        while let Some(f) = cap.next_frame() {
            let img = read_frame(gpu, &f);
            if img.width == W && img.height == H && pred(&img) {
                return Some(img);
            }
            last = Some(img);
        }
    }
    eprintln!("timed out; last frame {:?}", last);
    None
}

fn region_variance(img: &CpuImage, r: Rect) -> f64 {
    let mut vals = Vec::new();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            vals.push(img.pixel(x as u32, y as u32)[1] as f64);
        }
    }
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64
}

#[test]
#[ignore = "manual Windows integration test (windows + GPU + Windows.Graphics.Capture)"]
fn end_to_end_compose_of_synthetic_window() {
    set_thread_per_monitor_v2();
    let gpu = Gpu::new().expect("gpu");
    let src = Synthetic::new(&gpu);
    src.present(&gpu);
    pump(50);

    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, an_rx) = crossbeam_channel::bounded(1);
    let mut opts = PipelineOptions {
        holdback_ms: 50,
        show_preview: false,
        show_highlights: false,
        ..PipelineOptions::default()
    };
    opts.style.kind = HideStyle::Solid;
    opts.style.color = "#ff00ff".into();
    opts.style.label = false;
    let pipeline = Pipeline::new(opts.clone(), ev_tx, an_tx).expect("pipeline");
    let out_hwnd = pipeline.output_hwnd();
    assert_ne!(out_hwnd, 0);
    assert!(pipeline.own_windows().contains(&out_hwnd));
    // Own windows can't be captured.
    assert!(
        pipeline
            .start_capture(CaptureTarget::Window { hwnd: out_hwnd })
            .is_err()
    );

    let out_cap = WgcCapture::start(
        &gpu,
        Source::Window { hwnd: out_hwnd },
        Arc::new(Event::new().unwrap()),
    )
    .expect("capture output window");

    pipeline
        .start_capture(CaptureTarget::Window {
            hwnd: hwnd_u64(src.hwnd),
        })
        .expect("start capture");
    assert_eq!(pipeline.scope(), Some(src.rect));

    // Before any regions arrive the output must not show the source.
    let standby = wait_output(&gpu, &out_cap, &src, 1500, |img| {
        // Standby card: black corners, and nowhere near the green quadrant.
        close(at(img, 0.75, 0.25), [0, 0, 0]) && close(at(img, 0.02, 0.02), [0, 0, 0])
    });
    assert!(standby.is_some(), "standby card expected before regions");

    // Cover the top-left quadrant (desktop coordinates).
    let tl = Rect::new(src.rect.x, src.rect.y, W as i32 / 2, H as i32 / 2);
    let snapshot = RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![Region {
            rect: tl,
            category: Category::Email,
            source: CandidateSource::Ocr,
            window: None,
        }],
        pending_areas: vec![],
    };
    pipeline.submit_regions(snapshot);
    let solid = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        close(at(img, 0.12, 0.12), [255, 0, 255])
            && close(at(img, 0.75, 0.25), [0, 255, 0])
            && close(at(img, 0.25, 0.75), [255, 0, 0])
            && close(at(img, 0.75, 0.75), [255, 255, 255])
    })
    .expect("solid cover over exactly the region, rest untouched");
    // Exactly the rect: the pixel just outside it is the source.
    assert!(close(solid.pixel(W / 2, 10), [0, 255, 0]));
    assert!(close(solid.pixel(W / 2 - 1, 10), [255, 0, 255]));
    assert!(close(solid.pixel(10, H / 2), [255, 0, 0]));

    // Blur: the checkerboard turns into a flat-ish grey, nothing like the source.
    opts.style.kind = HideStyle::Blur;
    pipeline.set_options(opts.clone());
    let blurred = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        let p = at(img, 0.12, 0.12);
        p[1] > 40 && p[1] < 215 && close(at(img, 0.75, 0.25), [0, 255, 0])
    })
    .expect("blurred cover");
    let inner = Rect::new(8, 8, W as i32 / 2 - 16, H as i32 / 2 - 16);
    let var_out = region_variance(&blurred, inner);
    eprintln!("checkerboard variance after blur: {var_out:.1} (source ~16256)");
    assert!(var_out < 1500.0, "blur must destroy the pattern");

    // Pixelate: big quantized blocks, the 4 px checkerboard is gone too.
    opts.style.kind = HideStyle::Pixelate;
    pipeline.set_options(opts.clone());
    let pixelated = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        let p = at(img, 0.12, 0.12);
        p[1] > 40 && p[1] < 215 && close(at(img, 0.75, 0.25), [0, 255, 0])
    })
    .expect("pixelated cover");
    let var_px = region_variance(&pixelated, inner);
    eprintln!("checkerboard variance after pixelate: {var_px:.1}");
    assert!(var_px < 1500.0, "pixelate must destroy the pattern");

    // Labels: the pill draws something over the solid cover.
    opts.style.kind = HideStyle::Solid;
    opts.style.label = true;
    pipeline.set_options(opts.clone());
    let labelled = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        close(at(img, 0.05, 0.05), [255, 0, 255]) && !close(at(img, 0.25, 0.25), [255, 0, 255])
    });
    assert!(
        labelled.is_some(),
        "label pill expected in the middle of the cover"
    );
    // Later frames reuse the drawn label: still there, the same pixels, and
    // nothing but the pill drawn over the cover.
    let first = labelled.expect("labelled frame");
    std::thread::sleep(std::time::Duration::from_millis(200));
    let again = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        close(at(img, 0.05, 0.05), [255, 0, 255]) && close(at(img, 0.45, 0.05), [255, 0, 255])
    })
    .expect("cover with its label on a later frame");
    assert_eq!(
        at(&again, 0.25, 0.25),
        at(&first, 0.25, 0.25),
        "the label is drawn the same on every frame"
    );

    // Unverified pending area: the whole source changed at its first frame and
    // nothing was verified, so a pending area over the bottom-right is covered.
    let br = Rect::new(
        src.rect.x + W as i32 / 2,
        src.rect.y + H as i32 / 2,
        W as i32 / 2,
        H as i32 / 2,
    );
    opts.style.label = false;
    pipeline.set_options(opts.clone());
    pipeline.submit_regions(RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![],
        pending_areas: vec![br],
    });
    let pending = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        close(at(img, 0.75, 0.75), [255, 0, 255]) && close(at(img, 0.75, 0.25), [0, 255, 0])
    });
    assert!(pending.is_some(), "unverified pending area must be covered");
    // Verify everything: the pending cover goes away.
    pipeline.mark_verified(pipeline.latest_frame_id(), &[src.rect]);
    let verified = wait_output(&gpu, &out_cap, &src, 3000, |img| {
        close(at(img, 0.75, 0.75), [255, 255, 255])
    });
    assert!(verified.is_some(), "verified tiles are shown");

    // Click to reveal: new content under a revealed thing is covered again
    // by capture itself, with nothing from the engine or sensing.
    pipeline.submit_regions(RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![],
        pending_areas: vec![],
    });
    pipeline.set_reveals(vec![crate::RevealWatch {
        id: 41,
        rect: br,
        category: Category::Email,
        since: pipeline.latest_frame_id(),
    }]);
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, |img| close(
            at(img, 0.75, 0.75),
            [255, 255, 255]
        ))
        .is_some(),
        "an unchanged reveal shows"
    );
    assert!(pipeline.changed_reveals().is_empty());
    let local_br = Rect::new(W as i32 / 2, H as i32 / 2, W as i32 / 2, H as i32 / 2);
    src.fill(&gpu, local_br, [255, 0, 0, 255]);
    src.present(&gpu);
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, |img| close(
            at(img, 0.75, 0.75),
            [255, 0, 255]
        ))
        .is_some(),
        "a reveal whose pixels changed is covered again at once"
    );
    assert!(
        wait_event(&ev_rx, 2000, |e| matches!(
            e,
            PipelineEvent::RevealsChanged(ids) if ids == &[41]
        ))
        .is_some(),
        "the engine is told"
    );
    assert_eq!(pipeline.changed_reveals(), vec![41]);
    // Still covered while the engine keeps sending it.
    pipeline.set_reveals(vec![crate::RevealWatch {
        id: 41,
        rect: br,
        category: Category::Email,
        since: 1,
    }]);
    pump(200);
    assert!(
        wait_output(&gpu, &out_cap, &src, 1000, |img| close(
            at(img, 0.75, 0.75),
            [255, 0, 255]
        ))
        .is_some()
    );
    pipeline.set_reveals(vec![]);
    assert!(pipeline.changed_reveals().is_empty());
    src.fill(&gpu, local_br, [255, 255, 255, 255]);
    src.present(&gpu);
    pipeline.mark_verified(pipeline.latest_frame_id(), &[src.rect]);

    // Panic (black) and back.
    let mut black_opts = opts.clone();
    black_opts.panic_mode = PanicMode::Black;
    pipeline.set_options(black_opts);
    pipeline.set_panic(true);
    let black = wait_output(&gpu, &out_cap, &src, 2000, |img| {
        close(at(img, 0.75, 0.25), [0, 0, 0]) && close(at(img, 0.75, 0.75), [0, 0, 0])
    });
    assert!(black.is_some(), "panic black");
    pipeline.set_panic(false);
    pipeline.set_options(opts.clone());
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, |img| close(
            at(img, 0.75, 0.25),
            [0, 255, 0]
        ))
        .is_some(),
        "stream resumes after panic"
    );

    // Pause card: black background.
    pipeline.set_paused(true);
    assert!(
        wait_output(&gpu, &out_cap, &src, 2000, |img| close(
            at(img, 0.9, 0.1),
            [0, 0, 0]
        ))
        .is_some(),
        "pause card"
    );
    // The user's own picture (a synthetic blue square), no text: it fills the card.
    let blue = crate::pause_image::PauseImage::from_premultiplied_bgra(
        64,
        64,
        [255u8, 0, 0, 255].repeat(64 * 64),
    )
    .expect("picture");
    let mut picture_opts = opts.clone();
    picture_opts.pause_text = String::new();
    picture_opts.pause_image = Some(blue);
    pipeline.set_options(picture_opts);
    assert!(
        wait_output(&gpu, &out_cap, &src, 2000, |img| close(
            at(img, 0.5, 0.5),
            [255, 0, 0] // BGRA
        ))
        .is_some(),
        "pause picture"
    );
    pipeline.set_options(opts.clone());
    pipeline.set_paused(false);

    // The highlight overlay (drawn by the compose thread on the UI thread's
    // windows) draws the covers.
    pipeline.submit_regions(RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![Region {
            rect: Rect::new(src.rect.x + 8, src.rect.y + 8, 60, 20),
            category: Category::Email,
            source: CandidateSource::Ocr,
            window: None,
        }],
        pending_areas: vec![],
    });
    let shared = pipeline.inner.shared_for_tests();
    let before = shared
        .overlay_frames
        .load(std::sync::atomic::Ordering::Relaxed);
    pipeline.set_highlights_visible(true);
    let t = Instant::now();
    while shared
        .overlay_frames
        .load(std::sync::atomic::Ordering::Relaxed)
        == before
        && t.elapsed() < Duration::from_secs(3)
    {
        pump(20);
    }
    assert!(
        !shared.highlight_windows.lock().is_empty(),
        "no highlight windows"
    );
    assert!(
        shared
            .overlay_frames
            .load(std::sync::atomic::Ordering::Relaxed)
            > before,
        "the highlight overlay never drew"
    );
    pipeline.set_highlights_visible(false);

    // Watchdog black-out layer (what a stall engages) without stalling.
    pipeline
        .inner
        .shared_for_tests()
        .update_ui(|u| u.blackout = true);
    let blacked = wait_output(&gpu, &out_cap, &src, 2000, |img| {
        close(at(img, 0.75, 0.25), [0, 0, 0]) && close(at(img, 0.75, 0.75), [0, 0, 0])
    });
    assert!(
        blacked.is_some(),
        "black-out layer must be captured as black"
    );
    if let Some(img) = &blacked {
        eprintln!("black-out alpha: {}", at(img, 0.5, 0.5)[3]);
    }
    pipeline
        .inner
        .shared_for_tests()
        .update_ui(|u| u.blackout = false);
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, |img| close(
            at(img, 0.75, 0.25),
            [0, 255, 0]
        ))
        .is_some(),
        "stream visible again after black-out"
    );

    let stats = pipeline.stats();
    eprintln!("stats: {stats:?}");
    assert!(pipeline.latest_frame_id() > 0);
    assert!(pipeline.heartbeat_ms() > 0);

    // Analysis frames arrived with desktop coordinates inside the source.
    let mut analysed = 0;
    while let Ok(a) = an_rx.try_recv() {
        assert!(src.rect.contains(&a.area), "{:?}", a.area);
        assert_eq!(a.image.width as i32, a.area.w);
        analysed += 1;
    }
    eprintln!("analysis frames waiting: {analysed}");

    // Source closes: SourceLost, back to standby.
    unsafe {
        let _ = DestroyWindow(src.hwnd);
    }
    pump(400);
    let lost = ev_rx
        .try_iter()
        .any(|e| matches!(e, PipelineEvent::SourceLost));
    assert!(lost, "SourceLost after the window closed");
    drop(out_cap);
    drop(pipeline);
    pump(50);
}

fn wait_event(
    rx: &crossbeam_channel::Receiver<PipelineEvent>,
    timeout_ms: u64,
    pred: impl Fn(&PipelineEvent) -> bool,
) -> Option<PipelineEvent> {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < end {
        pump(10);
        while let Ok(e) = rx.try_recv() {
            if pred(&e) {
                return Some(e);
            }
        }
    }
    None
}

#[test]
#[ignore = "manual Windows integration test (windows + GPU + Windows.Graphics.Capture)"]
fn watchdog_blacks_out_on_stall_and_crash() {
    set_thread_per_monitor_v2();
    let gpu = Gpu::new().expect("gpu");
    let src = Synthetic::new(&gpu);
    src.present(&gpu);
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, _an_rx) = crossbeam_channel::bounded(1);
    let mut opts = PipelineOptions {
        holdback_ms: 50,
        show_preview: false,
        show_highlights: false,
        ..PipelineOptions::default()
    };
    opts.style.kind = HideStyle::Solid;
    opts.style.label = false;
    let pipeline = Pipeline::new(opts, ev_tx, an_tx).expect("pipeline");
    let out_cap = WgcCapture::start(
        &gpu,
        Source::Window {
            hwnd: pipeline.output_hwnd(),
        },
        Arc::new(Event::new().unwrap()),
    )
    .expect("capture output");
    pipeline
        .start_capture(CaptureTarget::Window {
            hwnd: hwnd_u64(src.hwnd),
        })
        .expect("start");
    let snap = |p: &Pipeline| RegionSnapshot {
        frame: p.latest_frame_id(),
        regions: vec![],
        pending_areas: vec![],
    };
    pipeline.submit_regions(snap(&pipeline));
    let green = |img: &CpuImage| close(at(img, 0.75, 0.25), [0, 255, 0]);
    let black = |img: &CpuImage| {
        close(at(img, 0.75, 0.25), [0, 0, 0]) && close(at(img, 0.75, 0.75), [0, 0, 0])
    };
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, green).is_some(),
        "stream up"
    );

    // Stall the compose loop for 2.5 s: black after ~1 s, then recovery.
    pipeline
        .inner
        .send_for_tests(super::shared::Command::Stall(2500));
    let engaged = wait_event(&ev_rx, 2500, |e| {
        matches!(e, PipelineEvent::FailSafe { engaged: true, .. })
    });
    assert!(engaged.is_some(), "stall must engage the fail-safe");
    assert!(
        wait_output(&gpu, &out_cap, &src, 1500, black).is_some(),
        "output black while stalled"
    );
    let released = wait_event(&ev_rx, 4000, |e| {
        matches!(e, PipelineEvent::FailSafe { engaged: false, .. })
    });
    assert!(released.is_some(), "fail-safe releases after recovery");
    assert!(
        wait_output(&gpu, &out_cap, &src, 3000, green).is_some(),
        "stream back"
    );

    // Crash the compose thread: black, restart, capture resumes, stream
    // after fresh regions.
    pipeline.inner.send_for_tests(super::shared::Command::Crash);
    let engaged = wait_event(&ev_rx, 2000, |e| {
        matches!(e, PipelineEvent::FailSafe { engaged: true, .. })
    });
    assert!(engaged.is_some(), "crash must engage the fail-safe");
    assert!(
        wait_output(&gpu, &out_cap, &src, 1500, black).is_some(),
        "output black after crash"
    );
    let released = wait_event(&ev_rx, 5000, |e| {
        matches!(e, PipelineEvent::FailSafe { engaged: false, .. })
    });
    assert!(
        released.is_some(),
        "restarted compose thread releases the fail-safe"
    );
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut back = false;
    while Instant::now() < deadline && !back {
        pipeline.submit_regions(snap(&pipeline));
        back = wait_output(&gpu, &out_cap, &src, 300, green).is_some();
    }
    assert!(back, "stream back after restart");
    drop(out_cap);
    drop(pipeline);
    unsafe {
        let _ = DestroyWindow(src.hwnd);
    }
    pump(50);
}

#[test]
#[ignore = "manual Windows integration test (shows the pick dim on screen for a moment)"]
fn pick_mode_outcomes() {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP,
    };

    use super::shared::WM_VEIL_PICK_ESC;
    use super::util::hwnd;
    use crate::{PickKind, PickOutcome};

    set_thread_per_monitor_v2();
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, _an_rx) = crossbeam_channel::bounded(1);
    let opts = PipelineOptions {
        show_preview: false,
        show_highlights: false,
        ..PipelineOptions::default()
    };
    let pipeline = Pipeline::new(opts, ev_tx, an_tx).expect("pipeline");
    let shared = pipeline.inner.shared_for_tests();
    let overlays = shared.overlays.lock().clone();
    assert!(!overlays.is_empty(), "one overlay per monitor");
    let controller = shared.windows.lock().controller;
    let pick = |rx: &crossbeam_channel::Receiver<PipelineEvent>| {
        wait_event(rx, 2000, |e| matches!(e, PipelineEvent::Pick(_))).and_then(|e| match e {
            PipelineEvent::Pick(o) => Some(o),
            _ => None,
        })
    };

    // A click without movement gives the cursor position.
    pipeline.begin_pick(PickKind::Click);
    pump(200);
    let mut cur = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cur);
        let _ = PostMessageW(
            Some(hwnd(overlays[0])),
            WM_LBUTTONDOWN,
            WPARAM(1),
            LPARAM(0),
        );
        let _ = PostMessageW(Some(hwnd(overlays[0])), WM_LBUTTONUP, WPARAM(0), LPARAM(0));
    }
    match pick(&ev_rx) {
        Some(PickOutcome::Point { x, y }) => {
            assert!((x - cur.x).abs() <= 6 && (y - cur.y).abs() <= 6)
        }
        other => panic!("expected a point, got {other:?}"),
    }

    // Esc cancels.
    pipeline.begin_pick(PickKind::Box);
    pump(200);
    unsafe {
        let _ = PostMessageW(
            Some(hwnd(controller)),
            WM_VEIL_PICK_ESC,
            WPARAM(0),
            LPARAM(0),
        );
    }
    assert_eq!(pick(&ev_rx), Some(PickOutcome::Cancelled));

    // A new request supersedes a running one, which reports Cancelled.
    pipeline.begin_pick(PickKind::Box);
    pump(100);
    pipeline.begin_pick(PickKind::Click);
    assert_eq!(pick(&ev_rx), Some(PickOutcome::Cancelled));
    unsafe {
        let _ = PostMessageW(
            Some(hwnd(controller)),
            WM_VEIL_PICK_ESC,
            WPARAM(0),
            LPARAM(0),
        );
    }
    assert_eq!(pick(&ev_rx), Some(PickOutcome::Cancelled));
    drop(pipeline);
    pump(50);
}

// ---- the highlight overlay keeps up with scrolling ------------------------

const SW: u32 = 480;
const SH: u32 = 1000;
/// Height of the page the scroller scrolls through.
const PAGE_H: u32 = 2048;

/// Grey noise: every row differs, so each scroll step is provable.
fn noise_page() -> Vec<u8> {
    let mut px = vec![0u8; (SW * PAGE_H * 4) as usize];
    let mut x: u32 = 0x9E37_79B9;
    for p in px.as_chunks_mut::<4>().0 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let v = (x & 0xFF) as u8;
        *p = [v, v, v, 255];
    }
    px
}

/// A window showing a tall page at any scroll offset.
struct Scroller {
    hwnd: HWND,
    chain: IDXGISwapChain1,
    page: ID3D11Texture2D,
    rect: Rect,
}

impl Scroller {
    fn new(gpu: &Gpu) -> Self {
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: w!("VeilTestScroller"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let vd = virtual_desktop();
            let (x, y) = offscreen_origin(&vd, SW as i32, SH as i32, 64);
            let y = y + 1400;
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("VeilTestScroller"),
                w!("Veil test scroller"),
                WS_POPUP,
                x,
                y,
                SW as i32,
                SH as i32,
                None,
                None,
                None,
                None,
            )
            .expect("scroller window");
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: SW,
                Height: SH,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let chain = gpu
                .dxgi_factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
                .expect("scroller swapchain");
            let data = noise_page();
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: data.as_ptr() as *const _,
                SysMemPitch: SW * 4,
                SysMemSlicePitch: 0,
            };
            let tdesc = D3D11_TEXTURE2D_DESC {
                Width: SW,
                Height: PAGE_H,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                ..Default::default()
            };
            let mut page = None;
            gpu.device
                .CreateTexture2D(&tdesc, Some(&init), Some(&mut page))
                .expect("page texture");
            Self {
                hwnd,
                chain,
                page: page.unwrap(),
                rect: Rect::new(x, y, SW as i32, SH as i32),
            }
        }
    }

    /// Show the page scrolled down by `offset` px and wait for the
    /// compositor to pick it up.
    fn show(&self, gpu: &Gpu, offset: u32) {
        let offset = offset.min(PAGE_H - SH);
        unsafe {
            let buf: ID3D11Texture2D = self.chain.GetBuffer(0).expect("buffer");
            let b = D3D11_BOX {
                left: 0,
                top: offset,
                front: 0,
                right: SW,
                bottom: offset + SH,
                back: 1,
            };
            gpu.context
                .CopySubresourceRegion(&buf, 0, 0, 0, 0, &self.page, 0, Some(&b));
            let _ = self.chain.Present(1, DXGI_PRESENT(0));
            let _ = DwmFlush();
        }
    }
}

impl Drop for Scroller {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn drain_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct ErrStats {
    n: usize,
    mean: f64,
    mean_abs: f64,
    max_abs: f64,
    /// Frame-to-frame change of the error: how unevenly the box moves.
    jitter: f64,
}

fn err_stats(errs: &[f64]) -> ErrStats {
    let n = errs.len().max(1) as f64;
    let jitter = if errs.len() > 1 {
        errs.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (errs.len() - 1) as f64
    } else {
        0.0
    };
    ErrStats {
        n: errs.len(),
        mean: errs.iter().sum::<f64>() / n,
        mean_abs: errs.iter().map(|e| e.abs()).sum::<f64>() / n,
        max_abs: errs.iter().fold(0.0, |m, e| m.max(e.abs())),
        jitter,
    }
}

/// Read an item at the top, scroll at `speed` (px/ms) until it nearly
/// leaves the window, stop, and compare the overlay with where it is.
fn scroll_once(
    gpu: &Gpu,
    src: &Scroller,
    pipeline: &Pipeline,
    shared: &super::shared::Shared,
    speed: f64,
) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(400) {
        src.show(gpu, 0);
        drain_messages();
    }
    assert!(pipeline.latest_frame_id() > 0, "no frames captured");
    let item = Rect::new(src.rect.x + 60, src.rect.y + 940, 200, 24);
    pipeline.submit_regions(RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![Region {
            rect: item,
            category: Category::Email,
            source: CandidateSource::Ocr,
            window: None,
        }],
        pending_areas: vec![],
    });
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(200) {
        src.show(gpu, 0);
        drain_messages();
    }
    shared.overlay_trace.lock().clear();
    let scroll_ms = (880.0 / speed) as u64;
    let mut shown: Vec<(u64, u32)> = Vec::new();
    let t0 = now_ms();
    loop {
        let t = now_ms() - t0;
        if t > scroll_ms {
            // Stopped: like a browser, it doesn't draw again.
            drain_messages();
            std::thread::sleep(Duration::from_millis(2));
            if t > scroll_ms + 400 {
                break;
            }
            continue;
        }
        let off = (speed * t as f64).round() as u32;
        src.show(gpu, off);
        shown.push((now_ms(), off));
        drain_messages();
    }
    let trace = shared.overlay_trace.lock().clone();
    // Where the item is on screen at `t`: the newest offset shown by then.
    let expected_y = |t: u64| -> Option<f64> {
        let i = shown.partition_point(|&(at, _)| at <= t);
        (i > 0).then(|| (item.y - shown[i - 1].1 as i32) as f64)
    };
    let steady = t0 + 200..t0 + scroll_ms - 50;
    let (mut drawn, mut raw) = (Vec::new(), Vec::new());
    let mut boxes = Vec::new();
    for e in trace.iter().filter(|e| steady.contains(&e.target)) {
        boxes.push(e.drawn.len());
        let (Some(exp), Some(d), Some(u)) =
            (expected_y(e.target), e.drawn.first(), e.unpredicted.first())
        else {
            continue;
        };
        drawn.push(d.y as f64 - exp);
        raw.push(u.y as f64 - exp);
    }
    let d = err_stats(&drawn);
    let r = err_stats(&raw);
    eprintln!(
        "overlay vs content while scrolling at {} px/s, {} drawings: carried ahead: mean {:+.1} px, |mean| {:.1}, max {:.1}, jitter {:.1}; without: mean {:+.1}, |mean| {:.1}, max {:.1}, jitter {:.1}",
        speed * 1000.0,
        d.n,
        d.mean,
        d.mean_abs,
        d.max_abs,
        d.jitter,
        r.mean,
        r.mean_abs,
        r.max_abs,
        r.jitter
    );
    // Right after an abrupt stop: how far past the content boxes go.
    let stop = t0 + scroll_ms;
    let overshoot = trace
        .iter()
        .filter(|e| (stop..stop + 200).contains(&e.target))
        .filter_map(|e| Some(e.drawn.first()?.y as f64 - expected_y(e.target)?))
        .fold(0.0f64, |m, e| m.max(-e));
    eprintln!("  after an abrupt stop, boxes overshoot by up to {overshoot:.0} px");
    if std::env::var_os("VEIL_TRACE_STOP").is_some() {
        for e in trace
            .iter()
            .filter(|e| (stop - 30..stop + 120).contains(&e.target))
        {
            let rel = |t: Option<u64>| t.map(|t| t as i64 - stop as i64);
            eprintln!(
                "    t{:+} aimed {:?} frame {:?} newest {:?} drawn {:?} raw {:?} content {:?}",
                e.target as i64 - stop as i64,
                rel(Some(e.aimed)),
                rel(e.frame_ms),
                rel(e.newest_ms),
                e.drawn.first().map(|r| r.y - item.y),
                e.unpredicted.first().map(|r| r.y - item.y),
                expected_y(e.target).map(|y| y as i32 - item.y)
            );
        }
    }
    let last = trace.last().expect("drawings after the scroll");
    let settled = expected_y(last.target).expect("shown");
    assert!(d.n >= 15, "too few drawings while scrolling: {}", d.n);
    assert!(
        boxes.iter().all(|&n| n == 1),
        "one box per hidden thing while it moves: {boxes:?}"
    );
    assert!(d.mean_abs < r.mean_abs, "carrying ahead should help");
    assert!(
        d.mean_abs < 4.0 + 6.0 * speed,
        "boxes trail the content: {:.1} px",
        d.mean_abs
    );
    // At most about a frame of motion: the last frame before an abrupt stop
    // still looks like motion until the next one doesn't come.
    assert!(
        overshoot <= 8.0 + 30.0 * speed,
        "boxes run past content that stopped: {overshoot:.0} px"
    );
    assert_eq!(last.drawn.len(), 1);
    assert!(
        (last.drawn[0].y as f64 - settled).abs() <= 1.0,
        "boxes settle on the content once it stops"
    );
}

#[test]
#[ignore = "manual Windows integration test (windows + GPU + Windows.Graphics.Capture)"]
fn overlay_keeps_up_with_a_scroll() {
    set_thread_per_monitor_v2();
    let gpu = Gpu::new().expect("gpu");
    let src = Scroller::new(&gpu);
    let (ev_tx, _ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, _an_rx) = crossbeam_channel::bounded(1);
    let opts = PipelineOptions {
        holdback_ms: 50,
        show_preview: false,
        show_highlights: true,
        ..PipelineOptions::default()
    };
    let pipeline = Pipeline::new(opts, ev_tx, an_tx).expect("pipeline");
    pipeline
        .start_capture(CaptureTarget::Window {
            hwnd: hwnd_u64(src.hwnd),
        })
        .expect("start capture");
    let shared = pipeline.inner.shared_for_tests();
    pipeline.set_highlights_visible(true);
    // A steady scroll, then a fast flick.
    for speed in [0.4f64, 1.5] {
        scroll_once(&gpu, &src, &pipeline, shared, speed);
    }
    pipeline.set_highlights_visible(false);
    drop(pipeline);
}

// ---- Veil's own windows: highlights stay off them, notes stay out of the way

/// A plain window standing in for one of Veil's (the app, say).
fn stand_in(r: Rect) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Veil stand-in"),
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
        .expect("stand-in window")
    }
}

#[test]
#[ignore = "manual Windows integration test (windows + GPU + Windows.Graphics.Capture; shows a heads-up note for ~5 s)"]
fn overlay_keeps_off_veil_windows_and_notes_stay_out_of_the_way() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetWindowDisplayAffinity, GetWindowLongW, HWND_TOP,
        IsWindowVisible, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };

    use super::util::hwnd;
    use crate::HeadsUp;
    use veil_core::scene::ScreenLayer;

    set_thread_per_monitor_v2();
    let gpu = Gpu::new().expect("gpu");
    // Everything but the note stays off-screen: the overlay works the same
    // there (drawings outside a monitor just land nowhere).
    let src = Scroller::new(&gpu);
    let (ev_tx, _ev_rx) = crossbeam_channel::unbounded();
    let (an_tx, _an_rx) = crossbeam_channel::bounded(1);
    let opts = PipelineOptions {
        holdback_ms: 50,
        show_preview: false,
        show_highlights: true,
        ..PipelineOptions::default()
    };
    let pipeline = Pipeline::new(opts, ev_tx, an_tx).expect("pipeline");
    pipeline
        .start_capture(CaptureTarget::Window {
            hwnd: hwnd_u64(src.hwnd),
        })
        .expect("start capture");
    let shared = pipeline.inner.shared_for_tests();
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(400) {
        src.show(&gpu, 0);
        drain_messages();
    }
    let item = Rect::new(src.rect.x + 40, src.rect.y + 60, 300, 40);
    pipeline.submit_regions(RegionSnapshot {
        frame: pipeline.latest_frame_id(),
        regions: vec![Region {
            rect: item,
            category: Category::Email,
            source: CandidateSource::Ocr,
            window: None,
        }],
        pending_areas: vec![],
    });
    pump(300);

    // Sensing reports a Veil window over part of the box.
    let mut at = Rect::new(src.rect.x + 200, src.rect.y + 20, 240, 160);
    let veil = stand_in(at);
    unsafe {
        let _ = ShowWindow(veil, SW_SHOWNOACTIVATE);
    }
    shared.overlay_trace.lock().clear();
    pipeline.set_veil_windows(vec![ScreenLayer {
        id: hwnd_u64(veil),
        rect: at,
        veil: true,
    }]);
    let clip_is = |want: &[Rect], within_ms: u64| -> Option<u64> {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(within_ms) {
            pump(2);
            if shared
                .overlay_trace
                .lock()
                .last()
                .is_some_and(|e| e.clip == want && !e.drawn.is_empty())
            {
                return Some(t.elapsed().as_millis() as u64);
            }
        }
        None
    };
    assert!(clip_is(&[at], 500).is_some(), "the overlay keeps off it");

    // Dragged: the clip follows every move within about a frame or two.
    let mut lags = Vec::new();
    for step in 0..40 {
        at = Rect::new(
            at.x + 6,
            at.y + if step % 2 == 0 { 3 } else { -3 },
            at.w,
            at.h,
        );
        unsafe {
            let _ = SetWindowPos(
                veil,
                Some(HWND_TOP),
                at.x,
                at.y,
                at.w,
                at.h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        let lag = clip_is(&[at], 300).expect("the clip follows the drag");
        lags.push(lag);
        pump(8);
    }
    // Resized.
    at = Rect::new(at.x, at.y, at.w + 120, at.h + 40);
    unsafe {
        let _ = SetWindowPos(
            veil,
            Some(HWND_TOP),
            at.x,
            at.y,
            at.w,
            at.h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
    lags.push(clip_is(&[at], 300).expect("the clip follows a resize"));
    lags.sort_unstable();
    let p50 = lags[lags.len() / 2];
    let max = *lags.last().unwrap_or(&0);
    eprintln!("clip follows a dragged Veil window: median {p50} ms, max {max} ms");
    assert!(p50 <= 40, "median lag {p50} ms");
    // Hidden: the whole box is drawn again.
    unsafe {
        let _ = ShowWindow(veil, SW_HIDE);
    }
    assert!(clip_is(&[], 300).is_some(), "a hidden window doesn't clip");

    // A heads-up note: shown without focus, excluded from capture,
    // click-through, and the overlay keeps off it too.
    if super::heads_up::quiet_time() {
        eprintln!("an exclusive full-screen app or presentation runs: note checks skipped");
    } else {
        let fg = unsafe { GetForegroundWindow() };
        pipeline.show_heads_up(HeadsUp {
            title: "Test note. It's hidden.",
            detail: "Synthetic test content.",
            near: None,
        });
        pump(400);
        let note = hwnd(shared.windows.lock().heads_up);
        assert!(!note.0.is_null(), "note window exists");
        unsafe {
            assert!(IsWindowVisible(note).as_bool(), "note shows");
            assert_eq!(GetForegroundWindow(), fg, "the note took focus");
            let mut affinity = 0u32;
            GetWindowDisplayAffinity(note, &mut affinity).expect("affinity");
            assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0, "never on a stream");
            let ex = GetWindowLongW(note, GWL_EXSTYLE) as u32;
            for (flag, what) in [
                (WS_EX_NOACTIVATE.0, "no-activate"),
                (WS_EX_TRANSPARENT.0, "click-through"),
                (WS_EX_TOPMOST.0, "topmost"),
                (WS_EX_LAYERED.0, "layered"),
            ] {
                assert!(ex & flag != 0, "note is {what}");
            }
        }
        let note_at = super::overlay::visible_bounds(hwnd_u64(note)).expect("note bounds");
        assert!(
            clip_is(&[note_at], 300).is_some(),
            "the overlay keeps off the note"
        );
        // It goes away by itself.
        let t = Instant::now();
        while unsafe { IsWindowVisible(note) }.as_bool() && t.elapsed() < Duration::from_secs(8) {
            pump(50);
        }
        assert!(
            !unsafe { IsWindowVisible(note) }.as_bool(),
            "note went away"
        );
        assert!(clip_is(&[], 300).is_some());
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "focus never moved");
    }
    pipeline.set_highlights_visible(false);
    drop(pipeline);
    unsafe {
        let _ = DestroyWindow(veil);
    }
}
