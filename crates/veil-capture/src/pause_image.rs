//! The pause screen's own picture: the limits it's held to, the decoded
//! image the compositor draws, and where picture and text go on the card.
//!
//! Reading and writing pictures uses Windows' own codecs (WIC) in the
//! private `win::image` module. Only PNG, JPEG, GIF (first frame) and BMP are
//! read, each with the decoder its first bytes call for, never one WIC picks
//! by content (third-party codecs are never reached). A picture is shrunk to
//! fit [`MAX_WIDTH`] x [`MAX_HEIGHT`] and flattened onto black, the card's
//! own colour. The engine stores it re-encoded as PNG, so nothing but the
//! pixels (no camera or location metadata) is ever kept.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A stored picture is never bigger than this (a 1920x1080 PNG is far smaller).
pub const MAX_STORED_BYTES: usize = 16 * 1024 * 1024;
/// Longest side of a picture that is decoded at all.
pub const MAX_SOURCE_SIDE: u32 = 16_384;
/// Most pixels of a picture that is decoded at all (before shrinking).
pub const MAX_SOURCE_PIXELS: u64 = 25_000_000;
/// The picture used fits inside this.
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
/// The app's preview of the picture fits inside this.
pub const THUMB_WIDTH: u32 = 480;
pub const THUMB_HEIGHT: u32 = 270;

/// Shown on the pause screen when there is neither text nor a picture.
pub const DEFAULT_PAUSE_TEXT: &str = "Be right back";

/// The picture formats Veil reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Bmp,
}

/// The format a file's first bytes say it is.
pub fn sniff(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else {
        None
    }
}

/// Why a picture can't be used. Messages never include the picture or a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PauseImageError {
    #[error("the picture is empty")]
    Empty,
    #[error("the picture file is too large")]
    TooLarge,
    #[error("only PNG, JPEG, GIF and BMP pictures can be used")]
    UnknownFormat,
    #[error("the picture has too many pixels")]
    TooManyPixels,
    #[error("the picture couldn't be read")]
    Corrupt,
    #[error("pictures can't be read on this system")]
    Unsupported,
    #[error("the picture couldn't be prepared ({0})")]
    Codec(String),
}

/// Checks a file before it is decoded.
pub fn check_file(bytes: &[u8], max_bytes: usize) -> Result<ImageFormat, PauseImageError> {
    if bytes.is_empty() {
        return Err(PauseImageError::Empty);
    }
    if bytes.len() > max_bytes {
        return Err(PauseImageError::TooLarge);
    }
    sniff(bytes).ok_or(PauseImageError::UnknownFormat)
}

/// Checks a picture's size (as its header says) before any pixel is decoded.
pub fn check_source_size(width: u32, height: u32) -> Result<(), PauseImageError> {
    if width == 0 || height == 0 {
        return Err(PauseImageError::Corrupt);
    }
    if width > MAX_SOURCE_SIDE
        || height > MAX_SOURCE_SIDE
        || u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS
    {
        return Err(PauseImageError::TooManyPixels);
    }
    Ok(())
}

/// `width` x `height` shrunk (never grown) to fit `max_w` x `max_h`,
/// keeping its shape. Never zero.
pub fn fit_within(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (width.max(1), height.max(1));
    let (mw, mh) = (max_w.max(1), max_h.max(1));
    if w <= mw && h <= mh {
        return (w, h);
    }
    let scale = (f64::from(mw) / f64::from(w)).min(f64::from(mh) / f64::from(h));
    let fw = ((f64::from(w) * scale).round() as u32).clamp(1, mw);
    let fh = ((f64::from(h) * scale).round() as u32).clamp(1, mh);
    (fw, fh)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A decoded pause picture: opaque BGRA rows, `width * 4` bytes each.
/// Cheap to clone; two values are equal when they are the same decode.
#[derive(Clone)]
pub struct PauseImage {
    id: u64,
    width: u32,
    height: u32,
    pixels: Arc<[u8]>,
}

impl PauseImage {
    /// From premultiplied BGRA rows; the result is flattened onto black.
    pub fn from_premultiplied_bgra(
        width: u32,
        height: u32,
        mut pixels: Vec<u8>,
    ) -> Result<Self, PauseImageError> {
        if width == 0 || height == 0 || width > MAX_WIDTH || height > MAX_HEIGHT {
            return Err(PauseImageError::TooManyPixels);
        }
        let len = width as usize * height as usize * 4;
        if pixels.len() != len {
            return Err(PauseImageError::Corrupt);
        }
        // Premultiplied colour over black is the colour itself.
        for px in pixels.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        Ok(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            pixels: pixels.into(),
        })
    }

    /// Unique for each picture decoded while the engine runs.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Opaque BGRA rows (also valid as premultiplied BGRA).
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

impl PartialEq for PauseImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for PauseImage {}

/// Size only: never the pixels.
impl std::fmt::Debug for PauseImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PauseImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// What the pause screen says: a title and a smaller line below it. With a
/// picture, empty text shows the picture alone; without one it falls back to
/// [`DEFAULT_PAUSE_TEXT`].
pub fn pause_card_text(text: &str, detail: &str, has_image: bool) -> (String, String) {
    let title = text.trim();
    let detail = detail.trim().to_string();
    let title = if title.is_empty() && detail.is_empty() && !has_image {
        DEFAULT_PAUSE_TEXT.to_string()
    } else {
        title.to_string()
    };
    (title, detail)
}

/// Where things go on a card (pixels: left, top, right, bottom).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardLayout {
    /// The picture, as large as fits, centred.
    pub image: Option<[f32; 4]>,
    /// A dark band along the bottom under the text, so it reads over a picture.
    pub band: Option<[f32; 4]>,
    /// Top of the text block.
    pub text_top: f32,
}

