//! Stream reports, the lifetime counter and the performance meter: the
//! engine's side of `report.rs` and `perf.rs`.
//!
//! A protected stream (not practice) gets a [`ReportBuilder`] when it goes
//! live. The engine feeds it what it already knows: things that start being
//! hidden (from each evaluation), the OCR timing behind them, panic, pause,
//! protection off and fail-safe changes (on every status change and watchdog
//! tick), the capture's "checking" time, and reveals. When the stream ends
//! the report is finished under the state lock and saved after it is
//! released (`flush_report`), together with the lifetime counter.

use veil_core::frame::AnalysisKind;
use veil_core::scene::Region;
use veil_protocol::{
    ClientKind, Event, LifetimeStats, ProcessKind, ReportDeleted, ReportList, ReportsCleared,
    StreamKind,
};

use super::calls::json;
use super::{ApiError, ApiResult, Engine, Inner, effective_panic, failsafe_engaged};
use crate::components::FramePipeline;
use crate::perf::{self, PerfInput};
use crate::report::{self, Flags, OcrCatch, ReportBuilder, ReportStart};

/// A store failure in the user's words (the error kind, never a path).
fn store_error(what: &str, e: report::StoreError) -> ApiError {
    ApiError::internal(format!("couldn't {what} ({e})"))
}

impl Engine {
    /// A protected stream just went live: start its report.
    pub(super) fn start_report(&self, inner: &mut Inner, pipeline: &dyn FramePipeline) {
        let Some(session_id) = inner.session.id.clone() else {
            return;
        };
        let stats = pipeline.stats();
        inner.pipeline_stats = stats;
        let cfg = inner.store.config();
        let start = ReportStart {
            session_id: &session_id,
            kind: inner.session.kind.unwrap_or(StreamKind::Unknown),
            now_ms: self.clock.now_ms(),
            unix_ms: self.clock.unix_ms(),
            strictness: cfg.strictness,
            holdback_ms: cfg.stream.holdback_ms,
            max_delay_ms: cfg
                .stream
                .adaptive_delay
                .then(|| cfg.stream.delay_range_ms().1),
            checking_ms: stats.checking_ms,
        };
        inner.report = Some(ReportBuilder::new(start));
        self.note_report(inner);
    }

    /// The stream ended: finish its report. It waits in `finished_report`
    /// until `flush_report` saves it (outside the state lock).
    pub(super) fn finish_report(&self, inner: &mut Inner) {
        self.note_report(inner);
        let Some(builder) = inner.report.take() else {
            return;
        };
        let report = builder.finish(self.clock.now_ms());
        tracing::info!(
            hidden = report.hidden_total,
            held_back = report.near_misses.held_back,
            late = report.near_misses.late,
            minutes = report.duration_ms / 60_000,
            "stream report finished"
        );
        inner.finished_report = Some(report);
    }

    /// What the stream shows now and the capture's "checking" time, for
    /// the running report.
    pub(super) fn note_report(&self, inner: &mut Inner) {
        if inner.report.is_none() {
            return;
        }
        let now = self.clock.now_ms();
        let flags = Flags {
            panic: inner.session.panic,
            paused: inner.session.paused,
            protection_off: inner.session.protection_off_until.is_some(),
            fail_safe: failsafe_engaged(inner),
        };
        let checking = inner.pipeline_stats.checking_ms;
        let delay = inner.pipeline_stats.delay_ms;
        if let Some(r) = inner.report.as_mut() {
            r.flags(now, flags);
            r.checking(now, checking);
            r.delay(delay);
        }
    }

    /// Things that started being hidden in the evaluation just made. When
    /// it follows an OCR result, its timing says how each was caught.
    pub(super) fn report_hidden(&self, inner: &mut Inner, now: u64, new: &[Region]) {
        if inner.report.is_none() {
            return;
        }
        // Viewers weren't seeing the screen anyway: nothing can be late.
        let held = effective_panic(inner) || inner.session.paused;
        // The delay frames get now (adaptive), never below the setting.
        let holdback_ms = inner
            .pipeline_stats
            .delay_ms
            .max(inner.store.config().stream.holdback_ms);
        let hidden_now = inner.stats.hidden_count;
        let catch = inner.ocr_read.map(|n| OcrCatch {
            read_ms: n.captured_ms,
            changed: n.kind == AnalysisKind::Changed,
            holdback_ms,
            pending: &inner.last_pending,
            held,
        });
        if let Some(r) = inner.report.as_mut() {
            r.hidden(now, new, catch.as_ref(), hidden_now);
        }
    }

