//! Windows Imaging Component: reading and writing the pause picture.
//! Everything happens in memory; nothing here touches files.

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatGif,
    GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_VendorMicrosoft,
    GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::Interface;

use crate::pause_image::{
    ImageFormat, MAX_HEIGHT, MAX_WIDTH, PauseImage, PauseImageError, check_source_size, fit_within,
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

fn codec(what: &str, e: windows::core::Error) -> PauseImageError {
    PauseImageError::Codec(format!("{what}: {:#010x}", e.code().0 as u32))
}

fn factory() -> Result<IWICImagingFactory, PauseImageError> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| codec("WIC", e))
}

/// Decode with Windows' own decoder for `format`, shrink to fit and
/// flatten onto black.
pub fn decode(bytes: &[u8], format: ImageFormat) -> Result<PauseImage, PauseImageError> {
    let _com = Com::init();
    let f = factory()?;
    let container = match format {
        ImageFormat::Png => GUID_ContainerFormatPng,
        ImageFormat::Jpeg => GUID_ContainerFormatJpeg,
        ImageFormat::Gif => GUID_ContainerFormatGif,
        ImageFormat::Bmp => GUID_ContainerFormatBmp,
    };
    let stream = unsafe { SHCreateMemStream(Some(bytes)) }
        .ok_or_else(|| PauseImageError::Codec("memory stream".into()))?;
    let decoder = unsafe { f.CreateDecoder(&container, &GUID_VendorMicrosoft) }
        .map_err(|e| codec("decoder", e))?;
    unsafe { decoder.Initialize(&stream, WICDecodeMetadataCacheOnDemand) }
        .map_err(|_| PauseImageError::Corrupt)?;
    let frame = unsafe { decoder.GetFrame(0) }.map_err(|_| PauseImageError::Corrupt)?;
    let (mut w, mut h) = (0u32, 0u32);
    unsafe { frame.GetSize(&mut w, &mut h) }.map_err(|_| PauseImageError::Corrupt)?;
    check_source_size(w, h)?;

    // Premultiply first so shrinking doesn't bleed hidden colours.
    let conv = unsafe { f.CreateFormatConverter() }.map_err(|e| codec("converter", e))?;
    unsafe {
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|_| PauseImageError::Corrupt)?;
    let (tw, th) = fit_within(w, h, MAX_WIDTH, MAX_HEIGHT);
    let source: IWICBitmapSource = if (tw, th) == (w, h) {
        conv.cast().map_err(|e| codec("cast", e))?
    } else {
        let scaler = unsafe { f.CreateBitmapScaler() }.map_err(|e| codec("scaler", e))?;
        unsafe { scaler.Initialize(&conv, tw, th, WICBitmapInterpolationModeFant) }
            .map_err(|e| codec("scale", e))?;
        scaler.cast().map_err(|e| codec("cast", e))?
    };
    let stride = tw * 4;
    let mut pixels = vec![0u8; stride as usize * th as usize];
    unsafe { source.CopyPixels(std::ptr::null(), stride, &mut pixels) }
        .map_err(|_| PauseImageError::Corrupt)?;
    PauseImage::from_premultiplied_bgra(tw, th, pixels)
}

/// The picture as PNG (24-bit, no metadata), shrunk to fit `max_w` x `max_h`.
pub fn encode_png(image: &PauseImage, max_w: u32, max_h: u32) -> Result<Vec<u8>, PauseImageError> {
    let _com = Com::init();
    let f = factory()?;
    let (w, h) = (image.width(), image.height());
    let bitmap = unsafe {
        f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, image.pixels())
    }
    .map_err(|e| codec("bitmap", e))?;
    let (tw, th) = fit_within(w, h, max_w, max_h);
    let source: IWICBitmapSource = if (tw, th) == (w, h) {
        bitmap.cast().map_err(|e| codec("cast", e))?
    } else {
        let scaler = unsafe { f.CreateBitmapScaler() }.map_err(|e| codec("scaler", e))?;
        unsafe { scaler.Initialize(&bitmap, tw, th, WICBitmapInterpolationModeFant) }
            .map_err(|e| codec("scale", e))?;
        scaler.cast().map_err(|e| codec("cast", e))?
    };

    let stream: IStream = unsafe { SHCreateMemStream(None) }
        .ok_or_else(|| PauseImageError::Codec("memory stream".into()))?;
    let encoder = unsafe { f.CreateEncoder(&GUID_ContainerFormatPng, &GUID_VendorMicrosoft) }
        .map_err(|e| codec("encoder", e))?;
    unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache) }
        .map_err(|e| codec("encoder", e))?;
    let mut frame = None;
    let mut props = None;
    unsafe { encoder.CreateNewFrame(&mut frame, &mut props) }.map_err(|e| codec("frame", e))?;
    let frame = frame.ok_or_else(|| PauseImageError::Codec("frame".into()))?;
    unsafe {
        frame
            .Initialize(props.as_ref())
            .map_err(|e| codec("frame", e))?;
        frame.SetSize(tw, th).map_err(|e| codec("size", e))?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame
            .SetPixelFormat(&mut format)
            .map_err(|e| codec("format", e))?;
        // WriteSource converts to whatever format the encoder settled on.
        frame
            .WriteSource(&source, std::ptr::null())
            .map_err(|e| codec("write", e))?;
        frame.Commit().map_err(|e| codec("commit", e))?;
        encoder.Commit().map_err(|e| codec("commit", e))?;
    }
    read_all(&stream)
}

