//! The window thread: Veil's output window, viewer preview, highlight
//! overlays and pick mode. All of these windows live on this one thread,
//! which only pumps messages. The compose thread renders into the output and
//! preview through swapchains on their child "surface" windows.
//!
//! - Output: off-screen (never on any monitor), sized to the source,
//!   "Veil — Protected Stream". Tool window by default; a normal app window
//!   when shareable. A hidden black child sits above the swapchain surface;
//!   the watchdog shows it to black out the stream without the compose thread.
//! - Preview: small, resizable, topmost, `WDA_EXCLUDEFROMCAPTURE`.
//! - Overlays: one per monitor, layered + click-through + topmost,
//!   `WDA_EXCLUDEFROMCAPTURE`. In pick mode they become interactive.
//! - Heads-up note: small, layered, click-through, topmost, never
//!   activated, `WDA_EXCLUDEFROMCAPTURE` (see `win::heads_up`).
//!
//! When the preview or the note moves, shows or hides, the compose thread is
//! poked so the highlight overlay keeps off them at once.

use std::cell::{Cell, RefCell};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_LINE_JOIN_ROUND,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACK_BRUSH, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, FillRect, GetDC,
    GetStockObject, HBITMAP, HBRUSH, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, w};

use veil_core::Rect;

use super::device::create_any_d3d;
use super::heads_up::{NOTE_TIMER, NoteWindow};
use super::monitors::{self, set_thread_per_monitor_v2};
use super::shared::{
    Shared, UiWindows, WM_VEIL_DISPLAY, WM_VEIL_PICK_ESC, WM_VEIL_QUIT, WM_VEIL_SYNC,
};
use super::util::{hwnd, hwnd_u64};
use crate::coords::offscreen_origin;
use crate::pick::{classify, drag_rect, is_drag};
use crate::style::Rgba;
use crate::{CaptureError, PickKind, PickOutcome, PipelineEvent};

pub const OUTPUT_TITLE: PCWSTR = w!("Veil \u{2014} Protected Stream");
pub const PREVIEW_TITLE: PCWSTR = w!("Veil \u{2014} Viewer preview");
const OVERLAY_TITLE: PCWSTR = w!("Veil highlights");
const NOTE_TITLE: PCWSTR = w!("Veil heads-up");

const CLASS_CONTROLLER: PCWSTR = w!("VeilCaptureController");
const CLASS_OUTPUT: PCWSTR = w!("VeilOutputWindow");
const CLASS_PREVIEW: PCWSTR = w!("VeilPreviewWindow");
const CLASS_SURFACE: PCWSTR = w!("VeilSurface");
const CLASS_OVERLAY: PCWSTR = w!("VeilHighlightOverlay");
const CLASS_NOTE: PCWSTR = w!("VeilHeadsUpNote");

/// Gap between the virtual desktop and the output window.
const OFFSCREEN_MARGIN: i32 = 64;
const PICK_TIMER: usize = 1;
/// Pick mode gives up after this long without a click.
const PICK_TIMEOUT_MS: u32 = 60_000;
const PICK_REDRAW_INTERVAL: Duration = Duration::from_millis(16);

thread_local! {
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
    /// Where the output window must stay (read by its WM_WINDOWPOSCHANGING).
    static OUT_POS: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    static CONTROLLER: Cell<isize> = const { Cell::new(0) };
    /// (parent, child) pairs whose children track the parent's client size.
    static CHILDREN: RefCell<Vec<(isize, isize)>> = const { RefCell::new(Vec::new()) };
    static SHARED: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
}

/// Run `f` with the UI state, unless it's already borrowed (re-entrant
/// message) or gone.
fn with_ui<R>(f: impl FnOnce(&mut UiState) -> R) -> Option<R> {
    UI.with(|u| match u.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => None,
    })
}

/// Window procedures must never unwind into user32. A panic marks the UI
/// thread poisoned; the compose loop and the watchdog then black out.
fn guarded(
    h: HWND,
    m: u32,
    wp: WPARAM,
    lp: LPARAM,
    f: impl FnOnce() -> Option<LRESULT>,
) -> LRESULT {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Some(r)) => r,
        Ok(None) => unsafe { DefWindowProcW(h, m, wp, lp) },
        Err(_) => {
            SHARED.with(|s| {
                if let Some(s) = s.borrow().as_ref() {
                    s.ui_poisoned.store(true, Ordering::SeqCst);
                    s.wake.set();
                }
            });
            unsafe { DefWindowProcW(h, m, wp, lp) }
        }
    }
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.unwrap_or_default().into()
}

fn black_brush() -> HBRUSH {
    HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0)
}

fn register_classes() {
    let classes: [(PCWSTR, WNDPROC, bool); 6] = [
        (CLASS_CONTROLLER, Some(controller_proc), false),
        (CLASS_OUTPUT, Some(output_proc), true),
        (CLASS_PREVIEW, Some(preview_proc), true),
        (CLASS_SURFACE, Some(surface_proc), true),
        (CLASS_OVERLAY, Some(overlay_proc), false),
        (CLASS_NOTE, Some(note_proc), false),
    ];
    for (name, proc_, black) in classes {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc_,
            hInstance: instance(),
            lpszClassName: name,
            hbrBackground: if black {
                black_brush()
            } else {
                HBRUSH::default()
            },
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            ..Default::default()
        };
        // Zero means "already registered" for a second pipeline in the process.
        unsafe { RegisterClassExW(&wc) };
    }
}

