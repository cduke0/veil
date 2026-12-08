//! OCR dispatcher: takes the latest frame, plans regions (foreground window
//! first), farms tiles out to the worker pool, rebuilds text layouts per
//! window, runs the detectors, looks for QR codes in the same regions and
//! reports `SenseUpdate::Ocr`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use veil_core::Rect;
use veil_core::apps::{AppClass, classify_app};
use veil_core::config::Config;
use veil_core::detect::{DetectorSet, OcrWord, TextContext, TextOrigin};
use veil_core::frame::{AnalysisFrame, AnalysisKind};
use veil_core::scene::{Candidate, CandidateSource, WindowInfo};

use super::ocr::{self, Job, Pool, PreparedRegion};
use super::util::per_monitor_dpi_for_thread;
use crate::bands;
use crate::imageprep;
use crate::ocr_cache::{CropCache, CropKey, OcrCache, PixelHasher, PixelKey};
use crate::panes;
use crate::qr;
use crate::refine::{self, Crop};
use crate::schedule::{self, OcrRegion, PendingFrame, PlanParams};
use crate::shared::{CHECK_OCR, ScopeState, Shared, TrackerMsg};
use crate::textlayout;
use crate::tiling;

/// After this much time in one round, lower-priority regions wait for the
/// next round (they are put back, never dropped).
const ROUND_BUDGET_MS: u64 = 250;
/// Most pieces of one region read one by one in a round. With more to read
/// than this (a page seen for the first time), the engine's fixed cost per
/// call outweighs what cutting saves: they are read in one picture, and
/// each piece remembers its share.
const MAX_READS: usize = 64;
/// Extra wait on top of the workers' own per-tile timeout.
const COLLECT_SLACK: Duration = Duration::from_millis(750);
/// Consecutive failing rounds before OCR is reported unhealthy.
const FAILURES_BEFORE_UNHEALTHY: u32 = 3;
/// An area asked to be read again for a QR code isn't asked for again
/// within this long (a code cut by an edge that keeps changing would
/// otherwise ask every round); see `qr::ReadAgainGate`.
const READ_AGAIN_GAP: Duration = Duration::from_millis(1000);

pub(crate) struct OcrThread {
    handle: JoinHandle<()>,
}

impl OcrThread {
    pub fn spawn(shared: Arc<Shared>) -> Result<Self, String> {
        let handle = std::thread::Builder::new()
            .name("veil-sense-ocr".into())
            .spawn(move || run(shared))
            .map_err(|e| format!("could not start OCR: {e}"))?;
        Ok(Self { handle })
    }

    pub fn join_until(self, deadline: Instant) {
        while !self.handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.handle.is_finished() {
            let _ = self.handle.join();
        }
    }
}

/// OCR worker threads: the user's choice (`performance.ocrThreads`), or a
/// quarter of the CPU's threads, between 1 and 3.
fn worker_count(config: &Config) -> usize {
    match config.performance.ocr_threads {
        0 => {
            let cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            (cores / 4).clamp(1, 3)
        }
        n => n as usize,
    }
}

fn start_pool(shared: &Arc<Shared>, workers: usize) -> Option<Pool> {
    match Pool::start(workers, shared.clone()) {
        Ok(p) => {
            tracing::info!(workers = p.workers, max_dim = p.max_dim, "OCR ready");
            Some(p)
        }
        Err(msg) => {
            tracing::warn!("OCR unavailable");
            shared.set_health(CHECK_OCR, false, msg);
            None
        }
    }
}

fn run(shared: Arc<Shared>) {
    per_monitor_dpi_for_thread();
    let workers = worker_count(&shared.config());
    let pool = start_pool(&shared, workers);
    let mut d = Dispatcher {
        shared: shared.clone(),
        pool,
        workers_wanted: workers,
        detectors: None,
        detector_generation: 0,
        ms_per_mpx: 80.0,
        ms_per_call: refine::DEFAULT_MS_PER_CALL,
        next_job: 1,
        failing_rounds: 0,
        hasher: PixelHasher::new(),
        cache: OcrCache::new(),
        crops: CropCache::new(),
        read_again: qr::ReadAgainGate::new(READ_AGAIN_GAP),
    };
    d.report_health();
    while !shared.stopping() {
        d.step();
    }
    shared.beats.ocr.set_active(false);
    if let Some(pool) = d.pool.take() {
        pool.shutdown(Instant::now() + Duration::from_secs(4));
    }
}

