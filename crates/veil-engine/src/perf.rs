//! The performance meter: how much of the PC Veil is using (`perf.get`).
//!
//! The platform samples Veil's processes (CPU time and working set of the
//! engine, and of the Veil app with its WebView2 helpers while it's
//! connected); capture and sensing already count their own work. A sample is
//! taken at most once a second, only when someone asks: [`PerfSampler`]
//! turns two samples into rates. Counts and timings only.

use std::collections::HashMap;

use veil_capture::{PipelineStats, TimePercentiles};
use veil_protocol::{FrameTimes, PerfStats, ProcessKind, ProcessPerf};
use veil_sense::SenseStats;

/// Samples closer together than this return the previous one.
pub const MIN_SAMPLE_MS: u64 = 1_000;

/// One of Veil's processes, as the platform read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcSample {
    pub kind: ProcessKind,
    pub pid: u32,
    /// Creation time (any fixed unit), to tell a reused pid from the
    /// process seen before.
    pub created: u64,
    /// CPU time used so far, user and kernel, in microseconds.
    pub cpu_us: u64,
    /// Working set, bytes.
    pub working_set: u64,
}

/// Everything one sample is made from.
#[derive(Debug, Clone, Default)]
pub struct PerfInput {
    /// Engine clock.
    pub now_ms: u64,
    pub logical_cpus: u32,
    pub procs: Vec<ProcSample>,
    /// Protecting or practising.
    pub capturing: bool,
    pub pipeline: PipelineStats,
    /// `pipeline.dropped_frames` when the stream or practice started.
    pub dropped_base: u64,
    pub sense: Option<SenseStats>,
}

#[derive(Debug, Clone)]
struct Point {
    at_ms: u64,
    cpu: HashMap<u32, (u64, u64)>,
    frames: u64,
    presents: u64,
    ocr_rounds: u64,
    ocr_total_ms: f64,
}

#[derive(Debug, Default)]
pub struct PerfSampler {
    last: Option<Point>,
    cached: Option<(u64, PerfStats)>,
}

fn per_sec(delta: u64, ms: u64) -> f32 {
    if ms == 0 {
        0.0
    } else {
        (delta as f64 * 1000.0 / ms as f64) as f32
    }
}

fn frame_times(t: TimePercentiles) -> FrameTimes {
    FrameTimes {
        p50: t.p50_us as f32 / 1000.0,
        p95: t.p95_us as f32 / 1000.0,
    }
}

impl PerfSampler {
    /// The last sample, while it's under [`MIN_SAMPLE_MS`] old.
    pub fn fresh(&self, now_ms: u64) -> Option<PerfStats> {
        self.cached
            .as_ref()
            .filter(|(at, _)| now_ms.saturating_sub(*at) < MIN_SAMPLE_MS)
            .map(|(_, s)| s.clone())
    }

