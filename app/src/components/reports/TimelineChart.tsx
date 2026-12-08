import type { StreamReport } from "@shared/protocol";
import { formatDuration, groupColor, groupName, SPAN_COPY, timelineChart } from "@/lib/reports";

const W = 640;
const H = 150;
const BAND_H = 8;

const BAND_COLOR: Record<string, string> = {
  panic: "var(--danger)",
  paused: "var(--fg-3)",
  protection_off: "var(--warn)",
  fail_safe: "var(--accent)",
};

/**
 * What was hidden over the stream: one bar per slice, stacked by kind of
 * thing, with a strip underneath for panic, pause, protection off and the
 * fail-safe. The whole chart is described in text for screen readers.
 */
export function TimelineChart({ report }: { report: StreamReport }) {
  const chart = timelineChart(report, W, H);
  const kinds = [...new Set(report.spans.map((s) => s.kind))];
  const slice = formatDuration(report.timeline.bucketMs);
  const description = `${chart.bars.length} slices of ${slice}. The busiest had ${chart.max === 1 && chart.bars.every((b) => b.total === 0) ? "nothing" : `${chart.max} things`} hidden.`;
  return (
    <figure className="m-0">
      <svg
        viewBox={`0 0 ${W} ${H + BAND_H + 6}`}
        className="h-auto w-full overflow-visible"
        role="img"
        aria-label={`Timeline of what Veil hid. ${description}`}
      >
        {/* baseline */}
        <line x1={0} x2={W} y1={H + 0.5} y2={H + 0.5} stroke="var(--line-strong)" strokeWidth={1} />
        {chart.bars.map((b) => (
          <g key={b.index}>
            <title>{b.label}</title>
            {b.checking > 0 && (
              <rect x={b.x} y={0} width={b.width} height={H} fill="var(--warn-soft)" opacity={Math.max(0.25, b.checking)} rx={2} />
            )}
            {b.segments.map((s, i) => (
              <rect
                key={s.group}
                x={b.x}
                y={s.y}
                width={b.width}
                height={Math.max(1, s.height - (i === b.segments.length - 1 ? 0 : 1))}
                fill={groupColor(s.group)}
                rx={Math.min(3, b.width / 3)}
              />
            ))}
            {b.late > 0 && <circle cx={b.x + b.width / 2} cy={Math.max(5, (b.segments.at(-1)?.y ?? H) - 6)} r={3} fill="var(--warn)" />}
          </g>
        ))}
        {chart.bands.map((band, i) => (
          <rect key={i} x={band.x} y={H + 4} width={band.width} height={BAND_H} rx={2} fill={BAND_COLOR[band.kind]}>
            <title>{SPAN_COPY[band.kind].name}</title>
          </rect>
        ))}
      </svg>
      <figcaption className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-fg-2">
        {chart.groups.map((g) => (
          <span key={g} className="inline-flex items-center gap-1.5">
            <span className="size-2.5 rounded-[3px]" style={{ background: groupColor(g) }} aria-hidden="true" />
            {groupName(g)}
          </span>
        ))}
        {chart.bars.some((b) => b.checking > 0) && (
          <span className="inline-flex items-center gap-1.5">
            <span className="size-2.5 rounded-[3px] bg-warn-soft ring-1 ring-warn/40" aria-hidden="true" />
            &ldquo;Checking&rdquo; covers
          </span>
        )}
        {chart.bars.some((b) => b.late > 0) && (
          <span className="inline-flex items-center gap-1.5">
            <span className="size-2 rounded-full bg-warn" aria-hidden="true" />
            Covered a moment late
          </span>
        )}
        {kinds.map((k) => (
          <span key={k} className="inline-flex items-center gap-1.5">
            <span className="h-1.5 w-3 rounded-sm" style={{ background: BAND_COLOR[k] }} aria-hidden="true" />
            {SPAN_COPY[k].name}
          </span>
        ))}
        <span className="ml-auto text-fg-3">Each bar is {slice}</span>
      </figcaption>
    </figure>
  );
}