struct Dispatcher {
    shared: Arc<Shared>,
    pool: Option<Pool>,
    /// Worker threads the current config asks for.
    workers_wanted: usize,
    detectors: Option<DetectorSet>,
    detector_generation: u64,
    /// Measured engine cost, exponentially averaged.
    ms_per_mpx: f32,
    /// Measured fixed engine cost per call (small refinement crops).
    ms_per_call: f32,
    next_job: u64,
    failing_rounds: u32,
    /// What was read before, by pixels (see `ocr_cache.rs`).
    hasher: PixelHasher,
    cache: OcrCache,
    crops: CropCache,
    /// Areas asked to be read again (QR codes seen in part).
    read_again: qr::ReadAgainGate,
}

/// Per-piece bookkeeping while its tiles are in flight. A region is read in
/// the pieces that hold something (see `bands.rs`).
struct RegionWork {
    /// Which region of the group it is a piece of.
    parent: usize,
    /// The part of its region that it is a piece of: the region, a window
    /// in it or a strip beside one (see `panes.rs`). Second looks may reach
    /// around the piece, inside this.
    bounds: Rect,
    prepared: PreparedRegion,
    pending: usize,
    failed: bool,
    words: Vec<(String, Rect)>,
    /// The piece's own rows (desktop pixels) and their pixels, when its read
    /// should be remembered, with the blank rows read above and below them.
    key: Option<(PixelKey, Rect, (u8, u8))>,
    /// Nothing was left out for lack of time (so far).
    complete: bool,
    /// Pieces read as part of this one, to be remembered by their own
    /// pixels.
    seeds: Vec<Seed>,
}

/// A piece of a region that was read inside a bigger picture.
struct Seed {
    key: PixelKey,
    /// The piece and its own rows, in desktop pixels.
    rect: Rect,
    core: Rect,
    room: (u8, u8),
}

/// A piece that has to be read.
struct PieceRead {
    /// Image pixels.
    src: Rect,
    /// See [`RegionWork::bounds`].
    bounds: Rect,
    cut: bool,
    /// What to remember the read by: the pixels of the piece's own rows,
    /// where they are (desktop pixels) and the blank rows read with them.
    key: Option<(PixelKey, Rect, (u8, u8))>,
}

/// Marks the frame slot as no longer reading when a round ends, however it
/// ends.
struct Reading(Arc<Shared>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.frames.done();
    }
}

impl Dispatcher {
    fn report_health(&self) {
        let config = self.shared.config();
        match &self.pool {
            Some(_) if !config.scanning.ocr => {
                self.shared
                    .set_health(CHECK_OCR, true, "Text recognition is off in settings")
            }
            Some(p) if self.failing_rounds < FAILURES_BEFORE_UNHEALTHY => self.shared.set_health(
                CHECK_OCR,
                true,
                format!("Windows OCR ready ({})", p.language),
            ),
            Some(_) => self
                .shared
                .set_health(CHECK_OCR, false, "Text recognition keeps failing"),
            None => {}
        }
    }

