//! Stream reports and the lifetime counter.
//!
//! [`ReportBuilder`] follows one protected stream (pure: the engine feeds it
//! what it already knows) and turns into a [`StreamReport`] when the stream
//! ends. [`ReportStore`] keeps reports as small JSON files on this PC (the
//! last N) and the lifetime counter next to them. Everything here is kinds,
//! counts and times: never screen text, titles, URLs or pixels.
//!
//! Definitions (docs/engine.md, "Stream reports"):
//! - **Hidden**: a thing counts once, when it starts being covered (the same
//!   rule as `Status.sessionHiddenTotal`, `scene::HiddenStats`).
//! - **Caught in the hold-back**: read from content that had just changed
//!   (OCR of a `Changed` frame) and covered no later than that frame's
//!   capture time plus the hold-back, so the frames Veil read it in never
//!   went out uncovered.
//! - **Covered while checking**: covered after that, but its spot lay inside
//!   an area covered as "checking" when the result came in.
//! - **Covered late**: neither: viewers may have seen it for up to the time
//!   past the hold-back.
//! - Panic, pause, protection off and fail-safe periods, "checking" time and
//!   reveals are counted as they happen.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use veil_core::Category;
use veil_core::Rect;
use veil_core::config::Strictness;
use veil_core::scene::{CandidateSource, Region};
use veil_protocol::{
    Episodes, LifetimeStats, NearMisses, REPORT_VERSION, ReportSpan, ReportSummary, SpanKind,
    StreamKind, StreamReport, Timeline, TimelineBucket,
};

/// The timeline is kept in slices this long while the stream runs.
pub const BASE_BUCKET_MS: u64 = 10_000;
/// A finished timeline has at most this many slices (longer ones are merged).
pub const MAX_BUCKETS: usize = 120;
/// Slices of a finished timeline, as multiples of [`BASE_BUCKET_MS`]: 10 s,
/// 30 s, 1, 2, 5, 10, 15 and 30 min, 1 h; whole hours after that.
const BUCKET_STEPS: [u64; 9] = [1, 3, 6, 12, 30, 60, 90, 180, 360];
/// At most this many base slices are kept (a week); later ones go in the last.
const MAX_BASE_BUCKETS: usize = 7 * 24 * 360;
/// Periods kept in a report; more are counted but not listed.
pub const MAX_SPANS: usize = 200;
/// Report files larger than this aren't read.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

const SPAN_KINDS: [SpanKind; 4] = [
    SpanKind::Panic,
    SpanKind::Paused,
    SpanKind::ProtectionOff,
    SpanKind::FailSafe,
];

/// What viewers were shown instead of the screen as usual, right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flags {
    pub panic: bool,
    pub paused: bool,
    pub protection_off: bool,
    /// Veil fell behind or part of it stopped (`Status.failsafe`).
    pub fail_safe: bool,
}

impl Flags {
    fn get(self, kind: SpanKind) -> bool {
        match kind {
            SpanKind::Panic => self.panic,
            SpanKind::Paused => self.paused,
            SpanKind::ProtectionOff => self.protection_off,
            SpanKind::FailSafe => self.fail_safe,
        }
    }
}

/// An evaluation that follows an OCR result: when the frame Veil read was
/// captured, and what the stream showed when the result came in.
#[derive(Debug, Clone, Copy)]
pub struct OcrCatch<'a> {
    /// Engine-clock capture time of the frame that was read.
    pub read_ms: u64,
    /// It was read because its content changed (not a recheck or refresh,
    /// whose things may have been on screen for a while).
    pub changed: bool,
    /// The stream delay in use when the result came in.
    pub holdback_ms: u32,
    /// Areas covered as "checking" in the snapshot before this one.
    pub pending: &'a [Rect],
    /// Viewers weren't seeing the screen anyway (panic, pause, a frozen or
    /// black fail-safe): nothing can have been late.
    pub held: bool,
}

/// How one newly hidden thing was caught.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catch {
    HeldBack,
    WhileChecking,
    /// Up to this many ms past the hold-back.
    Late(u64),
}

