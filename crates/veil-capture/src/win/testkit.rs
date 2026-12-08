//! Helpers for manual integration tests in other crates (not part of the
//! product API): grab the frames of any window with Windows.Graphics.Capture,
//! for example Veil's off-screen output window.

use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use veil_core::frame::CpuImage;

use super::capture::{Source, WgcCapture, frame_texture};
use super::device::{Gpu, dev_err};
use super::monitors::set_thread_per_monitor_v2;
use super::util::Event;
use crate::CaptureError;

/// One captured frame of the grabbed window.
pub struct Grabbed {
    pub image: CpuImage,
    /// When the frame was read on this side.
    pub at: Instant,
}

/// Captures one window and hands its frames back as CPU images.
pub struct WindowGrabber {
    gpu: Gpu,
    cap: WgcCapture,
    _event: Arc<Event>,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

impl WindowGrabber {
    pub fn new(hwnd: u64) -> Result<Self, CaptureError> {
        set_thread_per_monitor_v2();
        let gpu = Gpu::new()?;
        let event = Arc::new(Event::new()?);
        let cap = WgcCapture::start(&gpu, Source::Window { hwnd }, event.clone())?;
        Ok(Self {
            gpu,
            cap,
            _event: event,
            staging: None,
        })
    }

    /// Every frame that arrived since the last call, oldest first.
    pub fn frames(&mut self) -> Result<Vec<Grabbed>, CaptureError> {
        let mut out = Vec::new();
        while let Some(frame) = self.cap.next_frame() {
            let size = frame.ContentSize().map_err(|e| dev_err("frame size", e))?;
            let tex = frame_texture(&frame).map_err(|e| dev_err("frame texture", e))?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { tex.GetDesc(&mut desc) };
            let w = (size.Width.max(1) as u32).min(desc.Width);
            let h = (size.Height.max(1) as u32).min(desc.Height);
            let image = self.read(&tex, w, h)?;
            let _ = frame.Close();
            out.push(Grabbed {
                image,
                at: Instant::now(),
            });
        }
        Ok(out)
    }

    fn read(&mut self, tex: &ID3D11Texture2D, w: u32, h: u32) -> Result<CpuImage, CaptureError> {
        if self
            .staging
            .as_ref()
            .is_none_or(|(_, sw, sh)| *sw < w || *sh < h)
        {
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
            let mut t = None;
            unsafe { self.gpu.device.CreateTexture2D(&desc, None, Some(&mut t)) }
                .map_err(|e| dev_err("staging", e))?;
            let t = t.ok_or_else(|| CaptureError::Device("staging".into()))?;
            self.staging = Some((t, w, h));
        }
        let Some((staging, _, _)) = &self.staging else {
            return Err(CaptureError::Device("staging".into()));
        };
        let b = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: w,
            bottom: h,
            back: 1,
        };
        let mut img = CpuImage::new(w, h);
        unsafe {
            let ctx = &self.gpu.context;
            ctx.CopySubresourceRegion(staging, 0, 0, 0, 0, tex, 0, Some(&b));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .map_err(|e| dev_err("map", e))?;
            for y in 0..h as usize {
                let src = (map.pData as *const u8).add(y * map.RowPitch as usize);
                std::ptr::copy_nonoverlapping(
                    src,
                    img.data.as_mut_ptr().add(y * img.stride as usize),
                    (w * 4) as usize,
                );
            }
            ctx.Unmap(staging, 0);
        }
        Ok(img)
    }
}