fn create(
    ex: WINDOW_EX_STYLE,
    class: PCWSTR,
    title: PCWSTR,
    style: WINDOW_STYLE,
    r: Rect,
    parent: Option<HWND>,
) -> Result<HWND, CaptureError> {
    unsafe {
        CreateWindowExW(
            ex,
            class,
            title,
            style,
            r.x,
            r.y,
            r.w.max(1),
            r.h.max(1),
            parent,
            None,
            Some(instance()),
            None,
        )
    }
    .map_err(|e| CaptureError::Other(format!("CreateWindowEx: {e}")))
}

fn exclude_from_capture(h: HWND) -> bool {
    unsafe { SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
}

/// A per-pixel-alpha surface for one overlay window.
pub(super) struct LayerSurface {
    pub(super) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub(super) rt: ID2D1DCRenderTarget,
    w: i32,
    h: i32,
}

impl LayerSurface {
    pub(super) fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    pub(super) fn new(factory: &ID2D1Factory, w: i32, h: i32) -> Option<Self> {
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            ReleaseDC(None, screen);
            if dc.is_invalid() {
                return None;
            }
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
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = factory.CreateDCRenderTarget(&props).ok()?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            if rt.BindDC(dc, &rect).is_err() {
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bmp,
                old,
                rt,
                w,
                h,
            })
        }
    }
}

impl Drop for LayerSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Opaque black for the watchdog, drawn with this thread's own small D3D
/// device so it works while the compose thread is stuck. It has to be a
/// swapchain: GDI content of an off-screen window is not captured (see
/// docs/capture.md, "Off-screen capture").
struct Blackout {
    context: ID3D11DeviceContext,
    chains: Vec<(IDXGISwapChain1, ID3D11RenderTargetView)>,
    _device: ID3D11Device,
}

impl Blackout {
    fn new(children: &[HWND]) -> Option<Self> {
        let (device, context) = create_any_d3d().ok()?;
        let factory: IDXGIFactory2 = unsafe {
            device
                .cast::<IDXGIDevice>()
                .and_then(|d| d.GetAdapter())
                .and_then(|a| a.GetParent())
        }
        .ok()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 16,
            Height: 16,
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
        let mut chains = Vec::new();
        for &h in children {
            let chain =
                unsafe { factory.CreateSwapChainForHwnd(&device, h, &desc, None, None) }.ok()?;
            let buf: ID3D11Texture2D = unsafe { chain.GetBuffer(0) }.ok()?;
            let mut rtv = None;
            unsafe { device.CreateRenderTargetView(&buf, None, Some(&mut rtv)) }.ok()?;
            chains.push((chain, rtv?));
        }
        let b = Self {
            context,
            chains,
            _device: device,
        };
        b.present();
        Some(b)
    }

    fn present(&self) {
        for (chain, rtv) in &self.chains {
            unsafe {
                self.context
                    .ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
                let _ = chain.Present(0, DXGI_PRESENT(0));
            }
        }
    }
}

struct Overlay {
    hwnd: HWND,
    rect: Rect,
    /// The monitor's DPI scale (1.0 = 96 dpi).
    scale: f32,
    excluded: bool,
    surface: Option<LayerSurface>,
    visible: bool,
    /// Something non-transparent is currently drawn.
    dirty: bool,
}

struct Pick {
    kind: PickKind,
    down: Option<(i32, i32)>,
    cur: (i32, i32),
    dragging: bool,
    last_draw: Instant,
}

#[derive(Default)]
struct Applied {
    preview_visible: bool,
    highlights_visible: bool,
    shareable: bool,
    output_size: (u32, u32),
    blackout: bool,
    pick_seq: u64,
    note_seq: u64,
}

struct UiState {
    shared: Arc<Shared>,
    events: Sender<PipelineEvent>,
    win: UiWindows,
    preview_excluded: bool,
    applied: Applied,
    /// Pick-mode windows (dim and selection; interactive while picking).
    overlays: Vec<Overlay>,
    /// Highlight windows (drawn by the compose thread, see `overlay`).
    highlight_windows: Vec<HWND>,
    d2d: Option<ID2D1Factory>,
    dashed: Option<ID2D1StrokeStyle>,
    pick: Option<Pick>,
    hook: Option<HHOOK>,
    taskbar: Option<ITaskbarList>,
    blackout: Option<Blackout>,
    /// The heads-up note window (`None` if it couldn't be excluded from
    /// capture).
    note: Option<NoteWindow>,
}