fn read_all(stream: &IStream) -> Result<Vec<u8>, PauseImageError> {
    let mut stat = STATSTG::default();
    unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.map_err(|e| codec("stat", e))?;
    let len = usize::try_from(stat.cbSize).map_err(|_| PauseImageError::Codec("size".into()))?;
    unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.map_err(|e| codec("seek", e))?;
    let mut out = vec![0u8; len];
    let mut filled = 0usize;
    while filled < len {
        let want = u32::try_from(len - filled).unwrap_or(u32::MAX);
        let mut got = 0u32;
        // SAFETY: `out[filled..]` has at least `want` writable bytes.
        unsafe { stream.Read(out[filled..].as_mut_ptr().cast(), want, Some(&mut got)) }
            .ok()
            .map_err(|e| codec("read", e))?;
        if got == 0 {
            break;
        }
        filled += got as usize;
    }
    out.truncate(filled);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use crate::pause_image::{self, PauseImage, PauseImageError};

    /// A synthetic gradient, nothing real.
    fn gradient(w: u32, h: u32) -> PauseImage {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                px.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 128, 255]);
            }
        }
        PauseImage::from_premultiplied_bgra(w, h, px).unwrap()
    }

    #[test]
    fn png_round_trips_exactly() {
        let img = gradient(64, 32);
        let png = pause_image::encode_png(&img, 1920, 1080).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let back = pause_image::decode(&png, png.len()).unwrap();
        assert_eq!((back.width(), back.height()), (64, 32));
        assert_eq!(back.pixels(), img.pixels());
        assert_ne!(back, img, "a new decode is a new picture");
    }

    /// An uncompressed 24-bit BMP of one colour (bottom-up rows).
    fn bmp(w: u32, h: u32, bgr: [u8; 3]) -> Vec<u8> {
        let row = (w * 3).div_ceil(4) * 4;
        let size = 54 + row * h;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(h as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&24u16.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        for _ in 0..h {
            for _ in 0..w {
                out.extend_from_slice(&bgr);
            }
            out.resize(out.len() + (row - w * 3) as usize, 0);
        }
        out
    }

    #[test]
    fn big_pictures_are_shrunk_to_fit() {
        let file = bmp(2400, 1200, [10, 20, 30]);
        let img = pause_image::decode(&file, pause_image::MAX_STORED_BYTES).unwrap();
        assert_eq!((img.width(), img.height()), (1920, 960));
        assert_eq!(&img.pixels()[..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn thumbnails_shrink() {
        let img = gradient(960, 540);
        let png = pause_image::encode_png(&img, 480, 270).unwrap();
        let back = pause_image::decode(&png, png.len()).unwrap();
        assert_eq!((back.width(), back.height()), (480, 270));
    }

    #[test]
    fn broken_files_are_refused() {
        let img = gradient(16, 16);
        let png = pause_image::encode_png(&img, 1920, 1080).unwrap();
        // Right magic, nothing after it.
        assert_eq!(
            pause_image::decode(&png[..12], 100),
            Err(PauseImageError::Corrupt)
        );
        // Header claims a PNG, the rest is noise.
        let mut noise = png[..8].to_vec();
        noise.extend((0..200u32).map(|i| (i * 37 % 251) as u8));
        assert!(pause_image::decode(&noise, 1000).is_err());
        assert_eq!(
            pause_image::decode(&png, png.len() - 1),
            Err(PauseImageError::TooLarge)
        );
    }
}
