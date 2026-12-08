//! The Windows side of the source thumbnails: GDI for the pixels, WIC for
//! the JPEG. Everything stays in memory.
//!
//! - Screens: `StretchBlt` (halftone) from the screen DC straight into a
//!   thumbnail-sized DIB, so a 4K monitor never needs a full-size copy.
//!   Windows with `WDA_EXCLUDEFROMCAPTURE` (all of Veil's) aren't in what
//!   the screen DC returns, so the picker never shows itself.
//! - Windows: `PrintWindow(PW_RENDERFULLCONTENT)`, which asks DWM for the
//!   window's own content (GPU-drawn apps included) even when it's covered,
//!   into a scratch DIB reused across the call, then the visible part is
//!   shrunk the same way.

use std::ffi::c_void;
use std::mem::size_of;

use veil_core::Rect;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACKNESS, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW,
    HALFTONE, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO, PatBlt, ReleaseDC, SRCCOPY,
    SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_VendorMicrosoft,
    GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGR, IWICImagingFactory,
    WICBitmapEncoderNoCache,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::Variant::{VARIANT, VT_R4};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, GetWindowRect, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindow, IsWindowVisible, PW_RENDERFULLCONTENT, WDA_NONE,
};
use windows::core::{BOOL, PWSTR, w};

use super::{
    Grabber, JPEG_QUALITY, MAX_SOURCE_PIXELS, Miss, Source, fit_within, looks_blank, visible_part,
};

/// COM for this call. A thread already in another apartment is fine as is.
struct Com(bool);

impl Com {
    fn init() -> Self {
        // SAFETY: balanced in Drop when it succeeded.
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful CoInitializeEx in `init`.
            unsafe { CoUninitialize() };
        }
    }
}

fn rect_of(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

/// Monitor rects in EnumDisplayMonitors order: index n is "screen:<n>:0",
/// as the engine numbers them.
fn monitors() -> Vec<Rect> {
    unsafe extern "system" fn collect(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` is the Vec passed below, alive for the whole call.
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(hmon);
        BOOL(1)
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `list`.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut list as *mut Vec<HMONITOR> as isize),
        );
    }
    list.into_iter()
        .map(|hmon| {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` is a MONITORINFO with its size set.
            if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
                rect_of(info.rcMonitor)
            } else {
                // Keeps the numbering; an empty rect has no picture.
                Rect::default()
            }
        })
        .collect()
}

/// The screen's DC, released on drop.
struct ScreenDc(HDC);

impl ScreenDc {
    fn get() -> Option<Self> {
        // SAFETY: plain GetDC of the whole screen.
        let dc = unsafe { GetDC(None) };
        (!dc.is_invalid()).then_some(ScreenDc(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: from GetDC(None) above.
        unsafe { ReleaseDC(None, self.0) };
    }
}

/// A top-down 32-bit DIB selected into its own memory DC.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        // SAFETY: a memory DC compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative: rows top to bottom.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a 32-bit DIB; `bits` receives its memory.
        let bitmap = match unsafe {
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        } {
            Ok(b) if !bits.is_null() => b,
            Ok(b) => {
                // SAFETY: created just above, never selected.
                unsafe {
                    let _ = DeleteObject(b.into());
                    let _ = DeleteDC(dc);
                }
                return None;
            }
            Err(_) => {
                // SAFETY: created just above.
                unsafe {
                    let _ = DeleteDC(dc);
                }
                return None;
            }
        };
        // SAFETY: both are live; the old object is put back in Drop.
        let old = unsafe { SelectObject(dc, bitmap.into()) };
        Some(Dib {
            dc,
            bitmap,
            old,
            bits: bits.cast(),
            w,
            h,
        })
    }

    fn fits(&self, w: i32, h: i32) -> bool {
        self.w >= w && self.h >= h
    }

    /// The pixels (BGRx rows, `w * 4` bytes each) after GDI is done.
    fn pixels(&self) -> &[u8] {
        // SAFETY: GDI may batch drawing; flush before reading the bits.
        unsafe {
            let _ = GdiFlush();
        }
        let len = self.w as usize * self.h as usize * 4;
        // SAFETY: a 32-bit top-down DIB of w x h is exactly `len` bytes,
        // alive as long as `self`.
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }

    /// Paint the top-left `w` x `h` black.
    fn clear(&self, w: i32, h: i32) {
        // SAFETY: our own memory DC.
        unsafe {
            let _ = PatBlt(self.dc, 0, 0, w.min(self.w), h.min(self.h), BLACKNESS);
        }
    }