/// Spawn the UI thread and wait until its windows exist.
pub fn spawn(
    shared: Arc<Shared>,
    events: Sender<PipelineEvent>,
) -> Result<(std::thread::JoinHandle<()>, UiWindows), CaptureError> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let handle = std::thread::Builder::new()
        .name("veil-capture-ui".into())
        .spawn(move || ui_main(shared, events, tx))
        .map_err(|e| CaptureError::Other(format!("spawn UI thread: {e}")))?;
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(w)) => Ok((handle, w)),
        Ok(Err(e)) => {
            let _ = handle.join();
            Err(e)
        }
        Err(_) => Err(CaptureError::Other("UI thread did not start".into())),
    }
}

fn ui_main(
    shared: Arc<Shared>,
    events: Sender<PipelineEvent>,
    ready: Sender<Result<UiWindows, CaptureError>>,
) {
    set_thread_per_monitor_v2();
    let _sta = windows::core::init_sta().ok();
    SHARED.with(|s| *s.borrow_mut() = Some(shared.clone()));
    let state = match UiState::create(shared.clone(), events) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    *shared.windows.lock() = state.win;
    let win = state.win;
    UI.with(|u| *u.borrow_mut() = Some(state));
    let _ = ready.send(Ok(win));
    with_ui(|ui| ui.apply_sync());

    let mut msg = MSG::default();
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Normally torn down by WM_VEIL_QUIT already.
    QUITTING.with(|q| q.set(true));
    let state = UI.with(|u| u.borrow_mut().take());
    if let Some(mut s) = state {
        s.teardown();
    }
    SHARED.with(|s| *s.borrow_mut() = None);
}

fn primary_rect() -> Rect {
    monitors::primary()
        .map(|m| m.rect)
        .unwrap_or(Rect::new(0, 0, 1920, 1080))
}

fn work_area() -> Rect {
    let mut r = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok {
        monitors::rect_from_win(&r)
    } else {
        primary_rect()
    }
}

impl UiState {
    fn create(shared: Arc<Shared>, events: Sender<PipelineEvent>) -> Result<Self, CaptureError> {
        register_classes();
        let controller = create(
            WINDOW_EX_STYLE(0),
            CLASS_CONTROLLER,
            w!(""),
            WINDOW_STYLE(0),
            Rect::new(0, 0, 1, 1),
            Some(HWND_MESSAGE),
        )?;
        CONTROLLER.with(|c| c.set(controller.0 as isize));

        // Output: off-screen, sized to the primary monitor until a source arrives.
        let p = primary_rect();
        let (ow, oh) = (p.w.max(1), p.h.max(1));
        let (ox, oy) = offscreen_origin(&monitors::virtual_desktop(), ow, oh, OFFSCREEN_MARGIN);
        OUT_POS.with(|c| c.set((ox, oy)));
        let output = create(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS_OUTPUT,
            OUTPUT_TITLE,
            WS_POPUP | WS_CLIPCHILDREN,
            Rect::new(ox, oy, ow, oh),
            None,
        )?;
        let output_surface = create(
            WINDOW_EX_STYLE(0),
            CLASS_SURFACE,
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_DISABLED,
            Rect::new(0, 0, ow, oh),
            Some(output),
        )?;
        let output_blackout = create(
            WINDOW_EX_STYLE(0),
            CLASS_SURFACE,
            w!(""),
            WS_CHILD | WS_DISABLED,
            Rect::new(0, 0, ow, oh),
            Some(output),
        )?;

        // Preview: bottom-right of the work area, hidden until asked for.
        let wa = work_area();
        let pw = (p.w / 6).max(400);
        let ph = pw * 9 / 16;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN;
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: pw,
            bottom: ph,
        };
        unsafe {
            let _ = AdjustWindowRectEx(&mut frame, style, false, ex);
        }
        let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
        let preview = create(
            ex,
            CLASS_PREVIEW,
            PREVIEW_TITLE,
            style,
            Rect::new(wa.right() - fw - 24, wa.bottom() - fh - 24, fw, fh),
            None,
        )?;
        let preview_excluded = exclude_from_capture(preview);
        if !preview_excluded {
            tracing::warn!("viewer preview can't be excluded from capture; it stays hidden");
        }
        let (cw, ch) = client(preview);
        let preview_surface = create(
            WINDOW_EX_STYLE(0),
            CLASS_SURFACE,
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_DISABLED,
            Rect::new(0, 0, cw, ch),
            Some(preview),
        )?;
        let preview_blackout = create(
            WINDOW_EX_STYLE(0),
            CLASS_SURFACE,
            w!(""),
            WS_CHILD | WS_DISABLED,
            Rect::new(0, 0, cw, ch),
            Some(preview),
        )?;
        CHILDREN.with(|c| {
            let mut c = c.borrow_mut();
            for (parent, child) in [
                (output, output_surface),
                (output, output_blackout),
                (preview, preview_surface),
                (preview, preview_blackout),
            ] {
                c.push((parent.0 as isize, child.0 as isize));
            }
        });
        unsafe {
            let _ = SetWindowPos(
                output,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        let taskbar = unsafe {
            CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
        }
        .ok()
        .filter(|t| unsafe { t.HrInit() }.is_ok());
        let d2d =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .ok();
        let dashed = d2d.as_ref().and_then(|f| {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_FLAT,
                endCap: D2D1_CAP_STYLE_FLAT,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_CUSTOM,
                dashOffset: 0.0,
            };
            unsafe { f.CreateStrokeStyle(&props, Some(&[3.0, 2.5])) }.ok()
        });
        // Heads-up note: hidden until a note comes. Excluded from capture
        // before it is ever shown, or never used.
        let note = create(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS_NOTE,
            NOTE_TITLE,
            WS_POPUP,
            Rect::new(wa.x, wa.y, 1, 1),
            None,
        )
        .ok()
        .and_then(|h| NoteWindow::new(h, exclude_from_capture(h)));
        let blackout = Blackout::new(&[output_blackout, preview_blackout]);
        if blackout.is_none() {
            tracing::warn!(
                "watchdog black-out surface unavailable; falling back to hiding the stream surface"
            );
        }
        let win = UiWindows {
            controller: hwnd_u64(controller),
            output: hwnd_u64(output),
            output_surface: hwnd_u64(output_surface),
            output_blackout: hwnd_u64(output_blackout),
            preview: hwnd_u64(preview),
            preview_surface: hwnd_u64(preview_surface),
            preview_blackout: hwnd_u64(preview_blackout),
            heads_up: note.as_ref().map_or(0, |n| hwnd_u64(n.hwnd())),
        };
        let mut s = Self {
            shared,
            events,
            win,
            preview_excluded,
            applied: Applied {
                output_size: (ow as u32, oh as u32),
                ..Default::default()
            },
            overlays: Vec::new(),
            highlight_windows: Vec::new(),
            d2d,
            dashed,
            pick: None,
            hook: None,
            taskbar,
            blackout,
            note,
        };
        s.rebuild_overlays();
        Ok(s)
    }