    pub fn sample(&mut self, input: PerfInput) -> PerfStats {
        let now = input.now_ms;
        let cpus = input.logical_cpus.max(1);
        let last = self.last.take();
        let interval_ms = last.as_ref().map_or(0, |l| now.saturating_sub(l.at_ms));
        let wall_us = interval_ms as f64 * 1000.0 * f64::from(cpus);

        // CPU per group: only processes seen in both samples count (a new
        // process's first interval is its baseline).
        let mut groups: Vec<ProcessPerf> = Vec::new();
        for kind in [ProcessKind::Engine, ProcessKind::App] {
            let procs: Vec<&ProcSample> = input.procs.iter().filter(|p| p.kind == kind).collect();
            if procs.is_empty() {
                continue;
            }
            let used_us: u64 = procs
                .iter()
                .filter_map(|p| {
                    let (created, cpu) = *last.as_ref()?.cpu.get(&p.pid)?;
                    (created == p.created).then(|| p.cpu_us.saturating_sub(cpu))
                })
                .sum();
            groups.push(ProcessPerf {
                kind,
                count: procs.len() as u32,
                cpu_percent: if wall_us > 0.0 {
                    (used_us as f64 * 100.0 / wall_us).min(100.0) as f32
                } else {
                    0.0
                },
                memory_bytes: procs.iter().map(|p| p.working_set).sum(),
            });
        }

        let w = input.pipeline.work;
        let (ocr_rounds, ocr_avg, ocr_last) = input.sense.as_ref().map_or((0, 0.0, 0), |s| {
            (s.ocr_rounds, s.ocr_avg_round_ms, s.ocr_last_round_ms)
        });
        let ocr_total_ms = ocr_avg as f64 * ocr_rounds as f64;
        let (frames, presents, rounds, round_ms) = match &last {
            Some(l) => {
                let rounds = ocr_rounds.saturating_sub(l.ocr_rounds);
                let round_ms = if rounds > 0 {
                    ((ocr_total_ms - l.ocr_total_ms).max(0.0) / rounds as f64) as f32
                } else {
                    0.0
                };
                (
                    w.frames.saturating_sub(l.frames),
                    w.presents.saturating_sub(l.presents),
                    rounds,
                    round_ms,
                )
            }
            None => (0, 0, 0, ocr_last as f32),
        };

        let capturing = input.capturing;
        let stats = PerfStats {
            interval_ms,
            logical_cpus: cpus,
            cpu_percent: groups.iter().map(|g| g.cpu_percent).sum::<f32>().min(100.0),
            memory_bytes: groups.iter().map(|g| g.memory_bytes).sum(),
            processes: groups,
            capturing,
            capture_fps: if capturing {
                per_sec(frames, interval_ms)
            } else {
                0.0
            },
            output_fps: if capturing {
                per_sec(presents, interval_ms)
            } else {
                0.0
            },
            capture_ms: if capturing {
                frame_times(input.pipeline.capture_us)
            } else {
                FrameTimes::default()
            },
            compose_ms: if capturing {
                frame_times(input.pipeline.compose_us)
            } else {
                FrameTimes::default()
            },
            latency_ms: if capturing {
                input.pipeline.latency_ms
            } else {
                0.0
            },
            dropped_frames: if capturing {
                input
                    .pipeline
                    .dropped_frames
                    .saturating_sub(input.dropped_base)
            } else {
                0
            },
            ocr_round_ms: round_ms,
            ocr_rounds_per_sec: per_sec(rounds, interval_ms),
        };

        self.last = Some(Point {
            at_ms: now,
            cpu: input
                .procs
                .iter()
                .map(|p| (p.pid, (p.created, p.cpu_us)))
                .collect(),
            frames: w.frames,
            presents: w.presents,
            ocr_rounds,
            ocr_total_ms,
        });
        self.cached = Some((now, stats.clone()));
        stats
    }
}