    /// Shrink `from` (in `src`) into all of this DIB, averaging pixels.
    fn shrink_from(&self, src: HDC, from: Rect) -> bool {
        // SAFETY: both DCs are live; HALFTONE needs the brush origin reset.
        unsafe {
            SetStretchBltMode(self.dc, HALFTONE);
            let _ = SetBrushOrgEx(self.dc, 0, 0, None);
            StretchBlt(
                self.dc,
                0,
                0,
                self.w,
                self.h,
                Some(src),
                from.x,
                from.y,
                from.w,
                from.h,
                SRCCOPY,
            )
            .as_bool()
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: undo `new` in reverse.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn hwnd(id: u64) -> HWND {
    HWND(id as usize as *mut c_void)
}

fn cloaked(h: HWND) -> bool {
    let mut v: u32 = 0;
    // SAFETY: DWMWA_CLOAKED writes a u32.
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut v).cast(), 4).is_ok() && v != 0 }
}

/// What DWM shows of the window, or its rect without DWM.
fn frame_bounds(h: HWND, window: Rect) -> Rect {
    let mut r = RECT::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS writes a RECT.
    let ok = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if ok { rect_of(r) } else { window }
}

/// Makes one call's pictures. COM, the WIC factory, the monitor list and
/// the PrintWindow scratch bitmap are set up once per call.
pub struct WinGrabber {
    /// Before `_com`: released before COM is.
    factory: Option<IWICImagingFactory>,
    monitors: Vec<Rect>,
    own_pid: u32,
    scratch: Option<Dib>,
    _com: Com,
}

impl WinGrabber {
    pub fn new() -> Self {
        let com = Com::init();
        // SAFETY: COM is initialised on this thread (or already was).
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| tracing::warn!(code = e.code().0, "WIC unavailable"))
                .ok();
        WinGrabber {
            factory,
            monitors: monitors(),
            own_pid: std::process::id(),
            scratch: None,
            _com: com,
        }
    }

    fn screen(&self, n: usize, max: (u32, u32)) -> Result<Vec<u8>, Miss> {
        let rect = *self.monitors.get(n).ok_or(Miss::Gone)?;
        if rect.is_empty() {
            return Err(Miss::Gone);
        }
        let (tw, th) = fit_within(rect.w as u32, rect.h as u32, max.0, max.1);
        let screen = ScreenDc::get().ok_or(Miss::Failed)?;
        let thumb = Dib::new(tw as i32, th as i32).ok_or(Miss::Failed)?;
        if !thumb.shrink_from(screen.0, rect) {
            return Err(Miss::Failed);
        }
        drop(screen);
        self.encode(&thumb)
    }

    fn window(&mut self, id: u64, max: (u32, u32)) -> Result<Vec<u8>, Miss> {
        let h = hwnd(id);
        // SAFETY (this block): read-only queries on a window handle that may
        // be stale; each one fails cleanly for a window that's gone.
        unsafe {
            if !IsWindow(Some(h)).as_bool() {
                return Err(Miss::Gone);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == self.own_pid {
                return Err(Miss::Protected);
            }
            if IsIconic(h).as_bool() {
                return Err(Miss::Minimized);
            }
            if !IsWindowVisible(h).as_bool() || cloaked(h) {
                return Err(Miss::Hidden);
            }
            let mut affinity = 0u32;
            if GetWindowDisplayAffinity(h, &mut affinity).is_ok() && affinity != WDA_NONE.0 {
                return Err(Miss::Protected);
            }
            if IsHungAppWindow(h).as_bool() {
                return Err(Miss::Hung);
            }
        }
        let mut r = RECT::default();
        // SAFETY: writes a RECT.
        unsafe { GetWindowRect(h, &mut r) }.map_err(|_| Miss::Gone)?;
        let window = rect_of(r);
        if window.is_empty() {
            return Err(Miss::Hidden);
        }
        if window.area() > MAX_SOURCE_PIXELS {
            return Err(Miss::TooLarge);
        }
        let part = visible_part(window, frame_bounds(h, window)).ok_or(Miss::Hidden)?;

        // One scratch bitmap per call, grown when a bigger window comes along.
        // PrintWindow draws at (0,0); whatever lies beyond is never read.
        if !self
            .scratch
            .as_ref()
            .is_some_and(|s| s.fits(window.w, window.h))
        {
            let (sw, sh) = match &self.scratch {
                Some(s) => (s.w.max(window.w), s.h.max(window.h)),
                None => (window.w, window.h),
            };
            self.scratch = None;
            self.scratch = Some(Dib::new(sw, sh).ok_or(Miss::Failed)?);
        }
        let scratch = self.scratch.as_ref().ok_or(Miss::Failed)?;
        // Black first, so a corner the window doesn't paint (Windows 11
        // rounds them) never shows the previous window.
        scratch.clear(window.w, window.h);
        // SAFETY: a live window and our memory DC.
        let drawn = unsafe { PrintWindow(h, scratch.dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) };
        if !drawn.as_bool() {
            return Err(Miss::Failed);
        }
        let (tw, th) = fit_within(part.w as u32, part.h as u32, max.0, max.1);
        let thumb = Dib::new(tw as i32, th as i32).ok_or(Miss::Failed)?;
        if !thumb.shrink_from(scratch.dc, part) {
            return Err(Miss::Failed);
        }
        self.encode(&thumb)
    }

    /// The thumbnail as a JPEG, unless it's one flat colour.
    fn encode(&self, thumb: &Dib) -> Result<Vec<u8>, Miss> {
        let pixels = thumb.pixels();
        if looks_blank(pixels) {
            return Err(Miss::Blank);
        }
        let factory = self.factory.as_ref().ok_or(Miss::Failed)?;
        jpeg(factory, thumb.w as u32, thumb.h as u32, pixels).map_err(|e| {
            tracing::debug!(code = e.code().0, "thumbnail encode failed");
            Miss::Failed
        })
    }
}

