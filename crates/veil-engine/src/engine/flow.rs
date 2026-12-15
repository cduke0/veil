//! Orchestration: sensing and capture input → scene → policy → pipeline,
//! plus the watchdog tick (heartbeats, status events, outside config edits,
//! health changes).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use veil_capture::{PickOutcome, PipelineEvent};
use veil_core::config::NotSureMode;
use veil_core::frame::{AnalysisFrame, AnalysisKind};
use veil_core::policy::SpotlightTarget;
use veil_core::scene::{FrameId, ManualHide, WindowKind};
use veil_protocol::{Event, NoticeLevel, PickResult, RevealOutcome, RevealResult, SpotlightResult};
use veil_sense::SenseUpdate;

use super::{
    ANALYSIS_LOG, AnalysisNote, Engine, Inner, PickPurpose, Receivers, spotlight_kind,
    spotlight_now, spotlight_settled, status_key,
};
use crate::components::FramePipeline;
use crate::scene::{self, EvalContext, RevealPick};
use crate::session::Phase;
use crate::watchdog::{Beats, WatchEvent};

/// How often crashed or missing sensing is restarted.
const SENSE_RESTART_MS: u64 = 5_000;
const SENSE_RETRY_MS: u64 = 30_000;
/// Watchdog thread period.
const TICK_MS: u64 = 50;
/// How often work counters are logged (target `veil_perf`, debug level).
const PERF_LOG_MS: u64 = 1_000;
/// How often Windows' app mode is read while capturing with
/// `style.matchTheme` on.
const SCHEME_POLL_MS: u64 = 2_000;