/// Logical processors, for "share of the whole PC".
pub fn logical_cpus() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(kind: ProcessKind, pid: u32, created: u64, cpu_us: u64, mem: u64) -> ProcSample {
        ProcSample {
            kind,
            pid,
            created,
            cpu_us,
            working_set: mem,
        }
    }

    fn input(now_ms: u64, procs: Vec<ProcSample>) -> PerfInput {
        PerfInput {
            now_ms,
            logical_cpus: 4,
            procs,
            ..PerfInput::default()
        }
    }

    #[test]
    fn cpu_is_a_share_of_the_whole_pc() {
        let mut s = PerfSampler::default();
        let first = s.sample(input(
            1_000,
            vec![
                proc(ProcessKind::Engine, 10, 1, 5_000_000, 100),
                proc(ProcessKind::App, 20, 1, 1_000_000, 300),
                proc(ProcessKind::App, 21, 1, 1_000_000, 200),
            ],
        ));
        assert_eq!(first.interval_ms, 0);
        assert_eq!(first.cpu_percent, 0.0, "no rate from one sample");
        assert_eq!(first.memory_bytes, 600);
        // One second later: the engine used 200 ms of CPU (5% of 4 CPUs),
        // the app 40 ms in one helper; a new helper is only a baseline.
        let second = s.sample(input(
            2_000,
            vec![
                proc(ProcessKind::Engine, 10, 1, 5_200_000, 110),
                proc(ProcessKind::App, 20, 1, 1_000_000, 300),
                proc(ProcessKind::App, 21, 1, 1_040_000, 200),
                proc(ProcessKind::App, 22, 1, 9_000_000, 50),
            ],
        ));
        assert_eq!(second.interval_ms, 1_000);
        assert_eq!(second.logical_cpus, 4);
        let engine = &second.processes[0];
        assert_eq!(engine.kind, ProcessKind::Engine);
        assert!(
            (engine.cpu_percent - 5.0).abs() < 1e-4,
            "{}",
            engine.cpu_percent
        );
        let app = &second.processes[1];
        assert_eq!(
            (app.kind, app.count, app.memory_bytes),
            (ProcessKind::App, 3, 550)
        );
        assert!((app.cpu_percent - 1.0).abs() < 1e-4);
        assert!((second.cpu_percent - 6.0).abs() < 1e-4);
        assert_eq!(second.memory_bytes, 660);
    }

    #[test]
    fn a_reused_pid_starts_over() {
        let mut s = PerfSampler::default();
        s.sample(input(0, vec![proc(ProcessKind::App, 7, 1, 1_000, 1)]));
        let r = s.sample(input(1_000, vec![proc(ProcessKind::App, 7, 2, 900_000, 1)]));
        assert_eq!(r.cpu_percent, 0.0);
    }

    #[test]
    fn samples_are_cached_for_a_second() {
        let mut s = PerfSampler::default();
        assert!(s.fresh(0).is_none());
        let a = s.sample(input(5_000, vec![]));
        assert_eq!(s.fresh(5_999), Some(a));
        assert!(s.fresh(6_000).is_none());
    }

    #[test]
    fn frame_and_ocr_rates_while_capturing() {
        let mut s = PerfSampler::default();
        let mut pipeline = PipelineStats {
            latency_ms: 120.0,
            dropped_frames: 12,
            capture_us: TimePercentiles {
                p50_us: 800,
                p95_us: 2_500,
            },
            compose_us: TimePercentiles {
                p50_us: 1_500,
                p95_us: 4_000,
            },
            ..PipelineStats::default()
        };
        pipeline.work.frames = 100;
        pipeline.work.presents = 90;
        let sense = SenseStats {
            ocr_rounds: 10,
            ocr_avg_round_ms: 50.0,
            ocr_last_round_ms: 40,
            ..SenseStats::default()
        };
        let first = s.sample(PerfInput {
            now_ms: 0,
            logical_cpus: 8,
            capturing: true,
            pipeline,
            dropped_base: 10,
            sense: Some(sense.clone()),
            ..PerfInput::default()
        });
        assert_eq!(
            first.ocr_round_ms, 40.0,
            "the last round, before a rate exists"
        );
        assert_eq!(first.dropped_frames, 2);
        pipeline.work.frames = 160;
        pipeline.work.presents = 150;
        // Two more rounds of 80 ms each: the average since start is 55.
        let sense = SenseStats {
            ocr_rounds: 12,
            ocr_avg_round_ms: 55.0,
            ..sense
        };
        let r = s.sample(PerfInput {
            now_ms: 2_000,
            logical_cpus: 8,
            capturing: true,
            pipeline,
            dropped_base: 10,
            sense: Some(sense),
            ..PerfInput::default()
        });
        assert!(r.capturing);
        assert_eq!(r.capture_fps, 30.0);
        assert_eq!(r.output_fps, 30.0);
        assert_eq!(r.capture_ms, FrameTimes { p50: 0.8, p95: 2.5 });
        assert_eq!(r.compose_ms, FrameTimes { p50: 1.5, p95: 4.0 });
        assert_eq!(r.latency_ms, 120.0);
        assert!((r.ocr_round_ms - 80.0).abs() < 1e-3, "{}", r.ocr_round_ms);
        assert_eq!(r.ocr_rounds_per_sec, 1.0);

        // Idle: frame figures are zero.
        let idle = s.sample(PerfInput {
            now_ms: 4_000,
            logical_cpus: 8,
            pipeline,
            ..PerfInput::default()
        });
        assert!(!idle.capturing);
        assert_eq!(idle.capture_fps, 0.0);
        assert_eq!(idle.dropped_frames, 0);
        assert_eq!(idle.compose_ms, FrameTimes::default());
    }
}
