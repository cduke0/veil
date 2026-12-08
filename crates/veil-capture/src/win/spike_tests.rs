//! Off-screen capture spike: can Windows.Graphics.Capture read the pixels of
//! a window that sits entirely outside every monitor? (docs/capture.md)
//!
//! Manual: `cargo test -p veil-capture -- --ignored --nocapture offscreen`.
//! Creates small off-screen windows only; nothing appears on screen.

use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOP, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{Interface, PCWSTR, w};

use super::capture::{Source, WgcCapture, frame_texture};
use super::device::Gpu;
use super::monitors::{set_thread_per_monitor_v2, virtual_desktop};
use super::util::{Event, hwnd_u64};
use crate::coords::offscreen_origin;

const W: i32 = 320;
const H: i32 = 240;

unsafe extern "system" fn proc_(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

fn class(name: PCWSTR, rgb: (u8, u8, u8)) {
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(COLORREF(
            rgb.0 as u32 | (rgb.1 as u32) << 8 | (rgb.2 as u32) << 16,
        ));
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: name,
            hbrBackground: brush,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

fn popup(class: PCWSTR, x: i32, y: i32, ex: WINDOW_EX_STYLE) -> HWND {
    unsafe {
        CreateWindowExW(
            ex,
            class,
            w!("Veil spike"),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            W,
            H,
            None,
            None,
            None,
            None,
        )
        .expect("create window")
    }
}

fn child(class: PCWSTR, parent: HWND, visible: bool) -> HWND {
    let style = if visible {
        WS_CHILD | WS_VISIBLE
    } else {
        WS_CHILD
    };
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            style,
            0,
            0,
            W,
            H,
            Some(parent),
            None,
            None,
            None,
        )
        .expect("create child")
    }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn swapchain(gpu: &Gpu, hwnd: HWND) -> IDXGISwapChain1 {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: W as u32,
        Height: H as u32,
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
    unsafe {
        gpu.dxgi_factory
            .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
            .expect("swapchain")
    }
}

fn present(gpu: &Gpu, sc: &IDXGISwapChain1, rgba: [f32; 4]) {
    unsafe {
        let buf: ID3D11Texture2D = sc.GetBuffer(0).expect("buffer");
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        gpu.device
            .CreateRenderTargetView(&buf, None, Some(&mut rtv))
            .expect("rtv");
        gpu.context
            .ClearRenderTargetView(rtv.as_ref().unwrap(), &rgba);
        let _ = sc.Present(0, DXGI_PRESENT(0));
    }
}

/// BGRA of the captured frame's center pixel.
fn center_pixel(gpu: &Gpu, frame: &windows::Graphics::Capture::Direct3D11CaptureFrame) -> [u8; 4] {
    unsafe {
        let tex = frame_texture(frame).expect("frame texture");
        let size = frame.ContentSize().expect("size");
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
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
        let (cx, cy) = ((size.Width / 2) as u32, (size.Height / 2) as u32);
        let b = D3D11_BOX {
            left: cx,
            top: cy,
            front: 0,
            right: cx + 1,
            bottom: cy + 1,
            back: 1,
        };
        gpu.context
            .CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex, 0, Some(&b));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
            .expect("map");
        let p = std::slice::from_raw_parts(map.pData as *const u8, 4);
        let px = [p[0], p[1], p[2], p[3]];
        gpu.context.Unmap(&staging, 0);
        px
    }
}

/// Capture `hwnd` until the center pixel matches `want` (BGR) or time runs out.
fn wait_for_color(
    gpu: &Gpu,
    cap: &WgcCapture,
    want: [u8; 3],
    timeout_ms: u64,
    mut tick: impl FnMut(),
) -> (bool, Option<[u8; 4]>, u32) {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last = None;
    let mut frames = 0;
    while Instant::now() < end {
        tick();
        pump(10);
        while let Some(f) = cap.next_frame() {
            frames += 1;
            let px = center_pixel(gpu, &f);
            last = Some(px);
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 2;
            if close(px[0], want[0]) && close(px[1], want[1]) && close(px[2], want[2]) {
                return (true, last, frames);
            }
        }
    }
    (false, last, frames)
}