/// Lays out a `w` x `h` card with an optional `image` (its size) and a text
/// block `text_h` tall (0: no text). `pad` is the space around text on a band.
pub fn card_layout(w: u32, h: u32, image: Option<(u32, u32)>, text_h: f32, pad: f32) -> CardLayout {
    let (wf, hf) = (w as f32, h as f32);
    let image = image.filter(|&(iw, ih)| iw > 0 && ih > 0).map(|(iw, ih)| {
        let scale = (wf / iw as f32).min(hf / ih as f32);
        let (dw, dh) = (iw as f32 * scale, ih as f32 * scale);
        let (x, y) = ((wf - dw) / 2.0, (hf - dh) / 2.0);
        [x, y, x + dw, y + dh]
    });
    if text_h <= 0.0 {
        return CardLayout {
            image,
            band: None,
            text_top: hf / 2.0,
        };
    }
    match image {
        None => CardLayout {
            image,
            band: None,
            text_top: (hf - text_h) / 2.0,
        },
        Some(_) => {
            let band_h = (text_h + 2.0 * pad).min(hf);
            let top = hf - band_h;
            CardLayout {
                image,
                band: Some([0.0, top, wf, hf]),
                text_top: top + (band_h - text_h).max(0.0) / 2.0,
            }
        }
    }
}

/// Reads a picture file (see the module docs) of at most `max_bytes`.
pub fn decode(bytes: &[u8], max_bytes: usize) -> Result<PauseImage, PauseImageError> {
    let format = check_file(bytes, max_bytes)?;
    #[cfg(windows)]
    {
        crate::win::image::decode(bytes, format)
    }
    #[cfg(not(windows))]
    {
        let _ = format;
        Err(PauseImageError::Unsupported)
    }
}