impl Grabber for WinGrabber {
    fn grab(&mut self, source: Source, max: (u32, u32)) -> Result<Vec<u8>, Miss> {
        match source {
            Source::Screen(n) => self.screen(n, max),
            Source::Window(id) => self.window(id, max),
        }
    }
}

/// BGRx pixels to JPEG with Windows' encoder.
fn jpeg(f: &IWICImagingFactory, w: u32, h: u32, bgrx: &[u8]) -> windows::core::Result<Vec<u8>> {
    // SAFETY (this function): COM calls on live interfaces; `bgrx` holds
    // `w * h * 4` bytes and the bitmap copies it.
    unsafe {
        let bitmap = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGR, w * 4, bgrx)?;
        let stream: IStream = SHCreateMemStream(None).ok_or_else(windows::core::Error::empty)?;
        let encoder = f.CreateEncoder(&GUID_ContainerFormatJpeg, &GUID_VendorMicrosoft)?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut props: Option<IPropertyBag2> = None;
        encoder.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        if let Some(props) = &props {
            // Not fatal: the encoder's default quality is fine too.
            let _ = set_quality(props, JPEG_QUALITY);
        }
        frame.Initialize(props.as_ref())?;
        frame.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        // WriteSource converts to whatever format the encoder settled on.
        frame.WriteSource(&bitmap, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
        read_all(&stream)
    }
}

fn set_quality(props: &IPropertyBag2, quality: f32) -> windows::core::Result<()> {
    let name = w!("ImageQuality");
    let bag = PROPBAG2 {
        pstrName: PWSTR(name.as_ptr().cast_mut()),
        ..Default::default()
    };
    let mut value = VARIANT::default();
    // SAFETY: a VT_R4 variant holds an f32; nothing to free.
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_R4;
        inner.Anonymous.fltVal = quality;
        // The bag only reads the name.
        props.Write(1, &bag, &value)
    }
}

fn read_all(stream: &IStream) -> windows::core::Result<Vec<u8>> {
    let mut stat = STATSTG::default();
    // SAFETY: plain stream calls; reads go into `out`, which has room.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let len = usize::try_from(stat.cbSize).map_err(|_| windows::core::Error::empty())?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut out = vec![0u8; len];
        let mut filled = 0usize;
        while filled < len {
            let want = u32::try_from(len - filled).unwrap_or(u32::MAX);
            let mut got = 0u32;
            stream
                .Read(out[filled..].as_mut_ptr().cast(), want, Some(&mut got))
                .ok()?;
            if got == 0 {
                break;
            }
            filled += got as usize;
        }
        out.truncate(filled);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic picture through the real encoder: no screen involved.
    #[test]
    fn wic_makes_a_jpeg() {
        let _com = Com::init();
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .expect("WIC");
        let (w, h) = (64u32, 36u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                px.extend_from_slice(&[(x * 4) as u8, (y * 7) as u8, 128, 0]);
            }
        }
        let out = jpeg(&factory, w, h, &px).expect("encode");
        assert_eq!(&out[..2], &[0xFF, 0xD8], "JPEG start");
        assert_eq!(&out[out.len() - 2..], &[0xFF, 0xD9], "JPEG end");
        assert!(out.len() < px.len(), "{} bytes", out.len());
    }

    #[test]
    fn a_dib_starts_blank_and_reports_its_size() {
        let dib = Dib::new(8, 4).expect("dib");
        assert_eq!(dib.pixels().len(), 8 * 4 * 4);
        assert!(looks_blank(dib.pixels()));
        assert!(dib.fits(8, 4) && dib.fits(1, 1) && !dib.fits(9, 4));
        assert!(Dib::new(0, 4).is_none());
    }

    #[test]
    fn unknown_sources_have_no_picture() {
        let mut g = WinGrabber::new();
        assert_eq!(g.grab(Source::Screen(999), (384, 216)), Err(Miss::Gone));
        // No window has this handle.
        assert_eq!(
            g.grab(Source::Window(0x7FFF_FFF1), (384, 216)),
            Err(Miss::Gone)
        );
    }
}