    fn rebuild_overlays(&mut self) {
        for o in self.overlays.drain(..) {
            unsafe {
                let _ = DestroyWindow(o.hwnd);
            }
        }
        for h in self.highlight_windows.drain(..) {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        let mut published = Vec::new();
        for m in monitors::enumerate() {
            // No redirection bitmap: DirectComposition content only.
            // Layered + transparent: clicks go through.
            let Ok(h) = create(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                CLASS_OVERLAY,
                OVERLAY_TITLE,
                WS_POPUP,
                m.rect,
                None,
            ) else {
                continue;
            };
            unsafe {
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            }
            if !exclude_from_capture(h) {
                tracing::warn!(
                    "highlight overlay can't be excluded from capture; outlines disabled"
                );
                unsafe {
                    let _ = DestroyWindow(h);
                }
                continue;
            }
            self.highlight_windows.push(h);
            published.push((hwnd_u64(h), m.rect, monitors::scale(m.handle)));
        }
        *self.shared.highlight_windows.lock() = published;
        self.shared.wake.set();
        self.applied.highlights_visible = false;
        for m in monitors::enumerate() {
            let Ok(h) = create(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                CLASS_OVERLAY,
                OVERLAY_TITLE,
                WS_POPUP,
                m.rect,
                None,
            ) else {
                continue;
            };
            let excluded = exclude_from_capture(h);
            if !excluded {
                tracing::warn!(
                    "highlight overlay can't be excluded from capture; outlines disabled"
                );
            }
            self.overlays.push(Overlay {
                hwnd: h,
                rect: m.rect,
                scale: monitors::scale(m.handle),
                excluded,
                surface: None,
                visible: false,
                dirty: false,
            });
        }
        *self.shared.overlays.lock() = self.overlays.iter().map(|o| hwnd_u64(o.hwnd)).collect();
    }

    fn apply_sync(&mut self) {
        let d = self.shared.ui.lock().clone();
        if d.blackout != self.applied.blackout {
            self.applied.blackout = d.blackout;
            self.set_blackout(d.blackout);
        }
        if d.output_size != self.applied.output_size && d.output_size.0 > 0 && d.output_size.1 > 0 {
            self.applied.output_size = d.output_size;
            self.place_output();
        }
        if d.shareable != self.applied.shareable {
            self.applied.shareable = d.shareable;
            self.set_shareable(d.shareable);
        }
        let want_preview = d.preview_visible && self.preview_excluded;
        if want_preview != self.applied.preview_visible {
            self.applied.preview_visible = want_preview;
            unsafe {
                let _ = ShowWindow(
                    hwnd(self.win.preview),
                    if want_preview {
                        SW_SHOWNOACTIVATE
                    } else {
                        SW_HIDE
                    },
                );
            }
        }
        if let Some((seq, kind)) = d.pick
            && seq != self.applied.pick_seq
        {
            // Every request gets one answer, in order: the pick on screen,
            // then requests replaced before this thread saw them, then this.
            let skipped = seq.saturating_sub(self.applied.pick_seq).saturating_sub(1);
            self.applied.pick_seq = seq;
            if self.pick.is_some() {
                self.finish_pick(PickOutcome::Cancelled);
            }
            for _ in 0..skipped {
                let _ = self
                    .events
                    .send(PipelineEvent::Pick(PickOutcome::Cancelled));
            }
            self.start_pick(kind);
        }
        if let Some((seq, note)) = d.heads_up
            && seq != self.applied.note_seq
        {
            self.applied.note_seq = seq;
            let reduce = d
                .overlay_reduce_motion
                .unwrap_or_else(windows_reduces_motion);
            if let (Some(n), Some(f)) = (self.note.as_mut(), self.d2d.as_ref())
                && n.show(&note, f, reduce, veil_core::clock::now_ms())
            {
                self.shared.poke_veil_windows();
            }
        }
        if d.highlights_visible != self.applied.highlights_visible {
            self.applied.highlights_visible = d.highlights_visible;
            let cmd = if d.highlights_visible {
                SW_SHOWNOACTIVATE
            } else {
                SW_HIDE
            };
            for &h in &self.highlight_windows {
                unsafe {
                    let _ = ShowWindow(h, cmd);
                }
            }
        }
    }

    /// Windows' "Animation effects" changed: the compose thread re-resolves
    /// the overlay's look.
    fn on_setting_change(&mut self) {
        self.shared.ui.lock().overlay_rev += 1;
        self.shared.wake.set();
    }

    /// A monitor's scale changed under an overlay.
    fn on_overlay_dpi(&mut self, h: HWND, dpi: u32) {
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        if let Some(i) = self.overlays.iter().position(|o| o.hwnd == h) {
            self.overlays[i].scale = scale;
            if self.overlays[i].visible {
                self.draw_overlay(i);
            }
        }
        let mut hw = self.shared.highlight_windows.lock();
        if let Some(w) = hw.iter_mut().find(|w| w.0 == hwnd_u64(h)) {
            w.2 = scale;
            drop(hw);
            self.shared.wake.set();
        }
    }

    /// Black out (or restore) the output and preview. Two independent layers:
    /// an opaque black swapchain child goes on top, and the stream surface is
    /// hidden (an off-screen window with nothing visible captures as black).
    fn set_blackout(&self, on: bool) {
        for (child, surface, parent) in [
            (
                self.win.output_blackout,
                self.win.output_surface,
                self.win.output,
            ),
            (
                self.win.preview_blackout,
                self.win.preview_surface,
                self.win.preview,
            ),
        ] {
            let (w, h) = client(hwnd(parent));
            unsafe {
                if on {
                    let _ = SetWindowPos(
                        hwnd(child),
                        Some(HWND_TOP),
                        0,
                        0,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = ShowWindow(hwnd(surface), SW_HIDE);
                } else {
                    let _ = ShowWindow(hwnd(surface), SW_SHOWNA);
                    let _ = ShowWindow(hwnd(child), SW_HIDE);
                }
            }
        }
        if on && let Some(b) = &self.blackout {
            b.present();
        }
    }

    fn place_output(&self) {
        let (w, h) = self.applied.output_size;
        let (w, h) = (w as i32, h as i32);
        let (x, y) = offscreen_origin(&monitors::virtual_desktop(), w, h, OFFSCREEN_MARGIN);
        OUT_POS.with(|c| c.set((x, y)));
        unsafe {
            let _ = SetWindowPos(
                hwnd(self.win.output),
                Some(HWND_BOTTOM),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE,
            );
        }
    }

    fn set_shareable(&self, on: bool) {
        let out = hwnd(self.win.output);
        unsafe {
            let ex = GetWindowLongPtrW(out, GWL_EXSTYLE);
            let new = if on {
                (ex & !(WS_EX_TOOLWINDOW.0 as isize)) | WS_EX_APPWINDOW.0 as isize
            } else {
                (ex & !(WS_EX_APPWINDOW.0 as isize)) | WS_EX_TOOLWINDOW.0 as isize
            };
            SetWindowLongPtrW(out, GWL_EXSTYLE, new);
            let _ = SetWindowPos(
                out,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            if on {
                let icon = LoadIconW(Some(instance()), PCWSTR(std::ptr::without_provenance(1)))
                    .or_else(|_| LoadIconW(None, IDI_APPLICATION));
                if let Ok(icon) = icon {
                    for kind in [ICON_BIG, ICON_SMALL] {
                        SendMessageW(
                            out,
                            WM_SETICON,
                            Some(WPARAM(kind as usize)),
                            Some(LPARAM(icon.0 as isize)),
                        );
                    }
                }
            }
            if let Some(t) = &self.taskbar {
                let _ = if on { t.AddTab(out) } else { t.DeleteTab(out) };
            }
        }
    }

    fn overlay_wanted(&self, o: &Overlay) -> bool {
        o.excluded && self.pick.is_some()
    }

    /// Redraw overlays whose content changed and fix their visibility.
    fn refresh_overlays(&mut self, force: bool) {
        for i in 0..self.overlays.len() {
            let wanted = self.overlay_wanted(&self.overlays[i]);
            if wanted {
                let has = self.pick.is_some();
                if has || self.overlays[i].dirty || force {
                    self.draw_overlay(i);
                }
                if !self.overlays[i].visible {
                    self.overlays[i].visible = true;
                    unsafe {
                        let _ = ShowWindow(self.overlays[i].hwnd, SW_SHOWNOACTIVATE);
                    }
                }
            } else if self.overlays[i].visible {
                self.overlays[i].visible = false;
                unsafe {
                    let _ = ShowWindow(self.overlays[i].hwnd, SW_HIDE);
                }
            }
        }
    }

    fn selection(&self) -> Option<Rect> {
        let p = self.pick.as_ref()?;
        let down = p.down?;
        p.dragging.then(|| drag_rect(down, p.cur))
    }

    fn draw_overlay(&mut self, i: usize) {
        let Some(factory) = self.d2d.clone() else {
            return;
        };
        let sel = self.selection();
        let picking = self.pick.is_some();
        let o = &mut self.overlays[i];
        let (w, h) = (o.rect.w, o.rect.h);
        if o.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            o.surface = LayerSurface::new(&factory, w, h);
        }
        let Some(s) = &o.surface else { return };
        let rt = &s.rt;
        let col = |c: Rgba| D2D1_COLOR_F {
            r: c[0],
            g: c[1],
            b: c[2],
            a: c[3],
        };
        let mut drew = false;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            if picking {
                // Barely visible dim: makes every pixel hit-testable and signals pick mode.
                if let Ok(b) = rt.CreateSolidColorBrush(&col([0.0, 0.0, 0.0, 0.12]), None) {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: w as f32,
                            bottom: h as f32,
                        },
                        &b,
                    );
                }
                drew = true;
            }
            if let Some(sel) = sel {
                let r = sel.offset(-o.rect.x, -o.rect.y);
                let rect = D2D_RECT_F {
                    left: r.x as f32,
                    top: r.y as f32,
                    right: r.right() as f32,
                    bottom: r.bottom() as f32,
                };
                if let Ok(fill) = rt.CreateSolidColorBrush(&col([1.0, 1.0, 1.0, 0.10]), None) {
                    rt.FillRectangle(&rect, &fill);
                }
                if let Ok(line) = rt.CreateSolidColorBrush(&col([1.0, 1.0, 1.0, 0.95]), None) {
                    rt.DrawRectangle(&rect, &line, 1.5, self.dashed.as_ref());
                }
            }
            let _ = rt.EndDraw(None, None);
            let dst = POINT {
                x: o.rect.x,
                y: o.rect.y,
            };
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                o.hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(s.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
        o.dirty = drew;
    }

    fn set_overlay_interactive(&self, o: &Overlay, interactive: bool) {
        unsafe {
            let ex = GetWindowLongPtrW(o.hwnd, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT.0 as isize;
            let new = if interactive { ex & !t } else { ex | t };
            SetWindowLongPtrW(o.hwnd, GWL_EXSTYLE, new);
            if interactive {
                let _ = SetWindowPos(
                    o.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn start_pick(&mut self, kind: PickKind) {
        if self.pick.is_some() {
            self.finish_pick(PickOutcome::Cancelled);
        }
        if !self.overlays.iter().any(|o| o.excluded) {
            // Pick UI would be visible on the stream.
            let _ = self.events.send(PipelineEvent::Error(
                "pick mode unavailable: overlays can't be excluded from capture".into(),
            ));
            let _ = self
                .events
                .send(PipelineEvent::Pick(PickOutcome::Cancelled));
            return;
        }
        let mut cur = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cur);
        }
        self.pick = Some(Pick {
            kind,
            down: None,
            cur: (cur.x, cur.y),
            dragging: false,
            last_draw: Instant::now(),
        });
        self.hook =
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard), Some(instance()), 0) }
                .ok();
        unsafe {
            SetTimer(
                Some(hwnd(self.win.controller)),
                PICK_TIMER,
                PICK_TIMEOUT_MS,
                None,
            );
        }
        for o in self.overlays.iter().filter(|o| o.excluded) {
            self.set_overlay_interactive(o, true);
        }
        self.refresh_overlays(true);
        // Best effort: keyboard focus for Esc (the low-level hook covers it anyway).
        if let Some(o) = self
            .overlays
            .iter()
            .find(|o| o.excluded && o.rect.contains_point(cur.x, cur.y))
        {
            unsafe {
                let _ = SetForegroundWindow(o.hwnd);
            }
        }
    }

    fn finish_pick(&mut self, outcome: PickOutcome) {
        if self.pick.take().is_none() {
            return;
        }
        if let Some(h) = self.hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h);
            }
        }
        unsafe {
            let _ = KillTimer(Some(hwnd(self.win.controller)), PICK_TIMER);
            let _ = ReleaseCapture();
        }
        for o in &self.overlays {
            self.set_overlay_interactive(o, false);
        }
        self.refresh_overlays(true);
        let _ = self.events.send(PipelineEvent::Pick(outcome));
    }

    fn on_mouse(&mut self, h: HWND, msg: u32) {
        if self.pick.is_none() {
            return;
        }
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let pos = (p.x, p.y);
        match msg {
            WM_LBUTTONDOWN => {
                if let Some(pk) = &mut self.pick {
                    pk.down = Some(pos);
                    pk.cur = pos;
                    unsafe { SetCapture(h) };
                }
            }
            WM_MOUSEMOVE => {
                let mut redraw = None;
                if let Some(pk) = &mut self.pick
                    && let Some(down) = pk.down
                {
                    let before = pk.dragging.then(|| drag_rect(down, pk.cur));
                    pk.cur = pos;
                    pk.dragging = pk.dragging || is_drag(down, pos);
                    if pk.dragging && pk.last_draw.elapsed() >= PICK_REDRAW_INTERVAL {
                        pk.last_draw = Instant::now();
                        let after = drag_rect(down, pos);
                        redraw = Some(before.map_or(after, |b| b.union(&after)));
                    }
                }
                if let Some(area) = redraw {
                    for i in 0..self.overlays.len() {
                        if self.overlays[i].excluded
                            && self.overlays[i].rect.intersects(&area.inflate(4))
                        {
                            self.draw_overlay(i);
                        }
                    }
                }
            }
            WM_LBUTTONUP => {
                let outcome = self
                    .pick
                    .as_ref()
                    .and_then(|pk| pk.down.map(|d| classify(pk.kind, d, pos)));
                if let Some(o) = outcome {
                    self.finish_pick(o);
                }
            }
            WM_RBUTTONDOWN => self.finish_pick(PickOutcome::Cancelled),
            _ => {}
        }
    }

    fn on_display_change(&mut self) {
        self.place_output();
        self.rebuild_overlays();
        if self.pick.is_some() {
            for o in self.overlays.iter().filter(|o| o.excluded) {
                self.set_overlay_interactive(o, true);
            }
        }
        self.refresh_overlays(true);
    }

    fn teardown(&mut self) {
        if self.pick.is_some() {
            self.finish_pick(PickOutcome::Cancelled);
        }
        QUITTING.with(|q| q.set(true));
        for o in self.overlays.drain(..) {
            unsafe {
                let _ = DestroyWindow(o.hwnd);
            }
        }
        for h in self.highlight_windows.drain(..) {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        self.shared.overlays.lock().clear();
        self.shared.highlight_windows.lock().clear();
        if let Some(mut n) = self.note.take() {
            n.destroy();
        }
        unsafe {
            if let Some(t) = &self.taskbar {
                let _ = t.DeleteTab(hwnd(self.win.output));
            }
            let _ = DestroyWindow(hwnd(self.win.preview));
            let _ = DestroyWindow(hwnd(self.win.output));
            let _ = DestroyWindow(hwnd(self.win.controller));
        }
        self.win = UiWindows::default();
    }
}

