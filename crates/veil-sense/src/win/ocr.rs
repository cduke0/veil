//! Windows.Media.Ocr: engine creation, bitmap conversion, recognition with a
//! timeout, and the worker pool. Fully on-device.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use veil_core::Rect;
use veil_core::detect::{OcrWord, TextLayout};
use veil_core::frame::CpuImage;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::{HSTRING, Interface};

use super::util::ComGuard;
use crate::imageprep::{self, Bar, GrayImage};
use crate::refine::{self, Crop};
use crate::shared::Shared;
use crate::tiling::{self, Tile, TileWord};
use crate::{SenseError, textlayout};

/// How long one tile may take before it's abandoned.
pub const TILE_TIMEOUT: Duration = Duration::from_millis(3000);
/// Fallback when the engine doesn't report its limit.
const DEFAULT_MAX_DIM: u32 = 2600;
/// Engine cost the one-shot path plans refinement with: a typical release
/// build's measured cost. Fixed, so a one-shot read (diagnostics, tests)
/// re-reads the same crops on a busy machine or in a debug build; live
/// sensing measures its own.
const ONE_SHOT_MS_PER_MPX: f32 = 40.0;

pub struct Engine {
    engine: OcrEngine,
    /// BCP-47 tag of the recognizer language (not private).
    pub language: String,
    pub max_dim: u32,
}

/// Create an engine from the user's profile languages, falling back to
/// English, then to any installed OCR language.
pub fn create_engine() -> Result<Engine, String> {
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(DEFAULT_MAX_DIM);
    let wrap = |engine: OcrEngine| {
        let language = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string_lossy())
            .unwrap_or_default();
        Engine {
            engine,
            language,
            max_dim,
        }
    };
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(wrap(engine));
    }
    for tag in ["en-US", "en-GB", "en"] {
        let Ok(lang) = Language::CreateLanguage(&HSTRING::from(tag)) else {
            continue;
        };
        if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false)
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang)
        {
            return Ok(wrap(engine));
        }
    }
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        for lang in &langs {
            if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                return Ok(wrap(engine));
            }
        }
    }
    Err("No Windows OCR language is installed. Add a language with \
         \"Optical character recognition\" in Settings > Time & language > \
         Language & region (English is recommended)."
        .into())
}

#[derive(Debug)]
pub enum RecognizeError {
    Timeout,
    Engine(windows::core::Error),
}

impl std::fmt::Display for RecognizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecognizeError::Timeout => write!(f, "timed out"),
            RecognizeError::Engine(e) => write!(f, "engine error {:#010x}", e.code().0 as u32),
        }
    }
}

impl From<windows::core::Error> for RecognizeError {
    fn from(e: windows::core::Error) -> Self {
        RecognizeError::Engine(e)
    }
}

impl Engine {
    /// Recognize one gray image (already within `max_dim`).
    pub fn recognize(
        &self,
        img: &GrayImage,
        timeout: Duration,
    ) -> Result<Vec<TileWord>, RecognizeError> {
        let bitmap = to_bitmap(img)?;
        let op = self.engine.RecognizeAsync(&bitmap)?;
        let (tx, rx) = bounded::<windows::core::Result<OcrResult>>(1);
        op.when(move |r| {
            let _ = tx.send(r);
        })?;
        match rx.recv_timeout(timeout) {
            Ok(result) => Ok(words_of(&result?)?),
            Err(_) => {
                let _ = op.Cancel();
                Err(RecognizeError::Timeout)
            }
        }
    }
}

fn words_of(result: &OcrResult) -> windows::core::Result<Vec<TileWord>> {
    let mut out = Vec::new();
    for line in &result.Lines()? {
        for word in &line.Words()? {
            let r = word.BoundingRect()?;
            out.push(TileWord {
                text: word.Text()?.to_string_lossy(),
                x: r.X,
                y: r.Y,
                w: r.Width,
                h: r.Height,
            });
        }
    }
    Ok(out)
}

