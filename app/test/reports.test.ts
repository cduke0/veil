// Stream reports, the lifetime counter and the performance meter in the app:
// the words and chart geometry, the mock engine's reports, the store, and the
// views rendered against made-up reports.

import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultConfig } from "@shared/config";
import { REPORT_VERSION, type EventMsg, type LifetimeStats, type PerfStats, type ReportSummary } from "@shared/protocol";
import { LastReportView, LifetimeView, PerfView } from "@/components/reports/HomeCards";
import { ReportDetail, ReportList } from "@/components/reports/ReportViews";
import { MockEngine, mockReport } from "@/engine/mock";
import {
  formatBytes,
  formatDuration,
  formatPercent,
  lifetimeLine,
  lifetimeShareText,
  nearMissLine,
  delaySummary,
  nearMissRows,
  perfHeadline,
  summaryLine,
  timelineChart,
  topCategoriesLine,
} from "@/lib/reports";
import { KEEP_CHOICES } from "@/pages/Reports";
import { VeilStore } from "@/store/store";

const T0 = 1_765_000_000_000;

function sample() {
  return mockReport({
    sessionId: "00ab",
    kind: "guild_voice",
    startedAt: T0,
    durationMs: 41 * 60_000,
    hidden: [
      { atMs: 5_000, category: "email" },
      { atMs: 6_000, category: "email" },
      { atMs: 7_000, category: "api_key" },
      { atMs: 600_000, category: "system_notification" },
      { atMs: 2_400_000, category: "discord_dms" },
    ],
    spans: [{ kind: "panic", startMs: 60_000, durationMs: 9_000 }],
    heldBack: 2,
    late: 1,
  });
}

const summaryOf = (r: ReturnType<typeof sample>): ReportSummary => ({
  id: r.id,
  sessionId: r.sessionId,
  sessionKind: r.sessionKind,
  startedAt: r.startedAt,
  endedAt: r.endedAt,
  durationMs: r.durationMs,
  hiddenTotal: r.hiddenTotal,
  byCategory: r.byCategory,
  heldBack: r.nearMisses.heldBack,
  late: r.nearMisses.late,
});

const PERF: PerfStats = {
  intervalMs: 1000,
  logicalCpus: 8,
  cpuPercent: 3.46,
  memoryBytes: 420 * 1024 * 1024,
  processes: [
    { kind: "engine", count: 1, cpuPercent: 3.1, memoryBytes: 240 * 1024 * 1024 },
    { kind: "app", count: 4, cpuPercent: 0.36, memoryBytes: 180 * 1024 * 1024 },
  ],
  capturing: true,
  captureFps: 59.8,
  outputFps: 59.6,
  captureMs: { p50: 0.6, p95: 1.4 },
  composeMs: { p50: 1.8, p95: 3.9 },
  latencyMs: 114,
  droppedFrames: 2,
  ocrRoundMs: 62,
  ocrRoundsPerSec: 2.5,
};