fn client(h: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    ((r.right - r.left).max(1), (r.bottom - r.top).max(1))
}

fn fit_children(parent: HWND) {
    let (w, h) = client(parent);
    let kids: Vec<isize> = CHILDREN.with(|c| {
        c.borrow()
            .iter()
            .filter(|(p, _)| *p == parent.0 as isize)
            .map(|(_, k)| *k)
            .collect()
    });
    for k in kids {
        unsafe {
            let _ = SetWindowPos(
                HWND(k as *mut core::ffi::c_void),
                None,
                0,
                0,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn paint_black(h: HWND, wp: WPARAM) -> LRESULT {
    let dc = HDC(wp.0 as *mut core::ffi::c_void);
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
        FillRect(dc, &r, black_brush());
    }
    LRESULT(1)
}

unsafe extern "system" fn ll_keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && (wp.0 as u32 == WM_KEYDOWN || wp.0 as u32 == WM_SYSKEYDOWN) {
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        if k.vkCode == VK_ESCAPE.0 as u32 {
            let c = CONTROLLER.with(|c| c.get());
            if c != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(c as *mut core::ffi::c_void)),
                        WM_VEIL_PICK_ESC,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn controller_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_VEIL_SYNC => {
            with_ui(|ui| ui.apply_sync());
            Some(LRESULT(0))
        }
        WM_VEIL_PICK_ESC => {
            with_ui(|ui| ui.finish_pick(PickOutcome::Cancelled));
            Some(LRESULT(0))
        }
        WM_TIMER if wp.0 == PICK_TIMER => {
            with_ui(|ui| ui.finish_pick(PickOutcome::Cancelled));
            Some(LRESULT(0))
        }
        WM_VEIL_DISPLAY => {
            with_ui(|ui| ui.on_display_change());
            Some(LRESULT(0))
        }
        WM_VEIL_QUIT => {
            let state = UI.with(|u| u.try_borrow_mut().ok().and_then(|mut g| g.take()));
            if let Some(mut s) = state {
                s.teardown();
            }
            unsafe { PostQuitMessage(0) };
            Some(LRESULT(0))
        }
        _ => None,
    })
}

unsafe extern "system" fn output_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_WINDOWPOSCHANGING => {
            // Never let anything (snap, Win+Shift+arrows, display changes)
            // move the output onto a monitor, hide it or minimize it.
            let pos = unsafe { &mut *(lp.0 as *mut WINDOWPOS) };
            if !QUITTING.with(|q| q.get()) {
                if pos.flags.0 & SWP_NOMOVE.0 == 0 {
                    let (x, y) = OUT_POS.with(|c| c.get());
                    pos.x = x;
                    pos.y = y;
                }
                pos.flags.0 &= !SWP_HIDEWINDOW.0;
            }
            Some(LRESULT(0))
        }
        WM_GETMINMAXINFO => {
            let mm = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mm.ptMaxTrackSize = POINT {
                x: 16_384,
                y: 16_384,
            };
            mm.ptMaxSize = POINT {
                x: 16_384,
                y: 16_384,
            };
            Some(LRESULT(0))
        }
        WM_SYSCOMMAND => {
            let cmd = (wp.0 & 0xFFF0) as u32;
            if [SC_MINIMIZE, SC_MAXIMIZE, SC_MOVE, SC_SIZE, SC_CLOSE].contains(&cmd) {
                Some(LRESULT(0))
            } else {
                None
            }
        }
        WM_SIZE => {
            if wp.0 as u32 == SIZE_MINIMIZED {
                unsafe {
                    let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
                }
            } else {
                fit_children(h);
            }
            Some(LRESULT(0))
        }
        WM_DPICHANGED => Some(LRESULT(0)),
        WM_CLOSE => Some(LRESULT(0)),
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_ERASEBKGND => Some(paint_black(h, wp)),
        WM_DISPLAYCHANGE => {
            let c = CONTROLLER.with(|c| c.get());
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(c as *mut core::ffi::c_void)),
                    WM_VEIL_DISPLAY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            None
        }
        _ => None,
    })
}