/// Copy a gray image into a Gray8 SoftwareBitmap.
fn to_bitmap(img: &GrayImage) -> windows::core::Result<SoftwareBitmap> {
    let bitmap = SoftwareBitmap::Create(
        BitmapPixelFormat::Gray8,
        img.width as i32,
        img.height as i32,
    )?;
    {
        let buffer = bitmap.LockBuffer(BitmapBufferAccessMode::Write)?;
        let plane = buffer.GetPlaneDescription(0)?;
        let reference = buffer.CreateReference()?;
        let access: IMemoryBufferByteAccess = reference.cast()?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut capacity: u32 = 0;
        unsafe { access.GetBuffer(&mut ptr, &mut capacity)? };
        let (w, h) = (img.width as usize, img.height as usize);
        let start = plane.StartIndex.max(0) as usize;
        let stride = plane.Stride.max(0) as usize;
        let needed = start + stride * h.saturating_sub(1) + w;
        if ptr.is_null() || stride < w || needed > capacity as usize {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x8007_0057_u32 as i32, // E_INVALIDARG
            )));
        }
        unsafe {
            let dst = std::slice::from_raw_parts_mut(ptr, capacity as usize);
            for y in 0..h {
                let d = start + y * stride;
                dst[d..d + w].copy_from_slice(&img.data[y * w..(y + 1) * w]);
            }
        }
        drop(access);
        reference.Close()?;
        buffer.Close()?;
    }
    Ok(bitmap)
}

/// A region of an image prepared for OCR: which pixels, at what scale, cut
/// into which tiles.
pub struct PreparedRegion {
    /// Source rect in image pixels.
    pub src: Rect,
    pub scale: f32,
    pub tiles: Vec<Tile>,
}

pub fn prepare_region(src: Rect, scale: f32, max_dim: u32, workers: u32) -> PreparedRegion {
    let sw = (src.w as f32 * scale).ceil().max(1.0) as u32;
    let sh = (src.h as f32 * scale).ceil().max(1.0) as u32;
    PreparedRegion {
        src,
        scale,
        tiles: tiling::plan_tiles(sw, sh, max_dim, workers),
    }
}

pub fn tile_image(image: &CpuImage, region: &PreparedRegion, tile: &Tile) -> GrayImage {
    let mut gray = imageprep::extract_gray(
        image,
        region.src,
        region.scale,
        Rect::new(tile.x as i32, tile.y as i32, tile.w as i32, tile.h as i32),
    );
    imageprep::normalize_polarity(&mut gray);
    imageprep::pad_to_min(gray)
}

/// Words of one tile mapped to desktop pixels, cut-off and out-of-core
/// words removed.
pub fn map_tile_words(
    words: Vec<TileWord>,
    region: &PreparedRegion,
    tile: &Tile,
    origin: (i32, i32),
) -> Vec<(String, Rect)> {
    let base = (origin.0 + region.src.x, origin.1 + region.src.y);
    words
        .into_iter()
        .filter(|w| tiling::keep_word(tile, w))
        .map(|w| {
            let rect = tiling::map_word_rect(tile, &w, base, region.scale);
            (w.text, rect)
        })
        .collect()
}

/// A refinement crop ready for the engine: polarity-normalised, scaled,
/// underscores erased (see `imageprep::erase_underscores`), padded.
/// `image_origin` is the desktop position of `image`'s top-left; the crop is
/// in desktop pixels.
pub fn crop_image(
    image: &CpuImage,
    crop: &Crop,
    image_origin: (i32, i32),
) -> (GrayImage, Vec<Bar>) {
    let src = crop.src.offset(-image_origin.0, -image_origin.1);
    let w = (src.w as f32 * crop.scale).ceil() as i32;
    let h = (src.h as f32 * crop.scale).ceil() as i32;
    let mut gray = imageprep::extract_gray(image, src, crop.scale, Rect::new(0, 0, w, h));
    imageprep::normalize_polarity(&mut gray);
    if crop.binary {
        imageprep::binarize(&mut gray);
    }
    let bars = imageprep::erase_underscores(&mut gray);
    (imageprep::pad_to_min(gray), bars)
}