describe("report words", () => {
  it("formats times, sizes and shares", () => {
    expect(formatDuration(12_000)).toBe("12 s");
    expect(formatDuration(41 * 60_000)).toBe("41 min");
    expect(formatDuration(65 * 60_000)).toBe("1 h 5 min");
    expect(formatDuration(2 * 3_600_000)).toBe("2 h");
    expect(formatBytes(420 * 1024 * 1024)).toBe("420 MB");
    expect(formatBytes(1.5 * 1024 ** 3)).toBe("1.5 GB");
    expect(formatPercent(0)).toBe("0%");
    expect(formatPercent(0.04)).toBe("<0.1%");
    expect(formatPercent(3.46)).toBe("3.5%");
    expect(formatPercent(12.4)).toBe("12%");
  });

  it("says what a stream hid and what came close", () => {
    const s = summaryOf(sample());
    expect(summaryLine(s)).toBe("Veil hid 5 things in 41 min.");
    expect(summaryLine({ ...s, hiddenTotal: 0 })).toBe("Nothing needed hiding in 41 min.");
    expect(nearMissLine(s)).toBe("2 caught in the hold-back · 1 covered a moment late");
    expect(nearMissLine({ heldBack: 0, late: 0 })).toBeNull();
    expect(topCategoriesLine(s.byCategory, 2)).toBe("Email addresses 2 · API keys and tokens 1");
  });

  it("puts the lifetime counter as a count and nothing else", () => {
    const l: LifetimeStats = { hiddenTotal: 214, byCategory: { email: 200 }, heldBack: 9, streams: 23, protectedMs: 1, since: T0 };
    expect(lifetimeLine(l)).toBe("Veil has stopped 214 leaks");
    expect(lifetimeLine({ ...l, hiddenTotal: 1 })).toBe("Veil has stopped 1 leak");
    expect(lifetimeLine(null)).toBe("Veil hasn't had to hide anything yet");
    expect(lifetimeShareText(l)).toBe("Veil has stopped 214 leaks across 23 streams.");
  });

  it("headlines the performance meter once it has a reading", () => {
    expect(perfHeadline(null)).toMatch(/^Measuring/);
    expect(perfHeadline({ ...PERF, intervalMs: 0 })).toMatch(/^Measuring/);
    expect(perfHeadline(PERF)).toBe("Veil is using 3.5% CPU and 420 MB of memory");
  });

  it("lists near misses in order, leaving out what didn't happen", () => {
    const r = sample();
    const rows = nearMissRows(r.nearMisses, r.holdbackMs);
    expect(rows.map((x) => x.key)).toEqual(["held_back", "late", "checking", "panic"]);
    expect(rows.find((x) => x.key === "late")?.tone).toBe("warn");
    expect(rows.find((x) => x.key === "panic")?.value).toBe("1 time · 9 s");
    const quiet = mockReport({ sessionId: "1", kind: "standalone", startedAt: T0, durationMs: 5_000, hidden: [] });
    expect(nearMissRows({ ...quiet.nearMisses, checkingMs: 0 }, 100)).toEqual([]);
  });

  it("describes a fixed or adaptive delay", () => {
    expect(delaySummary({ holdbackMs: 100 })).toBe("100 ms hold-back");
    expect(delaySummary({ holdbackMs: 100, maxDelayMs: 100, peakDelayMs: 100 })).toBe("100 ms hold-back");
    expect(delaySummary({ holdbackMs: 100, maxDelayMs: 400, peakDelayMs: 100 })).toBe("100–400 ms delay");
    expect(delaySummary({ holdbackMs: 100, maxDelayMs: 400, peakDelayMs: 240 })).toBe("100–400 ms delay, at most 240 ms used");
    const r = sample();
    const late = nearMissRows(r.nearMisses, r.holdbackMs, true).find((x) => x.key === "late");
    expect(late?.detail).toMatch(/longest delay/);
    expect(nearMissRows(r.nearMisses, r.holdbackMs).find((x) => x.key === "held_back")?.detail).toContain("100 ms hold-back");
  });
});

describe("timeline chart", () => {
  it("stacks each slice's groups inside the box, tallest slice full height", () => {
    const r = sample();
    // 41 min in 10 s slices is 246, too many; three at a time fits.
    expect(r.timeline.bucketMs).toBe(30_000);
    expect(r.timeline.buckets).toHaveLength(82);
    const c = timelineChart(r, 640, 150, "en-GB");
    expect(c.bars).toHaveLength(82);
    expect(c.max).toBe(3);
    const first = c.bars[0]!;
    expect(first.total).toBe(3);
    expect(first.segments.reduce((a, s) => a + s.height, 0)).toBeCloseTo(150);
    expect(first.segments[0]!.y).toBeGreaterThanOrEqual(first.segments.at(-1)!.y);
    for (const b of c.bars) {
      expect(b.x).toBeGreaterThanOrEqual(0);
      expect(b.x + b.width).toBeLessThanOrEqual(640.001);
      for (const s of b.segments) expect(s.y).toBeGreaterThanOrEqual(-0.001);
    }
    expect(c.bars.reduce((a, b) => a + b.total, 0)).toBe(r.hiddenTotal);
    expect(c.bands).toEqual([{ kind: "panic", x: expect.closeTo((60_000 / (82 * 30_000)) * 640), width: expect.any(Number) }]);
    expect(c.groups.length).toBeGreaterThan(0);
    expect(first.label).toMatch(/3 things hidden$/);
  });

  it("draws an empty stream as one empty slice", () => {
    const r = mockReport({ sessionId: "1", kind: "standalone", startedAt: T0, durationMs: 0, hidden: [] });
    const c = timelineChart({ ...r, timeline: { bucketMs: 10_000, buckets: [] } }, 640, 150);
    expect(c.bars).toHaveLength(1);
    expect(c.max).toBe(1);
    expect(c.groups).toEqual([]);
  });
});