/// Classify a thing first covered at `covered_ms` (see the module docs).
/// `None` when the timing says nothing: not read from changed content, or
/// the stream was held anyway.
pub fn classify(region: &Region, covered_ms: u64, catch: &OcrCatch<'_>) -> Option<Catch> {
    if region.source != CandidateSource::Ocr || !catch.changed || catch.held {
        return None;
    }
    let deadline = catch.read_ms.saturating_add(u64::from(catch.holdback_ms));
    if covered_ms <= deadline {
        Some(Catch::HeldBack)
    } else if catch.pending.iter().any(|p| p.contains(&region.rect)) {
        Some(Catch::WhileChecking)
    } else {
        Some(Catch::Late(covered_ms - deadline))
    }
}

/// One protected stream, as it happens.
#[derive(Debug, Clone)]
pub struct ReportBuilder {
    id: String,
    session_id: String,
    kind: StreamKind,
    /// Engine clock at the start, and the wall clock then.
    start_ms: u64,
    started_at: u64,
    strictness: Strictness,
    holdback_ms: u32,
    max_delay_ms: Option<u32>,
    /// The longest stream delay seen in use.
    peak_delay_ms: u32,
    hidden_total: u32,
    by_category: BTreeMap<Category, u32>,
    peak_hidden: u32,
    buckets: Vec<TimelineBucket>,
    near: NearMisses,
    spans: Vec<ReportSpan>,
    spans_dropped: u32,
    /// When each open period started (engine clock), by `SPAN_KINDS` index.
    open: [Option<u64>; 4],
    /// The capture's cumulative "checking" time last seen.
    checking_seen: u64,
}

/// The settings a report notes.
#[derive(Debug, Clone, Copy)]
pub struct ReportStart<'a> {
    pub session_id: &'a str,
    pub kind: StreamKind,
    /// Engine clock and wall clock (Unix ms) now.
    pub now_ms: u64,
    pub unix_ms: u64,
    pub strictness: Strictness,
    pub holdback_ms: u32,
    /// The adaptive delay's ceiling, or `None` for a fixed delay.
    pub max_delay_ms: Option<u32>,
    /// The capture's cumulative "checking" time now.
    pub checking_ms: u64,
}

