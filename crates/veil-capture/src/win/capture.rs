//! Windows.Graphics.Capture sessions for monitors and windows.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow, IsWindowVisible};
use windows::core::{IInspectable, Interface};

use veil_core::Rect;

use super::device::Gpu;
use super::monitors::{self, rect_from_win};
use super::util::{Event, hwnd};
use crate::{CaptureError, CaptureTarget};

const POOL_BUFFERS: i32 = 3;

/// The OS object behind a capture target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Monitor { handle: u64 },
    Window { hwnd: u64 },
}

/// What a source looks like right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceState {
    Present(Rect),
    Minimized,
    Gone,
}

impl Source {
    /// Find the OS object for a target, or report why not.
    pub fn resolve(target: &CaptureTarget) -> Result<Self, CaptureError> {
        match *target {
            CaptureTarget::Monitor { rect } => monitors::monitor_for_rect(&rect)
                .map(|m| Source::Monitor { handle: m.handle })
                .ok_or_else(|| CaptureError::SourceNotFound("monitor".into())),
            CaptureTarget::Window { hwnd: h } => {
                if unsafe { IsWindow(Some(hwnd(h))) }.as_bool() {
                    Ok(Source::Window { hwnd: h })
                } else {
                    Err(CaptureError::SourceNotFound("window".into()))
                }
            }
        }
    }

    pub fn state(&self) -> SourceState {
        match *self {
            Source::Monitor { handle } => match monitors::monitor_rect(handle) {
                Some(r) => SourceState::Present(r),
                None => SourceState::Gone,
            },
            Source::Window { hwnd: h } => {
                let w = hwnd(h);
                if !unsafe { IsWindow(Some(w)) }.as_bool() {
                    return SourceState::Gone;
                }
                if unsafe { IsIconic(w) }.as_bool() || !unsafe { IsWindowVisible(w) }.as_bool() {
                    return SourceState::Minimized;
                }
                match window_bounds(h) {
                    Some(r) => SourceState::Present(r),
                    None => SourceState::Gone,
                }
            }
        }
    }
}

/// A window's visible bounds: DWM extended frame bounds (no drop shadow),
/// falling back to GetWindowRect.
pub fn window_bounds(h: u64) -> Option<Rect> {
    let _dpi = monitors::DpiScope::per_monitor_v2();
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut core::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !ok && unsafe { GetWindowRect(hwnd(h), &mut r) }.is_err() {
        return None;
    }
    let rect = rect_from_win(&r);
    (!rect.is_empty()).then_some(rect)
}

fn item_for(source: &Source) -> windows::core::Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    unsafe {
        match *source {
            Source::Monitor { handle } => interop.CreateForMonitor(monitors::hmonitor(handle)),
            Source::Window { hwnd: h } => interop.CreateForWindow(hwnd(h)),
        }
    }
}

/// A running capture. Frames are pulled with [`WgcCapture::next_frame`] on
/// the compose thread; the WGC callback only signals `frame_event`.
pub struct WgcCapture {
    pub source: Source,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
    closed_token: i64,
    pool_size: SizeInt32,
    closed: Arc<AtomicBool>,
}

impl WgcCapture {
    pub fn start(gpu: &Gpu, source: Source, frame_event: Arc<Event>) -> Result<Self, CaptureError> {
        let wgc = |what: &str, e: windows::core::Error| {
            CaptureError::Unsupported(format!("Windows.Graphics.Capture {what}: {e}"))
        };
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err(CaptureError::Unsupported(
                "Windows.Graphics.Capture is not available".into(),
            ));
        }
        let item = item_for(&source).map_err(|e| match source {
            Source::Window { .. } => CaptureError::SourceNotFound(format!("window: {e}")),
            Source::Monitor { .. } => CaptureError::SourceNotFound(format!("monitor: {e}")),
        })?;
        let size = item.Size().map_err(|e| wgc("item size", e))?;
        let size = SizeInt32 {
            Width: size.Width.max(1),
            Height: size.Height.max(1),
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &gpu.winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_BUFFERS,
            size,
        )
        .map_err(|e| wgc("frame pool", e))?;
        let ev = frame_event.clone();
        let frame_token = pool
            .FrameArrived(
                &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |_, _| {
                    ev.set();
                    Ok(())
                }),
            )
            .map_err(|e| wgc("FrameArrived", e))?;
        let closed = Arc::new(AtomicBool::new(false));
        let (c, ev) = (closed.clone(), frame_event);
        let closed_token = item
            .Closed(
                &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                    c.store(true, Ordering::SeqCst);
                    ev.set();
                    Ok(())
                }),
            )
            .map_err(|e| wgc("Closed", e))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(|e| wgc("session", e))?;
        // Best effort: older builds lack these properties.
        let _ = session.SetIsCursorCaptureEnabled(true);
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture().map_err(|e| wgc("StartCapture", e))?;
        Ok(Self {
            source,
            item,
            pool,
            session,
            frame_token,
            closed_token,
            pool_size: size,
            closed,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Ask Windows not to produce frames more often than every
    /// `interval_us` microseconds (0: as often as the display refreshes).
    /// The compositor then skips the capture work for the frames in between
    /// and always delivers the newest content. Returns false where Windows
    /// can't do this (before Windows 11 24H2); the pipeline limits itself
    /// then.
    pub fn set_min_update_interval(&self, interval_us: u64) -> bool {
        // 100 ns units; Windows' own default is one display frame.
        let duration = (interval_us.max(1) * 10) as i64;
        self.session
            .SetMinUpdateInterval(TimeSpan { duration })
            .is_ok()
    }

    /// The next queued frame, if any.
    pub fn next_frame(&self) -> Option<Direct3D11CaptureFrame> {
        self.pool.TryGetNextFrame().ok()
    }

    /// Resize the pool's buffers when the content size changed.
    pub fn ensure_pool_size(&mut self, gpu: &Gpu, w: u32, h: u32) -> Result<(), CaptureError> {
        if self.pool_size.Width == w as i32 && self.pool_size.Height == h as i32 {
            return Ok(());
        }
        let size = SizeInt32 {
            Width: w.max(1) as i32,
            Height: h.max(1) as i32,
        };
        self.pool
            .Recreate(
                &gpu.winrt_device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                POOL_BUFFERS,
                size,
            )
            .map_err(|e| CaptureError::Device(format!("frame pool recreate: {e}")))?;
        self.pool_size = size;
        Ok(())
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// The D3D11 texture behind a captured frame.
pub fn frame_texture(frame: &Direct3D11CaptureFrame) -> windows::core::Result<ID3D11Texture2D> {
    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    unsafe { access.GetInterface::<ID3D11Texture2D>() }
}