describe("report views", () => {
  const html = (el: Parameters<typeof renderToStaticMarkup>[0]) => renderToStaticMarkup(el);

  it("shows a report's numbers, timeline, kinds and near misses", () => {
    const r = sample();
    const out = html(createElement(ReportDetail, { report: r, onBack: () => {}, onDelete: () => {} }));
    expect(out).toContain("Discord Go Live");
    expect(out).toContain("Over the stream");
    expect(out).toContain('role="img"');
    expect(out).toContain("Timeline of what Veil hid. 82 slices of 30 s.");
    expect(out).toContain("Caught in the hold-back");
    expect(out).toContain("Covered a moment late");
    expect(out).toContain("Panic");
    expect(out).toContain("All reports");
    expect(out).toContain("Delete this report");
    expect(out).toContain("never what was on screen");
  });

  it("lists reports, or says there are none yet", () => {
    expect(html(createElement(ReportList, { reports: [], onOpen: () => {} }))).toContain("No stream reports yet");
    const s = summaryOf(sample());
    const out = html(createElement(ReportList, { reports: [s, { ...s, id: "2", late: 0, heldBack: 0, hiddenTotal: 0, byCategory: {} }], onOpen: () => {} }));
    expect(out).toContain("1 late cover");
    expect(out).toContain("nothing needed hiding");
    expect(out).toContain('aria-label="Stream reports"');
  });

  it("shows the lifetime counter with the stream running now added", () => {
    const l: LifetimeStats = { hiddenTotal: 210, byCategory: {}, heldBack: 0, streams: 3, protectedMs: 3_600_000, since: null };
    const out = html(createElement(LifetimeView, { lifetime: l, liveExtra: 4, onCopy: () => {} }));
    expect(out).toContain("Veil has stopped 214 leaks");
    expect(out).toContain("3 streams · 1 h protected");
    expect(out).toContain("Copy");
    expect(html(createElement(LifetimeView, { lifetime: null }))).toContain("Veil hasn&#x27;t had to hide anything yet");
  });

  it("shows the performance meter, with more figures when detailed", () => {
    expect(html(createElement(PerfView, { perf: null }))).toContain("Measuring");
    const brief = html(createElement(PerfView, { perf: PERF }));
    expect(brief).toContain("Veil is using 3.5% CPU");
    expect(brief).toContain("App (4 processes)");
    expect(brief).toContain("1.8 ms / 3.9 ms");
    expect(brief).not.toContain("Dropped frames");
    const full = html(createElement(PerfView, { perf: PERF, detailed: true }));
    expect(full).toContain("Dropped frames");
    expect(full).toContain("62 ms a round");
    expect(full).toContain("GPU use isn&#x27;t measured");
    expect(html(createElement(PerfView, { perf: { ...PERF, capturing: false } }))).toContain("Idle until you protect or practise");
  });

  it("sums up a stream that just ended", () => {
    const out = html(createElement(LastReportView, { report: summaryOf(sample()), onOpen: () => {}, onDismiss: () => {} }));
    expect(out).toContain("Stream over. Veil hid 5 things in 41 min.");
    expect(out).toContain("See report");
    expect(out).toContain('role="status"');
  });

  it("offers keep choices inside the engine's range", () => {
    for (const n of KEEP_CHOICES) {
      expect(n).toBeGreaterThanOrEqual(1);
      expect(n).toBeLessThanOrEqual(200);
    }
    expect(KEEP_CHOICES).toContain(defaultConfig().reports.keep);
  });
});