unsafe extern "system" fn preview_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_CLOSE => {
            // Closing the preview just hides it until it's asked for again.
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
            SHARED.with(|s| {
                if let Some(s) = s.borrow().as_ref() {
                    s.ui.lock().preview_visible = false;
                }
            });
            with_ui(|ui| ui.applied.preview_visible = false);
            Some(LRESULT(0))
        }
        WM_SIZE => {
            fit_children(h);
            Some(LRESULT(0))
        }
        WM_WINDOWPOSCHANGED => {
            // Moved, resized, shown or hidden: the highlight overlay keeps
            // off it at once. DefWindowProc still sends WM_SIZE / WM_MOVE.
            SHARED.with(|s| {
                if let Some(s) = s.borrow().as_ref() {
                    s.poke_veil_windows();
                }
            });
            None
        }
        WM_GETMINMAXINFO => {
            let mm = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mm.ptMinTrackSize = POINT { x: 200, y: 140 };
            Some(LRESULT(0))
        }
        WM_NCHITTEST => {
            // Drag the preview by its content.
            let r = unsafe { DefWindowProcW(h, m, wp, lp) };
            Some(if r.0 as u32 == HTCLIENT {
                LRESULT(HTCAPTION as isize)
            } else {
                r
            })
        }
        WM_DPICHANGED => {
            let r = unsafe { &*(lp.0 as *const RECT) };
            unsafe {
                let _ = SetWindowPos(
                    h,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            Some(LRESULT(0))
        }
        WM_ERASEBKGND => Some(paint_black(h, wp)),
        _ => None,
    })
}

