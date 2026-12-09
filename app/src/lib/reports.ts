// Words and shapes for stream reports, the lifetime counter and the
// performance meter. Display only: the engine builds the reports (Rust),
// this turns its counts into sentences and chart geometry.

import { CATEGORY_GROUP, type Category, type CategoryGroup } from "@shared/config";
import type {
  LifetimeStats,
  NearMisses,
  PerfStats,
  ReportSpan,
  ReportSummary,
  SpanKind,
  StreamKind,
  StreamReport,
  TimelineBucket,
} from "@shared/protocol";
import { plural } from "@/store/derive";
import { CATEGORY_COPY, GROUP_COPY } from "./copy";
import { cssColor, GROUP_COLORS } from "./overlayStyle";

/** "1 h 5 min", "41 min", "12 s". */
export function formatDuration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const min = Math.round(s / 60);
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const rest = min % 60;
  return rest ? `${h} h ${rest} min` : `${h} h`;
}

/** "Sat 6 Dec, 8:42 pm" in the user's locale. */
export function formatWhen(unixMs: number, locale?: string): string {
  const d = new Date(unixMs);
  const day = d.toLocaleDateString(locale, { weekday: "short", day: "numeric", month: "short" });
  const time = d.toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  return `${day}, ${time}`;
}

/** "6 Dec 2025". */
export function formatDay(unixMs: number, locale?: string): string {
  return new Date(unixMs).toLocaleDateString(locale, { day: "numeric", month: "short", year: "numeric" });
}

/** What the stream was. */
export function sessionKindLabel(kind: StreamKind): string {
  switch (kind) {
    case "standalone":
      return "Protected window";
    case "dm":
      return "Discord DM call";
    case "group_dm":
      return "Discord group call";
    case "guild_voice":
      return "Discord Go Live";
    case "stage":
      return "Discord Stage";
    case "call":
      return "Discord call";
    default:
      return "Protected stream";
  }
}

/** "1.2 GB", "180 MB", "900 KB". */
export function formatBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  return `${Math.max(0, Math.round(bytes / 1024))} KB`;
}