describe("mock engine reports", () => {
  let engine: MockEngine;
  let events: EventMsg[];

  beforeEach(() => {
    vi.useFakeTimers();
    let i = 0;
    const values = [0.1, 0.5, 0.2, 0.95, 0.05];
    engine = new MockEngine({ random: () => values[i++ % values.length]!, latencyMs: 0, connectDelayMs: 10, startDelayMs: 100, tickMs: 250 });
    events = [];
    engine.transport().onEvent((e) => events.push(e));
  });

  afterEach(() => {
    engine.dispose();
    vi.useRealTimers();
  });

  async function stream(ms = 250 * 40) {
    const t = engine.transport();
    await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await vi.advanceTimersByTimeAsync(100 + ms);
    await t.call("session.stop", {});
    await vi.advanceTimersByTimeAsync(300);
  }

  const of = <E extends EventMsg["event"]>(name: E) => events.filter((e) => e.event === name) as Extract<EventMsg, { event: E }>[];

  it("leaves a report and adds to the counter when a stream ends", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await t.call("practice.set", { enabled: false });
    expect((await t.call("reports.list", {})).reports).toEqual([]);
    await stream();
    const [ready] = of("reportReady");
    expect(ready).toBeDefined();
    const list = (await t.call("reports.list", {})).reports;
    expect(list).toEqual([ready!.data]);
    const r = await t.call("reports.get", { id: list[0]!.id });
    expect(r.version).toBe(REPORT_VERSION);
    expect(r.hiddenTotal).toBe(list[0]!.hiddenTotal);
    expect(r.hiddenTotal).toBeGreaterThan(0);
    const life = await t.call("lifetime.get", {});
    expect(life).toEqual(of("lifetime").at(-1)!.data);
    expect(life).toMatchObject({ hiddenTotal: r.hiddenTotal, streams: 1 });
    await expect(t.call("reports.get", { id: "nope" })).rejects.toMatchObject({ code: "bad_request" });
  });

  it("keeps no report for practice", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await t.call("practice.set", { enabled: true });
    await vi.advanceTimersByTimeAsync(250 * 20);
    await t.call("practice.set", { enabled: false });
    expect(of("reportReady")).toEqual([]);
    expect((await t.call("reports.list", {})).reports).toEqual([]);
  });

  it("follows the switches, keeps the newest, deletes, clears and resets", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const cfg = defaultConfig();
    cfg.reports = { enabled: false, keep: 2, lifetime: false, discordSummary: true };
    await t.call("config.set", { config: cfg });
    await stream();
    expect(of("reportReady")).toEqual([]);
    expect(of("lifetime")).toEqual([]);
    expect((await t.call("lifetime.get", {})).streams).toBe(0);

    cfg.reports = { ...cfg.reports, enabled: true, lifetime: true };
    await t.call("config.set", { config: cfg });
    for (let i = 0; i < 3; i++) await stream(1000);
    const kept = (await t.call("reports.list", {})).reports;
    expect(kept).toHaveLength(2);
    expect(kept[0]!.startedAt).toBeGreaterThan(kept[1]!.startedAt);

    cfg.reports = { ...cfg.reports, keep: 1 };
    await t.call("config.set", { config: cfg });
    expect((await t.call("reports.list", {})).reports).toEqual([kept[0]]);

    expect(await t.call("reports.delete", { id: "nope" })).toEqual({ deleted: false });
    expect(await t.call("reports.delete", { id: kept[0]!.id })).toEqual({ deleted: true });
    await stream(1000);
    expect(await t.call("reports.clear", {})).toEqual({ deleted: 1 });
    expect((await t.call("reports.list", {})).reports).toEqual([]);
    expect((await t.call("lifetime.get", {})).streams).toBe(4);

    const reset = await t.call("lifetime.reset", {});
    expect(reset).toMatchObject({ hiddenTotal: 0, streams: 0 });
    expect(reset.since).toBeGreaterThan(0);
    expect(of("lifetime").at(-1)!.data).toEqual(reset);
  });

  it("measures a second after the first reading", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    expect((await t.call("perf.get", {})).intervalMs).toBe(0);
    const p = await t.call("perf.get", {});
    expect(p.intervalMs).toBe(1000);
    expect(p.capturing).toBe(false);
    expect(p.processes.map((x) => x.kind)).toEqual(["engine", "app"]);
  });

  it("seeds two past reports and 214 leaks for a set-up user", async () => {
    const e = new MockEngine({ connectDelayMs: 10, onboarded: true, latencyMs: 0 });
    await vi.advanceTimersByTimeAsync(10);
    const t = e.transport();
    expect((await t.call("reports.list", {})).reports).toHaveLength(2);
    expect((await t.call("lifetime.get", {})).hiddenTotal).toBe(214);
    e.dispose();
  });
});

describe("store", () => {
  it("loads the counter, then follows reportReady and lifetime events", async () => {
    vi.useFakeTimers();
    const engine = new MockEngine({ connectDelayMs: 10, onboarded: true, latencyMs: 0 });
    const store = new VeilStore(engine.transport(), { debounceMs: 300, toastMs: 0 });
    store.start();
    await vi.advanceTimersByTimeAsync(50);
    expect(store.getState().lifetime?.hiddenTotal).toBe(214);
    expect(store.getState().lastReport).toBeNull();

    const t = engine.transport();
    await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await vi.advanceTimersByTimeAsync(800 + 250 * 20);
    await t.call("session.stop", {});
    await vi.advanceTimersByTimeAsync(300);
    const last = store.getState().lastReport;
    expect(last).not.toBeNull();
    expect(store.getState().lifetime?.hiddenTotal).toBe(214 + last!.hiddenTotal);
    expect(store.getState().lifetime?.streams).toBe(24);
    store.dismissLastReport();
    expect(store.getState().lastReport).toBeNull();
    store.stop();
    engine.dispose();
    vi.useRealTimers();
  });
});