#[test]
#[ignore = "manual Windows integration test (creates off-screen windows, uses the GPU)"]
fn offscreen_window_capture_spike() {
    set_thread_per_monitor_v2();
    let gpu = Gpu::new().expect("gpu");
    let vd = virtual_desktop();
    let (x, y) = offscreen_origin(&vd, W, H, 64);
    eprintln!("virtual desktop {vd:?}; placing spike windows at ({x}, {y})");
    class(w!("VeilSpikeRed"), (255, 0, 0));
    class(w!("VeilSpikeBlack"), (0, 0, 0));
    let ev = Arc::new(Event::new().unwrap());

    // A: plain GDI-painted window (class background brush).
    let gdi = popup(
        w!("VeilSpikeRed"),
        x,
        y,
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
    );
    unsafe {
        let _ = ShowWindow(gdi, SW_SHOWNOACTIVATE);
    }
    pump(100);
    let cap = WgcCapture::start(
        &gpu,
        Source::Window {
            hwnd: hwnd_u64(gdi),
        },
        ev.clone(),
    )
    .expect("capture gdi window");
    let (gdi_ok, gdi_px, gdi_frames) = wait_for_color(&gpu, &cap, [0, 0, 255], 2000, || {});
    eprintln!("A  GDI off-screen tool window: ok={gdi_ok} px={gdi_px:?} frames={gdi_frames}");
    drop(cap);

    // B: flip-model swapchain directly on an off-screen tool window, content changes.
    let sw = popup(
        w!("VeilSpikeBlack"),
        x,
        y + H + 16,
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
    );
    unsafe {
        let _ = ShowWindow(sw, SW_SHOWNOACTIVATE);
    }
    let sc = swapchain(&gpu, sw);
    present(&gpu, &sc, [0.0, 1.0, 0.0, 1.0]);
    pump(50);
    let cap = WgcCapture::start(&gpu, Source::Window { hwnd: hwnd_u64(sw) }, ev.clone())
        .expect("capture swapchain window");
    let (green_ok, green_px, _) = wait_for_color(&gpu, &cap, [0, 255, 0], 2000, || {
        present(&gpu, &sc, [0.0, 1.0, 0.0, 1.0])
    });
    let (blue_ok, blue_px, _) = wait_for_color(&gpu, &cap, [255, 0, 0], 2000, || {
        present(&gpu, &sc, [0.0, 0.0, 1.0, 1.0])
    });
    eprintln!(
        "B  swapchain off-screen tool window: green={green_ok} {green_px:?} blue={blue_ok} {blue_px:?}"
    );
    drop(cap);

    // C: Veil's real layout: parent + swapchain child + hidden blackout child.
    let parent = popup(
        w!("VeilSpikeBlack"),
        x + W + 16,
        y,
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
    );
    let surface = child(w!("VeilSpikeBlack"), parent, true);
    let blackout = child(w!("VeilSpikeBlack"), parent, false);
    unsafe {
        let _ = ShowWindow(parent, SW_SHOWNOACTIVATE);
    }
    let sc2 = swapchain(&gpu, surface);
    present(&gpu, &sc2, [0.0, 1.0, 0.0, 1.0]);
    let cap = WgcCapture::start(
        &gpu,
        Source::Window {
            hwnd: hwnd_u64(parent),
        },
        ev.clone(),
    )
    .expect("capture parent");
    let (child_ok, child_px, _) = wait_for_color(&gpu, &cap, [0, 255, 0], 2000, || {
        present(&gpu, &sc2, [0.0, 1.0, 0.0, 1.0])
    });
    unsafe {
        let _ = SetWindowPos(
            blackout,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    let (black_gdi_ok, black_gdi_px, _) = wait_for_color(&gpu, &cap, [0, 0, 0], 2000, || {});
    unsafe {
        let _ = ShowWindow(blackout, SW_HIDE);
        let _ = ShowWindow(surface, SW_HIDE);
    }
    let (hidden_ok, hidden_px, _) = wait_for_color(&gpu, &cap, [0, 0, 0], 2000, || {});
    eprintln!(
        "C  child swapchain: green={child_ok} {child_px:?}; GDI blackout child shown: black={black_gdi_ok} {black_gdi_px:?}; surface hidden: black={hidden_ok} {hidden_px:?}"
    );
    drop(cap);

    // D: same as B but a normal app window (taskbar button), still off-screen.
    let app = popup(w!("VeilSpikeBlack"), x, y + 2 * (H + 16), WS_EX_APPWINDOW);
    unsafe {
        let _ = ShowWindow(app, SW_SHOWNOACTIVATE);
    }
    let sc3 = swapchain(&gpu, app);
    present(&gpu, &sc3, [1.0, 0.0, 1.0, 1.0]);
    let cap = WgcCapture::start(
        &gpu,
        Source::Window {
            hwnd: hwnd_u64(app),
        },
        ev,
    )
    .expect("capture app window");
    let (app_ok, app_px, _) = wait_for_color(&gpu, &cap, [255, 0, 255], 2000, || {
        present(&gpu, &sc3, [1.0, 0.0, 1.0, 1.0])
    });
    eprintln!("D  swapchain off-screen app window: ok={app_ok} {app_px:?}");
    drop(cap);

    drop((sc, sc2, sc3));
    unsafe {
        for h in [gdi, sw, parent, app] {
            let _ = DestroyWindow(h);
        }
    }
    pump(50);
    let _ = (gpu.device.as_raw(), 0);
    assert!(
        green_ok && blue_ok,
        "swapchain window must be captured off-screen"
    );
    assert!(child_ok, "child swapchain must be captured off-screen");
    assert!(app_ok, "shareable (app) window must be captured off-screen");
}