impl Engine {
    pub(super) fn orchestrator_loop(self: Arc<Self>, rx: Receivers) {
        let no_frames = crossbeam_channel::never::<AnalysisFrame>();
        while !self.is_shutting_down() {
            let step = catch_unwind(AssertUnwindSafe(|| {
                let (capturing, ready) = {
                    let inner = self.inner.lock();
                    (inner.session.phase.capturing(), takes_frames(&inner))
                };
                let timeout = Duration::from_millis(if capturing { 5 } else { 100 });
                let frames = if ready { &rx.analysis } else { &no_frames };
                crossbeam_channel::select! {
                    recv(rx.sense) -> m => if let Ok(u) = m { self.on_sense_update(u) },
                    recv(rx.events) -> m => if let Ok(e) = m { self.on_pipeline_event(e) },
                    recv(frames) -> m => if let Ok(f) = m { self.on_analysis(f) },
                    default(timeout) => {}
                }
                self.maybe_evaluate();
            }));
            if step.is_err() {
                self.crash_failclosed("orchestrator");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    pub(super) fn watchdog_loop(self: Arc<Self>) {
        while !self.is_shutting_down() {
            if catch_unwind(AssertUnwindSafe(|| self.tick())).is_err() {
                self.crash_failclosed("watchdog");
            }
            std::thread::sleep(Duration::from_millis(TICK_MS));
        }
    }

    /// Drain queued component input and run one watchdog tick, on the calling
    /// thread. Tests drive the engine with this instead of the threads.
    pub fn pump(&self) {
        {
            let rx = self.rx.lock();
            if let Some(rx) = rx.as_ref() {
                while let Ok(u) = rx.sense.try_recv() {
                    self.on_sense_update(u);
                }
                while let Ok(e) = rx.events.try_recv() {
                    self.on_pipeline_event(e);
                }
                loop {
                    let ready = takes_frames(&self.inner.lock());
                    if !ready {
                        break;
                    }
                    match rx.analysis.try_recv() {
                        Ok(f) => self.on_analysis(f),
                        Err(_) => break,
                    }
                }
            }
        }
        self.maybe_evaluate();
        self.tick();
    }

    pub(super) fn on_sense_update(&self, update: SenseUpdate) {
        let mut inner = self.inner.lock();
        let frame = self.latest_frame(&inner);
        match update {
            SenseUpdate::Windows(list) => {
                inner.scene.set_windows(list, frame);
                inner.windows_seq = inner.windows_seq.wrapping_add(1);
                // Discord windows may have moved: re-map their DOM regions.
                for hwnd in inner.scene.dom_windows() {
                    let origin = self.platform.client_origin(hwnd);
                    inner.scene.set_dom_origin(hwnd, origin, frame);
                }
                // And browser pages (and what's above them).
                self.browser_windows_changed(&mut inner);
            }
            SenseUpdate::Live { source, candidates } => {
                inner.scene.set_live(source, candidates, frame);
            }
            SenseUpdate::Ocr {
                frame: analyzed_frame,
                analyzed,
                candidates,
            } => {
                tracing::trace!(
                    frame = analyzed_frame,
                    rects = analyzed.len(),
                    found = candidates.len(),
                    "OCR result"
                );
                // Land the result where its content is now (see "Motion" in
                // scene.rs).
                match inner.pipeline.clone() {
                    Some(p) => {
                        let ended = self.end_changed_reveals(&mut inner, &*p);
                        if ended > 0 {
                            tracing::info!(ended, "revealed things changed; covered again");
                        }
                        Self::follow_motion(&mut inner, &*p, analyzed_frame);
                        let now = inner.scene.motion_at();
                        let span = if analyzed_frame < now {
                            p.motion_span(analyzed_frame, now)
                        } else {
                            Default::default()
                        };
                        inner
                            .scene
                            .apply_ocr_moved(analyzed_frame, &analyzed, candidates, &span);
                    }
                    None => inner.scene.apply_ocr(analyzed_frame, &analyzed, candidates),
                }
                // Regions first, then "verified": the pipeline must never see
                // tiles as checked before it has the regions that cover what
                // the check found. The stream report learns when the frame
                // that was read was captured.
                inner.ocr_read = inner
                    .analysis_log
                    .iter()
                    .rev()
                    .find(|n| n.frame == analyzed_frame)
                    .copied();
                self.evaluate_locked(&mut inner, true);
                inner.ocr_read = None;
                if let Some(p) = &inner.pipeline {
                    p.mark_verified(analyzed_frame, &analyzed);
                }
            }
            SenseUpdate::Health(checks) => {
                inner.sense_checks = checks;
            }
            SenseUpdate::Game(game) => {
                if inner.game == game {
                    return;
                }
                tracing::info!(in_front = game.is_some(), "game in front changed");
                inner.game = game;
                // Highlights pause or come back, and the game's picture gets
                // its pace (or loses it).
                self.sync_pipeline(&inner);
                self.sync_paced(&mut inner);
                self.publish_status(&mut inner);
            }
            SenseUpdate::SeeThrough(list) => {
                inner.scene.set_see_through(list, frame);
                self.browser_windows_changed(&mut inner);
            }
            SenseUpdate::VeilWindows(layers) => {
                // Straight through: only the overlay on the user's screen
                // uses it, and it should keep up with Veil's windows.
                if let Some(p) = &inner.pipeline {
                    p.set_veil_windows(layers.clone());
                }
                inner.veil_windows = layers;
            }
            SenseUpdate::ReadAgain(areas) => {
                // A QR code seen in part: one more look at the area, whole.
                // Its finders are covered meanwhile (the Ocr update before
                // this one).
                if let Some(p) = &inner.pipeline {
                    p.read_again(areas);
                }
            }
        }
    }

    /// Cumulative work counters of capture and sensing, for performance
    /// diagnostics (`--log-level info,veil_perf=debug`). Counts only.
    fn log_perf(&self, inner: &Inner) {
        let w = inner.pipeline_stats.work;
        let s = inner
            .sense
            .as_ref()
            .and_then(|s| s.stats())
            .unwrap_or_default();
        tracing::debug!(
            target: "veil_perf",
            loops = w.loops,
            frames = w.frames,
            skipped = w.frames_skipped,
            composed = w.composed,
            presents = w.presents,
            overlay = w.overlay_draws,
            an_changed = w.analysis_frames[0],
            an_recheck = w.analysis_frames[1],
            an_refresh = w.analysis_frames[2],
            an_px_changed = w.analysis_pixels[0],
            an_px_recheck = w.analysis_pixels[1],
            an_px_refresh = w.analysis_pixels[2],
            diffs = w.diffs,
            diffs_moved = w.diffs_moved,
            tiles_changed = w.tiles_changed,
            tiles_pointer = w.tiles_pointer,
            tiles_to_read = w.tiles_to_read,
            tiles_animated = w.tiles_animated,
            tiles_picture = w.tiles_picture,
            tiles_fresh = w.tiles_fresh,
            sent_plain = w.tiles_sent[0],
            sent_moving = w.tiles_sent[1],
            sent_rested = w.tiles_sent[2],
            ocr_rounds = s.ocr_rounds,
            ocr_changed = s.ocr_rounds_by_kind[0],
            ocr_recheck = s.ocr_rounds_by_kind[1],
            ocr_refresh = s.ocr_rounds_by_kind[2],
            ocr_calls = s.ocr_calls,
            ocr_hits = s.ocr_cache_hits,
            ocr_skipped = s.ocr_skipped,
            ocr_refine_calls = s.ocr_refine_calls,
            ocr_refine_cached = s.ocr_refine_cached,
            ocr_refine_kpx = (s.ocr_refine_megapixels * 1000.0) as u64,
            ocr_words = s.ocr_words,
            ocr_kpx = (s.ocr_megapixels * 1000.0) as u64,
            ocr_engine_ms = s.ocr_engine_ms,
            uia_scans = s.uia_scans,
            text_reads = s.uia_text_reads,
            qr_scans = s.qr_scans,
            qr_kpx = (s.qr_megapixels * 1000.0) as u64,
            qr_ms = s.qr_ms,
            qr_codes = s.qr_codes,
            "perf"
        );
    }

    /// How long past protection off's time capture waits for the engine to
    /// cover again before it blacks out on its own.
    pub(super) const PROTECTION_OFF_GRACE_MS: u64 = 3000;

    /// Hand capture the reveal list. Sent while anything is revealed (or
    /// just stopped being), so a restarted capture has it too.
    fn send_reveals(
        inner: &mut Inner,
        pipeline: &dyn FramePipeline,
        watches: Vec<veil_capture::RevealWatch>,
    ) {
        if watches.is_empty() && inner.last_reveals.is_empty() {
            return;
        }
        pipeline.set_reveals(watches.clone());
        inner.last_reveals = watches;
    }

    /// Reveals capture covered again (new content under them) end here
    /// too. Asked before an OCR result lands, so a re-read of new content
    /// never takes a reveal over. When capture doesn't answer, every reveal
    /// ends.
    fn end_changed_reveals(&self, inner: &mut Inner, pipeline: &dyn FramePipeline) -> usize {
        if inner.scene.revealed_count() == 0 {
            return 0;
        }
        let frame = self.latest_frame(inner);
        match pipeline.changed_reveals() {
            Some(ids) => inner.scene.end_reveals(&ids, frame),
            None => {
                let n = inner.scene.revealed_count();
                inner.scene.clear_reveals(frame);
                n
            }
        }
    }

    pub(super) fn on_analysis(&self, frame: AnalysisFrame) {
        let sense = {
            let mut inner = self.inner.lock();
            // When it was captured and why it's read, for the stream report.
            if inner.session.phase.capturing() {
                if inner.analysis_log.len() >= ANALYSIS_LOG {
                    inner.analysis_log.pop_front();
                }
                inner.analysis_log.push_back(AnalysisNote {
                    frame: frame.frame,
                    captured_ms: frame.captured_ms,
                    kind: frame.kind,
                });
            }
            // Whatever the user revealed where the pixels changed may be
            // something else now: cover it again before it's even read.
            if matches!(frame.kind, AnalysisKind::Changed | AnalysisKind::Recheck)
                && inner.scene.revealed_count() > 0
            {
                let changed = if frame.dirty.is_empty() {
                    std::slice::from_ref(&frame.area)
                } else {
                    &frame.dirty[..]
                };
                let at = self.latest_frame(&inner);
                let ended = inner.scene.content_changed(changed, at);
                if ended > 0 {
                    tracing::info!(ended, "revealed things changed; covered again");
                    self.evaluate_locked(&mut inner, true);
                    self.publish_status(&mut inner);
                }
            }
            inner.sense.clone()
        };
        // Without sensing nothing gets verified, so changed areas stay covered.
        if let Some(s) = sense {
            s.submit_frame(frame);
        }
    }

    pub(super) fn on_pipeline_event(&self, event: PipelineEvent) {
        match event {
            PipelineEvent::Pick(outcome) => self.on_pick(outcome),
            PipelineEvent::SourceMoved(rect) => {
                let mut inner = self.inner.lock();
                if !inner.session.phase.capturing() {
                    return;
                }
                inner.session.scope = Some(rect);
                self.sync_sense_scope(&inner);
                let frame = self.latest_frame(&inner);
                inner.scene.touch(frame);
            }
            PipelineEvent::SourceLost => {
                let mut inner = self.inner.lock();
                if !inner.session.phase.capturing() {
                    return;
                }
                tracing::warn!("captured source went away");
                self.notice(
                    NoticeLevel::Warn,
                    "source_lost",
                    "The window or screen being protected went away. Viewers see a black screen until you pick another one.",
                );
                self.publish_status(&mut inner);
            }
            PipelineEvent::FailSafe { engaged, reason } => {
                let mut inner = self.inner.lock();
                if inner.pipeline_failsafe == engaged {
                    return;
                }
                inner.pipeline_failsafe = engaged;
                tracing::warn!(engaged, reason = %reason, "capture fail-safe changed");
                if engaged {
                    self.notice(
                        NoticeLevel::Warn,
                        "failsafe_engaged",
                        "Veil fell behind, so the stream is frozen or black until it catches up.",
                    );
                } else {
                    self.notice(NoticeLevel::Info, "failsafe_released", "Veil caught up.");
                }
                self.publish_status(&mut inner);
            }
            PipelineEvent::RevealsChanged(ids) => {
                let mut inner = self.inner.lock();
                let frame = self.latest_frame(&inner);
                let ended = inner.scene.end_reveals(&ids, frame);
                if ended > 0 {
                    tracing::info!(ended, "revealed things changed; covered again");
                    self.evaluate_locked(&mut inner, true);
                    self.publish_status(&mut inner);
                }
            }
            PipelineEvent::Error(message) => {
                tracing::warn!(message = %message, "capture reported an error");
            }
        }
    }

    fn on_pick(&self, outcome: PickOutcome) {
        // A pick on the viewer preview means what the preview shows there.
        let pipeline = self.inner.lock().pipeline.clone();
        let outcome = match pipeline {
            Some(p) => preview_pick(&*p, outcome),
            None => outcome,
        };
        // Each answer is for the oldest pick not answered yet, and goes
        // where that pick was meant to: a hide click answered after a
        // reveal started is still a hide.
        let purpose = {
            let mut inner = self.inner.lock();
            let Some((purpose, replaced)) = inner.picks.pop_front() else {
                tracing::debug!("pick answer with no pick waiting; ignored");
                return;
            };
            if outcome == PickOutcome::Cancelled && replaced {
                // A pick that a newer one replaced: nothing to report.
                return;
            }
            purpose
        };
        match purpose {
            PickPurpose::Hide => self.on_hide_pick(outcome),
            PickPurpose::Spotlight => self.on_spotlight_pick(outcome),
            PickPurpose::Reveal => self.on_reveal_pick(outcome),
        }
    }

    /// The user clicked what to reveal.
    fn on_reveal_pick(&self, outcome: PickOutcome) {
        let (outcome, category) = match outcome {
            PickOutcome::Cancelled => (RevealOutcome::Cancelled, None),
            // A drag reveals nothing: reveal is one thing at a time.
            PickOutcome::Rect(_) => (RevealOutcome::Nothing, None),
            PickOutcome::Point { x, y } => {
                let mut inner = self.inner.lock();
                if !inner.session.phase.capturing() {
                    (RevealOutcome::Nothing, None)
                } else {
                    let frame = self.latest_frame(&inner);
                    let regions = std::mem::take(&mut inner.last_regions);
                    let pick = inner.scene.reveal_at(&regions, x, y, frame);
                    inner.last_regions = regions;
                    let result = match pick {
                        RevealPick::Revealed(c) => (RevealOutcome::Revealed, Some(c)),
                        RevealPick::Nothing => (RevealOutcome::Nothing, None),
                        RevealPick::NotAllowed(c) => (RevealOutcome::NotAllowed, Some(c)),
                        RevealPick::Unsupported(c) => (RevealOutcome::Unsupported, Some(c)),
                    };
                    if let (RevealOutcome::Revealed, Some(c)) = result {
                        if let Some(r) = inner.report.as_mut() {
                            r.reveal(c);
                        }
                        self.evaluate_locked(&mut inner, true);
                        self.publish_status(&mut inner);
                    }
                    result
                }
            }
        };
        tracing::info!(outcome = ?outcome, category = ?category, "reveal pick finished");
        self.hub
            .broadcast(&Event::RevealResult(RevealResult { outcome, category }));
    }

    /// The user picked what to spotlight: a window (click) or an area (drag).
    fn on_spotlight_pick(&self, outcome: PickOutcome) {
        let (sense, active) = {
            let inner = self.inner.lock();
            (inner.sense.clone(), inner.session.phase.capturing())
        };
        let target = match outcome {
            _ if !active => None,
            PickOutcome::Cancelled => None,
            PickOutcome::Rect(r) if !r.is_empty() => Some(SpotlightTarget::Area(r)),
            PickOutcome::Rect(_) => None,
            // UI Automation can be slow: no state lock held here.
            PickOutcome::Point { x, y } => sense
                .and_then(|s| s.window_at(x, y))
                .filter(|w| w.kind != WindowKind::VeilOwn)
                .map(|w| SpotlightTarget::Window(w.id)),
        };
        let spotlight = target.and_then(|t| {
            let mut inner = self.inner.lock();
            if !inner.session.phase.capturing() {
                return None;
            }
            self.set_spotlight(&mut inner, t);
            spotlight_kind(&inner)
        });
        tracing::info!(on = spotlight.is_some(), "spotlight pick finished");
        self.hub
            .broadcast(&Event::SpotlightResult(SpotlightResult { spotlight }));
    }

    /// Click to hide or drag a box finished.
    fn on_hide_pick(&self, outcome: PickOutcome) {
        let (sense, active) = {
            let inner = self.inner.lock();
            (inner.sense.clone(), inner.session.phase.capturing())
        };
        let resolved = if !active {
            None
        } else {
            match outcome {
                PickOutcome::Cancelled => None,
                PickOutcome::Rect(r) if !r.is_empty() => {
                    Some((ManualHide::Rect { rect: r }, "area"))
                }
                PickOutcome::Rect(_) => None,
                PickOutcome::Point { x, y } => sense.and_then(|s| {
                    // UI Automation can be slow: no state lock held here.
                    let window = s.window_at(x, y);
                    let element = s.element_rect_at(x, y);
                    scene::manual_from_point(window.as_ref(), element)
                }),
            }
        };
        let added = resolved.and_then(|(hide, label)| {
            let mut inner = self.inner.lock();
            if !inner.session.phase.capturing() {
                return None;
            }
            let frame = self.latest_frame(&inner);
            inner.scene.add_manual(hide, frame);
            self.evaluate_locked(&mut inner, true);
            Some(label.to_string())
        });
        tracing::info!(added = added.is_some(), "pick finished");
        self.hub.broadcast(&Event::PickResult(PickResult { added }));
    }

    /// Evaluate the policy and hand the snapshot to the pipeline, at most
    /// once per `eval_interval_ms` unless `force`.
    pub(super) fn evaluate_locked(&self, inner: &mut Inner, force: bool) {
        let now = self.clock.now_ms();
        if !force && now.saturating_sub(inner.last_eval_ms) < self.opts.eval_interval_ms {
            return;
        }
        if !inner.session.phase.capturing() {
            inner.scene.clear_dirty();
            return;
        }
        let Some(pipeline) = inner.pipeline.clone() else {
            return;
        };
        let scope = inner
            .session
            .scope
            .unwrap_or_else(|| self.platform.virtual_desktop());
        if self.protection_off_now(inner, now) {
            // The user turned protection off: nothing is covered until it
            // turns back on. Panic, pause and the fail-safes still apply in
            // the pipeline.
            let snapshot = scene::uncovered_snapshot(inner.scene.stamp());
            inner.last_regions.clear();
            inner.last_pending.clear();
            inner.stats.observe(&snapshot.regions);
            inner.heads_up.observe(&snapshot.regions, now);
            Self::send_reveals(inner, &*pipeline, Vec::new());
            pipeline.submit_regions(snapshot);
            // Capture blacks out on its own if nothing covers again soon
            // after the time is up (a stuck engine can't keep it off).
            if let Some(until) = inner.session.protection_off_until {
                pipeline
                    .set_uncovered_until(Some(until.saturating_add(Self::PROTECTION_OFF_GRACE_MS)));
                inner.uncovered_sent = true;
            }
            inner.scene.clear_dirty();
            inner.last_eval_ms = now;
            self.sync_paced(inner);
            self.observe_not_sure(inner, now);
            return;
        }
        // OCR candidates must sit where their content is at the stamp.
        let stamp = inner.scene.stamp();
        Self::follow_motion(inner, &*pipeline, stamp);
        let ctx = EvalContext {
            scope,
            shared_window: inner.session.shared_window,
            whole_scope_pending: inner.watchdog.sense_stalled()
                || inner.crash_failsafe
                || inner.sense.is_none()
                || !inner.scene.primed()
                || super::resuming(inner, now),
        };
        let evaluated = catch_unwind(AssertUnwindSafe(|| {
            scene::evaluate(&*inner.policy, &inner.scene, ctx)
        }));
        let mut snapshot = match evaluated {
            Ok(s) => s,
            Err(_) => {
                self.crash_failclosed_locked(inner, "policy");
                scene::initial_snapshot(inner.scene.stamp(), scope)
            }
        };
        if let Some(spot) = spotlight_now(inner, now) {
            // Everything outside the spotlight is curtained off.
            let curtain = catch_unwind(AssertUnwindSafe(|| {
                scene::spotlight_regions(inner.store.config(), &inner.scene, &ctx, &spot)
            }));
            match curtain {
                Ok(regions) => snapshot.regions.extend(regions),
                Err(_) => {
                    self.crash_failclosed_locked(inner, "spotlight");
                    snapshot.pending_areas.push(scope);
                }
            }
        }
        let new = inner.stats.observe(&snapshot.regions);
        self.report_hidden(inner, now, &new);
        inner.heads_up.observe(&snapshot.regions, now);
        inner.last_regions.clone_from(&snapshot.regions);
        inner.last_pending.clone_from(&snapshot.pending_areas);
        // Capture watches what's revealed before the snapshot that lifts
        // its covers arrives.
        let watches = inner.scene.reveal_watches();
        Self::send_reveals(inner, &*pipeline, watches);
        pipeline.submit_regions(snapshot);
        if std::mem::take(&mut inner.uncovered_sent) {
            // After the snapshot that covers again.
            pipeline.set_uncovered_until(None);
        }
        inner.scene.clear_dirty();
        inner.last_eval_ms = now;
        // Windows, the scope or the rules may have changed.
        self.sync_paced(inner);
        self.flush_heads_up(inner, now);
        self.observe_not_sure(inner, now);
    }

    /// What Veil isn't sure about on screen now (`notSure: ask` only), as
    /// the stream covers it, for the prompts; then open or close one when
    /// it's due.
    pub(super) fn observe_not_sure(&self, inner: &mut Inner, now: u64) {
        if inner.store.config().not_sure != NotSureMode::Ask {
            return;
        }
        let finds = inner
            .scene
            .not_sure_finds(inner.store.config(), &inner.last_regions);
        inner.not_sure.observe(&finds, now);
        self.flush_not_sure(inner, now);
    }

    /// Open the prompt that's due or close one nobody answered, and tell
    /// clients when the open prompt changed. Kind and counts only in logs.
    pub(super) fn flush_not_sure(&self, inner: &mut Inner, now: u64) {
        let allowed = not_sure_allowed(inner);
        if inner.not_sure.tick(now, allowed) {
            if let Some(p) = inner.not_sure.prompt() {
                tracing::info!(category = ?p.category, more = p.more, "not-sure prompt");
            }
            self.publish_status(inner);
        }
    }

    /// Show the heads-up note that is due, if notes are on right now
    /// (`viewer.headsUp`, protecting or practising, not paused or in panic,
    /// and no game in front while the highlights pause for games).
    pub(super) fn flush_heads_up(&self, inner: &mut Inner, now: u64) {
        let on = inner.store.config().viewer.heads_up
            && matches!(inner.session.phase, Phase::Live | Phase::Practice)
            && !inner.session.paused
            && !inner.session.panic
            && !veil_core::games::hide_highlights_for_game(inner.store.config(), inner.game);
        if !on {
            inner.heads_up.drop_pending();
            return;
        }
        let Some(pipeline) = inner.pipeline.clone() else {
            return;
        };
        if let Some((kind, near)) = inner.heads_up.next(now) {
            tracing::info!(kind = kind.name(), "heads-up note");
            pipeline.show_heads_up(kind.note(near));
        }
    }

    /// Move the scene's OCR candidates along the captured motion up to `to`.
    fn follow_motion(inner: &mut Inner, pipeline: &dyn FramePipeline, to: FrameId) {
        let from = inner.scene.motion_at();
        if to > from {
            let span = pipeline.motion_span(from, to);
            inner.scene.follow_motion(&span, to);
        }
    }

    pub(super) fn maybe_evaluate(&self) {
        let mut inner = self.inner.lock();
        if inner.scene.is_dirty() {
            self.evaluate_locked(&mut inner, false);
        }
    }

    /// An engine thread or component panicked: black out the stream until
    /// the session is restarted. Never fall back to raw frames.
    pub(super) fn crash_failclosed(&self, what: &str) {
        let mut inner = self.inner.lock();
        self.crash_failclosed_locked(&mut inner, what);
    }

    fn crash_failclosed_locked(&self, inner: &mut Inner, what: &str) {
        if !inner.session.phase.capturing() {
            tracing::error!(component = what, "a part of Veil panicked while idle");
            return;
        }
        if inner.crash_failsafe {
            return;
        }
        inner.crash_failsafe = true;
        tracing::error!(
            component = what,
            "a part of Veil panicked; blacking out the stream"
        );
        self.sync_pipeline(inner);
        self.notice(
            NoticeLevel::Error,
            "component_crashed",
            "Part of Veil stopped unexpectedly. The stream is blacked out until you stop and start protection again.",
        );
        self.publish_status(inner);
    }

    pub(super) fn on_watch_event(&self, inner: &mut Inner, ev: WatchEvent) {
        match ev {
            WatchEvent::SenseStalled => {
                tracing::warn!("sensing stalled; covering everything that changes");
                self.sync_paced(inner);
                self.notice(
                    NoticeLevel::Warn,
                    "failsafe_engaged",
                    "Veil's screen checks fell behind, so anything that changes stays covered until they catch up.",
                );
                self.evaluate_locked(inner, true);
            }
            WatchEvent::SenseRecovered => {
                tracing::info!("sensing caught up");
                self.sync_paced(inner);
                self.notice(
                    NoticeLevel::Info,
                    "failsafe_released",
                    "Veil's screen checks caught up.",
                );
                self.evaluate_locked(inner, true);
            }
            WatchEvent::PipelineStalled => {
                tracing::warn!("capture stalled; forcing panic");
                self.sync_pipeline(inner);
                self.notice(
                    NoticeLevel::Error,
                    "pipeline_stalled",
                    "Veil's capture stalled. Viewers see a frozen or black frame until it recovers.",
                );
            }
            WatchEvent::PipelineRecovered => {
                tracing::info!("capture recovered");
                self.sync_pipeline(inner);
                self.notice(
                    NoticeLevel::Info,
                    "pipeline_recovered",
                    "Veil's capture recovered.",
                );
            }
        }
        self.publish_status(inner);
    }

    /// One watchdog period: heartbeats, sensing restarts, status events,
    /// outside config edits and health changes.
    pub fn tick(&self) {
        let now = self.clock.now_ms();
        let mut inner = self.inner.lock();
        self.browser_tick(&mut inner, now);

        if inner.session.phase.capturing() {
            // Protection off whose time is up comes back on here.
            self.protection_off_now(&mut inner, now);
            // After protection was off, the whole scope stays unchecked
            // until sensing read it again or the wait ran out: look again
            // even on a screen where nothing changes.
            if inner.resume_since.is_some() {
                let frame = self.latest_frame(&inner);
                inner.scene.touch(frame);
            }
            // A spotlit window that stopped moving shows whole again.
            if spotlight_settled(&inner, now) {
                self.evaluate_locked(&mut inner, true);
            }
            if inner.watchdog.armed() {
                let beats = Beats {
                    now,
                    sense: inner
                        .sense
                        .as_ref()
                        .filter(|s| !s.crashed())
                        .map(|s| s.heartbeat_ms()),
                    pipeline: inner
                        .pipeline
                        .as_ref()
                        .filter(|p| !p.crashed())
                        .map(|p| p.heartbeat_ms()),
                    strictness: inner.store.config().strictness,
                };
                for ev in inner.watchdog.check(beats) {
                    self.on_watch_event(&mut inner, ev);
                }
            }
            if inner.pipeline.as_ref().is_some_and(|p| p.crashed()) {
                self.crash_failclosed_locked(&mut inner, "capture");
            }
            if let Some(p) = &inner.pipeline {
                inner.pipeline_stats = p.stats();
            }
            // Periods and "checking" time for the stream report.
            self.note_report(&mut inner);
            // Notes waiting for their turn, and the next "not sure" prompt.
            self.flush_heads_up(&mut inner, now);
            self.flush_not_sure(&mut inner, now);
            if now.saturating_sub(inner.last_perf_ms) >= PERF_LOG_MS
                && tracing::enabled!(target: "veil_perf", tracing::Level::DEBUG)
            {
                inner.last_perf_ms = now;
                self.log_perf(&inner);
            }
        }

        self.release_unused_capture(&mut inner, now);

        if inner.activated || inner.session.phase.capturing() {
            let crashed = inner.sense.as_ref().is_some_and(|s| s.crashed());
            let missing = inner.sense.is_none();
            if (crashed || missing) && now >= inner.sense_retry_at {
                inner.sense_retry_at = now
                    + if crashed {
                        SENSE_RESTART_MS
                    } else {
                        SENSE_RETRY_MS
                    };
                let _ = self.ensure_sense(&mut inner);
            }
        }

        let status = self.status_of(&inner);
        let key = status_key(&status);
        let periodic = inner.session.phase.capturing()
            && now.saturating_sub(inner.last_status_ms) >= self.opts.status_interval_ms;
        if periodic || inner.last_status.as_ref() != Some(&key) {
            inner.last_status = Some(key);
            inner.last_status_ms = now;
            self.hub.broadcast(&Event::Status(status));
        }

        // Windows' app mode, for labels and blocks that match the theme.
        if inner.session.phase.capturing()
            && inner.store.config().style.match_theme
            && now.saturating_sub(inner.last_scheme_poll_ms) >= SCHEME_POLL_MS
        {
            inner.last_scheme_poll_ms = now;
            let scheme = self.platform.windows_scheme();
            if scheme != inner.windows_scheme {
                inner.windows_scheme = scheme;
                self.sync_pipeline(&inner);
            }
        }

        if now.saturating_sub(inner.last_config_poll_ms) >= self.opts.config_poll_ms {
            inner.last_config_poll_ms = now;
            if inner.store.poll_external().is_some() {
                self.apply_config(&mut inner);
            }
            // The PIN reset: lock.json deleted by hand.
            if self.pin_lock.lock().poll_removed() {
                tracing::info!("the PIN lock file was removed; the PIN is off");
                self.hub
                    .broadcast(&Event::Lock(veil_protocol::LockEvent { set: false }));
            }
        }

        if now.saturating_sub(inner.last_health_ms) >= 1000 {
            inner.last_health_ms = now;
            self.publish_health_if_changed(&mut inner);
        }
    }
}

/// "Not sure" prompts may show now: asking is on, while protecting or
/// practising, not paused or in panic, and protection is on.
/// Does the engine take analysis frames now? Only when sensing is ready
/// for one, and never while protection is off: then capture's one-frame
/// channel stays full and it stops reading pixels back.
fn takes_frames(inner: &Inner) -> bool {
    !super::sensing_paused(inner) && inner.sense.as_ref().is_some_and(|s| s.ready_for_frame())
}

fn not_sure_allowed(inner: &Inner) -> bool {
    inner.store.config().not_sure == NotSureMode::Ask
        && matches!(inner.session.phase, Phase::Live | Phase::Practice)
        && !inner.session.paused
        && !inner.session.panic
        && inner.session.protection_off_until.is_none()
}

/// A pick made on the viewer preview stands for what the preview shows
/// there: map its point (or both corners of its box) to the desktop. Picks
/// elsewhere are left as they are. A pick on the preview over nothing it
/// shows (its bars or frame) is cancelled: the desktop behind the preview
/// isn't what the user saw there. So is one capture can't place, and a box
/// with one corner on the preview and one off it.
fn preview_pick(pipeline: &dyn FramePipeline, outcome: PickOutcome) -> PickOutcome {
    use veil_capture::coords::PreviewHit;
    let hit = |x, y| pipeline.preview_hit(x, y).unwrap_or(PreviewHit::Blank);
    match outcome {
        PickOutcome::Point { x, y } => match hit(x, y) {
            PreviewHit::Outside => outcome,
            PreviewHit::Shows(x, y) => PickOutcome::Point { x, y },
            PreviewHit::Blank => PickOutcome::Cancelled,
        },
        PickOutcome::Rect(r) => match (hit(r.x, r.y), hit(r.right() - 1, r.bottom() - 1)) {
            (PreviewHit::Outside, PreviewHit::Outside) => outcome,
            (PreviewHit::Shows(ax, ay), PreviewHit::Shows(bx, by)) => {
                PickOutcome::Rect(veil_capture::pick::drag_rect((ax, ay), (bx, by)))
            }
            _ => PickOutcome::Cancelled,
        },
        PickOutcome::Cancelled => outcome,
    }
}
