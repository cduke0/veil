//! The D3D11 device (BGRA support) plus its WinRT, DXGI, Direct2D and
//! DirectWrite companions.

use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIFactory2};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

use crate::CaptureError;

pub fn dev_err(what: &str, e: windows::core::Error) -> CaptureError {
    CaptureError::Device(format!("{what}: {e}"))
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    _dxgi_device: IDXGIDevice,
    pub dxgi_factory: IDXGIFactory2,
    pub winrt_device: IDirect3DDevice,
    _d2d_factory: ID2D1Factory1,
    pub d2d_device: ID2D1Device,
    pub d2d: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
    /// True when running on the WARP software rasterizer.
    pub software: bool,
}

/// Hardware device with BGRA support, WARP if there's no usable GPU.
pub fn create_any_d3d() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    create_d3d(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create_d3d(D3D_DRIVER_TYPE_WARP))
}

fn create_d3d(
    driver: D3D_DRIVER_TYPE,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(windows::core::Error::empty()),
    }
}

impl Gpu {
    pub fn new() -> Result<Self, CaptureError> {
        let (device, context, software) = match create_d3d(D3D_DRIVER_TYPE_HARDWARE) {
            Ok((d, c)) => (d, c, false),
            Err(e) => {
                tracing::warn!(error = %e, "hardware D3D11 device unavailable; using WARP");
                let (d, c) = create_d3d(D3D_DRIVER_TYPE_WARP)
                    .map_err(|e| dev_err("D3D11CreateDevice", e))?;
                (d, c, true)
            }
        };
        // WGC's free-threaded frame pool touches the device from its own threads.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        let dxgi_device: IDXGIDevice = device.cast().map_err(|e| dev_err("IDXGIDevice", e))?;
        let dxgi_factory: IDXGIFactory2 = unsafe {
            dxgi_device
                .GetAdapter()
                .and_then(|a| a.GetParent())
                .map_err(|e| dev_err("IDXGIFactory2", e))?
        };
        let winrt_device: IDirect3DDevice = unsafe {
            CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device)
                .and_then(|i| i.cast())
                .map_err(|e| dev_err("CreateDirect3D11DeviceFromDXGIDevice", e))?
        };
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| dev_err("D2D1CreateFactory", e))?;
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
            .map_err(|e| dev_err("ID2D1Device", e))?;
        let d2d = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .map_err(|e| dev_err("ID2D1DeviceContext", e))?;
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
            .map_err(|e| dev_err("DWriteCreateFactory", e))?;
        Ok(Self {
            device,
            context,
            _dxgi_device: dxgi_device,
            dxgi_factory,
            winrt_device,
            _d2d_factory: d2d_factory,
            d2d_device,
            d2d,
            dwrite,
            software,
        })
    }
}
