//! The compose thread: capture -> holdback ring -> change detection ->
//! temporal model -> GPU compositor -> output + preview swapchains, plus the
//! analysis readbacks for OCR.
//!
//! Invariant: the only things ever presented to the output are (a) a frame
//! that went through `compose_frame` completely, (b) a card rendered without
//! any captured pixels, or (c) black. Raw captured textures are never bound
//! to a swapchain.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use windows::Graphics::Capture::Direct3D11CaptureFrame;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};

use veil_core::Category;
use veil_core::Rect;
use veil_core::clock::now_ms;
use veil_core::compose::Palette;
use veil_core::config::PanicMode;
use veil_core::frame::{AnalysisFrame, AnalysisKind};
use veil_core::scene::FrameId;

use super::capture::{Source, SourceState, WgcCapture, frame_texture, window_bounds};
use super::cover::CoverPainter;
use super::device::{Gpu, dev_err};
use super::diff::{DiffResult, TileDiff};
use super::gfx::{Gfx, Params, Target, srv, texture};
use super::monitors::set_thread_per_monitor_v2;
use super::overlay::{OverlayRenderer, visible_bounds};
use super::readback::Readback;
use super::shared::{Command, Highlight, Shared};
use super::swap::{Swap, client_size};
use super::text::TextRenderer;
use super::util::{Timer, capture_time_to_engine_ms, cursor_rect, hwnd, wait_any};
use crate::analysis::{Batch, DirtyAccumulator, MAX_ANALYSIS_PIXELS, ReadAgain};
use crate::coords::{MappingHistory, SourceMapping};
use crate::delay::{AdaptiveDelay, DelayLimits};
use crate::highlight_style::OverlayLook;
use crate::holdback::{HeldFrame, Holdback, slots_for_budget};
use crate::motion::{Cursors, MotionStep, Sigs, estimate};
use crate::overlay_clip::VeilClip;
use crate::pace::{self, PaceMap, PacedArea};
use crate::pause_image::{PauseImage, pause_card_text};
use crate::pointer;
use crate::reveal_watch::{self, RevealWatches};
use crate::stats::StatsTracker;
use crate::style::{CoverStyles, has_highlight, has_stream_label, label_font_px};
use crate::sweep::{Refresh, Sweep};
use crate::temporal::{Cover, TemporalModel};
use crate::tiles::{TILE_SIZE, TileGrid, TileSet};
use crate::watchdog::IDLE_TICK_MS;
use crate::{CaptureError, CaptureTarget, PipelineEvent, PipelineOptions};

/// VRAM for held-back frames (see docs/capture.md, "Perf").
const RING_BUDGET_BYTES: u64 = 768 << 20;
const SOURCE_CHECK_MS: u64 = 100;
/// Shortest gap between two highlight overlay redraws (it follows the screen
/// at up to ~250 Hz; in practice at the capture rate).
const OVERLAY_INTERVAL_MS: u64 = 4;
/// Redraws while only an entrance animation runs (~60 fps).
const OVERLAY_ANIM_FRAME_MS: u64 = 16;
/// How often the display's refresh rate is looked up again.
const REFRESH_CHECK_MS: u64 = 2_000;
const CARD_REFRESH_MS: u64 = 500;
const STATS_INTERVAL_MS: u64 = 250;
const MAX_FRAMES_PER_WAKE: usize = 8;
/// A frame handed to the analysis channel counts as arrived at sensing after
/// this long, even if the gate never saw it (the engine may drop one).
const GATE_ARRIVAL_MS: u64 = 300;
/// Sensing has been busy this long: send what's waiting anyway (its queue
/// merges frames), so a stuck gate can never stop reading for good.
const GATE_PATIENCE_MS: u64 = 1_000;
/// How soon waiting analysis work is looked at again when nothing else
/// wakes the loop.
const ANALYSIS_POLL_MS: u64 = 20;
/// The same while only moving pictures wait for their turn: this is how
/// soon one that stopped moving is noticed when no frame arrives.
const HELD_POLL_MS: u64 = 50;
/// Content scrolled this recently: a check on its way back may leave only
/// the newly revealed strip to read (see `service_analysis`).
const SCROLL_RECENT_MS: u64 = 250;
/// How long the next readback waits for that check to land. Sensing reports
/// itself free a moment before the engine has passed its answer on.
const CHECK_LANDING_MS: u64 = 12;
/// Frames this share of the frame interval apart are close enough: the
/// display's refresh rarely divides evenly into the limit (a 144 Hz display
/// limited to 60 gives 72, not 48).
const FRAME_INTERVAL_SLACK: f32 = 0.8;

/// The gap between two frames that counts as far enough apart.
fn frame_gap_us(interval_us: u64) -> u64 {
    (interval_us as f32 * FRAME_INTERVAL_SLACK) as u64
}

const HELD: u8 = 1;
const PREV: u8 = 2;
const UNSHOWN: u8 = 4;
/// The frame currently on the output (kept so it can be re-composed).
const SHOWN: u8 = 8;

#[derive(Clone)]
pub struct Ctx {
    pub shared: Arc<Shared>,
    pub commands: Receiver<Command>,
    pub events: Sender<PipelineEvent>,
    pub analysis: Sender<AnalysisFrame>,
}

struct Slot {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    flags: u8,
}

/// Held-back frames on the GPU. Slots are created lazily up to a VRAM budget.
struct Ring {
    slots: Vec<Slot>,
    max: usize,
    w: u32,
    h: u32,
}

impl Ring {
    fn new(w: u32, h: u32) -> Self {
        Self {
            slots: Vec::new(),
            max: slots_for_budget(w, h, RING_BUDGET_BYTES),
            w,
            h,
        }
    }

    fn acquire(&mut self, gpu: &Gpu) -> Result<Option<usize>, CaptureError> {
        if let Some(i) = self.slots.iter().position(|s| s.flags == 0) {
            return Ok(Some(i));
        }
        if self.slots.len() >= self.max {
            return Ok(None);
        }
        let tex = texture(
            gpu,
            self.w,
            self.h,
            D3D11_BIND_SHADER_RESOURCE.0 as u32,
            D3D11_USAGE_DEFAULT,
            0,
        )?;
        let view = srv(gpu, &tex)?;
        self.slots.push(Slot {
            tex,
            srv: view,
            flags: 0,
        });
        Ok(Some(self.slots.len() - 1))
    }

    fn mark(&mut self, i: usize, f: u8) {
        if let Some(s) = self.slots.get_mut(i) {
            s.flags |= f;
        }
    }

    fn unmark(&mut self, i: usize, f: u8) {
        if let Some(s) = self.slots.get_mut(i) {
            s.flags &= !f;
        }
    }
}

/// Everything that belongs to one running capture.
struct Cap {
    wgc: WgcCapture,
    source_rect: Rect,
    minimized: bool,
    size: (u32, u32),
    ring: Ring,
    queue: Holdback<usize>,
    /// Newest kept frame: (id, slot, captured_ms). Change-detection reference
    /// and the frame analysis reads from.
    prev: Option<(FrameId, usize, u64)>,
    /// Newest due frame that couldn't be shown (paused, panic, no regions yet).
    unshown: Option<HeldFrame<usize>>,
    /// The frame on the output right now. When its covers change (a late
    /// detection, a verification) it is composed again, so a static screen
    /// doesn't keep showing stale covers until something else changes.
    shown: Option<HeldFrame<usize>>,
    diff: Option<TileDiff>,
    mappings: MappingHistory,
    dirty: DirtyAccumulator,
    /// Everything in `dirty` came from the settle sweep (nothing changed).
    recheck_only: bool,
    /// Areas sensing asked to have read again whole (QR codes seen in
    /// part).
    read_again: ReadAgain,
    sweep: Sweep,
    refresh: Refresh,
    last_check_ms: u64,
    /// Signatures of the newest frame whose diff resolved.
    sigs: Option<(FrameId, Sigs)>,
    /// Where the mouse cursor was drawn into recent frames (local pixels).
    cursors: VecDeque<(FrameId, Option<Rect>)>,
    /// Frames sent for analysis whose check hasn't come back: (frame, sent
    /// at). Their history is kept so a late check can still follow motion.
    in_analysis: VecDeque<(FrameId, u64)>,
    /// Frames sent for analysis with changed content in them, and the
    /// capture time of the oldest change they carry: how long content
    /// waited for its check, for the adaptive delay.
    check_waits: VecDeque<(FrameId, u64)>,
    /// The newest captured frame, waiting for the frame-rate limit, and
    /// where the pointer was (desktop) when it arrived.
    deferred: Option<(Direct3D11CaptureFrame, Option<Rect>)>,
    /// When the last frame was taken in.
    last_frame_at: Option<Instant>,
    /// When content last moved rigidly (a scroll), engine clock.
    moved_ms: Option<u64>,
    /// The frame read back last whose check hasn't come back yet, and when
    /// it was read.
    awaiting: Option<(FrameId, u64)>,
}

impl Cap {
    fn reset_size(&mut self, gpu: &Gpu, w: u32, h: u32) -> Result<(), CaptureError> {
        self.queue = Holdback::new(1);
        self.unshown = None;
        self.shown = None;
        self.prev = None;
        self.ring = Ring::new(w, h);
        self.queue
            .set_capacity(self.ring.max.saturating_sub(2).max(1));
        let grid = TileGrid::new(w, h, TILE_SIZE);
        self.diff = Some(TileDiff::new(gpu, grid)?);
        self.dirty = DirtyAccumulator::new(grid);
        self.read_again.clear();
        self.size = (w, h);
        self.sigs = None;
        self.cursors.clear();
        self.in_analysis.clear();
        self.check_waits.clear();
        self.awaiting = None;
        self.moved_ms = None;
        Ok(())
    }

    fn cursor_at(&self, frame: FrameId) -> Option<Rect> {
        self.cursors
            .iter()
            .find(|(f, _)| *f == frame)
            .and_then(|(_, r)| *r)
    }

    fn mapping_at(&self, frame: FrameId) -> SourceMapping {
        self.mappings.at(frame).unwrap_or(SourceMapping::new(
            self.source_rect,
            self.size.0,
            self.size.1,
        ))
    }