    fn step(&mut self) {
        let config = self.shared.config();
        let scope = self.shared.scope();
        let active = scope.rect.is_some() && config.scanning.ocr && self.pool.is_some();
        self.shared.beats.ocr.set_active(active);
        self.shared.beats.ocr.beat();

        // Areas held back from being read again, once their time comes,
        // even if no frame does.
        if scope.rect.is_none() || !qr::wanted(&config) {
            self.read_again.clear();
        } else if self.read_again.holding() {
            let due = self.ask_again(Vec::new());
            if !due.is_empty() {
                self.shared.emit(crate::SenseUpdate::ReadAgain(due));
            }
        }

        let generation = self.shared.config_generation.load(Ordering::Acquire);
        if generation != self.detector_generation {
            self.detector_generation = generation;
            // Rebuilt lazily on this thread so set_config never blocks.
            self.detectors = Some(self.shared.detector_set(&config));
            let workers = worker_count(&config);
            if workers != self.workers_wanted {
                self.workers_wanted = workers;
                if let Some(old) = self.pool.take() {
                    old.shutdown(Instant::now() + Duration::from_secs(4));
                }
                self.pool = start_pool(&self.shared, workers);
            }
            self.report_health();
        }
        if scope.rect.is_none() && !(self.cache.is_empty() && self.crops.is_empty()) {
            // Nothing is shared any more: keep no screen text around.
            self.cache.clear();
            self.crops.clear();
        }

        let Some(pending) = self.shared.frames.take(Duration::from_millis(100)) else {
            return;
        };
        let reading = Reading(self.shared.clone());
        // Re-read: scope or config may have changed while we waited.
        let config = self.shared.config();
        let scope = self.shared.scope();
        if scope.rect.is_none() || !config.scanning.ocr || self.pool.is_none() {
            return;
        }
        self.shared.beats.ocr.set_active(true);
        let failed = self.process(pending, &config, &scope);
        drop(reading);
        if failed {
            // Back off a little so a broken engine doesn't spin.
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Read one frame. Returns true if any region failed.
    fn process(&mut self, pending: PendingFrame, config: &Config, scope: &ScopeState) -> bool {
        let PendingFrame { frame, boost } = pending;
        let image_rect = Rect::new(
            frame.area.x,
            frame.area.y,
            frame.image.width as i32,
            frame.image.height as i32,
        );
        let area = frame.area.intersect(&image_rect);
        if area.is_empty() {
            return false;
        }
        let windows = self.shared.windows();
        let foreground = windows.iter().find(|w| w.foreground).map(|w| w.id);
        let regions = schedule::plan_regions(
            schedule::PlanInput {
                area,
                dirty: &frame.dirty,
                paced: &frame.paced,
            },
            &windows,
            foreground,
            scope.shared_window,
            boost,
            &PlanParams::default(),
        );
        if regions.is_empty() {
            return false;
        }

        // Group by priority (regions come sorted).
        let mut groups: Vec<Vec<OcrRegion>> = Vec::new();
        for r in regions {
            match groups.last_mut() {
                Some(g) if g[0].priority == r.priority => g.push(r),
                _ => groups.push(vec![r]),
            }
        }

        let started = Instant::now();
        let mut any_failed = false;
        let mut groups = groups.into_iter();
        while let Some(group) = groups.next() {
            if self.shared.stopping() {
                return any_failed;
            }
            let failed = self.read_group(&frame, group, &windows, config, scope);
            if !failed.is_empty() {
                any_failed = true;
                self.shared.frames.requeue(&frame, failed);
            }
            // A refresh never holds up changed content: yield between groups.
            let yield_to_urgent =
                frame.kind == AnalysisKind::Refresh && self.shared.frames.has_urgent();
            if yield_to_urgent || started.elapsed().as_millis() as u64 > ROUND_BUDGET_MS {
                let deferred: Vec<Rect> =
                    groups.by_ref().flatten().flat_map(|r| r.analyzed).collect();
                if !deferred.is_empty() {
                    self.shared.frames.requeue(&frame, deferred);
                }
                break;
            }
        }

        let ms = started.elapsed().as_millis() as u64;
        tracing::trace!(
            frame = frame.frame,
            kind = ?frame.kind,
            ms,
            failed = any_failed,
            "OCR round"
        );
        let stats = &self.shared.stats;
        stats.ocr_rounds.fetch_add(1, Ordering::Relaxed);
        let kind = match frame.kind {
            AnalysisKind::Changed => 0,
            AnalysisKind::Recheck => 1,
            AnalysisKind::Refresh => 2,
        };
        stats.ocr_rounds_by_kind[kind].fetch_add(1, Ordering::Relaxed);
        stats.ocr_round_ms_total.fetch_add(ms, Ordering::Relaxed);
        stats.ocr_last_round_ms.store(ms, Ordering::Relaxed);
        if any_failed {
            self.failing_rounds += 1;
        } else {
            self.failing_rounds = 0;
        }
        self.report_health();
        any_failed
    }

    /// Read one priority group and report it. Returns the analyzed rects of
    /// regions that failed (to be retried).
    fn read_group(
        &mut self,
        frame: &AnalysisFrame,
        group: Vec<OcrRegion>,
        windows: &[WindowInfo],
        config: &Config,
        scope: &ScopeState,
    ) -> Vec<Rect> {
        let Some((jobs, results, workers, max_dim)) = self
            .pool
            .as_ref()
            .map(|p| (p.jobs.clone(), p.results.clone(), p.workers, p.max_dim))
        else {
            return group.into_iter().flat_map(|r| r.analyzed).collect();
        };
        let started = Instant::now();
        let area = frame.area;
        let budget = ROUND_BUDGET_MS as f32 * workers as f32 / group.len().max(1) as f32;
        let mut work: Vec<RegionWork> = Vec::with_capacity(group.len());
        let mut in_flight: HashMap<u64, (usize, usize)> = HashMap::new();

        let stats = &self.shared.stats;
        // What each region vouches for, and whether a piece of it failed.
        let mut parents: Vec<(Vec<Rect>, bool)> = Vec::with_capacity(group.len());
        // Regions to look for QR codes in: every region that is read.
        let mut qr_regions: Vec<Rect> = Vec::new();
        let want_qr = qr::wanted(config);
        for region in group {
            let parent = parents.len();
            let bounds = region.rect;
            parents.push((region.analyzed, false));
            // The user's rule for the app under this region discards
            // whatever would be found: it counts as checked without reading.
            if schedule::reading_is_moot(&bounds, windows, scope.shared_window, config) {
                stats.ocr_skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            if want_qr {
                qr_regions.push(bounds);
            }
            // Flat background holds nothing, and a line of text that only
            // moved is the picture it was: read the region piece by piece.
            // On a shared screen the region also holds a little of what is
            // around its window, which nothing in the window lines up with.
            // So a window whose edges show in the pixels is cut into pieces
            // by itself, and so are the strips around it (see `panes.rs`).
            let local = bounds.offset(-area.x, -area.y);
            let parts = match scope.shared_window {
                Some(_) => vec![local],
                None => {
                    let rects: Vec<Rect> = windows
                        .iter()
                        .map(|w| w.rect.offset(-area.x, -area.y))
                        .collect();
                    panes::cut(&frame.image, local, &rects)
                }
            };
            let in_parts = parts.len();
            let pieces = parts.into_iter().flat_map(|part| {
                let bounds = part.offset(area.x, area.y);
                let cut = bands::split(&frame.image, part);
                cut.into_iter().map(move |piece| (piece, bounds))
            });
            let first = work.len();
            let mut reads: Vec<PieceRead> = Vec::new();
            let mut all: Option<Rect> = None;
            for (piece, bounds) in pieces {
                let src = piece.rect;
                let rect = src.offset(area.x, area.y);
                all = Some(all.map_or(src, |a| a.union(&src)));
                // Read before? The same pixels give the same words. A piece
                // is known by its own rows: the blank rows around them come
                // and go with the region's edge.
                let core = piece.core.offset(area.x, area.y);
                let rows = |n: i32| n.clamp(0, u8::MAX as i32) as u8;
                let room = (rows(core.y - rect.y), rows(rect.bottom() - core.bottom()));
                let key = self.hasher.key(&frame.image, piece.core);
                let hit = key.as_ref().and_then(|k| self.cache.get(k)).filter(|e| {
                    // A refresh reads a cut-short read again, in full.
                    e.serves(room) && !(frame.kind == AnalysisKind::Refresh && e.wants_reread())
                });
                if let Some(e) = hit {
                    let words = e
                        .words
                        .iter()
                        .map(|(t, r)| (t.clone(), r.offset(core.x, core.y)))
                        .collect();
                    stats.ocr_cache_hits.fetch_add(1, Ordering::Relaxed);
                    work.push(RegionWork {
                        parent,
                        bounds,
                        prepared: PreparedRegion {
                            src,
                            scale: 1.0,
                            tiles: Vec::new(),
                        },
                        pending: 0,
                        failed: false,
                        words,
                        key: None,
                        complete: true,
                        seeds: Vec::new(),
                    });
                    continue;
                }
                // Not known: read it, unless it is only here for context
                // (outside what this region vouches for) and is cut off by
                // the region's edge, where half a line says nothing.
                let analyzed = &parents[parent].0;
                if piece.cut
                    && !analyzed.is_empty()
                    && !analyzed.iter().any(|a| a.intersects(&rect))
                {
                    continue;
                }
                reads.push(PieceRead {
                    src,
                    bounds,
                    cut: piece.cut,
                    key: key.map(|k| (k, core, room)),
                });
            }
            if work.len() == first && reads.is_empty() {
                stats.ocr_skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            // Too many to read one by one: one picture of everything, the
            // way a region was read before it was cut up. What it holds of
            // each piece is remembered for that piece, so the next look at
            // this region finds most of it known.
            let mut seeds: Vec<Seed> = Vec::new();
            if let Some(all) = all.filter(|_| reads.len() > MAX_READS) {
                work.truncate(first);
                seeds = reads
                    .drain(..)
                    .filter(|r| !r.cut)
                    .filter_map(|r| {
                        let (key, core, room) = r.key?;
                        Some(Seed {
                            key,
                            rect: r.src.offset(area.x, area.y),
                            core,
                            room,
                        })
                    })
                    .collect();
                let key = self.hasher.key(&frame.image, all);
                reads.push(PieceRead {
                    src: all,
                    bounds,
                    cut: false,
                    key: key.map(|k| (k, all.offset(area.x, area.y), (0, 0))),
                });
            }
            tracing::trace!(
                parts = in_parts,
                known = work.len() - first,
                read = reads.len(),
                inside_one = seeds.len(),
                "OCR region in pieces"
            );
            // The pieces share the region's time.
            let px: u64 = reads.iter().map(|r| r.src.area() as u64).sum();
            let shared =
                tiling::shared_scale(px, reads.len(), self.ms_per_mpx, self.ms_per_call, budget);
            for read in reads {
                let src = read.src;
                let best = tiling::best_scale(src.area() as u64);
                let scale = shared.min(best);
                let complete = scale >= best;
                let prepared = ocr::prepare_region(src, scale, max_dim, workers as u32);
                let index = work.len();
                let mut pending = 0;
                for (ti, tile) in prepared.tiles.iter().enumerate() {
                    let image = ocr::tile_image(&frame.image, &prepared, tile);
                    let id = self.next_job;
                    self.next_job += 1;
                    stats
                        .ocr_pixels
                        .fetch_add(image.data.len() as u64, Ordering::Relaxed);
                    let job = Job {
                        id,
                        image,
                        bars: Vec::new(),
                    };
                    if jobs.send(job).is_ok() {
                        in_flight.insert(id, (index, ti));
                        pending += 1;
                    }
                }
                let failed = pending < prepared.tiles.len();
                work.push(RegionWork {
                    parent,
                    bounds: read.bounds,
                    prepared,
                    pending,
                    failed,
                    words: Vec::new(),
                    key: read.key,
                    complete,
                    seeds: std::mem::take(&mut seeds),
                });
            }
        }

        // Collect. Each wait counts as "busy" for the heartbeat; a worker
        // that hangs past the grace period stops the heartbeat.
        while !in_flight.is_empty() {
            let received = {
                let _busy = self.shared.beats.ocr.busy();
                results.recv_timeout(ocr::TILE_TIMEOUT + COLLECT_SLACK)
            };
            match received {
                Ok(res) => {
                    let Some((ri, ti)) = in_flight.remove(&res.id) else {
                        continue; // late result from an abandoned round
                    };
                    let w = &mut work[ri];
                    w.pending -= 1;
                    self.shared.stats.ocr_tiles.fetch_add(1, Ordering::Relaxed);
                    match res.result {
                        Ok(words) => {
                            let tile = w.prepared.tiles[ti];
                            let px = tile.w as f32 * tile.h as f32 / 1_000_000.0;
                            if px > 0.01 {
                                let ms = res.elapsed.as_secs_f32() * 1000.0;
                                self.ms_per_mpx = self.ms_per_mpx * 0.8 + (ms / px) * 0.2;
                            }
                            let origin = (area.x, area.y);
                            w.words
                                .extend(ocr::map_tile_words(words, &w.prepared, &tile, origin));
                        }
                        Err(e) => {
                            tracing::debug!(error = %e, "OCR tile failed");
                            self.shared
                                .stats
                                .ocr_tile_failures
                                .fetch_add(1, Ordering::Relaxed);
                            w.failed = true;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
                    tracing::warn!(tiles = in_flight.len(), "OCR tiles abandoned");
                    for (ri, _) in in_flight.values() {
                        work[*ri].failed = true;
                    }
                    in_flight.clear();
                }
            }
        }

        let first_pass_ms = started.elapsed().as_secs_f32() * 1000.0;
        self.refine(frame, &mut work, first_pass_ms);

        // QR codes, from the same pixels (see `qr`). Found whether or not
        // the text read of their region worked: they need no OCR.
        let mut read_again: Vec<Rect> = Vec::new();
        let codes = if qr_regions.is_empty() {
            Vec::new()
        } else {
            let t = Instant::now();
            let found = qr::find_in(
                &frame.image,
                (area.x, area.y),
                &qr_regions,
                scope.rect.unwrap_or(area),
                windows,
                scope.shared_window,
            );
            let stats = &self.shared.stats;
            stats.qr_scans.fetch_add(found.scans, Ordering::Relaxed);
            stats.qr_pixels.fetch_add(found.pixels, Ordering::Relaxed);
            stats
                .qr_us
                .fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
            stats
                .qr_codes
                .fetch_add(found.candidates.len() as u64, Ordering::Relaxed);
            if !found.candidates.is_empty() {
                tracing::debug!(codes = found.candidates.len(), "QR codes found");
            }
            read_again = self.ask_again(found.read_again);
            found.candidates
        };

        let mut read: Vec<Vec<(String, Rect)>> = vec![Vec::new(); parents.len()];
        for w in work {
            if w.failed {
                parents[w.parent].1 = true;
                continue;
            }
            if let Some((key, core, room)) = w.key {
                // Remember this read by its pixels, relative to them.
                let relative = w
                    .words
                    .iter()
                    .map(|(t, r)| (t.clone(), r.offset(-core.x, -core.y)))
                    .collect();
                self.cache.put(key, relative, w.complete, room);
            }
            // ...and every piece read inside it by its own: the words whose
            // middle lies in the piece.
            for seed in &w.seeds {
                let own = w
                    .words
                    .iter()
                    .filter(|(_, r)| seed.rect.contains_point(r.x + r.w / 2, r.y + r.h / 2))
                    .map(|(t, r)| (t.clone(), r.offset(-seed.core.x, -seed.core.y)))
                    .collect();
                self.cache.put(seed.key, own, w.complete, seed.room);
            }
            read[w.parent].extend(w.words);
        }
        // A region counts as checked only when every piece of it was read.
        let mut analyzed = Vec::new();
        let mut failed = Vec::new();
        let mut words = Vec::new();
        for ((rects, piece_failed), found) in parents.into_iter().zip(read) {
            if piece_failed {
                failed.extend(rects);
            } else {
                analyzed.extend(rects);
                words.extend(found);
            }
        }
        if analyzed.is_empty() {
            if !codes.is_empty() {
                // Nothing was read for text, but the codes are there now:
                // cover them at once (no area is vouched for).
                self.shared.emit(crate::SenseUpdate::Ocr {
                    frame: frame.frame,
                    analyzed: Vec::new(),
                    candidates: codes,
                });
            }
            if !read_again.is_empty() {
                self.shared.emit(crate::SenseUpdate::ReadAgain(read_again));
            }
            return failed;
        }

        let words: Vec<OcrWord> = tiling::dedup_words(words)
            .into_iter()
            .map(|(text, rect)| OcrWord { text, rect })
            .collect();
        self.shared
            .stats
            .ocr_words
            .fetch_add(words.len() as u64, Ordering::Relaxed);
        let mut candidates = self.detect(words, windows, config, scope);
        candidates.extend(codes);
        self.shared
            .stats
            .ocr_candidates
            .fetch_add(candidates.len() as u64, Ordering::Relaxed);

        self.shared.emit(crate::SenseUpdate::Ocr {
            frame: frame.frame,
            analyzed: analyzed.clone(),
            candidates,
        });
        self.shared.notify_tracker(TrackerMsg::Analyzed {
            captured_ms: frame.captured_ms,
            rects: analyzed,
        });
        // After the update that covers their finders.
        if !read_again.is_empty() {
            self.shared.emit(crate::SenseUpdate::ReadAgain(read_again));
        }
        failed
    }

    /// The areas to ask to be read again now (see `qr::ReadAgainGate`).
    fn ask_again(&mut self, areas: Vec<Rect>) -> Vec<Rect> {
        let out = self.read_again.ask(areas, Instant::now());
        if !out.is_empty() {
            tracing::debug!(areas = out.len(), "QR: read again");
        }
        out
    }

    /// Second look at damaged or dropped text in the regions just read (see
    /// `refine.rs`): tight crops at a higher scale, read in parallel, their
    /// words put in place of the first pass's. Best effort: a crop that fails
    /// or times out keeps the first pass's words, and never fails the region.
    fn refine(&mut self, frame: &AnalysisFrame, work: &mut [RegionWork], first_pass_ms: f32) {
        let Some((jobs, results, workers, max_dim)) = self
            .pool
            .as_ref()
            .map(|p| (p.jobs.clone(), p.results.clone(), p.workers, p.max_dim))
        else {
            return;
        };
        let area = frame.area;
        let mut remaining = refine::budget_ms(first_pass_ms, ROUND_BUDGET_MS as f32, workers);
        let mut crops: Vec<Vec<Crop>> = vec![Vec::new(); work.len()];
        let mut outcomes: Vec<Vec<Option<refine::Words>>> = vec![Vec::new(); work.len()];
        // job id -> (region, crop, engine pixels, what to remember it by)
        let mut in_flight: HashMap<u64, (usize, usize, f32, Option<CropKey>)> = HashMap::new();
        for (wi, w) in work.iter_mut().enumerate() {
            if w.failed || w.prepared.tiles.is_empty() {
                // Failed, or nothing was read (remembered or skipped).
                continue;
            }
            if remaining < self.ms_per_call {
                w.complete = false;
                continue;
            }
            w.words = tiling::dedup_words(std::mem::take(&mut w.words));
            let src = w.prepared.src;
            let gray =
                imageprep::extract_gray(&frame.image, src, 1.0, Rect::new(0, 0, src.w, src.h));
            let ink = refine::ink_boxes(&gray, (area.x + src.x, area.y + src.y));
            let params = refine::Params {
                first_scale: w.prepared.scale,
                ms_per_mpx: self.ms_per_mpx,
                ms_per_call: self.ms_per_call,
                budget_ms: remaining,
                max_dim,
            };
            let (planned, all) = refine::plan_all(&w.words, &ink, w.bounds, &params);
            w.complete &= all;
            remaining -= planned.iter().map(|c| c.cost_ms(&params)).sum::<f32>();
            outcomes[wi] = vec![None; planned.len()];
            for (ci, crop) in planned.iter().enumerate() {
                // The same crop pixels read the same way give the same
                // words: most crops of a region read again are unchanged.
                let key = self
                    .hasher
                    .key(&frame.image, crop.src.offset(-area.x, -area.y))
                    .map(|px| CropKey::new(px, crop.scale, crop.binary));
                if let Some(words) = key.as_ref().and_then(|k| self.crops.get(k)) {
                    outcomes[wi][ci] = Some(ocr::map_crop_words(words.to_vec(), crop));
                    self.shared
                        .stats
                        .ocr_refine_cached
                        .fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let (image, bars) = ocr::crop_image(&frame.image, crop, (area.x, area.y));
                let px = image.data.len() as f32;
                self.shared
                    .stats
                    .ocr_pixels
                    .fetch_add(image.data.len() as u64, Ordering::Relaxed);
                let id = self.next_job;
                self.next_job += 1;
                if jobs.send(Job { id, image, bars }).is_ok() {
                    in_flight.insert(id, (wi, ci, px, key));
                    let stats = &self.shared.stats;
                    stats.ocr_refine_calls.fetch_add(1, Ordering::Relaxed);
                    stats
                        .ocr_refine_pixels
                        .fetch_add(px as u64, Ordering::Relaxed);
                } else {
                    w.complete = false;
                }
            }
            crops[wi] = planned;
        }
        tracing::trace!(crops = in_flight.len(), "OCR refinement");

        while !in_flight.is_empty() {
            let received = {
                let _busy = self.shared.beats.ocr.busy();
                results.recv_timeout(ocr::TILE_TIMEOUT + COLLECT_SLACK)
            };
            match received {
                Ok(res) => {
                    let Some((wi, ci, px, key)) = in_flight.remove(&res.id) else {
                        continue; // late result from an abandoned round
                    };
                    self.shared.stats.ocr_tiles.fetch_add(1, Ordering::Relaxed);
                    match res.result {
                        Ok(words) => {
                            // The engine's fixed cost per call, measured on
                            // these small images.
                            let ms = res.elapsed.as_secs_f32() * 1000.0;
                            let fixed = ms - px / 1_000_000.0 * self.ms_per_mpx;
                            self.ms_per_call =
                                self.ms_per_call * 0.8 + fixed.clamp(1.0, 60.0) * 0.2;
                            if let Some(key) = key {
                                self.crops.put(key, words.clone());
                            }
                            outcomes[wi][ci] = Some(ocr::map_crop_words(words, &crops[wi][ci]));
                        }
                        Err(e) => {
                            tracing::debug!(error = %e, "OCR refinement crop failed");
                            work[wi].complete = false;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {
                    tracing::warn!(crops = in_flight.len(), "OCR refinement abandoned");
                    for (wi, ..) in in_flight.values() {
                        work[*wi].complete = false;
                    }
                    in_flight.clear();
                }
            }
        }
        for (wi, w) in work.iter_mut().enumerate() {
            if !crops[wi].is_empty() {
                let first = std::mem::take(&mut w.words);
                w.words = refine::merge(first, &crops[wi], std::mem::take(&mut outcomes[wi]));
            }
        }
    }

    /// Build a layout per window and run the detectors on it.
    fn detect(
        &mut self,
        words: Vec<OcrWord>,
        windows: &[WindowInfo],
        config: &Config,
        scope: &ScopeState,
    ) -> Vec<Candidate> {
        let detectors = self
            .detectors
            .get_or_insert_with(|| self.shared.detector_set(config));
        let mut out = Vec::new();
        for group in textlayout::assign_to_windows(words, windows, scope.shared_window) {
            let window = group
                .window
                .and_then(|id| windows.iter().find(|w| w.id == id));
            let app = window.map(|w| &w.app);
            let code_like = config.scanning.terminals
                && app.is_some_and(|a| {
                    matches!(classify_app(a), AppClass::Terminal | AppClass::CodeEditor)
                });
            let layout = textlayout::build_layout(group.words);
            let ctx = TextContext {
                origin: TextOrigin::Ocr,
                app,
                code_like,
            };
            for det in detectors.scan_layout(&layout, &ctx) {
                for rect in det.rects {
                    out.push(Candidate {
                        rect,
                        category: det.category,
                        confidence: det.confidence,
                        source: CandidateSource::Ocr,
                        window: group.window,
                    });
                }
            }
        }
        out
    }
}