/// The picture as a PNG file, shrunk to fit `max_w` x `max_h` if bigger.
pub fn encode_png(image: &PauseImage, max_w: u32, max_h: u32) -> Result<Vec<u8>, PauseImageError> {
    #[cfg(windows)]
    {
        crate::win::image::encode_png(image, max_w, max_h)
    }
    #[cfg(not(windows))]
    {
        let _ = (image, max_w, max_h);
        Err(PauseImageError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_the_four_formats_and_nothing_else() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some(ImageFormat::Png));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
        assert_eq!(sniff(b"GIF89a...."), Some(ImageFormat::Gif));
        assert_eq!(sniff(b"GIF87a...."), Some(ImageFormat::Gif));
        let mut bmp = b"BM".to_vec();
        bmp.resize(40, 0);
        assert_eq!(sniff(&bmp), Some(ImageFormat::Bmp));
        assert_eq!(sniff(b"BM"), None);
        assert_eq!(sniff(b"RIFF....WEBP"), None);
        assert_eq!(sniff(b"<svg"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn files_are_checked_before_decoding() {
        let png = b"\x89PNG\r\n\x1a\n0000";
        assert_eq!(check_file(png, 100), Ok(ImageFormat::Png));
        assert_eq!(check_file(b"", 100), Err(PauseImageError::Empty));
        assert_eq!(check_file(png, 4), Err(PauseImageError::TooLarge));
        assert_eq!(
            check_file(b"plain text", 100),
            Err(PauseImageError::UnknownFormat)
        );
        assert_eq!(check_source_size(1920, 1080), Ok(()));
        assert_eq!(check_source_size(0, 10), Err(PauseImageError::Corrupt));
        assert_eq!(
            check_source_size(MAX_SOURCE_SIDE + 1, 1),
            Err(PauseImageError::TooManyPixels)
        );
        assert_eq!(
            check_source_size(10_000, 10_000),
            Err(PauseImageError::TooManyPixels)
        );
    }

    #[test]
    fn fit_shrinks_and_keeps_shape() {
        assert_eq!(fit_within(800, 600, 1920, 1080), (800, 600));
        assert_eq!(fit_within(3840, 2160, 1920, 1080), (1920, 1080));
        assert_eq!(fit_within(4000, 1000, 1920, 1080), (1920, 480));
        assert_eq!(fit_within(1000, 4000, 1920, 1080), (270, 1080));
        assert_eq!(fit_within(16_000, 1, 480, 270), (480, 1));
        assert_eq!(fit_within(0, 0, 10, 10), (1, 1));
    }

    #[test]
    fn images_are_opaque_and_checked() {
        let img =
            PauseImage::from_premultiplied_bgra(2, 1, vec![10, 20, 30, 0, 1, 2, 3, 128]).unwrap();
        assert_eq!(img.pixels(), &[10, 20, 30, 255, 1, 2, 3, 255]);
        assert_eq!((img.width(), img.height()), (2, 1));
        let again = img.clone();
        assert_eq!(img, again);
        let other = PauseImage::from_premultiplied_bgra(2, 1, vec![0; 8]).unwrap();
        assert_ne!(img, other);
        assert_eq!(
            PauseImage::from_premultiplied_bgra(2, 2, vec![0; 8]),
            Err(PauseImageError::Corrupt)
        );
        assert_eq!(
            PauseImage::from_premultiplied_bgra(MAX_WIDTH + 1, 1, vec![0; 4]),
            Err(PauseImageError::TooManyPixels)
        );
        // Debug shows the size, never pixels.
        let dbg = format!("{img:?}");
        assert!(dbg.contains("width: 2") && !dbg.contains("10, 20"));
    }

    #[test]
    fn pause_text_falls_back_only_without_a_picture() {
        assert_eq!(
            pause_card_text("  ", "", false),
            (DEFAULT_PAUSE_TEXT.to_string(), String::new())
        );
        assert_eq!(
            pause_card_text("", "", true),
            (String::new(), String::new())
        );
        assert_eq!(
            pause_card_text(" Back soon ", " grabbing food ", true),
            ("Back soon".to_string(), "grabbing food".to_string())
        );
        assert_eq!(
            pause_card_text("", "just a detail", false),
            (String::new(), "just a detail".to_string())
        );
    }

    #[test]
    fn layout_centres_text_without_a_picture() {
        let l = card_layout(1920, 1080, None, 100.0, 20.0);
        assert_eq!(l.image, None);
        assert_eq!(l.band, None);
        assert_eq!(l.text_top, 490.0);
    }

    #[test]
    fn layout_fits_the_picture_and_bands_the_text() {
        // A square picture on a wide card: full height, centred.
        let l = card_layout(1920, 1080, Some((500, 500)), 0.0, 20.0);
        assert_eq!(l.image, Some([420.0, 0.0, 1500.0, 1080.0]));
        assert_eq!(l.band, None);
        // A wide picture on a taller card: full width.
        let l = card_layout(1000, 1000, Some((2000, 1000)), 0.0, 20.0);
        assert_eq!(l.image, Some([0.0, 250.0, 1000.0, 750.0]));
        // Text over a picture sits on a band along the bottom.
        let l = card_layout(1920, 1080, Some((1920, 1080)), 100.0, 20.0);
        assert_eq!(l.image, Some([0.0, 0.0, 1920.0, 1080.0]));
        assert_eq!(l.band, Some([0.0, 940.0, 1920.0, 1080.0]));
        assert_eq!(l.text_top, 960.0);
        // Text taller than the card: the band is the card.
        let l = card_layout(100, 50, Some((100, 50)), 80.0, 10.0);
        assert_eq!(l.band, Some([0.0, 0.0, 100.0, 50.0]));
    }

    #[cfg(not(windows))]
    #[test]
    fn decoding_is_unsupported_elsewhere() {
        assert_eq!(
            decode(b"\x89PNG\r\n\x1a\n", 100),
            Err(PauseImageError::Unsupported)
        );
    }
}