    /// Save a finished report and add it to the lifetime counter, per
    /// `reports.*`. Never called with the state lock held.
    pub(super) fn flush_report(&self) {
        let (report, cfg) = {
            let mut inner = self.inner.lock();
            (
                inner.finished_report.take(),
                inner.store.config().reports.clone(),
            )
        };
        let Some(report) = report else {
            return;
        };
        let _io = self.report_io.lock();
        if cfg.lifetime {
            let mut lifetime = self.reports.lifetime();
            report::add_to_lifetime(&mut lifetime, &report);
            match self.reports.save_lifetime(&lifetime) {
                Ok(()) => self.hub.broadcast(&Event::Lifetime(lifetime)),
                Err(e) => tracing::warn!(error = %e, "lifetime counter not saved"),
            }
        }
        if cfg.enabled {
            match self.reports.save(&report, cfg.keep) {
                Ok(()) => {
                    tracing::info!("stream report saved");
                    self.hub.broadcast(&Event::ReportReady(report.summary()));
                }
                Err(e) => tracing::warn!(error = %e, "stream report not saved"),
            }
        }
    }

    /// `reports.keep` went down: delete the reports past it.
    pub(super) fn prune_reports(&self, keep: u32) {
        let _io = self.report_io.lock();
        match self.reports.prune(keep) {
            Ok(0) => {}
            Ok(n) => tracing::info!(removed = n, "older stream reports deleted"),
            Err(e) => tracing::warn!(error = %e, "older stream reports not deleted"),
        }
    }

    // -- IPC ----------------------------------------------------------------

    pub(super) fn reports_list(&self) -> ApiResult {
        let _io = self.report_io.lock();
        let reports = self
            .reports
            .list()
            .map_err(|e| store_error("read the reports", e))?;
        json(ReportList { reports })
    }

    pub(super) fn reports_get(&self, id: &str) -> ApiResult {
        let _io = self.report_io.lock();
        match self.reports.get(id) {
            Some(r) => json(r),
            None => Err(ApiError::bad_request("that report isn't there any more")),
        }
    }

    pub(super) fn reports_delete(&self, id: &str) -> ApiResult {
        let _io = self.report_io.lock();
        let deleted = self
            .reports
            .delete(id)
            .map_err(|e| store_error("delete the report", e))?;
        tracing::info!(deleted, "stream report delete");
        json(ReportDeleted { deleted })
    }

    pub(super) fn reports_clear(&self) -> ApiResult {
        let _io = self.report_io.lock();
        let deleted = self
            .reports
            .clear()
            .map_err(|e| store_error("delete the reports", e))?;
        tracing::info!(deleted, "stream reports cleared");
        json(ReportsCleared { deleted })
    }

    pub(super) fn lifetime_get(&self) -> ApiResult {
        let _io = self.report_io.lock();
        json(self.reports.lifetime())
    }

    pub(super) fn lifetime_reset(&self) -> ApiResult {
        let _io = self.report_io.lock();
        let fresh = LifetimeStats {
            since: Some(self.clock.unix_ms()),
            ..LifetimeStats::default()
        };
        self.reports
            .save_lifetime(&fresh)
            .map_err(|e| store_error("reset the counter", e))?;
        tracing::info!("lifetime counter reset");
        self.hub.broadcast(&Event::Lifetime(fresh.clone()));
        json(fresh)
    }

    /// How much of the PC Veil is using. Sampled at most once a second;
    /// the process and sensing reads happen without the state lock.
    pub(super) fn perf_get(&self) -> ApiResult {
        let now = self.clock.now_ms();
        if let Some(s) = self.perf.lock().fresh(now) {
            return json(s);
        }
        let (roots, capturing, pipeline, dropped_base, sense) = {
            let inner = self.inner.lock();
            let mut roots = vec![(ProcessKind::Engine, std::process::id())];
            for pid in inner
                .clients
                .values()
                .filter(|c| c.kind == Some(ClientKind::App))
                .filter_map(|c| c.pid)
            {
                if !roots.iter().any(|(_, p)| *p == pid) {
                    roots.push((ProcessKind::App, pid));
                }
            }
            (
                roots,
                inner.session.phase.capturing(),
                inner.pipeline_stats,
                inner.dropped_base,
                inner.sense.clone(),
            )
        };
        let sense = sense.and_then(|s| s.stats());
        let procs = self.platform.process_samples(&roots);
        let mut sampler = self.perf.lock();
        if let Some(s) = sampler.fresh(now) {
            return json(s);
        }
        json(sampler.sample(PerfInput {
            now_ms: now,
            logical_cpus: perf::logical_cpus(),
            procs,
            capturing,
            pipeline,
            dropped_base,
            sense,
        }))
    }
}