    fn oldest_live(&self) -> Option<FrameId> {
        [
            self.queue.oldest_id(),
            self.unshown.as_ref().map(|f| f.id),
            self.shown.as_ref().map(|f| f.id),
            self.prev.map(|p| p.0),
            self.in_analysis.front().map(|a| a.0),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

/// What to put on the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Src {
    /// The last fully composed frame.
    Safe,
    /// The standby / pause card (rendered without captured pixels).
    Card,
    Black,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Nothing,
    Live,
    Freeze,
    Black,
    Pause,
    Standby,
}

/// What the label layer holds.
#[derive(Debug, Clone, PartialEq)]
struct LabelKey {
    covers: Vec<Cover>,
    size: (u32, u32),
    shows_type: bool,
    palette: Palette,
}

#[derive(Default)]
struct LabelCache {
    layer: Option<Target>,
    key: Option<LabelKey>,
    /// Pills drawn in `layer` (target pixels).
    pills: Vec<Rect>,
}

struct Compose {
    ctx: Ctx,
    gpu: Gpu,
    gfx: Gfx,
    text: TextRenderer,
    /// Stream labels, drawn when they change (see `draw_labels`).
    labels: LabelCache,
    out: Swap,
    preview: Swap,
    options: PipelineOptions,
    /// How each type is covered, and the label colours.
    styles: CoverStyles,
    covers: CoverPainter,
    /// The secret for pixelate's dither and texture: new for every capture
    /// started (`veil_core::compose::new_key`).
    key: u64,
    temporal: TemporalModel,
    snapshots_since_start: u64,
    cap: Option<Cap>,
    comp: Option<Target>,
    safe: Option<Target>,
    safe_valid: bool,
    card: Option<Target>,
    card_key: Option<(Shown, String, u32, u32)>,
    shown: Shown,
    shown_at: u64,
    stats: StatsTracker,
    stats_at: u64,
    readback: Readback,
    analysis_on: bool,
    /// Engine clock of the last analysis readback issued.
    analysis_at: u64,
    /// Draws the highlight overlay (created when first shown).
    overlay: Option<OverlayRenderer>,
    /// Creating or drawing it failed for these windows; don't retry until
    /// they change.
    overlay_failed: Option<Vec<(u64, Rect, f32)>>,
    /// The overlay's look and the `overlay_rev` it was resolved from.
    overlay_look: OverlayLook,
    overlay_rev: u64,
    overlay_at: u64,
    overlay_dirty: bool,
    overlay_visible: bool,
    /// Highlights were carried ahead of their frame (content is moving):
    /// redraw every display frame until a drawing without that.
    overlay_moving: bool,
    /// Where Veil's own windows are what the user sees: the overlay stays
    /// off them. `veil_rev` is the `Shared::veil_rev` it was taken from.
    veil_clip: VeilClip,
    veil_rev: u64,
    /// Veil's windows are moving under drawn highlights: follow them every
    /// display frame.
    clip_moving: bool,
    /// The display's refresh period (ms) and when it was looked up.
    refresh_ms: f32,
    refresh_at: Option<u64>,
    /// Usual gap between captured frames (ms, smoothed) while the source
    /// changes.
    capture_gap_ms: f32,
    /// The preview was visible at the last present.
    preview_on: bool,
    /// Covers of the last composed frame.
    last_covers: Vec<Cover>,
    /// What the user revealed, covered again here once new content shows
    /// up under it (see `reveal_watch`).
    reveals: RevealWatches,
    /// Protection is off until then (`set_uncovered_until`): past it, black.
    uncovered_until: Option<u64>,
    /// Regions, verification or style changed since the last compose.
    recheck_shown: bool,
    /// The analysis frame handed over last: the gate's count before it, and
    /// when. Nothing more is read back until sensing has it.
    sent: Option<(u64, u64)>,
    /// Since when the gate has refused changed content.
    gate_blocked_at: Option<u64>,
    /// Since when a readback has waited for the last check to land.
    check_wait_at: Option<u64>,
    /// While a page scrolls, reads held to be coalesced: since when, and
    /// until when at most (see `delay::coalesce_until`).
    coalesce: Option<(u64, u64)>,
    /// Analysis work is waiting (on the gate, on pacing): look again then.
    analysis_poll_at: Option<u64>,
    /// The tiles inside pending areas, as of this many snapshots received.
    pending_tiles: (u64, TileSet),
    /// Moving pictures read at a pace of their own (desktop), a counter
    /// bumped whenever they change, and the tiles they map to as of that
    /// counter and a mapping.
    paced: Vec<PacedArea>,
    paced_rev: u64,
    pace_map: Option<(u64, SourceMapping, PaceMap)>,
    /// The stream delay: fixed, or moved with how long checks take.
    delay: AdaptiveDelay,
    /// The delay in use now, ms.
    delay_ms: u32,
}

/// Thread entry. `ready` (first start only) reports device creation.
pub fn run(ctx: Ctx, ready: Option<Sender<Result<(), CaptureError>>>) -> Result<(), CaptureError> {
    set_thread_per_monitor_v2();
    let _ = windows::core::init_mta();
    let mut c = match Compose::new(ctx) {
        Ok(c) => {
            // Device setup and shader compilation take a while; don't let the
            // watchdog mistake that for a stall.
            c.ctx.shared.heartbeat_ms.store(now_ms(), Ordering::SeqCst);
            if let Some(r) = &ready {
                let _ = r.send(Ok(()));
            }
            c
        }
        Err(e) => {
            if let Some(r) = &ready {
                let _ = r.send(Err(CaptureError::Device(e.to_string())));
            }
            return Err(e);
        }
    };
    c.run()
}

/// The refresh period of the composition (ms), from DWM.
fn dwm_refresh_ms() -> Option<f32> {
    let mut info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.ok()?;
    let r = info.rateRefresh;
    (r.uiNumerator > 0 && r.uiDenominator > 0)
        .then(|| (1000.0 * r.uiDenominator as f32 / r.uiNumerator as f32).clamp(4.0, 34.0))
}

/// Does a composed frame show a "checking" cover?
fn has_checking(covers: &[Cover]) -> bool {
    covers.iter().any(|c| c.category == Category::Unverified)
}

fn elapsed_us(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

fn apply_diffs(
    temporal: &mut TemporalModel,
    cap: &mut Cap,
    shared: &Shared,
    work: &mut crate::WorkCounters,
    results: Vec<DiffResult>,
) -> bool {
    let mut any = false;
    let now = now_ms();
    for r in results {
        let mv = find_motion(temporal, cap, &r);
        // The pointer passing over content doesn't change the content (see
        // pointer.rs): those tiles keep their checks and covers.
        let mut pointer = if mv.is_none() {
            pointer_tiles(temporal, cap, &r)
        } else {
            Vec::new()
        };
        if !pointer.is_empty() {
            // Not where content stays covered until it is checked: there
            // the pointer's tiles are checked like any other change.
            let pending = temporal.pending_tiles(&cap.mapping_at(r.frame));
            pointer.retain(|&i| !pending.contains(i));
        }
        let real: Vec<usize> = r
            .changed
            .iter()
            .copied()
            .filter(|i| pointer.binary_search(i).is_err())
            .collect();
        temporal.record_changes(r.frame, real.iter().copied());
        temporal.record_motion(r.frame, r.prev, mv.clone());
        let mapping = cap.mapping_at(r.frame);
        let step = mv
            .as_ref()
            .map(|m| MotionStep::from_move(r.frame, m, mapping.source));
        shared.motion.lock().record(r.frame, r.prev, step);
        if let Some(m) = &mv {
            tracing::trace!(
                frame = r.frame,
                dx = m.dx,
                dy = m.dy,
                areas = m.dst.len(),
                moved_px = m.dst.iter().map(|r| r.area()).sum::<i64>(),
                changed_px = m.changed.iter().map(|r| r.area()).sum::<i64>(),
                bridged = m.bridged.len(),
                exact = m.exact.len(),
                changed = r.changed.len(),
                unverified = temporal.unverified_count(r.frame),
                "motion"
            );
        }
        // Exact copies of checked content carry their check (and covers)
        // with them; only the rest needs reading.
        let dirty: Vec<usize> = real
            .iter()
            .copied()
            .filter(|&i| temporal.is_unverified(i, r.frame))
            .collect();
        if !dirty.is_empty() {
            any = true;
            cap.recheck_only = false;
        }
        any |= mv.is_some();
        if mv.is_some() {
            cap.moved_ms = Some(now);
        }
        let shown = temporal.frame_time(r.frame).unwrap_or(now);
        cap.sweep.changed_since(dirty.iter().copied(), now, shown);
        if mv.is_none() {
            // Nothing scrolled: tiles that keep doing this are moving
            // pictures and get read at a steadier pace (see sweep.rs).
            cap.sweep.unexplained(dirty.iter().copied(), now);
            // How much of each tile changed tells a picture from text that
            // changes on a still background (see pace.rs).
            cap.sweep.densities(
                r.changed
                    .iter()
                    .zip(&r.counts)
                    .filter(|(i, _)| dirty.binary_search(i).is_ok())
                    .map(|(&i, &n)| (i, n)),
            );
        }
        // Something new that came to rest on a moving picture (a line of
        // chat, a subtitle, a window over a game) is read at once, not at
        // the picture's pace (see still.rs). Also in a frame where something
        // else scrolled: it comes to rest in one comparison only, and only
        // animated tiles are marked, which scrolling never makes.
        if !r.fresh.is_empty() {
            let marked = cap.sweep.fresh_detail(r.fresh.iter().copied(), now);
            work.tiles_fresh += marked as u64;
            tracing::trace!(
                frame = r.frame,
                tiles = r.fresh.len(),
                marked,
                "fresh still detail"
            );
        }
        work.diffs += 1;
        work.diffs_moved += mv.is_some() as u64;
        work.tiles_changed += r.changed.len() as u64;
        work.tiles_pointer += pointer.len() as u64;
        work.tiles_to_read += dirty.len() as u64;
        work.tiles_animated += dirty
            .iter()
            .filter(|&&i| cap.sweep.is_animated(i, now))
            .count() as u64;
        work.tiles_picture += dirty
            .iter()
            .filter(|&&i| cap.sweep.is_picture(i, now))
            .count() as u64;
        // Whatever changed (or was under the pointer) gets a second look
        // once it has been quiet.
        cap.refresh.touch(r.changed.iter().copied(), now);
        cap.dirty.add(dirty);
        cap.sigs = Some((r.frame, r.sigs));
        shared.latest_frame.store(r.frame, Ordering::SeqCst);
    }
    any
}

/// Look at what the user revealed for new content under it (see
/// `reveal_watch`), as of the newest frame whose changes are known: the
/// ones that changed are covered from now on and reported to the engine.
/// True when one did.
fn check_reveals(
    reveals: &mut RevealWatches,
    temporal: &TemporalModel,
    cap: &Cap,
    shared: &Shared,
    events: &Sender<PipelineEvent>,
) -> bool {
    if reveals.untripped() == 0 {
        return false;
    }
    let at = shared.latest_frame.load(Ordering::SeqCst);
    let map = cap.mapping_at(at);
    let fresh = reveals.check(|w| match map.cover_to_local(&w.rect) {
        Some(local) => reveal_watch::tripped(temporal, w, &local, at),
        None => false,
    });
    if fresh.is_empty() {
        return false;
    }
    *shared.reveals_tripped.lock() = reveals.tripped();
    tracing::info!(
        count = fresh.len(),
        "revealed things changed; covered again"
    );
    let _ = events.send(PipelineEvent::RevealsChanged(fresh));
    true
}

/// What frame `frame` is composed with: the temporal model's covers and the
/// reveals that changed.
fn covers_at(
    temporal: &TemporalModel,
    reveals: &RevealWatches,
    frame: FrameId,
    map: &SourceMapping,
) -> Vec<Cover> {
    let mut covers = temporal.covers(frame, map);
    covers.extend(reveals.covers(|r| map.cover_to_local(r)));
    covers
}

/// The changed tiles of `r` whose change is only the mouse pointer.
fn pointer_tiles(temporal: &TemporalModel, cap: &Cap, r: &DiffResult) -> Vec<usize> {
    let Some((pf, prev)) = cap.sigs.as_ref() else {
        return Vec::new();
    };
    if *pf != r.prev || r.changed.is_empty() {
        return Vec::new();
    }
    // Only 1:1 captures whose place didn't change in between (the pointer's
    // rects are exact only then).
    let (a, b) = (cap.mapping_at(r.prev), cap.mapping_at(r.frame));
    if a != b || a.source.w != a.content_w as i32 || a.source.h != a.content_h as i32 {
        return Vec::new();
    }
    // Where the pointer was when the last few frames arrived, oldest first.
    let mut samples: Vec<Option<Rect>> = cap
        .cursors
        .iter()
        .rev()
        .filter(|(f, _)| *f <= r.frame)
        .take(3)
        .map(|(_, c)| *c)
        .collect();
    samples.reverse();
    pointer::pointer_only(
        temporal.grid(),
        prev,
        &r.sigs,
        &r.changed,
        &r.counts,
        &samples,
    )
}

/// The rigid move between `r.prev` and `r.frame`, if the pixels prove one.
fn find_motion(temporal: &TemporalModel, cap: &Cap, r: &DiffResult) -> Option<crate::motion::Move> {
    let (pf, prev) = cap.sigs.as_ref()?;
    if *pf != r.prev || r.changed.is_empty() {
        return None;
    }
    // Only 1:1 captures whose place didn't change in between.
    let (a, b) = (cap.mapping_at(r.prev), cap.mapping_at(r.frame));
    if a != b || a.source.w != a.content_w as i32 || a.source.h != a.content_h as i32 {
        return None;
    }
    let grid = temporal.grid();
    let mut changed = TileSet::new(grid.len());
    r.changed.iter().for_each(|&i| changed.insert(i));
    let cursors = Cursors {
        prev: cap.cursor_at(r.prev),
        cur: cap.cursor_at(r.frame),
    };
    estimate(grid, prev, &r.sigs, &changed, cursors)
}

impl Compose {
    fn new(ctx: Ctx) -> Result<Self, CaptureError> {
        let gpu = Gpu::new()?;
        tracing::info!(software = gpu.software, "capture graphics device ready");
        let gfx = Gfx::new(&gpu)?;
        let text = TextRenderer::new(&gpu);
        let wins = *ctx.shared.windows.lock();
        let (ow, oh) = client_size(hwnd(wins.output_surface));
        let out = Swap::new(&gpu, hwnd(wins.output_surface), ow, oh)?;
        let (pw, ph) = client_size(hwnd(wins.preview_surface));
        let preview = Swap::new(&gpu, hwnd(wins.preview_surface), pw, ph)?;
        let options = ctx.shared.options.lock().clone();
        let styles = CoverStyles::new(&options.style, options.scheme);
        let delay_ms = options.holdback_ms;
        let mut reveals = RevealWatches::default();
        reveals.set(ctx.shared.reveals.lock().clone());
        let mut c = Self {
            ctx,
            gpu,
            gfx,
            text,
            labels: LabelCache::default(),
            out,
            preview,
            options,
            styles,
            covers: CoverPainter::default(),
            key: veil_core::compose::new_key(),
            temporal: TemporalModel::new(),
            snapshots_since_start: 0,
            cap: None,
            comp: None,
            safe: None,
            safe_valid: false,
            card: None,
            card_key: None,
            shown: Shown::Nothing,
            shown_at: 0,
            stats: StatsTracker::new(),
            stats_at: 0,
            readback: Readback::new(),
            analysis_on: true,
            analysis_at: 0,
            overlay: None,
            overlay_failed: None,
            overlay_look: OverlayLook::default(),
            overlay_rev: 0,
            overlay_at: 0,
            overlay_dirty: false,
            overlay_visible: false,
            overlay_moving: false,
            veil_clip: VeilClip::default(),
            veil_rev: 0,
            clip_moving: false,
            refresh_ms: 1000.0 / 60.0,
            refresh_at: None,
            capture_gap_ms: 1000.0 / 60.0,
            preview_on: false,
            last_covers: Vec::new(),
            reveals,
            uncovered_until: None,
            recheck_shown: false,
            sent: None,
            gate_blocked_at: None,
            check_wait_at: None,
            coalesce: None,
            analysis_poll_at: None,
            pending_tiles: (u64::MAX, TileSet::new(0)),
            paced: Vec::new(),
            paced_rev: 0,
            pace_map: None,
            delay: AdaptiveDelay::new(delay_ms),
            delay_ms,
        };
        // After a restart, resume the capture the user asked for.
        let target = *c.ctx.shared.target.lock();
        if let Some(t) = target
            && let Err(e) = c.start_capture(t)
        {
            *c.ctx.shared.target.lock() = None;
            let _ = c.ctx.events.send(PipelineEvent::Error(format!(
                "capture could not resume: {e}"
            )));
        }
        Ok(c)
    }

    fn run(&mut self) -> Result<(), CaptureError> {
        let timer = Timer::new()?;
        let shared = self.ctx.shared.clone();
        let handles = [
            shared.frame_event.handle(),
            shared.wake.handle(),
            timer.handle(),
        ];
        loop {
            let now = now_ms();
            shared.heartbeat_ms.store(now, Ordering::SeqCst);
            if shared.is_shutdown() {
                return Ok(());
            }
            self.stats.work.loops += 1;
            self.handle_commands()?;
            self.pump_frames()?;
            self.poll_gpu()?;
            self.service_analysis()?;
            self.check_source(now_ms());
            self.present(now_ms())?;
            self.update_overlay(now_ms());
            self.publish_stats(now_ms());
            let wait_us = self.next_wait_us(now_ms());
            timer.arm_in_us(wait_us);
            wait_any(&handles, Some(IDLE_TICK_MS as u32 + 10));
        }
    }

    // ---- commands -------------------------------------------------------

    fn handle_commands(&mut self) -> Result<(), CaptureError> {
        while let Ok(cmd) = self.ctx.commands.try_recv() {
            match cmd {
                Command::Start(target, reply) => {
                    let r = self.start_capture(target);
                    if r.is_ok() {
                        *self.ctx.shared.target.lock() = Some(target);
                    }
                    match reply {
                        Some(tx) => {
                            let _ = tx.send(r);
                        }
                        None => {
                            if let Err(e) = r {
                                let _ = self.ctx.events.send(PipelineEvent::Error(e.to_string()));
                            }
                        }
                    }
                }
                Command::Stop => {
                    self.stop_capture();
                    *self.ctx.shared.target.lock() = None;
                }
                Command::UncoveredUntil(until) => {
                    self.uncovered_until = until;
                }
                Command::Reveals(list) => {
                    self.reveals.set(list);
                    *self.ctx.shared.reveals_tripped.lock() = self.reveals.tripped();
                    if let Some(cap) = &self.cap {
                        check_reveals(
                            &mut self.reveals,
                            &self.temporal,
                            cap,
                            &self.ctx.shared,
                            &self.ctx.events,
                        );
                    }
                    self.recheck_shown = true;
                }
                Command::Regions(s) => {
                    self.temporal.submit(s);
                    self.snapshots_since_start += 1;
                    self.overlay_dirty = true;
                    self.recheck_shown = true;
                }
                Command::Verified(frame, rects) => {
                    if let Some(cap) = &self.cap {
                        let m = cap.mapping_at(frame);
                        let local: Vec<Rect> = rects
                            .iter()
                            .filter_map(|r| m.verified_to_local(r))
                            .collect();
                        self.temporal.mark_verified(frame, &local);
                        tracing::trace!(
                            frame,
                            rects = local.len(),
                            newest = cap.prev.map(|p| p.0),
                            unverified_then = self.temporal.unverified_count(frame),
                            unverified_now = cap.prev.map(|p| self.temporal.unverified_count(p.0)),
                            steps = self.temporal.motion_steps(),
                            "check landed"
                        );
                        self.overlay_dirty = true;
                        self.recheck_shown = true;
                        let now = now_ms();
                        if let Some(cap) = self.cap.as_mut() {
                            if let Some(pos) = cap.check_waits.iter().position(|w| w.0 == frame) {
                                let (_, since) = cap.check_waits[pos];
                                cap.check_waits.drain(..=pos);
                                self.delay.waited(now, since);
                            }
                            cap.sweep.verified(frame, now);
                            cap.refresh.verified(frame, &local, now);
                            cap.in_analysis.retain(|a| a.0 != frame);
                            if cap.awaiting.is_some_and(|a| a.0 <= frame) {
                                cap.awaiting = None;
                            }
                        }
                    }
                }
                Command::Vouched(at_ms, rects) => self.vouched(at_ms, &rects),
                Command::Options(o) => {
                    if o.frame_interval_us != self.options.frame_interval_us
                        && let Some(cap) = &self.cap
                    {
                        cap.wgc
                            .set_min_update_interval(frame_gap_us(o.frame_interval_us));
                    }
                    self.styles = CoverStyles::new(&o.style, o.scheme);
                    self.options = o;
                    self.card_key = None;
                    // Style changes show at once, even on a static screen.
                    self.last_covers.clear();
                    self.recheck_shown = true;
                }
                Command::RecheckAll => {
                    if let Some(cap) = self.cap.as_mut() {
                        cap.refresh.touch_all(now_ms());
                    }
                }
                Command::ReadAgain(areas) => {
                    if let Some(cap) = self.cap.as_mut()
                        && let Some(mapping) = cap.mappings.latest()
                    {
                        let bounds = cap.dirty.grid().bounds();
                        for a in &areas {
                            if let Some(local) = mapping.cover_to_local(a) {
                                cap.read_again.push(local, bounds);
                            }
                        }
                        tracing::trace!(areas = areas.len(), "read again");
                        self.analysis_poll_at = Some(now_ms());
                    }
                }
                Command::Paced(areas) => {
                    if areas != self.paced {
                        tracing::debug!(areas = areas.len(), "paced areas changed");
                        self.paced = areas;
                        self.paced_rev += 1;
                        // Tiles held under the old areas go by the new ones.
                        self.analysis_poll_at = Some(now_ms());
                    }
                }
                #[cfg(test)]
                Command::Stall(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                #[cfg(test)]
                Command::Crash => panic!("simulated compose crash"),
            }
        }
        Ok(())
    }

    fn own_window(&self, h: u64) -> bool {
        let w = *self.ctx.shared.windows.lock();
        [
            w.output,
            w.output_surface,
            w.output_blackout,
            w.preview,
            w.preview_surface,
            w.preview_blackout,
            w.controller,
        ]
        .contains(&h)
            || self.ctx.shared.overlays.lock().contains(&h)
    }

    fn start_capture(&mut self, target: CaptureTarget) -> Result<(), CaptureError> {
        if let CaptureTarget::Window { hwnd } = target
            && self.own_window(hwnd)
        {
            return Err(CaptureError::Other(
                "can't capture Veil's own window".into(),
            ));
        }
        let source = Source::resolve(&target)?;
        self.stop_capture();
        // A new secret for every capture, so one stream says nothing about
        // pixelate's dither in another.
        self.key = veil_core::compose::new_key();
        let rect = match source.state() {
            SourceState::Present(r) => r,
            SourceState::Minimized => match (source, target) {
                (Source::Window { hwnd }, _) => window_bounds(hwnd).unwrap_or_default(),
                (_, CaptureTarget::Monitor { rect }) => rect,
                _ => Rect::default(),
            },
            SourceState::Gone => return Err(CaptureError::SourceNotFound("source".into())),
        };
        let wgc = WgcCapture::start(&self.gpu, source, self.ctx.shared.frame_event.clone())?;
        // Let Windows hold frames back itself where it can: it then skips
        // the capture work for them too. The loop limits itself either way.
        let interval = self.options.frame_interval_us;
        let os_paced = interval > 0 && wgc.set_min_update_interval(frame_gap_us(interval));
        tracing::debug!(interval_us = interval, os_paced, "capture frame rate limit");
        self.cap = Some(Cap {
            wgc,
            source_rect: rect,
            minimized: false,
            size: (0, 0),
            ring: Ring::new(1, 1),
            queue: Holdback::new(1),
            prev: None,
            unshown: None,
            shown: None,
            diff: None,
            mappings: MappingHistory::new(),
            dirty: DirtyAccumulator::default(),
            recheck_only: false,
            read_again: ReadAgain::default(),
            sweep: Sweep::new(),
            refresh: Refresh::new(),
            last_check_ms: now_ms(),
            sigs: None,
            cursors: VecDeque::new(),
            in_analysis: VecDeque::new(),
            check_waits: VecDeque::new(),
            deferred: None,
            last_frame_at: None,
            moved_ms: None,
            awaiting: None,
        });
        // Regions computed for anything captured before belong to another
        // source: wait for fresh ones before showing anything.
        self.temporal.clear_snapshots();
        self.snapshots_since_start = 0;
        self.safe_valid = false;
        *self.ctx.shared.scope.lock() = Some(rect);
        tracing::info!(
            kind = match target {
                CaptureTarget::Monitor { .. } => "monitor",
                CaptureTarget::Window { .. } => "window",
            },
            "capture started"
        );
        Ok(())
    }

    fn stop_capture(&mut self) {
        if self.cap.take().is_some() {
            tracing::info!("capture stopped");
        }
        self.readback.cancel();
        self.sent = None;
        self.gate_blocked_at = None;
        self.check_wait_at = None;
        self.coalesce = None;
        self.safe_valid = false;
        *self.ctx.shared.scope.lock() = None;
        self.overlay_dirty = true;
    }

    // ---- frames ---------------------------------------------------------

    fn pump_frames(&mut self) -> Result<(), CaptureError> {
        let interval = self.options.frame_interval_us;
        if interval == 0 {
            for _ in 0..MAX_FRAMES_PER_WAKE {
                let Some(frame) = self.cap.as_ref().and_then(|c| c.wgc.next_frame()) else {
                    break;
                };
                self.take_frame(frame, cursor_rect())?;
            }
            return Ok(());
        }
        // A frame-rate limit: only the newest frame matters. Older ones
        // still waiting are let go unprocessed; the newest is kept until its
        // time comes, so the last frame before the screen goes still is
        // never lost.
        let Some(cap) = self.cap.as_mut() else {
            return Ok(());
        };
        let mut arrived = false;
        while let Some(frame) = cap.wgc.next_frame() {
            arrived = true;
            if let Some((old, _)) = cap.deferred.replace((frame, None)) {
                let _ = old.Close();
                self.stats.work.frames_skipped += 1;
            }
        }
        if arrived && let Some((_, cursor)) = cap.deferred.as_mut() {
            *cursor = cursor_rect();
        }
        let gap = Duration::from_micros(frame_gap_us(interval));
        let due = cap.last_frame_at.is_none_or(|t| t.elapsed() >= gap);
        if due && let Some((frame, cursor)) = cap.deferred.take() {
            self.take_frame(frame, cursor)?;
        }
        Ok(())
    }

    /// [`Self::on_frame`], timed for the performance meter.
    fn take_frame(
        &mut self,
        frame: Direct3D11CaptureFrame,
        cursor: Option<Rect>,
    ) -> Result<(), CaptureError> {
        let started = Instant::now();
        self.on_frame(frame, cursor)?;
        self.stats.capture_time(elapsed_us(started));
        Ok(())
    }

    /// Take a captured frame in. `cursor`: the pointer's desktop rect when
    /// the frame arrived.
    fn on_frame(
        &mut self,
        frame: Direct3D11CaptureFrame,
        cursor: Option<Rect>,
    ) -> Result<(), CaptureError> {
        let content = frame.ContentSize().map_err(|e| dev_err("frame size", e))?;
        let tex = frame_texture(&frame).map_err(|e| dev_err("frame texture", e))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let w = (content.Width.max(1) as u32).min(desc.Width);
        let h = (content.Height.max(1) as u32).min(desc.Height);
        let captured_ms = frame
            .SystemRelativeTime()
            .map(|t| capture_time_to_engine_ms(t.duration))
            .unwrap_or_else(|_| now_ms());
        let Some(cap) = self.cap.as_mut() else {
            return Ok(());
        };
        cap.last_frame_at = Some(Instant::now());
        if (w, h) != cap.size {
            cap.wgc.ensure_pool_size(
                &self.gpu,
                content.Width.max(1) as u32,
                content.Height.max(1) as u32,
            )?;
            cap.reset_size(&self.gpu, w, h)?;
            self.readback.cancel();
            self.ctx.shared.update_ui(|u| u.output_size = (w, h));
            tracing::debug!(w, h, "source size changed");
        }
        let Some(slot) = cap.ring.acquire(&self.gpu)? else {
            // Ring full (VRAM budget): drop this frame. Its changes are still
            // detected against the next kept frame.
            self.stats.dropped(1);
            let _ = frame.Close();
            return Ok(());
        };
        let b = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: w,
            bottom: h,
            back: 1,
        };
        unsafe {
            self.gpu.context.CopySubresourceRegion(
                &cap.ring.slots[slot].tex,
                0,
                0,
                0,
                0,
                &tex,
                0,
                Some(&b),
            );
        }
        drop(tex);
        let _ = frame.Close();
        self.stats.work.frames += 1;

        let id = self.ctx.shared.next_frame_id();
        self.temporal.note_frame_time(id, captured_ms);
        if let Some((_, _, prev_ms)) = cap.prev {
            let gap = captured_ms.saturating_sub(prev_ms);
            if (1..100).contains(&gap) {
                self.capture_gap_ms = self.capture_gap_ms * 0.8 + gap as f32 * 0.2;
            }
        }
        if let Source::Window { hwnd } = cap.wgc.source
            && let Some(r) = window_bounds(hwnd)
        {
            cap.source_rect = r;
        }
        cap.mappings
            .record(id, SourceMapping::new(cap.source_rect, w, h));
        let cursor =
            cursor.and_then(|r| SourceMapping::new(cap.source_rect, w, h).cover_to_local(&r));
        cap.cursors.push_back((id, cursor));
        while cap.cursors.len() > 64 {
            cap.cursors.pop_front();
        }
        match cap.prev {
            Some((pid, pslot, _)) => {
                let cur = cap.ring.slots[slot].srv.clone();
                let prev = cap.ring.slots[pslot].srv.clone();
                if let Some(diff) = cap.diff.as_mut() {
                    let done = diff.dispatch(&self.gpu, &self.gfx, &cur, &prev, id, pid)?;
                    if apply_diffs(
                        &mut self.temporal,
                        cap,
                        &self.ctx.shared,
                        &mut self.stats.work,
                        done,
                    ) {
                        self.overlay_dirty = true;
                    }
                }
                cap.ring.unmark(pslot, PREV);
            }
            None => {
                // First frame of this source/size: everything is new.
                let grid = TileGrid::new(w, h, TILE_SIZE);
                self.temporal.reset_grid(grid, id);
                cap.dirty.reset(grid);
                cap.recheck_only = false;
                cap.sweep.reset(grid, now_ms());
                cap.refresh.reset(grid, now_ms());
                cap.sigs = None;
                self.ctx.shared.motion.lock().reset(id);
                // Nothing to wait for: there is no diff for the first frame.
                self.ctx.shared.latest_frame.store(id, Ordering::SeqCst);
                self.overlay_dirty = true;
            }
        }
        cap.ring.mark(slot, PREV);
        cap.prev = Some((id, slot, captured_ms));
        match cap.queue.push(HeldFrame {
            id,
            captured_ms,
            payload: slot,
        }) {
            Ok(()) => cap.ring.mark(slot, HELD),
            Err(_) => self.stats.dropped(1),
        }
        if check_reveals(
            &mut self.reveals,
            &self.temporal,
            cap,
            &self.ctx.shared,
            &self.ctx.events,
        ) {
            self.recheck_shown = true;
        }
        Ok(())
    }

    fn poll_gpu(&mut self) -> Result<(), CaptureError> {
        if let Some(cap) = self.cap.as_mut()
            && let Some(diff) = cap.diff.as_mut()
        {
            let done = diff.poll(&self.gpu, None)?;
            if apply_diffs(
                &mut self.temporal,
                cap,
                &self.ctx.shared,
                &mut self.stats.work,
                done,
            ) {
                self.overlay_dirty = true;
            }
        }
        Ok(())
    }

    /// The browser extension vouched for `rects` (desktop) as of `at_ms`.
    fn vouched(&mut self, at_ms: u64, rects: &[Rect]) {
        let Some(cap) = self.cap.as_mut() else {
            return;
        };
        let Some(frame) = self.temporal.frame_at_or_before(at_ms) else {
            return;
        };
        let m = cap.mapping_at(frame);
        let local: Vec<Rect> = rects
            .iter()
            .filter_map(|r| m.verified_to_local(r))
            .collect();
        if local.is_empty() {
            return;
        }
        self.temporal.mark_verified(frame, &local);
        // What is checked at the newest frame no longer waits to be read.
        let newest = cap.prev.map_or(frame, |p| p.0);
        let grid = *self.temporal.grid();
        let mut done = Vec::new();
        for r in &local {
            let range = grid.touching(r);
            for row in range.r0..range.r1 {
                for col in range.c0..range.c1 {
                    let i = grid.index(col, row);
                    if !self.temporal.is_unverified(i, newest) {
                        done.push(i);
                    }
                }
            }
        }
        cap.sweep.vouched(done);
        tracing::trace!(frame, rects = local.len(), "vouched");
        self.overlay_dirty = true;
        self.recheck_shown = true;
    }

    // ---- analysis -------------------------------------------------------

    fn service_analysis(&mut self) -> Result<(), CaptureError> {
        self.analysis_poll_at = None;
        if !self.analysis_on {
            return Ok(());
        }
        let gate = self.ctx.shared.gate.lock().clone();
        if self.readback.busy() {
            if let Some(ready) = self.readback.poll(&self.gpu, false)? {
                let before = gate.as_ref().map(|g| g.received());
                match self.ctx.analysis.try_send(ready.frame) {
                    Ok(()) => self.sent = before.map(|n| (n, now_ms())),
                    Err(TrySendError::Full(_)) => {
                        if let Some(cap) = self.cap.as_mut() {
                            cap.dirty.restore(&ready.batch);
                            cap.read_again.restore(&ready.batch);
                        }
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        tracing::info!("analysis receiver gone; analysis readback stopped");
                        self.analysis_on = false;
                    }
                }
            }
            return Ok(());
        }
        let Some(cap) = self.cap.as_mut() else {
            return Ok(());
        };
        let now = now_ms();
        // Checks that never come back (merged into newer frames, failed).
        while cap.in_analysis.len() > 32
            || cap
                .in_analysis
                .front()
                .is_some_and(|a| now.saturating_sub(a.1) > 3000)
        {
            cap.in_analysis.pop_front();
        }
        // Changed content is waiting here or still on the GPU.
        let waiting = !cap.dirty.is_empty()
            || !cap.read_again.is_empty()
            || cap
                .diff
                .as_ref()
                .is_some_and(|d| d.newest_pending().is_some());
        // A zero-capacity channel always reports full: let try_send decide,
        // but don't read back more than ~10 times a second for it.
        let full = match self.ctx.analysis.capacity() {
            Some(0) => now.saturating_sub(self.analysis_at) < 100,
            _ => self.ctx.analysis.is_full(),
        };
        if full {
            if waiting {
                self.analysis_poll_at = Some(now + ANALYSIS_POLL_MS);
            }
            return Ok(());
        }
        // With a gate, pixels are read back only when sensing would start on
        // them now. Until then changed tiles keep accumulating here, and one
        // readback of the newest pixels replaces the many that would only
        // have queued up behind a busy OCR.
        if let (Some(g), Some((seen, at))) = (&gate, self.sent) {
            // The frame sent last is still on its way to sensing.
            if g.received() > seen || now.saturating_sub(at) > GATE_ARRIVAL_MS {
                self.sent = None;
            } else {
                if waiting {
                    self.analysis_poll_at = Some(now + 4);
                }
                return Ok(());
            }
        }
        let urgent_ok = match &gate {
            None => true,
            Some(g) if g.accepts(AnalysisKind::Changed) => {
                self.gate_blocked_at = None;
                true
            }
            Some(_) => {
                let since = *self.gate_blocked_at.get_or_insert(now);
                now.saturating_sub(since) > GATE_PATIENCE_MS
            }
        };
        if !urgent_ok {
            // Sensing wakes this loop when it is free; the poll is a net.
            if waiting {
                self.analysis_poll_at = Some(now + 50);
            }
            return Ok(());
        }
        let refresh_ok = gate
            .as_ref()
            .is_none_or(|g| g.accepts(AnalysisKind::Refresh));
        let Some((pid, pslot, pcap)) = cap.prev else {
            return Ok(());
        };
        // While content scrolls, the check that is on its way back decides
        // how much there is to read: once it lands, whatever it covered that
        // has only moved since is checked too (temporal.rs), and only the
        // newly revealed strip is left. Reading before it lands would read
        // the whole moving page again, every time.
        let scrolling = cap
            .moved_ms
            .is_some_and(|t| now.saturating_sub(t) < SCROLL_RECENT_MS);
        let expected = cap
            .awaiting
            .is_some_and(|a| now.saturating_sub(a.1) < GATE_PATIENCE_MS);
        if scrolling && expected && waiting {
            let since = *self.check_wait_at.get_or_insert(now);
            if now.saturating_sub(since) < CHECK_LANDING_MS {
                self.analysis_poll_at = Some(since + CHECK_LANDING_MS);
                return Ok(());
            }
        }
        self.check_wait_at = None;
        // Bring the dirty set up to the frame we're about to read. Waiting
        // for the GPU is only worth it when something will be sent anyway.
        if !cap.dirty.is_empty()
            && let Some(diff) = cap.diff.as_mut()
        {
            let done = diff.poll(&self.gpu, Some(FrameId::MAX))?;
            apply_diffs(
                &mut self.temporal,
                cap,
                &self.ctx.shared,
                &mut self.stats.work,
                done,
            );
            // Before these pixels go to sensing: the engine asks about
            // reveals when their reading comes back (`changed_reveals`).
            if check_reveals(
                &mut self.reveals,
                &self.temporal,
                cap,
                &self.ctx.shared,
                &self.ctx.events,
            ) {
                self.recheck_shown = true;
            }
        }
        // Content that went quiet while still unchecked: ask again.
        let temporal = &self.temporal;
        let dirty = &cap.dirty;
        let due = cap.sweep.due(
            now,
            |i| temporal.is_unverified(i, pid),
            |i| dirty.contains(i),
        );
        if !due.is_empty() {
            if cap.dirty.is_empty() {
                cap.recheck_only = true;
            }
            cap.dirty.add(due);
        }
        // Tiles checked since they were queued need no reading: a check
        // that came back for an earlier frame vouches for its content
        // wherever a scroll has carried it since.
        let temporal = &self.temporal;
        let queued = cap.dirty.pending_tiles();
        cap.dirty.retain(|i| temporal.is_unverified(i, pid));
        tracing::trace!(
            frame = pid,
            queued,
            left = cap.dirty.pending_tiles(),
            awaiting = cap.awaiting.map(|a| a.0),
            "read queue"
        );
        // Moving pictures wait for their turn (see sweep.rs), except where
        // content stays covered until it is checked: there every check
        // uncovers something, so nothing waits.
        let interval = self.options.motion_check_ms as u64;
        let seq = self.temporal.snapshots_received();
        if self.pending_tiles.0 != seq || self.pending_tiles.1.len() != self.temporal.grid().len() {
            self.pending_tiles = (seq, self.temporal.pending_tiles(&cap.mapping_at(pid)));
        }
        let covered_until_checked = &self.pending_tiles.1;
        // Game mode and skipped videos and gameplay (see pace.rs): only for
        // moving-picture tiles wholly inside their areas, never where
        // content stays covered until it is checked (that comes first).
        let mapping = cap.mapping_at(pid);
        let grid = *self.temporal.grid();
        if !self.pace_map.as_ref().is_some_and(|(rev, m, map)| {
            *rev == self.paced_rev && *m == mapping && map.len() == grid.len()
        }) {
            self.pace_map = Some((
                self.paced_rev,
                mapping,
                PaceMap::new(&grid, &mapping, &self.paced),
            ));
        }
        let paced = self
            .pace_map
            .as_ref()
            .map(|(_, _, map)| map)
            .filter(|m| !m.is_empty());
        // Pictures with something hidden on them are read as usual, so the
        // cover stays right (and goes once the thing has gone).
        let mut under_cover = TileSet::new(if paced.is_some() { grid.len() } else { 0 });
        if paced.is_some() {
            for c in &self.last_covers {
                let range = grid.touching(&c.rect);
                for row in range.r0..range.r1 {
                    for col in range.c0..range.c1 {
                        under_cover.insert(grid.index(col, row));
                    }
                }
            }
        }
        let videos = match paced {
            Some(map) if map.has_video() => pace::video_blocks(&grid, |i| {
                map.get(i) == Some(veil_core::games::Pace::VideoAtRest)
                    && !under_cover.contains(i)
                    && cap.sweep.is_picture(i, now)
            }),
            _ => TileSet::new(0),
        };
        let pace_of = |i: usize| {
            paced
                .filter(|_| !under_cover.contains(i))
                .and_then(|m| m.get(i))
        };
        let mut held = TileSet::new(0);
        if let Some(map) = paced {
            // Held back on purpose: when they stop qualifying they go out
            // with the other moving pictures, at the next interval.
            let sweep = &cap.sweep;
            let dirty = &cap.dirty;
            held = TileSet::new(map.len());
            for i in 0..map.len() {
                if !covered_until_checked.contains(i)
                    && dirty.contains(i)
                    && pace::paced_hold(sweep, i, now, pace_of(i), videos.contains(i)) == Some(true)
                {
                    held.insert(i);
                }
            }
            cap.sweep.defer(held.iter(), now);
        }
        let sweep = &cap.sweep;
        let ready = |i: usize| {
            covered_until_checked.contains(i)
                || !pace::holds(sweep, i, now, interval, pace_of(i), videos.contains(i))
        };
        // While a page scrolls, one read every few frames does the work of
        // one read per frame: what a scroll reveals stays on screen, and
        // covers found in a later frame follow the content back to earlier
        // ones (temporal.rs). So the read waits as long as its check still
        // lands before the oldest change in it is shown, never for content
        // that stays covered until it's checked (the cover would show
        // longer), rechecks or areas asked for again.
        if scrolling && !cap.recheck_only && cap.read_again.is_empty() {
            let mut oldest: Option<u64> = None;
            let mut eligible = true;
            for i in cap.dirty.iter().filter(|&i| ready(i)) {
                match sweep.pending_since(i) {
                    Some(t) if !covered_until_checked.contains(i) => {
                        oldest = Some(oldest.map_or(t, |o| o.min(t)));
                    }
                    _ => {
                        eligible = false;
                        break;
                    }
                }
            }
            let until = oldest.filter(|_| eligible).and_then(|t| {
                let round_trip = sweep.round_trip.ms()?;
                crate::delay::coalesce_until(t, now, self.delay_ms, round_trip, self.capture_gap_ms)
            });
            if let Some(until) = until {
                let start = self.coalesce.map_or(now, |c| c.0);
                self.coalesce = Some((start, until));
                self.analysis_poll_at = Some(until);
                return Ok(());
            }
        }
        // How long this read was held on purpose (not counted as waiting
        // for the adaptive delay: it only ever waits as long as the delay
        // allows).
        let coalesced = self
            .coalesce
            .take()
            .map_or(0, |(start, until)| now.min(until).saturating_sub(start));
        // A refresh band when nothing else is ready (or when it's long
        // overdue).
        let busy = !refresh_ok || cap.dirty.any(ready) || !cap.read_again.is_empty();
        let band = cap
            .refresh
            .next_band(now, busy, |i| sweep.is_animated(i, now));
        let batch = match band {
            Some(b) => Some(Batch {
                area: b.area,
                dirty: vec![b.core],
                tiles: Vec::new(),
                paced: Vec::new(),
                kind: AnalysisKind::Refresh,
            }),
            None => cap
                .dirty
                .take_batch_where(MAX_ANALYSIS_PIXELS, ready)
                .map(|mut b| {
                    if cap.recheck_only {
                        b.kind = AnalysisKind::Recheck;
                    }
                    // Reading around what goes out stops at the held
                    // pictures (none when nothing is held).
                    b.paced = pace::held_rects(&grid, &held);
                    if cap.dirty.is_empty() {
                        cap.recheck_only = false;
                    }
                    b
                })
                // Then areas asked to be read again whole.
                .or_else(|| cap.read_again.take(grid.bounds(), MAX_ANALYSIS_PIXELS)),
        };
        let Some(batch) = batch else {
            if !cap.dirty.is_empty() {
                // Only held tiles are left: their turn comes by the clock
                // (or sooner, once they hold still).
                let release = crate::sweep::Sweep::next_release(now, interval);
                self.analysis_poll_at = Some(release.min(now + HELD_POLL_MS));
            }
            return Ok(());
        };
        tracing::trace!(
            frame = pid,
            kind = ?batch.kind,
            px = batch.area.area(),
            tiles = batch.tiles.len(),
            dirty = batch.dirty.len(),
            "analysis batch"
        );
        let k = match batch.kind {
            AnalysisKind::Changed => 0,
            AnalysisKind::Recheck => 1,
            AnalysisKind::Refresh => 2,
        };
        self.stats.work.analysis_frames[k] += 1;
        self.stats.work.analysis_pixels[k] += batch.area.area().max(0) as u64;
        for &i in &batch.tiles {
            let why = match (cap.sweep.is_animated(i, now), cap.sweep.settled(i, now)) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            };
            self.stats.work.tiles_sent[why] += 1;
        }
        match batch.kind {
            AnalysisKind::Refresh => cap.refresh.issued(pid, batch.dirty[0], now),
            _ => {
                // How long the changes in it have waited so far: moving
                // pictures are read at their own pace on purpose and don't
                // count.
                let oldest = batch
                    .tiles
                    .iter()
                    .filter(|&&i| !cap.sweep.is_animated(i, now) && !cap.sweep.was_deferred(i))
                    .filter_map(|&i| cap.sweep.pending_since(i))
                    .min();
                if let Some(since) = oldest {
                    cap.check_waits
                        .push_back((pid, since.saturating_add(coalesced)));
                    while cap.check_waits.len() > 32 {
                        cap.check_waits.pop_front();
                    }
                }
                cap.sweep.requested(batch.tiles.iter().copied(), pid, now)
            }
        }
        let mapping = cap.mapping_at(pid);
        let tex = cap.ring.slots[pslot].tex.clone();
        self.readback
            .issue(&self.gpu, &tex, pid, pcap, batch, mapping)?;
        cap.in_analysis.push_back((pid, now));
        cap.awaiting = Some((pid, now));
        self.analysis_at = now;
        Ok(())
    }

    // ---- source tracking ------------------------------------------------

    fn check_source(&mut self, now: u64) {
        let Some(cap) = self.cap.as_mut() else { return };
        let closed = cap.wgc.is_closed();
        if !closed && now.saturating_sub(cap.last_check_ms) < SOURCE_CHECK_MS {
            return;
        }
        cap.last_check_ms = now;
        let state = if closed {
            SourceState::Gone
        } else {
            cap.wgc.source.state()
        };
        match state {
            SourceState::Gone => {
                let _ = self.ctx.events.send(PipelineEvent::SourceLost);
                self.stop_capture();
                *self.ctx.shared.target.lock() = None;
            }
            SourceState::Minimized => {
                if !cap.minimized {
                    cap.minimized = true;
                    let _ = self.ctx.events.send(PipelineEvent::SourceLost);
                }
            }
            SourceState::Present(r) => {
                if cap.minimized || r != cap.source_rect {
                    let _ = self.ctx.events.send(PipelineEvent::SourceMoved(r));
                }
                cap.minimized = false;
                cap.source_rect = r;
                *self.ctx.shared.scope.lock() = Some(r);
            }
        }
    }

    // ---- composing ------------------------------------------------------

    fn ensure_targets(&mut self, w: u32, h: u32) -> Result<(), CaptureError> {
        if self.comp.as_ref().is_none_or(|t| t.size() != (w, h)) {
            self.gfx.unbind(&self.gpu);
            self.comp = Some(Target::new(&self.gpu, w, h, true)?);
        }
        if self.safe.as_ref().is_none_or(|t| t.size() != (w, h)) {
            self.safe = Some(Target::new(&self.gpu, w, h, false)?);
        }
        Ok(())
    }

    /// Compose `frame` into `comp`, then commit it to `safe`.
    fn compose_frame(&mut self, frame: &HeldFrame<usize>) -> Result<(), CaptureError> {
        let Some(cap) = self.cap.as_mut() else {
            return Ok(());
        };
        // Every change up to this frame must be known before deciding what's verified.
        if let Some(diff) = cap.diff.as_mut() {
            let done = diff.poll(&self.gpu, Some(frame.id))?;
            apply_diffs(
                &mut self.temporal,
                cap,
                &self.ctx.shared,
                &mut self.stats.work,
                done,
            );
        }
        check_reveals(
            &mut self.reveals,
            &self.temporal,
            cap,
            &self.ctx.shared,
            &self.ctx.events,
        );
        let mapping = cap.mapping_at(frame.id);
        let covers: Vec<Cover> = covers_at(&self.temporal, &self.reveals, frame.id, &mapping);
        let (w, h) = cap.size;
        let src = cap.ring.slots[frame.payload].srv.clone();
        self.ensure_targets(w, h)?;
        let comp = self
            .comp
            .take()
            .ok_or_else(|| CaptureError::Device("compose target missing".into()))?;
        let result = self.compose_into(&comp, &src, &covers, w, h);
        self.comp = Some(comp);
        result?;
        self.stats.work.composed += 1;
        self.safe_valid = true;
        self.last_covers = covers;
        Ok(())
    }

    fn compose_into(
        &mut self,
        comp: &Target,
        src: &ID3D11ShaderResourceView,
        covers: &[Cover],
        w: u32,
        h: u32,
    ) -> Result<(), CaptureError> {
        self.gfx.draw(
            &self.gpu,
            &comp.rtv,
            Rect::new(0, 0, w as i32, h as i32),
            &self.gfx.shaders.copy,
            Some(src),
            &Params::default(),
        )?;
        self.covers.draw_all(
            &self.gpu,
            &self.gfx,
            src,
            comp,
            (w, h),
            covers,
            &self.styles,
            self.key,
        )?;
        self.gfx.unbind(&self.gpu);
        if self.options.style.label {
            let labelled: Vec<Cover> = covers
                .iter()
                .filter(|c| has_stream_label(c.category))
                .copied()
                .collect();
            if !labelled.is_empty() {
                self.draw_labels(comp, labelled, w, h)?;
            }
        }
        let safe = self
            .safe
            .as_ref()
            .ok_or_else(|| CaptureError::Device("safe target missing".into()))?;
        // Only a fully composed frame ever reaches `safe`.
        unsafe { self.gpu.context.CopyResource(&safe.tex, &comp.tex) };
        Ok(())
    }

    /// Draw the stream labels over `comp`. Direct2D draws them into a layer
    /// of their own only when they change (the covers labelled, their size
    /// or colours); every frame just blends the pills of that layer over the
    /// covers, the same pixels as drawing them there.
    fn draw_labels(
        &mut self,
        comp: &Target,
        covers: Vec<Cover>,
        w: u32,
        h: u32,
    ) -> Result<(), CaptureError> {
        let key = LabelKey {
            covers,
            size: (w, h),
            shows_type: self.options.style.label_shows_type,
            palette: self.styles.palette,
        };
        if self.labels.key.as_ref() != Some(&key) {
            self.labels.key = None;
            if self
                .labels
                .layer
                .as_ref()
                .is_none_or(|t| t.size() != (w, h))
            {
                self.labels.layer = None;
                self.labels.layer = Some(Target::new(&self.gpu, w, h, true)?);
            }
            let layer = self
                .labels
                .layer
                .as_ref()
                .ok_or_else(|| CaptureError::Device("label layer missing".into()))?;
            let bitmap = layer
                .bitmap
                .as_ref()
                .ok_or_else(|| CaptureError::Device("label layer bitmap missing".into()))?;
            self.gfx.clear(&self.gpu, &layer.rtv, [0.0; 4]);
            let placed = self.text.draw_labels(
                &self.gpu,
                bitmap,
                &key.covers,
                key.shows_type,
                label_font_px(h),
                &key.palette,
            );
            // Direct2D shares the immediate context; start the next pass clean.
            unsafe { self.gpu.context.ClearState() };
            let bounds = Rect::new(0, 0, w as i32, h as i32);
            self.labels.pills = placed?
                .iter()
                .map(|p| {
                    Rect::from_ltrb(
                        p[0].floor() as i32,
                        p[1].floor() as i32,
                        p[2].ceil() as i32,
                        p[3].ceil() as i32,
                    )
                    .intersect(&bounds)
                })
                .filter(|r| !r.is_empty())
                .collect();
            self.labels.key = Some(key);
        }
        let Some(layer) = self.labels.layer.as_ref() else {
            return Ok(());
        };
        for pill in &self.labels.pills {
            self.gfx
                .draw_over(&self.gpu, &comp.rtv, *pill, &layer.srv)?;
        }
        self.gfx.unbind(&self.gpu);
        Ok(())
    }

    // ---- presenting -----------------------------------------------------

    fn source_of(&self, which: Src) -> Option<&Target> {
        match which {
            Src::Safe => self.safe.as_ref(),
            Src::Card => self.card.as_ref(),
            Src::Black => None,
        }
    }

    fn present_target(&mut self, which: Src, now: u64) -> Result<(), CaptureError> {
        if let Some((w, h)) = self.source_of(which).map(|t| (t.w, t.h))
            && (self.out.w, self.out.h) != (w, h)
        {
            self.out.resize(&self.gpu, &self.gfx, w, h)?;
        }
        self.out.draw(&self.gpu, &self.gfx, self.source_of(which))?;
        self.out.present()?;
        if self.ctx.shared.ui.lock().preview_visible {
            self.preview.fit_client(&self.gpu, &self.gfx)?;
            self.preview
                .draw(&self.gpu, &self.gfx, self.source_of(which))?;
            self.preview.present()?;
        }
        self.gfx.unbind(&self.gpu);
        self.shown_at = now;
        self.ctx.shared.last_present_ms.store(now, Ordering::SeqCst);
        Ok(())
    }

    fn render_card(
        &mut self,
        kind: Shown,
        title: &str,
        subtitle: &str,
        image: Option<&PauseImage>,
    ) -> Result<(), CaptureError> {
        let (w, h) = match &self.cap {
            Some(c) if c.size.0 > 0 => c.size,
            _ => (self.out.w, self.out.h),
        };
        let picture = image.map_or(0, PauseImage::id);
        let key = (kind, format!("{title}\u{1}{subtitle}\u{1}{picture}"), w, h);
        if self.card_key.as_ref() == Some(&key) {
            return Ok(());
        }
        if self.card.as_ref().is_none_or(|t| t.size() != (w, h)) {
            self.gfx.unbind(&self.gpu);
            self.card = Some(Target::new(&self.gpu, w, h, true)?);
        }
        let Some(bitmap) = self.card.as_ref().and_then(|c| c.bitmap.clone()) else {
            return Err(CaptureError::Device("card target missing".into()));
        };
        self.gfx.unbind(&self.gpu);
        self.text
            .draw_card(&self.gpu, &bitmap, w, h, title, subtitle, image)?;
        unsafe { self.gpu.context.ClearState() };
        self.card_key = Some(key);
        Ok(())
    }

    fn present(&mut self, now: u64) -> Result<(), CaptureError> {
        let shared = self.ctx.shared.clone();
        let panic = shared.panic.load(Ordering::SeqCst);
        let paused = shared.paused.load(Ordering::SeqCst);
        // Protection off past its time and the engine hasn't covered
        // anything since: it's stuck, so black.
        let overdue = self.uncovered_until.is_some_and(|t| now >= t);
        if overdue && self.shown != Shown::Black {
            tracing::warn!("protection off past its time; output black");
        }
        let poisoned = shared.ui_poisoned.load(Ordering::SeqCst) || overdue;
        let can_compose =
            self.cap.is_some() && self.snapshots_since_start > 0 && !panic && !paused && !poisoned;
        let holdback = self.update_delay(now);
        let mut presented = false;

        let mut to_compose: Option<HeldFrame<usize>> = None;
        if let Some(cap) = self.cap.as_mut() {
            if let Some(due) = cap.queue.take_due(now, holdback) {
                for s in due.skipped {
                    cap.ring.unmark(s.payload, HELD);
                    if can_compose {
                        self.stats.dropped(1);
                    }
                }
                let f = due.frame;
                cap.ring.unmark(f.payload, HELD);
                if let Some(old) = cap.unshown.take() {
                    cap.ring.unmark(old.payload, UNSHOWN);
                }
                if can_compose {
                    cap.ring.mark(f.payload, UNSHOWN);
                    to_compose = Some(f);
                } else {
                    cap.ring.mark(f.payload, UNSHOWN);
                    cap.unshown = Some(f);
                }
            } else if can_compose {
                to_compose = cap.unshown.take();
            }
        }
        if let Some(f) = to_compose {
            let started = Instant::now();
            let r = self.compose_frame(&f);
            if let Some(cap) = self.cap.as_mut() {
                cap.ring.unmark(f.payload, UNSHOWN);
                if r.is_ok() {
                    if let Some(old) = cap.shown.replace(f.clone()) {
                        cap.ring.unmark(old.payload, SHOWN);
                    }
                    cap.ring.mark(f.payload, SHOWN);
                }
            }
            r?;
            self.present_target(Src::Safe, now)?;
            self.stats.compose_time(elapsed_us(started));
            self.stats.shown(now, has_checking(&self.last_covers));
            self.shown = Shown::Live;
            self.stats.frame_presented(now_ms(), f.captured_ms);
            self.stats.work.presents += 1;
            presented = true;
            self.recheck_shown = false;
        } else if can_compose && self.recheck_shown && self.shown == Shown::Live {
            // Nothing new is due, but what's on the output may now be covered
            // differently: compose it again when its covers changed.
            self.recheck_shown = false;
            let shown = self.cap.as_ref().and_then(|c| c.shown.clone());
            if let Some(f) = shown {
                let changed = self.cap.as_ref().is_some_and(|cap| {
                    let mapping = cap.mapping_at(f.id);
                    covers_at(&self.temporal, &self.reveals, f.id, &mapping) != self.last_covers
                });
                if changed {
                    let started = Instant::now();
                    self.compose_frame(&f)?;
                    self.present_target(Src::Safe, now)?;
                    self.stats.compose_time(elapsed_us(started));
                    self.stats.shown(now, has_checking(&self.last_covers));
                    presented = true;
                }
            }
        }
        // Forget snapshots no future compose can select (also while paused,
        // so a long pause can't pile them up).
        let oldest = self
            .cap
            .as_ref()
            .and_then(|c| c.oldest_live())
            .unwrap_or_else(|| shared.latest_frame.load(Ordering::SeqCst));
        self.temporal.prune(oldest);

        // A preview that just opened needs a frame even if nothing changed.
        let preview_now = shared.ui.lock().preview_visible;
        let preview_opened = preview_now && !self.preview_on;
        self.preview_on = preview_now;

        let mode = if poisoned {
            Shown::Black
        } else if panic {
            if self.options.panic_mode == PanicMode::Black || !self.safe_valid {
                Shown::Black
            } else {
                Shown::Freeze
            }
        } else if paused {
            Shown::Pause
        } else if self.cap.is_none() || !self.safe_valid {
            Shown::Standby
        } else {
            Shown::Live
        };
        let stale = self.shown != mode
            || preview_opened
            || now.saturating_sub(self.shown_at) >= CARD_REFRESH_MS;
        match mode {
            Shown::Live => {
                if !presented && (self.shown != Shown::Live || preview_opened) {
                    // Resuming with no new frame: re-show the last composited frame.
                    self.present_target(Src::Safe, now)?;
                    self.stats.card_presented(now);
                    self.stats.shown(now, has_checking(&self.last_covers));
                }
            }
            Shown::Freeze => {
                if stale {
                    self.present_target(Src::Safe, now)?;
                    self.stats.card_presented(now);
                }
            }
            Shown::Black => {
                if stale {
                    self.present_target(Src::Black, now)?;
                    self.stats.card_presented(now);
                }
            }
            Shown::Pause => {
                if stale {
                    let image = self.options.pause_image.clone();
                    let (title, detail) = pause_card_text(
                        &self.options.pause_text,
                        &self.options.pause_detail,
                        image.is_some(),
                    );
                    self.render_card(Shown::Pause, &title, &detail, image.as_ref())?;
                    self.present_target(Src::Card, now)?;
                    self.stats.card_presented(now);
                }
            }
            Shown::Standby | Shown::Nothing => {
                if stale {
                    self.render_card(Shown::Standby, "Veil", "Starting protected stream", None)?;
                    self.present_target(Src::Card, now)?;
                    self.stats.card_presented(now);
                }
            }
        }
        self.shown = mode;
        Ok(())
    }

    // ---- highlights, stats, timing -------------------------------------

    fn overlay_animating(&self, now: u64) -> bool {
        self.overlay
            .as_ref()
            .and_then(|o| o.animating_until())
            .is_some_and(|t| now <= t)
    }

    /// The display's refresh period in ms (60 Hz if DWM won't say).
    fn refresh_ms(&mut self, now: u64) -> f32 {
        if self
            .refresh_at
            .is_none_or(|at| now.saturating_sub(at) >= REFRESH_CHECK_MS)
        {
            self.refresh_at = Some(now);
            if let Some(ms) = dwm_refresh_ms() {
                self.refresh_ms = ms;
            }
        }
        self.refresh_ms
    }

    /// Gap between overlay redraws while it animates or follows motion: one
    /// display frame.
    fn overlay_frame_ms(&self) -> u64 {
        if self.overlay_moving || self.clip_moving {
            (self.refresh_ms.floor() as u64).clamp(OVERLAY_INTERVAL_MS, OVERLAY_ANIM_FRAME_MS)
        } else {
            OVERLAY_ANIM_FRAME_MS
        }
    }

    /// Redraw the highlight overlay (F7) when what's hidden moved: boxes
    /// around what the newest frame hides, on the live screen. While content
    /// moves they are carried ahead to when the drawing reaches the screen
    /// and redrawn every display frame, so they keep up with a scroll.
    fn update_overlay(&mut self, now: u64) {
        let (visible, look) = {
            let u = self.ctx.shared.ui.lock();
            let look = (u.overlay_rev != self.overlay_rev)
                .then(|| (u.overlay_rev, u.overlay.clone(), u.overlay_reduce_motion));
            (u.highlights_visible, look)
        };
        if let Some((rev, config, reduce)) = look {
            self.overlay_rev = rev;
            self.overlay_look = OverlayLook::resolve(
                &config,
                reduce.unwrap_or_else(super::ui::windows_reduces_motion),
            );
            if let Some(o) = self.overlay.as_mut() {
                o.set_look(self.overlay_look.clone());
            }
            self.overlay_dirty = true;
        }
        if visible != self.overlay_visible {
            self.overlay_visible = visible;
            self.overlay_dirty = true;
            if !visible && let Some(o) = self.overlay.as_mut() {
                o.reset_animations();
            }
        }
        // Veil's own windows: where they are right now, asked only while
        // something is drawn or about to be. A change makes `clip_moving`:
        // redraws every display frame until they hold still.
        let drawing = visible && self.overlay.as_ref().is_some_and(|o| o.has_drawn());
        if drawing || (visible && self.overlay_dirty) {
            self.refresh_veil_clip(now);
        }
        self.clip_moving = drawing && self.veil_clip.moving(now);
        let gap = if self.overlay_dirty {
            OVERLAY_INTERVAL_MS
        } else if self.overlay_animating(now) || self.overlay_moving || self.clip_moving {
            self.overlay_frame_ms()
        } else {
            return;
        };
        if now.saturating_sub(self.overlay_at) < gap {
            return;
        }
        let refresh = self.refresh_ms(now);
        let mut next: Vec<Highlight> = Vec::new();
        let mut moving = false;
        if visible && let Some(cap) = &self.cap {
            // The newest frame whose motion is known: marks sit on its content.
            let latest = self.ctx.shared.latest_frame.load(Ordering::SeqCst);
            let m = cap.mapping_at(latest);
            // Drawn now, shown at the next composition: half a refresh away
            // on average. Never more than a frame past the newest frame
            // (the next one might show it stopped), and when no frame came
            // for a while the source stopped changing: it is where the
            // newest frame has it.
            let mut target = now + (refresh * 0.5).round() as u64;
            if let Some((_, _, newest)) = cap.prev {
                let gap = self.capture_gap_ms.clamp(4.0, 40.0);
                let quiet = (gap * 1.5).max(refresh) as u64;
                target = if now.saturating_sub(newest) > quiet {
                    target.min(newest)
                } else {
                    target.min(newest + gap.ceil() as u64)
                };
            }
            let marks = self.temporal.marks(latest, &m, Some(target));
            moving = marks.moving_until.is_some();
            #[cfg(test)]
            self.ctx
                .shared
                .overlay_trace
                .lock()
                .push(super::shared::OverlayTrace {
                    clip: self.veil_clip.areas().to_vec(),
                    target: now + (refresh * 0.5).round() as u64,
                    aimed: target,
                    frame_ms: self.temporal.frame_time(latest),
                    newest_ms: cap.prev.map(|p| p.2),
                    drawn: marks
                        .marks
                        .iter()
                        .map(|c| m.local_to_desktop(&c.rect))
                        .collect(),
                    unpredicted: self
                        .temporal
                        .marks(latest, &m, None)
                        .marks
                        .iter()
                        .map(|c| m.local_to_desktop(&c.rect))
                        .collect(),
                });
            next = marks
                .marks
                .into_iter()
                .filter(|c| has_highlight(c.category))
                .map(|c| Highlight {
                    rect: m.local_to_desktop(&c.rect),
                    unverified: c.category == Category::Unverified,
                    category: c.category,
                })
                .collect();
        }
        self.overlay_moving = moving;
        self.overlay_dirty = false;
        self.overlay_at = now;
        let windows = self.ctx.shared.highlight_windows.lock().clone();
        if self.overlay_failed.as_ref() == Some(&windows) {
            return;
        }
        if self.overlay.is_none() {
            if next.is_empty() || windows.is_empty() {
                return;
            }
            match OverlayRenderer::new(&self.gpu) {
                Ok(mut o) => {
                    o.set_look(self.overlay_look.clone());
                    self.overlay = Some(o);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "highlight overlay unavailable");
                    self.overlay_failed = Some(windows);
                    return;
                }
            }
        }
        let Some(o) = self.overlay.as_mut() else {
            return;
        };
        o.set_clip(self.veil_clip.areas());
        let drawn = o.set_windows(&windows).and_then(|()| {
            if o.needs(&next, now) {
                o.render(&next, now)?;
                self.stats.work.overlay_draws += 1;
                self.ctx
                    .shared
                    .overlay_frames
                    .fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
        if let Err(e) = drawn {
            tracing::warn!(error = %e, "highlight overlay failed");
            self.overlay = None;
            self.overlay_failed = Some(windows);
        }
    }

    /// Bring the overlay's view of Veil's windows up to date (sensing's
    /// stack, capture's own windows, their live positions) when it's due.
    fn refresh_veil_clip(&mut self, now: u64) {
        let shared = &self.ctx.shared;
        let rev = shared.veil_rev.load(Ordering::SeqCst);
        if rev != self.veil_rev {
            self.veil_rev = rev;
            self.veil_clip.set_layers(shared.veil_layers.lock().clone());
        }
        let w = *shared.windows.lock();
        self.veil_clip.set_own(
            [w.preview, w.heads_up]
                .into_iter()
                .filter(|h| *h != 0)
                .collect(),
        );
        if shared.veil_poke.swap(false, Ordering::SeqCst) {
            self.veil_clip.poke();
        }
        if self.veil_clip.due(now) {
            self.veil_clip.refresh(now, visible_bounds);
        }
    }

    fn publish_stats(&mut self, now: u64) {
        if now.saturating_sub(self.stats_at) < STATS_INTERVAL_MS {
            return;
        }
        self.stats_at = now;
        self.stats.delay_ms = self.delay_ms;
        *self.ctx.shared.stats.lock() = self.stats.snapshot(now);
    }

    /// Move the stream delay with how long checks take (or keep it where
    /// the user set it), never past what the frame ring can hold.
    fn update_delay(&mut self, now: u64) -> u32 {
        let limits = DelayLimits {
            min_ms: self.options.holdback_ms,
            max_ms: self.options.max_delay_ms,
        };
        let cap_ms = self.cap.as_ref().map(|c| {
            let frames = c.queue.capacity().saturating_sub(2).max(1) as f32;
            (frames * self.capture_gap_ms.max(1000.0 / 240.0)) as u32
        });
        let ms = self.delay.update(now, limits, cap_ms);
        if ms != self.delay_ms {
            tracing::trace!(delay_ms = ms, "stream delay");
        }
        self.delay_ms = ms;
        ms
    }

    fn next_wait_us(&self, now: u64) -> u64 {
        let mut wait_ms = IDLE_TICK_MS;
        // A frame held for the frame-rate limit: wake when its time comes.
        let mut frame_us = u64::MAX;
        if let Some(cap) = &self.cap {
            if let Some(due) = cap.queue.next_due_ms(self.delay_ms) {
                wait_ms = wait_ms.min(due.saturating_sub(now));
            }
            let gpu_pending = cap
                .diff
                .as_ref()
                .is_some_and(|d| d.newest_pending().is_some());
            if gpu_pending || self.readback.busy() {
                wait_ms = wait_ms.min(2);
            }
            if cap.deferred.is_some() {
                let gap = frame_gap_us(self.options.frame_interval_us);
                let since = cap
                    .last_frame_at
                    .map_or(gap, |t| t.elapsed().as_micros() as u64);
                frame_us = gap.saturating_sub(since);
            }
        }
        if let Some(at) = self.analysis_poll_at {
            wait_ms = wait_ms.min(at.saturating_sub(now));
        }
        if self.overlay_dirty {
            wait_ms = wait_ms
                .min(OVERLAY_INTERVAL_MS.saturating_sub(now.saturating_sub(self.overlay_at)));
        } else if self.overlay_animating(now) || self.overlay_moving || self.clip_moving {
            wait_ms = wait_ms.min(
                self.overlay_frame_ms()
                    .saturating_sub(now.saturating_sub(self.overlay_at)),
            );
        }
        // Highlights are up and a Veil window is about: notice it moving
        // within a frame, even when nothing else wakes the loop.
        if self.overlay_visible
            && self.overlay.as_ref().is_some_and(|o| o.has_drawn())
            && let Some(ms) = self.veil_clip.next_poll_in(now)
        {
            wait_ms = wait_ms.min(ms);
        }
        if self.shown != Shown::Live {
            wait_ms =
                wait_ms.min(CARD_REFRESH_MS.saturating_sub(now.saturating_sub(self.shown_at)));
        }
        (wait_ms * 1000).min(frame_us).max(500)
    }
}