/// Words read from a crop, mapped to desktop pixels.
pub fn map_crop_words(words: Vec<TileWord>, crop: &Crop) -> Vec<(String, Rect)> {
    let whole = Tile {
        x: 0,
        y: 0,
        w: u32::MAX,
        h: u32::MAX,
        core: Rect::new(0, 0, i32::MAX, i32::MAX),
        interior: [false; 4],
    };
    words
        .into_iter()
        .map(|w| {
            let rect = tiling::map_word_rect(&whole, &w, (crop.src.x, crop.src.y), crop.scale);
            (w.text, rect)
        })
        .collect()
}

/// One-shot OCR settings (diagnostics and tests).
#[derive(Debug, Clone, Copy)]
pub struct OneShot {
    /// First-pass upscale factor (`None`: pick automatically, as live
    /// sensing does).
    pub scale: Option<f32>,
    /// Re-read damaged or dropped text on tight crops (as live sensing does).
    pub refine: bool,
}

impl Default for OneShot {
    fn default() -> Self {
        Self {
            scale: None,
            refine: true,
        }
    }
}

/// Counts, timings and areas of a one-shot read (no text).
#[derive(Debug, Clone, Default)]
pub struct OneShotStats {
    pub first_pass_ms: u64,
    pub first_pass_scale: f32,
    pub refine_ms: u64,
    pub crops: usize,
    /// Refinement crops read: core, source rect, scale, priority, black and
    /// white (desktop pixels).
    pub crop_areas: Vec<(Rect, Rect, f32, u32, bool)>,
    /// Megapixels the engine read, both passes.
    pub engine_mpx: f32,
}

/// One-shot OCR of a whole image on the calling thread (see
/// `crate::ocr_image`).
pub fn recognize_image_once(
    image: &CpuImage,
    origin: (i32, i32),
) -> Result<TextLayout, SenseError> {
    recognize_image_with(image, origin, OneShot::default()).map(|(layout, _)| layout)
}

/// Like [`recognize_image_once`] with explicit settings, also returning
/// counts and timings.
pub fn recognize_image_with(
    image: &CpuImage,
    origin: (i32, i32),
    opts: OneShot,
) -> Result<(TextLayout, OneShotStats), SenseError> {
    let _com = ComGuard::mta().ok();
    let engine = create_engine().map_err(SenseError::Unsupported)?;
    let src = Rect::new(0, 0, image.width as i32, image.height as i32);
    let mut stats = OneShotStats::default();
    if src.is_empty() {
        return Ok((TextLayout::default(), stats));
    }
    let failed = |e: RecognizeError| SenseError::Other(format!("OCR failed: {e}"));
    let started = Instant::now();
    let scale = opts
        .scale
        .unwrap_or_else(|| tiling::choose_scale(src.area() as u64, 80.0, 1500.0));
    let region = prepare_region(src, scale, engine.max_dim, 1);
    let mut words = Vec::new();
    for tile in &region.tiles {
        let gray = tile_image(image, &region, tile);
        stats.engine_mpx += gray.data.len() as f32 / 1_000_000.0;
        let found = engine.recognize(&gray, TILE_TIMEOUT).map_err(failed)?;
        words.extend(map_tile_words(found, &region, tile, origin));
    }
    let mut words = tiling::dedup_words(words);
    let first_ms = started.elapsed().as_secs_f32() * 1000.0;
    stats.first_pass_ms = first_ms as u64;
    stats.first_pass_scale = scale;

    if opts.refine {
        let started = Instant::now();
        let params = refine::Params {
            first_scale: scale,
            ms_per_mpx: ONE_SHOT_MS_PER_MPX,
            ms_per_call: refine::DEFAULT_MS_PER_CALL,
            budget_ms: refine::REFINE_MAX_MS,
            max_dim: engine.max_dim,
        };
        let gray = imageprep::extract_gray(image, src, 1.0, src);
        let ink = refine::ink_boxes(&gray, origin);
        let bounds = src.offset(origin.0, origin.1);
        let crops = refine::plan(&words, &ink, bounds, &params);
        let mut results = Vec::with_capacity(crops.len());
        for crop in &crops {
            let (gray, bars) = crop_image(image, crop, origin);
            stats.engine_mpx += gray.data.len() as f32 / 1_000_000.0;
            let found = engine.recognize(&gray, TILE_TIMEOUT).map_err(failed)?;
            let found = imageprep::restore_underscores(found, &bars);
            results.push(Some(map_crop_words(found, crop)));
        }
        words = tiling::dedup_words(refine::merge(words, &crops, results));
        stats.crops = crops.len();
        stats.crop_areas = crops
            .iter()
            .map(|c| (c.core, c.src, c.scale, c.priority, c.binary))
            .collect();
        stats.refine_ms = started.elapsed().as_millis() as u64;
    }

    let words = words
        .into_iter()
        .map(|(text, rect)| OcrWord { text, rect })
        .collect();
    Ok((textlayout::build_layout(words), stats))
}