impl ReportBuilder {
    pub fn new(s: ReportStart<'_>) -> Self {
        Self {
            id: report_id(s.unix_ms, s.session_id),
            session_id: s.session_id.to_string(),
            kind: s.kind,
            start_ms: s.now_ms,
            started_at: s.unix_ms,
            strictness: s.strictness,
            holdback_ms: s.holdback_ms,
            max_delay_ms: s.max_delay_ms,
            peak_delay_ms: s.holdback_ms,
            hidden_total: 0,
            by_category: BTreeMap::new(),
            peak_hidden: 0,
            buckets: Vec::new(),
            near: NearMisses::default(),
            spans: Vec::new(),
            spans_dropped: 0,
            open: [None; 4],
            checking_seen: s.checking_ms,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn bucket(&mut self, now_ms: u64) -> &mut TimelineBucket {
        let i = (now_ms.saturating_sub(self.start_ms) / BASE_BUCKET_MS) as usize;
        let i = i.min(MAX_BASE_BUCKETS - 1);
        if self.buckets.len() <= i {
            self.buckets.resize_with(i + 1, TimelineBucket::default);
        }
        &mut self.buckets[i]
    }

    /// Things that started being hidden in this evaluation (`new`), and how
    /// many are hidden now. `catch` is set when the evaluation follows an
    /// OCR result.
    pub fn hidden(
        &mut self,
        now_ms: u64,
        new: &[Region],
        catch: Option<&OcrCatch<'_>>,
        hidden_now: u32,
    ) {
        self.peak_hidden = self.peak_hidden.max(hidden_now);
        for r in new {
            if !r.category.counts_as_hidden() {
                continue;
            }
            self.hidden_total = self.hidden_total.saturating_add(1);
            bump(&mut self.by_category, r.category);
            let caught = catch.and_then(|c| classify(r, now_ms, c));
            let near = &mut self.near;
            match caught {
                Some(Catch::HeldBack) => {
                    near.held_back = near.held_back.saturating_add(1);
                    bump(&mut near.held_back_by_category, r.category);
                }
                Some(Catch::WhileChecking) => {
                    near.while_checking = near.while_checking.saturating_add(1);
                }
                Some(Catch::Late(ms)) => {
                    near.late = near.late.saturating_add(1);
                    bump(&mut near.late_by_category, r.category);
                    near.late_max_ms = near.late_max_ms.max(clamp_u32(ms));
                }
                None => {}
            }
            let b = self.bucket(now_ms);
            bump(&mut b.hidden, r.category);
            match caught {
                Some(Catch::HeldBack) => b.held_back = b.held_back.saturating_add(1),
                Some(Catch::Late(_)) => b.late = b.late.saturating_add(1),
                _ => {}
            }
        }
    }

    /// The capture's cumulative time with a "checking" cover on the stream
    /// (`PipelineStats::checking_ms`). A smaller value means a new pipeline.
    /// The stream delay in use now.
    pub fn delay(&mut self, delay_ms: u32) {
        self.peak_delay_ms = self.peak_delay_ms.max(delay_ms);
    }

    pub fn checking(&mut self, now_ms: u64, total_ms: u64) {
        let delta = if total_ms >= self.checking_seen {
            total_ms - self.checking_seen
        } else {
            total_ms
        };
        self.checking_seen = total_ms;
        if delta == 0 {
            return;
        }
        self.near.checking_ms = self.near.checking_ms.saturating_add(delta);
        let b = self.bucket(now_ms);
        b.checking_ms = b.checking_ms.saturating_add(clamp_u32(delta));
    }

    /// What the stream shows now: opens and closes periods.
    pub fn flags(&mut self, now_ms: u64, flags: Flags) {
        for (i, kind) in SPAN_KINDS.into_iter().enumerate() {
            match (self.open[i], flags.get(kind)) {
                (None, true) => {
                    self.open[i] = Some(now_ms);
                    let e = self.episodes(kind);
                    e.count = e.count.saturating_add(1);
                }
                (Some(start), false) => {
                    self.open[i] = None;
                    self.close_span(kind, start, now_ms);
                }
                _ => {}
            }
        }
    }

    fn episodes(&mut self, kind: SpanKind) -> &mut Episodes {
        match kind {
            SpanKind::Panic => &mut self.near.panic,
            SpanKind::Paused => &mut self.near.paused,
            SpanKind::ProtectionOff => &mut self.near.protection_off,
            SpanKind::FailSafe => &mut self.near.fail_safe,
        }
    }

    fn close_span(&mut self, kind: SpanKind, start: u64, end: u64) {
        let duration_ms = end.saturating_sub(start);
        let e = self.episodes(kind);
        e.total_ms = e.total_ms.saturating_add(duration_ms);
        if self.spans.len() < MAX_SPANS {
            self.spans.push(ReportSpan {
                kind,
                start_ms: start.saturating_sub(self.start_ms),
                duration_ms,
            });
        } else {
            self.spans_dropped = self.spans_dropped.saturating_add(1);
        }
    }

    /// The user revealed a thing of this kind (click to reveal).
    pub fn reveal(&mut self, category: Category) {
        self.near.reveals = self.near.reveals.saturating_add(1);
        bump(&mut self.near.reveals_by_category, category);
    }

    /// The stream ended at `now_ms` (engine clock).
    pub fn finish(mut self, now_ms: u64) -> StreamReport {
        let end = now_ms.max(self.start_ms);
        for (i, kind) in SPAN_KINDS.into_iter().enumerate() {
            if let Some(start) = self.open[i].take() {
                self.close_span(kind, start, end);
            }
        }
        self.spans.sort_by_key(|s| s.start_ms);
        let duration_ms = end - self.start_ms;
        StreamReport {
            version: REPORT_VERSION,
            id: self.id,
            session_id: self.session_id,
            session_kind: self.kind,
            started_at: self.started_at,
            // Measured on the engine clock: a wall clock change mid-stream
            // doesn't stretch the report.
            ended_at: self.started_at.saturating_add(duration_ms),
            duration_ms,
            strictness: self.strictness,
            holdback_ms: self.holdback_ms,
            max_delay_ms: self.max_delay_ms,
            peak_delay_ms: self.max_delay_ms.map(|_| self.peak_delay_ms),
            hidden_total: self.hidden_total,
            by_category: self.by_category,
            peak_hidden: self.peak_hidden,
            timeline: coarse_timeline(self.buckets, duration_ms),
            near_misses: self.near,
            spans: self.spans,
            spans_dropped: self.spans_dropped,
        }
    }
}

fn bump<K: Ord>(map: &mut BTreeMap<K, u32>, key: K) {
    let v = map.entry(key).or_insert(0);
    *v = v.saturating_add(1);
}

fn clamp_u32(v: u64) -> u32 {
    v.min(u64::from(u32::MAX)) as u32
}

/// The slice length a finished timeline of this long uses.
pub fn bucket_ms_for(duration_ms: u64) -> u64 {
    let base = duration_ms.div_ceil(BASE_BUCKET_MS).max(1);
    let max = MAX_BUCKETS as u64;
    for step in BUCKET_STEPS {
        if base.div_ceil(step) <= max {
            return step * BASE_BUCKET_MS;
        }
    }
    let hours = base.div_ceil(360).div_ceil(max).max(1);
    hours * 360 * BASE_BUCKET_MS
}

/// Merge base slices into the slices `bucket_ms_for` picks, covering the
/// whole stream (empty slices included).
fn coarse_timeline(base: Vec<TimelineBucket>, duration_ms: u64) -> Timeline {
    let bucket_ms = bucket_ms_for(duration_ms);
    let per = (bucket_ms / BASE_BUCKET_MS) as usize;
    let count = (duration_ms.div_ceil(bucket_ms).max(1) as usize).max(base.len().div_ceil(per));
    let mut buckets = vec![TimelineBucket::default(); count];
    for (i, b) in base.into_iter().enumerate() {
        let out = &mut buckets[(i / per).min(count - 1)];
        for (c, n) in b.hidden {
            let v = out.hidden.entry(c).or_insert(0);
            *v = v.saturating_add(n);
        }
        out.held_back = out.held_back.saturating_add(b.held_back);
        out.late = out.late.saturating_add(b.late);
        out.checking_ms = out.checking_ms.saturating_add(b.checking_ms);
    }
    Timeline { bucket_ms, buckets }
}

/// `<startedAt>-<sessionId>`: sorts by time, safe as a file name.
pub fn report_id(started_at: u64, session_id: &str) -> String {
    let session: String = session_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase();
    let session = if session.is_empty() {
        "0".to_string()
    } else {
        session
    };
    format!("{started_at}-{session}")
}

/// Is this a report id the engine could have made? Anything else is never
/// turned into a path.
pub fn valid_id(id: &str) -> bool {
    let Some((time, session)) = id.split_once('-') else {
        return false;
    };
    (1..=20).contains(&time.len())
        && time.bytes().all(|b| b.is_ascii_digit())
        && (1..=32).contains(&session.len())
        && session
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Add a finished stream to the lifetime counter.
pub fn add_to_lifetime(l: &mut LifetimeStats, r: &StreamReport) {
    l.hidden_total = l.hidden_total.saturating_add(u64::from(r.hidden_total));
    for (c, n) in &r.by_category {
        let v = l.by_category.entry(*c).or_insert(0);
        *v = v.saturating_add(u64::from(*n));
    }
    l.held_back = l
        .held_back
        .saturating_add(u64::from(r.near_misses.held_back));
    l.streams = l.streams.saturating_add(1);
    l.protected_ms = l.protected_ms.saturating_add(r.duration_ms);
    l.since.get_or_insert(r.started_at);
}

/// Reports and the lifetime counter on disk.
#[derive(Debug, Clone)]
pub struct ReportStore {
    dir: PathBuf,
    lifetime: PathBuf,
}

/// A store failure, by kind only (never a path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreError(pub io::ErrorKind);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self(e.kind())
    }
}

impl ReportStore {
    pub fn new(dir: impl Into<PathBuf>, lifetime: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            lifetime: lifetime.into(),
        }
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        valid_id(id).then(|| self.dir.join(format!("{id}.json")))
    }