/** "2.1%", "<0.1%", "12%". */
export function formatPercent(p: number): string {
  if (p <= 0) return "0%";
  if (p < 0.1) return "<0.1%";
  return p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

/** "3.4 ms". */
export function formatMs(ms: number): string {
  return ms < 10 ? `${ms.toFixed(1)} ms` : `${Math.round(ms)} ms`;
}

/** The performance meter's headline. */
export function perfHeadline(p: PerfStats | null): string {
  if (!p || p.intervalMs === 0) return "Measuring how much of your PC Veil uses…";
  return `Veil is using ${formatPercent(p.cpuPercent)} CPU and ${formatBytes(p.memoryBytes)} of memory`;
}

/** Near misses worth a mention: caught in the hold-back plus covered late. */
export function nearMissCount(s: Pick<ReportSummary, "heldBack" | "late">): number {
  return s.heldBack + s.late;
}

/** "Veil hid 12 things in 41 min." */
export function summaryLine(s: ReportSummary): string {
  const things = s.hiddenTotal === 0 ? "Nothing needed hiding" : `Veil hid ${plural(s.hiddenTotal, "thing")}`;
  return `${things} in ${formatDuration(s.durationMs)}.`;
}

/** "2 caught in the hold-back · 1 covered a moment late", or null. */
export function nearMissLine(s: Pick<ReportSummary, "heldBack" | "late">): string | null {
  const parts: string[] = [];
  if (s.heldBack) parts.push(`${s.heldBack} caught in the hold-back`);
  if (s.late) parts.push(`${s.late} covered a moment late`);
  return parts.length ? parts.join(" · ") : null;
}

/** The biggest kinds first: [category, count]. */
export function topCategories(byCategory: Partial<Record<Category, number>>, n = 3): [Category, number][] {
  return (Object.entries(byCategory) as [Category, number][])
    .filter(([, v]) => v > 0)
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .slice(0, n);
}

/** "Emails 4 · API keys 2". */
export function topCategoriesLine(byCategory: Partial<Record<Category, number>>, n = 3): string {
  return topCategories(byCategory, n)
    .map(([c, v]) => `${CATEGORY_COPY[c].name} ${v}`)
    .join(" · ");
}

/** "Veil has stopped 214 leaks", the lifetime counter's line. */
export function lifetimeLine(l: LifetimeStats | null): string {
  const n = l?.hiddenTotal ?? 0;
  if (n === 0) return "Veil hasn't had to hide anything yet";
  return `Veil has stopped ${n.toLocaleString("en")} ${n === 1 ? "leak" : "leaks"}`;
}

/** What "Copy" puts on the clipboard: a count and nothing else. */
export function lifetimeShareText(l: LifetimeStats | null): string {
  const n = l?.hiddenTotal ?? 0;
  const streams = l?.streams ?? 0;
  return `Veil has stopped ${n.toLocaleString("en")} ${n === 1 ? "leak" : "leaks"} across ${plural(streams, "stream")}.`;
}

export const SPAN_COPY: Record<SpanKind, { name: string; description: string }> = {
  panic: { name: "Panic", description: "You hit panic: viewers saw a frozen or black frame." },
  paused: { name: "Paused", description: "The pause screen was up." },
  protection_off: { name: "Protection off", description: "You turned protection off: viewers saw your screen as it was." },
  fail_safe: { name: "Fail-safe", description: "Veil fell behind, so changing areas stayed covered or the stream froze until it caught up." },
};

/** One row of the near-miss list. */
export interface NearMissRow {
  key: string;
  label: string;
  value: string;
  detail: string;
  tone: "ok" | "neutral" | "warn";
}

/** The stream delay a report ran with: "100 ms hold-back", or "100–400 ms delay, at most 240 ms used". */
export function delaySummary(r: Pick<StreamReport, "holdbackMs" | "maxDelayMs" | "peakDelayMs">): string {
  if (r.maxDelayMs === undefined || r.maxDelayMs <= r.holdbackMs) return `${r.holdbackMs} ms hold-back`;
  const range = `${r.holdbackMs}–${r.maxDelayMs} ms delay`;
  return r.peakDelayMs !== undefined && r.peakDelayMs > r.holdbackMs ? `${range}, at most ${r.peakDelayMs} ms used` : range;
}

/**
 * The near misses, in the order they're shown, leaving out what didn't
 * happen. `adaptive`: the delay moved with how long checks took, so it had
 * no single length.
 */
export function nearMissRows(n: NearMisses, holdbackMs: number, adaptive = false): NearMissRow[] {
  const rows: NearMissRow[] = [];
  if (n.heldBack) {
    rows.push({
      key: "held_back",
      label: "Caught in the hold-back",
      value: String(n.heldBack),
      detail: adaptive
        ? "Covered before the frame Veil read it in reached viewers, so those frames never showed it."
        : `Covered within the ${holdbackMs} ms hold-back of the frame Veil read it in, so those frames never showed it.`,
      tone: "ok",
    });
  }
  if (n.whileChecking) {
    rows.push({
      key: "while_checking",
      label: "Covered while checking",
      value: String(n.whileChecking),
      detail: "Its spot was already covered as “checking”, so viewers saw the cover, then the hide.",
      tone: "ok",
    });
  }
  if (n.late) {
    rows.push({
      key: "late",
      label: "Covered a moment late",
      value: String(n.late),
      detail: adaptive
        ? `Covered after the delay ran out: viewers may have seen it for up to ${formatMs(n.lateMaxMs)}. A longer hold-back or longest delay (Stream safety) gives Veil more time.`
        : `Covered after the hold-back ran out: viewers may have seen it for up to ${formatMs(n.lateMaxMs)}. A longer hold-back (Stream safety) gives Veil more time.`,
      tone: "warn",
    });
  }
  if (n.checkingMs >= 1000) {
    rows.push({
      key: "checking",
      label: "“Checking” covers on stream",
      value: formatDuration(n.checkingMs),
      detail: "New things stay covered until Veil has read them.",
      tone: "neutral",
    });
  }
  const episodes: [string, SpanKind, NearMisses["panic"]][] = [
    ["panic", "panic", n.panic],
    ["paused", "paused", n.paused],
    ["protection_off", "protection_off", n.protectionOff],
    ["fail_safe", "fail_safe", n.failSafe],
  ];
  for (const [key, kind, e] of episodes) {
    if (!e.count) continue;
    rows.push({
      key,
      label: SPAN_COPY[kind].name,
      value: `${plural(e.count, "time")} · ${formatDuration(e.totalMs)}`,
      detail: SPAN_COPY[kind].description,
      tone: kind === "protection_off" || kind === "fail_safe" ? "warn" : "neutral",
    });
  }
  if (n.reveals) {
    rows.push({
      key: "reveals",
      label: "Revealed by you",
      value: String(n.reveals),
      detail: topCategoriesLine(n.revealsByCategory) || "Things you clicked to show, just that once.",
      tone: "neutral",
    });
  }
  return rows;
}

// -- the timeline chart -------------------------------------------------------

/** Groups in a fixed stacking order (bottom first). */
export const CHART_GROUPS: readonly CategoryGroup[] = [
  "logins_and_secrets",
  "money",
  "personal_details",
  "notifications",
  "discord",
  "browser",
  "coding",
  "whole_apps_and_sites",
  "gaming",
];

export function groupColor(g: CategoryGroup): string {
  return cssColor(GROUP_COLORS[g]);
}

export function groupName(g: CategoryGroup): string {
  return GROUP_COPY[g].name;
}

/** A bucket's things by group. */
export function bucketGroups(b: TimelineBucket): Partial<Record<CategoryGroup, number>> {
  const out: Partial<Record<CategoryGroup, number>> = {};
  for (const [c, n] of Object.entries(b.hidden) as [Category, number][]) {
    if (!n) continue;
    const g = CATEGORY_GROUP[c];
    out[g] = (out[g] ?? 0) + n;
  }
  return out;
}

export interface ChartBar {
  index: number;
  x: number;
  width: number;
  /** Stacked segments, bottom first. */
  segments: { group: CategoryGroup; y: number; height: number; count: number }[];
  total: number;
  heldBack: number;
  late: number;
  /** 0..1: share of the slice with a "checking" cover. */
  checking: number;
  /** "8:42 pm – 8:43 pm: 3 hidden" for the bar's tooltip / screen readers. */
  label: string;
}

export interface ChartBand {
  kind: SpanKind;
  x: number;
  width: number;
}

export interface Chart {
  bars: ChartBar[];
  bands: ChartBand[];
  /** The tallest bar's count (the y axis' top). */
  max: number;
  groups: CategoryGroup[];
}

/**
 * Geometry for the timeline chart in a `width` × `height` box (bars from the
 * bottom). Bands are spans placed on the same time axis.
 */
export function timelineChart(r: StreamReport, width: number, height: number, locale?: string): Chart {
  const buckets = r.timeline.buckets.length ? r.timeline.buckets : [{ hidden: {}, heldBack: 0, late: 0, checkingMs: 0 }];
  const n = buckets.length;
  const slot = width / n;
  const gap = Math.min(4, slot * 0.25);
  const totals = buckets.map((b) => Object.values(b.hidden).reduce((a, v) => a + (v ?? 0), 0));
  const max = Math.max(1, ...totals);
  const used = new Set<CategoryGroup>();
  const time = (ms: number) => new Date(r.startedAt + ms).toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
  const bars: ChartBar[] = buckets.map((b, i) => {
    const groups = bucketGroups(b);
    let y = height;
    const segments: ChartBar["segments"] = [];
    for (const g of CHART_GROUPS) {
      const count = groups[g] ?? 0;
      if (!count) continue;
      used.add(g);
      const h = (count / max) * height;
      y -= h;
      segments.push({ group: g, y, height: h, count });
    }
    const start = i * r.timeline.bucketMs;
    const end = Math.min(r.durationMs, start + r.timeline.bucketMs);
    return {
      index: i,
      x: i * slot + gap / 2,
      width: Math.max(1, slot - gap),
      segments,
      total: totals[i] ?? 0,
      heldBack: b.heldBack,
      late: b.late,
      checking: Math.min(1, b.checkingMs / Math.max(1, r.timeline.bucketMs)),
      label: `${time(start)} to ${time(Math.max(start, end))}: ${plural(totals[i] ?? 0, "thing")} hidden`,
    };
  });
  const span = Math.max(1, n * r.timeline.bucketMs);
  const bands: ChartBand[] = r.spans.map((s: ReportSpan) => ({
    kind: s.kind,
    x: (s.startMs / span) * width,
    width: Math.max(2, (s.durationMs / span) * width),
  }));
  return { bars, bands, max, groups: CHART_GROUPS.filter((g) => used.has(g)) };
}