unsafe extern "system" fn surface_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_NCHITTEST => Some(LRESULT(HTTRANSPARENT as isize)),
        WM_ERASEBKGND => Some(paint_black(h, wp)),
        _ => None,
    })
}

unsafe extern "system" fn overlay_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_SETCURSOR => {
            let picking = with_ui(|ui| ui.pick.is_some()).unwrap_or(false);
            if picking {
                unsafe {
                    if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                        SetCursor(Some(c));
                    }
                }
                Some(LRESULT(1))
            } else {
                None
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_RBUTTONDOWN => {
            with_ui(|ui| ui.on_mouse(h, m));
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_DPICHANGED => {
            // Overlays keep covering their monitor; only the drawing scale changes.
            let dpi = ((wp.0 >> 16) & 0xFFFF) as u32;
            with_ui(|ui| ui.on_overlay_dpi(h, dpi));
            Some(LRESULT(0))
        }
        WM_SETTINGCHANGE => {
            with_ui(|ui| ui.on_setting_change());
            None
        }
        _ => None,
    })
}

unsafe extern "system" fn note_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(h, m, wp, lp, || match m {
        WM_TIMER if wp.0 == NOTE_TIMER => {
            let gone = with_ui(|ui| {
                ui.note
                    .as_mut()
                    .is_some_and(|n| n.tick(veil_core::clock::now_ms()))
            })
            .unwrap_or(false);
            if gone {
                SHARED.with(|s| {
                    if let Some(s) = s.borrow().as_ref() {
                        s.poke_veil_windows();
                    }
                });
            }
            Some(LRESULT(0))
        }
        // Never takes focus or a click.
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_NCHITTEST => Some(LRESULT(HTTRANSPARENT as isize)),
        // It sizes itself for the monitor it shows on.
        WM_DPICHANGED => Some(LRESULT(0)),
        _ => None,
    })
}

/// Windows' reduce-motion preference: "Animation effects" switched off.
pub(super) fn windows_reduces_motion() -> bool {
    let mut on = BOOL::from(true);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut on as *mut BOOL as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && !on.as_bool()
}

/// Ask the UI thread to tear down and exit.
pub fn post_quit(shared: &Shared) {
    shared.post_ui_msg(WM_VEIL_QUIT);
}