    /// Ids of the reports on disk, newest first.
    fn ids(&self) -> io::Result<Vec<String>> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids: Vec<(u64, String)> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name.strip_suffix(".json")?;
                if !valid_id(id) {
                    return None;
                }
                let time = id.split('-').next()?.parse().ok()?;
                Some((time, id.to_string()))
            })
            .collect();
        ids.sort_by(|a, b| b.cmp(a));
        Ok(ids.into_iter().map(|(_, id)| id).collect())
    }

    /// Save a report, then keep only the newest `keep`.
    pub fn save(&self, report: &StreamReport, keep: u32) -> Result<(), StoreError> {
        let path = self
            .path(&report.id)
            .ok_or(StoreError(io::ErrorKind::InvalidInput))?;
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec_pretty(report)
            .map_err(|_| StoreError(io::ErrorKind::InvalidData))?;
        write_atomic(&path, &json)?;
        self.prune(keep)?;
        Ok(())
    }

    /// Delete all but the newest `keep` reports. Returns how many went.
    pub fn prune(&self, keep: u32) -> Result<u32, StoreError> {
        let mut removed = 0;
        for id in self.ids()?.into_iter().skip(keep as usize) {
            if let Some(p) = self.path(&id) {
                std::fs::remove_file(p)?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// One report; `None` when there's no such report or it can't be read.
    pub fn get(&self, id: &str) -> Option<StreamReport> {
        let path = self.path(id)?;
        read_json(&path)
    }

    /// Every readable report's summary, newest first. Files that can't be
    /// read are skipped (and left alone).
    pub fn list(&self) -> Result<Vec<ReportSummary>, StoreError> {
        Ok(self
            .ids()?
            .iter()
            .filter_map(|id| {
                let r: Option<StreamReport> = self.path(id).and_then(|p| read_json(&p));
                if r.is_none() {
                    tracing::debug!("an unreadable stream report was skipped");
                }
                r
            })
            .map(|r| r.summary())
            .collect())
    }

    /// Delete one report. False when it wasn't there.
    pub fn delete(&self, id: &str) -> Result<bool, StoreError> {
        let Some(path) = self.path(id) else {
            return Ok(false);
        };
        match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Delete every report. Returns how many went.
    pub fn clear(&self) -> Result<u32, StoreError> {
        self.prune(0)
    }

    /// The lifetime counter (zero when there's none yet or it can't be read).
    pub fn lifetime(&self) -> LifetimeStats {
        read_json(&self.lifetime).unwrap_or_default()
    }

    pub fn save_lifetime(&self, l: &LifetimeStats) -> Result<(), StoreError> {
        if let Some(dir) = self.lifetime.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json =
            serde_json::to_vec_pretty(l).map_err(|_| StoreError(io::ErrorKind::InvalidData))?;
        write_atomic(&self.lifetime, &json)?;
        Ok(())
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Write a temp file next to `path`, then rename it over `path`.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn region(category: Category, source: CandidateSource, rect: Rect) -> Region {
        Region {
            rect,
            category,
            source,
            window: Some(1),
        }
    }

    fn start_args(now_ms: u64) -> ReportStart<'static> {
        ReportStart {
            session_id: "00ab12cd",
            kind: StreamKind::GuildVoice,
            now_ms,
            unix_ms: 1_765_000_000_000,
            strictness: Strictness::Balanced,
            holdback_ms: 100,
            max_delay_ms: None,
            checking_ms: 500,
        }
    }

    fn start(now_ms: u64) -> ReportBuilder {
        ReportBuilder::new(start_args(now_ms))
    }

    fn catch(read_ms: u64, pending: &[Rect]) -> OcrCatch<'_> {
        OcrCatch {
            read_ms,
            changed: true,
            holdback_ms: 100,
            pending,
            held: false,
        }
    }

    #[test]
    fn the_adaptive_delay_is_noted() {
        let mut fixed = start(0);
        fixed.delay(250);
        let r = fixed.finish(1_000);
        assert_eq!((r.max_delay_ms, r.peak_delay_ms), (None, None));

        let mut b = ReportBuilder::new(ReportStart {
            max_delay_ms: Some(400),
            ..start_args(0)
        });
        let r = b.clone().finish(1_000);
        assert_eq!(r.peak_delay_ms, Some(100), "never below the shortest");
        b.delay(240);
        b.delay(180);
        let r = b.finish(2_000);
        assert_eq!((r.max_delay_ms, r.peak_delay_ms), (Some(400), Some(240)));
    }

    #[test]
    fn near_misses_are_classified_by_the_hold_back() {
        let email = region(
            Category::Email,
            CandidateSource::Ocr,
            Rect::new(10, 10, 50, 10),
        );
        let pending = [Rect::new(0, 0, 100, 100)];
        // Covered 80 ms after the frame was captured: within 100 ms.
        assert_eq!(
            classify(&email, 1_080, &catch(1_000, &[])),
            Some(Catch::HeldBack)
        );
        assert_eq!(
            classify(&email, 1_100, &catch(1_000, &[])),
            Some(Catch::HeldBack),
            "exactly at the deadline still made it"
        );
        // Past it, inside a "checking" cover.
        assert_eq!(
            classify(&email, 1_300, &catch(1_000, &pending)),
            Some(Catch::WhileChecking)
        );
        // Past it, in the open: up to 200 ms late.
        assert_eq!(
            classify(&email, 1_300, &catch(1_000, &[Rect::new(0, 0, 30, 30)])),
            Some(Catch::Late(200))
        );
        // Not from changed content, held anyway, or not read from pixels.
        let mut c = catch(1_000, &[]);
        c.changed = false;
        assert_eq!(classify(&email, 1_300, &c), None);
        let mut c = catch(1_000, &[]);
        c.held = true;
        assert_eq!(classify(&email, 1_300, &c), None);
        let window = region(
            Category::PasswordManager,
            CandidateSource::Window,
            Rect::new(0, 0, 10, 10),
        );
        assert_eq!(classify(&window, 1_050, &catch(1_000, &[])), None);
    }

    #[test]
    fn builds_counts_timeline_and_near_misses() {
        let mut b = start(10_000);
        let email = region(
            Category::Email,
            CandidateSource::Ocr,
            Rect::new(0, 0, 50, 10),
        );
        let phone = region(
            Category::Phone,
            CandidateSource::Ocr,
            Rect::new(0, 20, 50, 10),
        );
        let manager = region(
            Category::PasswordManager,
            CandidateSource::Window,
            Rect::new(200, 0, 400, 400),
        );
        let checking = region(
            Category::Unverified,
            CandidateSource::Window,
            Rect::new(0, 0, 9, 9),
        );
        // At 5 s: an email caught in the hold-back and a window cover.
        b.hidden(
            15_000,
            &[email.clone(), manager, checking],
            Some(&catch(14_950, &[])),
            3,
        );
        // At 75 s: a phone number 300 ms late.
        b.hidden(85_000, &[phone], Some(&catch(84_600, &[])), 2);
        b.checking(20_000, 900);
        b.reveal(Category::Email);
        let r = b.finish(130_000);

        assert_eq!(r.id, "1765000000000-00ab12cd");
        assert_eq!(r.session_id, "00ab12cd");
        assert_eq!(r.duration_ms, 120_000);
        assert_eq!(r.ended_at, 1_765_000_120_000);
        assert_eq!(r.hidden_total, 3, "checking covers aren't counted");
        assert_eq!(r.by_category.get(&Category::Email), Some(&1));
        assert_eq!(r.by_category.get(&Category::PasswordManager), Some(&1));
        assert_eq!(r.by_category.values().sum::<u32>(), r.hidden_total);
        assert_eq!(r.peak_hidden, 3);
        let n = &r.near_misses;
        assert_eq!((n.held_back, n.while_checking, n.late), (1, 0, 1));
        assert_eq!(n.late_max_ms, 300);
        assert_eq!(n.late_by_category.get(&Category::Phone), Some(&1));
        assert_eq!(n.checking_ms, 400, "only what accrued since the start");
        assert_eq!(n.reveals, 1);
        // 2 minutes: 10-second slices fit.
        assert_eq!(r.timeline.bucket_ms, 10_000);
        assert_eq!(r.timeline.buckets.len(), 12);
        assert_eq!(r.timeline.buckets[0].held_back, 1);
        assert_eq!(r.timeline.buckets[0].hidden.len(), 2);
        assert_eq!(r.timeline.buckets[0].checking_ms, 0);
        assert_eq!(r.timeline.buckets[1].checking_ms, 400);
        assert_eq!(r.timeline.buckets[7].late, 1);
        let s = r.summary();
        assert_eq!((s.hidden_total, s.held_back, s.late), (3, 1, 1));
    }

    #[test]
    fn periods_open_and_close_and_end_with_the_stream() {
        let mut b = start(0);
        let off = Flags::default();
        b.flags(1_000, Flags { panic: true, ..off });
        b.flags(1_050, Flags { panic: true, ..off }); // still on
        b.flags(4_000, off);
        b.flags(
            5_000,
            Flags {
                paused: true,
                protection_off: true,
                ..off
            },
        );
        b.flags(
            6_000,
            Flags {
                protection_off: true,
                ..off
            },
        );
        b.flags(
            7_000,
            Flags {
                protection_off: true,
                fail_safe: true,
                ..off
            },
        );
        let r = b.finish(10_000);
        let n = &r.near_misses;
        assert_eq!(
            n.panic,
            Episodes {
                count: 1,
                total_ms: 3_000
            }
        );
        assert_eq!(
            n.paused,
            Episodes {
                count: 1,
                total_ms: 1_000
            }
        );
        assert_eq!(
            n.protection_off,
            Episodes {
                count: 1,
                total_ms: 5_000
            },
            "closed at the end"
        );
        assert_eq!(
            n.fail_safe,
            Episodes {
                count: 1,
                total_ms: 3_000
            }
        );
        let kinds: Vec<(SpanKind, u64, u64)> = r
            .spans
            .iter()
            .map(|s| (s.kind, s.start_ms, s.duration_ms))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (SpanKind::Panic, 1_000, 3_000),
                (SpanKind::Paused, 5_000, 1_000),
                (SpanKind::ProtectionOff, 5_000, 5_000),
                (SpanKind::FailSafe, 7_000, 3_000),
            ]
        );
    }

    #[test]
    fn spans_are_capped_but_still_counted() {
        let mut b = start(0);
        let off = Flags::default();
        for i in 0..(MAX_SPANS as u64 + 5) {
            b.flags(i * 10, Flags { panic: true, ..off });
            b.flags(i * 10 + 5, off);
        }
        let r = b.finish(10_000);
        assert_eq!(r.spans.len(), MAX_SPANS);
        assert_eq!(r.spans_dropped, 5);
        assert_eq!(r.near_misses.panic.count, MAX_SPANS as u32 + 5);
        assert_eq!(r.near_misses.panic.total_ms, (MAX_SPANS as u64 + 5) * 5);
    }

    #[test]
    fn checking_time_survives_a_new_pipeline() {
        let mut b = start(0);
        b.checking(1_000, 700);
        b.checking(2_000, 50); // a new pipeline started counting from zero
        b.checking(3_000, 80);
        assert_eq!(b.finish(4_000).near_misses.checking_ms, 200 + 50 + 30);
    }

    #[test]
    fn long_streams_get_coarser_slices() {
        assert_eq!(bucket_ms_for(0), 10_000);
        assert_eq!(bucket_ms_for(20 * 60_000), 10_000);
        assert_eq!(bucket_ms_for(20 * 60_000 + 1), 30_000);
        assert_eq!(bucket_ms_for(2 * 3_600_000), 60_000);
        assert_eq!(bucket_ms_for(3 * 3_600_000), 120_000);
        assert_eq!(bucket_ms_for(24 * 3_600_000), 900_000);
        assert_eq!(bucket_ms_for(500 * 3_600_000), 5 * 3_600_000);
        for h in [1u64, 2, 5, 9, 30, 200] {
            let ms = bucket_ms_for(h * 3_600_000);
            assert!((h * 3_600_000).div_ceil(ms) <= MAX_BUCKETS as u64, "{h} h");
        }

        let mut b = start(0);
        let email = region(Category::Email, CandidateSource::Ocr, Rect::new(0, 0, 5, 5));
        for minute in 0..180u64 {
            b.hidden(minute * 60_000 + 1, std::slice::from_ref(&email), None, 1);
        }
        let r = b.finish(3 * 3_600_000);
        assert_eq!(r.timeline.bucket_ms, 120_000);
        assert_eq!(r.timeline.buckets.len(), 90);
        let total: u32 = r
            .timeline
            .buckets
            .iter()
            .flat_map(|b| b.hidden.values())
            .sum();
        assert_eq!(total, 180, "merging keeps every count");
        assert_eq!(r.timeline.buckets[0].hidden[&Category::Email], 2);
    }

    #[test]
    fn an_empty_or_instant_stream_still_has_one_slice() {
        let r = start(500).finish(400);
        assert_eq!(r.duration_ms, 0);
        assert_eq!(r.timeline.buckets.len(), 1);
        assert_eq!(r.hidden_total, 0);
    }

    #[test]
    fn ids_are_safe_file_names() {
        assert_eq!(report_id(17, "00AB-cd/../x"), "17-00abcd");
        assert_eq!(report_id(17, "///"), "17-0");
        assert!(valid_id("1765000000000-00ab12cd"));
        for bad in [
            "",
            "-",
            "1765-",
            "-ab",
            "1765-xyz",
            "17..-ab",
            "1765-ab/..",
            "..\\1765-ab",
            "1765-AB",
            "123456789012345678901-ab",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    fn report_at(started_at: u64, hidden: u32) -> StreamReport {
        let mut b = ReportBuilder::new(ReportStart {
            session_id: &format!("{started_at:x}"),
            kind: StreamKind::Standalone,
            now_ms: 0,
            unix_ms: started_at,
            strictness: Strictness::Paranoid,
            holdback_ms: 200,
            max_delay_ms: None,
            checking_ms: 0,
        });
        let email = region(Category::Email, CandidateSource::Ocr, Rect::new(0, 0, 5, 5));
        for i in 0..hidden {
            b.hidden(u64::from(i), std::slice::from_ref(&email), None, 1);
        }
        b.finish(60_000)
    }

    #[test]
    fn store_keeps_the_newest_and_lists_newest_first() {
        let dir = TempDir::new();
        let store = ReportStore::new(dir.path().join("reports"), dir.path().join("lifetime.json"));
        assert!(store.list().unwrap().is_empty(), "no folder yet is fine");
        for (i, t) in [1_000u64, 3_000, 2_000, 4_000].into_iter().enumerate() {
            store.save(&report_at(t, i as u32), 3).unwrap();
        }
        let list = store.list().unwrap();
        let starts: Vec<u64> = list.iter().map(|s| s.started_at).collect();
        assert_eq!(starts, vec![4_000, 3_000, 2_000], "the oldest went");
        assert_eq!(list[0].hidden_total, 3);

        let got = store.get(&list[1].id).unwrap();
        assert_eq!(got.started_at, 3_000);
        assert_eq!(got.strictness, Strictness::Paranoid);
        assert!(store.get("1000-3e8").is_none(), "pruned");
        assert!(store.get("../lifetime").is_none());

        // Lower the limit: prune.
        assert_eq!(store.prune(1).unwrap(), 2);
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(store.delete(&list[0].id).unwrap());
        assert!(!store.delete(&list[0].id).unwrap(), "already gone");
        assert!(!store.delete("not an id").unwrap());

        for t in [10u64, 20, 30] {
            store.save(&report_at(t, 0), 50).unwrap();
        }
        assert_eq!(store.clear().unwrap(), 3);
        assert!(store.list().unwrap().is_empty());
        // No temp files left behind.
        let left: Vec<_> = std::fs::read_dir(dir.path().join("reports"))
            .unwrap()
            .collect();
        assert!(left.is_empty());
    }

    #[test]
    fn unreadable_and_foreign_files_are_left_alone() {
        let dir = TempDir::new();
        let reports = dir.path().join("reports");
        let store = ReportStore::new(&reports, dir.path().join("lifetime.json"));
        store.save(&report_at(5_000, 1), 10).unwrap();
        std::fs::write(reports.join("6000-ab.json"), b"{not json").unwrap();
        std::fs::write(reports.join("notes.txt"), b"mine").unwrap();
        std::fs::write(reports.join("x.json"), b"{}").unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].started_at, 5_000);
        // Clearing removes reports only (a broken one included).
        assert_eq!(store.clear().unwrap(), 2);
        assert!(reports.join("notes.txt").exists());
        assert!(reports.join("x.json").exists());
    }

    #[test]
    fn lifetime_adds_up_and_starts_at_the_first_stream() {
        let dir = TempDir::new();
        let store = ReportStore::new(dir.path().join("reports"), dir.path().join("lifetime.json"));
        let mut l = store.lifetime();
        assert_eq!(l, LifetimeStats::default());
        let a = report_at(7_000, 2);
        let b = report_at(9_000, 3);
        add_to_lifetime(&mut l, &a);
        add_to_lifetime(&mut l, &b);
        assert_eq!(l.hidden_total, 5);
        assert_eq!(l.by_category.get(&Category::Email), Some(&5));
        assert_eq!(l.streams, 2);
        assert_eq!(l.protected_ms, 120_000);
        assert_eq!(l.since, Some(7_000));
        store.save_lifetime(&l).unwrap();
        assert_eq!(store.lifetime(), l);
        // A broken file reads as zero rather than failing.
        std::fs::write(dir.path().join("lifetime.json"), b"garbage").unwrap();
        assert_eq!(store.lifetime(), LifetimeStats::default());
    }

    #[test]
    fn reports_hold_no_content() {
        // The whole report is kinds, counts and times: its JSON has no
        // free text besides the id.
        let r = report_at(1_000, 2);
        let v = serde_json::to_value(&r).unwrap();
        fn strings(v: &serde_json::Value, out: &mut Vec<String>) {
            match v {
                serde_json::Value::String(s) => out.push(s.clone()),
                serde_json::Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
                serde_json::Value::Object(o) => o.values().for_each(|x| strings(x, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        strings(&v, &mut found);
        found.sort();
        assert_eq!(found, vec!["1000-3e8", "3e8", "paranoid", "standalone"]);
    }
}