/// A tile or refinement crop to read.
pub struct Job {
    pub id: u64,
    pub image: GrayImage,
    /// Underscores erased from `image`, put back into the words read.
    pub bars: Vec<Bar>,
}

pub struct JobResult {
    pub id: u64,
    pub result: Result<Vec<TileWord>, RecognizeError>,
    pub elapsed: Duration,
}

/// OCR worker threads, each with its own engine.
pub struct Pool {
    pub jobs: Sender<Job>,
    pub results: Receiver<JobResult>,
    pub workers: usize,
    pub max_dim: u32,
    pub language: String,
    handles: Vec<JoinHandle<()>>,
}

impl Pool {
    pub fn start(count: usize, shared: Arc<Shared>) -> Result<Pool, String> {
        let (job_tx, job_rx) = unbounded::<Job>();
        let (res_tx, res_rx) = unbounded::<JobResult>();
        let (init_tx, init_rx) = unbounded::<Result<(String, u32), String>>();
        let mut handles = Vec::new();
        for i in 0..count.max(1) {
            let (job_rx, res_tx, init_tx, shared) = (
                job_rx.clone(),
                res_tx.clone(),
                init_tx.clone(),
                shared.clone(),
            );
            let spawned = std::thread::Builder::new()
                .name(format!("veil-sense-ocr-{i}"))
                .spawn(move || worker(job_rx, res_tx, init_tx, shared));
            if let Ok(h) = spawned {
                handles.push(h);
            }
        }
        drop(init_tx);
        let mut ready = 0usize;
        let mut info: Option<(String, u32)> = None;
        let mut failure: Option<String> = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        for _ in 0..handles.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            match init_rx.recv_timeout(left) {
                Ok(Ok(i)) => {
                    ready += 1;
                    info.get_or_insert(i);
                }
                Ok(Err(e)) => {
                    failure.get_or_insert(e);
                }
                Err(_) => break,
            }
        }
        match info {
            Some((language, max_dim)) if ready > 0 => Ok(Pool {
                jobs: job_tx,
                results: res_rx,
                workers: ready,
                max_dim,
                language,
                handles,
            }),
            _ => {
                drop(job_tx);
                Err(failure.unwrap_or_else(|| "Windows OCR did not start".into()))
            }
        }
    }

    /// Wait for the workers to exit (they stop when the job channel closes).
    pub fn shutdown(self, deadline: Instant) {
        drop(self.jobs);
        for h in self.handles {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}

fn worker(
    jobs: Receiver<Job>,
    results: Sender<JobResult>,
    init: Sender<Result<(String, u32), String>>,
    shared: Arc<Shared>,
) {
    let _com = match ComGuard::mta() {
        Ok(g) => g,
        Err(e) => {
            let _ = init.send(Err(e));
            return;
        }
    };
    let engine = match create_engine() {
        Ok(e) => e,
        Err(e) => {
            let _ = init.send(Err(e));
            return;
        }
    };
    let _ = init.send(Ok((engine.language.clone(), engine.max_dim)));
    drop(init);
    loop {
        if shared.stopping() {
            return;
        }
        let job = match jobs.recv_timeout(Duration::from_millis(200)) {
            Ok(j) => j,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let started = Instant::now();
        let result = engine
            .recognize(&job.image, TILE_TIMEOUT)
            .map(|words| imageprep::restore_underscores(words, &job.bars));
        let elapsed = started.elapsed();
        let stats = &shared.stats;
        stats.ocr_calls.fetch_add(1, Ordering::Relaxed);
        stats
            .ocr_engine_us
            .fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
        if results
            .send(JobResult {
                id: job.id,
                result,
                elapsed,
            })
            .is_err()
        {
            return;
        }
    }
}
