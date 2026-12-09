//! GPU resources and the draw helper every pass uses.

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    ID2D1Bitmap1,
};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER,
    D3D11_CPU_ACCESS_WRITE, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11DepthStencilView,
    ID3D11InputLayout, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::core::Interface;

use veil_core::Rect;

use super::device::{Gpu, dev_err};
use super::shaders::Shaders;
use crate::CaptureError;

/// Mirror of the HLSL `Params` cbuffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Params {
    pub i0: [i32; 4],
    pub i1: [i32; 4],
    pub f0: [f32; 4],
    pub f1: [f32; 4],
}

pub fn texture(
    gpu: &Gpu,
    w: u32,
    h: u32,
    bind: u32,
    usage: D3D11_USAGE,
    cpu: u32,
) -> Result<ID3D11Texture2D, CaptureError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w.max(1),
        Height: h.max(1),
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut tex = None;
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)) }
        .map_err(|e| dev_err("CreateTexture2D", e))?;
    tex.ok_or_else(|| CaptureError::Device("CreateTexture2D".into()))
}

pub fn srv(gpu: &Gpu, tex: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView, CaptureError> {
    let mut v = None;
    unsafe { gpu.device.CreateShaderResourceView(tex, None, Some(&mut v)) }
        .map_err(|e| dev_err("CreateShaderResourceView", e))?;
    v.ok_or_else(|| CaptureError::Device("CreateShaderResourceView".into()))
}

pub fn rtv(gpu: &Gpu, tex: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView, CaptureError> {
    let mut v = None;
    unsafe { gpu.device.CreateRenderTargetView(tex, None, Some(&mut v)) }
        .map_err(|e| dev_err("CreateRenderTargetView", e))?;
    v.ok_or_else(|| CaptureError::Device("CreateRenderTargetView".into()))
}

/// A texture we draw into and sample from.
pub struct Target {
    pub tex: ID3D11Texture2D,
    pub rtv: ID3D11RenderTargetView,
    pub srv: ID3D11ShaderResourceView,
    /// Direct2D view of the texture, for labels and cards.
    pub bitmap: Option<ID2D1Bitmap1>,
    pub w: u32,
    pub h: u32,
}

impl Target {
    pub fn new(gpu: &Gpu, w: u32, h: u32, with_d2d: bool) -> Result<Self, CaptureError> {
        let tex = texture(
            gpu,
            w,
            h,
            (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            D3D11_USAGE_DEFAULT,
            0,
        )?;
        let bitmap = if with_d2d {
            Some(d2d_bitmap(gpu, &tex)?)
        } else {
            None
        };
        Ok(Self {
            rtv: rtv(gpu, &tex)?,
            srv: srv(gpu, &tex)?,
            tex,
            bitmap,
            w: w.max(1),
            h: h.max(1),
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }
}

pub fn d2d_bitmap(gpu: &Gpu, tex: &ID3D11Texture2D) -> Result<ID2D1Bitmap1, CaptureError> {
    let surface: IDXGISurface = tex.cast().map_err(|e| dev_err("IDXGISurface", e))?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    unsafe { gpu.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props)) }
        .map_err(|e| dev_err("CreateBitmapFromDxgiSurface", e))
}

/// Shaders plus the shared constant buffer and sampler.
pub struct Gfx {
    pub shaders: Shaders,
    cbuf: ID3D11Buffer,
    linear: ID3D11SamplerState,
    /// Premultiplied alpha "over".
    over: ID3D11BlendState,
}

impl Gfx {
    pub fn new(gpu: &Gpu) -> Result<Self, CaptureError> {
        let shaders = Shaders::new(&gpu.device)?;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<Params>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut cbuf = None;
        unsafe { gpu.device.CreateBuffer(&desc, None, Some(&mut cbuf)) }
            .map_err(|e| dev_err("constant buffer", e))?;
        let sdesc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        let mut linear = None;
        unsafe { gpu.device.CreateSamplerState(&sdesc, Some(&mut linear)) }
            .map_err(|e| dev_err("sampler", e))?;
        let rt = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let bdesc = D3D11_BLEND_DESC {
            AlphaToCoverageEnable: false.into(),
            IndependentBlendEnable: false.into(),
            RenderTarget: [rt; 8],
        };
        let mut over = None;
        unsafe { gpu.device.CreateBlendState(&bdesc, Some(&mut over)) }
            .map_err(|e| dev_err("blend state", e))?;
        Ok(Self {
            shaders,
            cbuf: cbuf.ok_or_else(|| CaptureError::Device("constant buffer".into()))?,
            linear: linear.ok_or_else(|| CaptureError::Device("sampler".into()))?,
            over: over.ok_or_else(|| CaptureError::Device("blend state".into()))?,
        })
    }

    pub fn constant_buffer(&self) -> &ID3D11Buffer {
        &self.cbuf
    }

    pub fn set_params(&self, gpu: &Gpu, p: &Params) -> Result<(), CaptureError> {
        unsafe {
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&self.cbuf, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut map))
                .map_err(|e| dev_err("map constants", e))?;
            std::ptr::copy_nonoverlapping(p as *const Params, map.pData as *mut Params, 1);
            gpu.context.Unmap(&self.cbuf, 0);
        }
        Ok(())
    }

    /// Run `ps` over `viewport` (target pixels) of `rtv`, sampling `src`.
    pub fn draw(
        &self,
        gpu: &Gpu,
        rtv: &ID3D11RenderTargetView,
        viewport: Rect,
        ps: &ID3D11PixelShader,
        src: Option<&ID3D11ShaderResourceView>,
        p: &Params,
    ) -> Result<(), CaptureError> {
        self.draw_with(gpu, rtv, viewport, ps, [src, None], p)
    }

    /// [`Gfx::draw`] with a second texture (`t1`).
    pub fn draw_with(
        &self,
        gpu: &Gpu,
        rtv: &ID3D11RenderTargetView,
        viewport: Rect,
        ps: &ID3D11PixelShader,
        srcs: [Option<&ID3D11ShaderResourceView>; 2],
        p: &Params,
    ) -> Result<(), CaptureError> {
        self.draw_blended(gpu, rtv, viewport, ps, srcs, p, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_blended(
        &self,
        gpu: &Gpu,
        rtv: &ID3D11RenderTargetView,
        viewport: Rect,
        ps: &ID3D11PixelShader,
        srcs: [Option<&ID3D11ShaderResourceView>; 2],
        p: &Params,
        blend: Option<&ID3D11BlendState>,
    ) -> Result<(), CaptureError> {
        if viewport.is_empty() {
            return Ok(());
        }
        self.set_params(gpu, p)?;
        let ctx = &gpu.context;
        let vp = D3D11_VIEWPORT {
            TopLeftX: viewport.x as f32,
            TopLeftY: viewport.y as f32,
            Width: viewport.w as f32,
            Height: viewport.h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None::<&ID3D11DepthStencilView>);
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(None::<&ID3D11RasterizerState>);
            ctx.OMSetBlendState(blend, None, 0xffff_ffff);
            ctx.IASetInputLayout(None::<&ID3D11InputLayout>);
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&self.shaders.vs, None);
            ctx.PSSetShader(ps, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.linear.clone())]));
            ctx.PSSetShaderResources(0, Some(&[srcs[0].cloned(), srcs[1].cloned()]));
            ctx.Draw(3, 0);
            if blend.is_some() {
                ctx.OMSetBlendState(None::<&ID3D11BlendState>, None, 0xffff_ffff);
            }
        }
        Ok(())
    }

    /// Blend `layer` (premultiplied, the size of the target) over `viewport`
    /// of `rtv`.
    pub fn draw_over(
        &self,
        gpu: &Gpu,
        rtv: &ID3D11RenderTargetView,
        viewport: Rect,
        layer: &ID3D11ShaderResourceView,
    ) -> Result<(), CaptureError> {
        self.draw_blended(
            gpu,
            rtv,
            viewport,
            &self.shaders.layer,
            [Some(layer), None],
            &Params::default(),
            Some(&self.over),
        )
    }

    /// Unbind everything that could alias a texture we're about to reuse.
    pub fn unbind(&self, gpu: &Gpu) {
        unsafe {
            gpu.context.PSSetShaderResources(0, Some(&[None, None]));
            gpu.context
                .OMSetRenderTargets(None, None::<&ID3D11DepthStencilView>);
        }
    }

    pub fn clear(&self, gpu: &Gpu, rtv: &ID3D11RenderTargetView, rgba: [f32; 4]) {
        unsafe { gpu.context.ClearRenderTargetView(rtv, &rgba) };
    }
}
