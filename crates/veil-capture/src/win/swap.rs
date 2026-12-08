//! Flip-model swapchains for the output and preview surfaces.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGISwapChain1,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use veil_core::Rect;

use super::device::{Gpu, dev_err};
use super::gfx::{Gfx, Params, Target, rtv};
use crate::CaptureError;
use crate::coords::letterbox;

pub struct Swap {
    pub hwnd: HWND,
    chain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    pub w: u32,
    pub h: u32,
}

/// Client size of a window (physical pixels for a PMv2 window).
pub fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut r) }.is_err() {
        return (1, 1);
    }
    (
        (r.right - r.left).max(1) as u32,
        (r.bottom - r.top).max(1) as u32,
    )
}

impl Swap {
    pub fn new(gpu: &Gpu, hwnd: HWND, w: u32, h: u32) -> Result<Self, CaptureError> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w.max(1),
            Height: h.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };
        let chain = unsafe {
            gpu.dxgi_factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
        }
        .map_err(|e| dev_err("CreateSwapChainForHwnd", e))?;
        unsafe {
            let _ = gpu
                .dxgi_factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        }
        let mut s = Self {
            hwnd,
            chain,
            rtv: None,
            w: w.max(1),
            h: h.max(1),
        };
        s.make_rtv(gpu)?;
        Ok(s)
    }

    fn make_rtv(&mut self, gpu: &Gpu) -> Result<(), CaptureError> {
        let buf: ID3D11Texture2D =
            unsafe { self.chain.GetBuffer(0) }.map_err(|e| dev_err("GetBuffer", e))?;
        self.rtv = Some(rtv(gpu, &buf)?);
        Ok(())
    }

    pub fn resize(&mut self, gpu: &Gpu, gfx: &Gfx, w: u32, h: u32) -> Result<(), CaptureError> {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == (self.w, self.h) {
            return Ok(());
        }
        gfx.unbind(gpu);
        self.rtv = None;
        unsafe {
            gpu.context.Flush();
            self.chain
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| dev_err("ResizeBuffers", e))?;
        }
        self.w = w;
        self.h = h;
        self.make_rtv(gpu)
    }

    /// Match the buffers to the window's client area.
    pub fn fit_client(&mut self, gpu: &Gpu, gfx: &Gfx) -> Result<(), CaptureError> {
        let (w, h) = client_size(self.hwnd);
        self.resize(gpu, gfx, w, h)
    }

    pub fn rtv(&self) -> Result<&ID3D11RenderTargetView, CaptureError> {
        self.rtv
            .as_ref()
            .ok_or_else(|| CaptureError::Device("swapchain has no render target".into()))
    }

    /// Show `src` letterboxed on black (pixel exact when sizes match), or plain black.
    pub fn draw(&self, gpu: &Gpu, gfx: &Gfx, src: Option<&Target>) -> Result<(), CaptureError> {
        let rtv = self.rtv()?;
        gfx.clear(gpu, rtv, [0.0, 0.0, 0.0, 1.0]);
        let Some(src) = src else { return Ok(()) };
        if (src.w, src.h) == (self.w, self.h) {
            gfx.draw(
                gpu,
                rtv,
                Rect::new(0, 0, self.w as i32, self.h as i32),
                &gfx.shaders.copy,
                Some(&src.srv),
                &Params::default(),
            )
        } else {
            let vp = letterbox(self.w, self.h, src.w, src.h);
            gfx.draw(
                gpu,
                rtv,
                vp,
                &gfx.shaders.blit,
                Some(&src.srv),
                &Params {
                    f0: [1.0, 1.0, 0.0, 0.0],
                    ..Default::default()
                },
            )
        }
    }

    pub fn present(&self) -> Result<(), CaptureError> {
        // Sync interval 0: never block the compose loop on the compositor.
        unsafe { self.chain.Present(0, DXGI_PRESENT(0)) }
            .ok()
            .map_err(|e| dev_err("Present", e))
    }
}
