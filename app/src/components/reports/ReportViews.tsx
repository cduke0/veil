// The Reports page's pieces, as plain components (data in, callbacks out)
// so they can be rendered and tested without an engine.

import type { ReactNode } from "react";
import { motion } from "motion/react";
import { ArrowLeft, ChevronRight, History, Trash2 } from "lucide-react";
import type { Category } from "@shared/config";
import type { ReportSummary, StreamReport } from "@shared/protocol";
import { Button } from "@/components/ui/button";
import { Badge, EmptyState } from "@/components/ui/feedback";
import { Card } from "@/components/ui/layout";
import { CATEGORY_COPY, STRICTNESS_COPY } from "@/lib/copy";
import { itemVariants, listVariants } from "@/lib/motion";
import {
  formatDuration,
  formatWhen,
  nearMissCount,
  delaySummary,
  nearMissRows,
  sessionKindLabel,
  topCategories,
  topCategoriesLine,
} from "@/lib/reports";
import { plural } from "@/store/derive";
import { TimelineChart } from "./TimelineChart";

function Stat({ label, value, hint }: { label: string; value: ReactNode; hint?: string }) {
  return (
    <div className="rounded-xl border border-line bg-surface px-4 py-3.5 shadow-card">
      <div className="text-xs font-medium text-fg-2">{label}</div>
      <div className="tabular mt-1.5 font-display text-2xl font-semibold text-fg">{value}</div>
      {hint && <div className="mt-0.5 text-2xs text-fg-3">{hint}</div>}
    </div>
  );
}

/** Every report kept on this PC, newest first. */
export function ReportList({ reports, onOpen }: { reports: ReportSummary[]; onOpen: (id: string) => void }) {
  if (reports.length === 0) {
    return (
      <Card>
        <EmptyState icon={<History />} title="No stream reports yet">
          After your next protected stream, a report of what Veil hid shows up here. It stays on this PC.
        </EmptyState>
      </Card>
    );
  }
  return (
    <motion.ul variants={listVariants} initial="hidden" animate="show" className="space-y-2" aria-label="Stream reports">
      {reports.map((r) => {
        const near = nearMissCount(r);
        return (
          <motion.li key={r.id} variants={itemVariants}>
            <button
              type="button"
              onClick={() => onOpen(r.id)}
              className="group flex w-full items-center gap-4 rounded-xl border border-line bg-surface px-4 py-3.5 text-left shadow-card transition-colors duration-150 hover:bg-surface-2"
            >
              <span className="tabular grid size-11 shrink-0 place-items-center rounded-lg bg-accent-soft font-display text-lg font-semibold text-accent">
                {r.hiddenTotal}
              </span>
              <span className="min-w-0 flex-1">
                <span className="block text-base font-semibold text-fg">{formatWhen(r.startedAt)}</span>
                <span className="mt-0.5 block truncate text-sm text-fg-2">
                  {sessionKindLabel(r.sessionKind)} · {formatDuration(r.durationMs)}
                  {r.hiddenTotal > 0 ? ` · ${topCategoriesLine(r.byCategory, 2)}` : " · nothing needed hiding"}
                </span>
              </span>
              {r.late > 0 ? (
                <Badge tone="warn">{plural(r.late, "late cover")}</Badge>
              ) : near > 0 ? (
                <Badge tone="ok">{plural(near, "near miss", "near misses")}</Badge>
              ) : null}
              <ChevronRight className="size-4 text-fg-3 transition-transform duration-150 group-hover:translate-x-0.5" aria-hidden="true" />
            </button>
          </motion.li>
        );
      })}
    </motion.ul>
  );
}

/** One report: the headline numbers, the timeline, kinds and near misses. */
export function ReportDetail({
  report,
  onBack,
  onDelete,
}: {
  report: StreamReport;
  onBack?: () => void;
  onDelete?: () => void;
}) {
  const kinds = topCategories(report.byCategory, 99);
  const adaptive = report.maxDelayMs !== undefined && report.maxDelayMs > report.holdbackMs;
  const rows = nearMissRows(report.nearMisses, report.holdbackMs, adaptive);
  const top = kinds[0]?.[1] ?? 1;
  return (
    <div>
      <div className="mb-5 flex items-center gap-2">
        {onBack && (
          <Button variant="ghost" size="sm" icon={<ArrowLeft />} onClick={onBack}>
            All reports
          </Button>
        )}
        <div className="ml-auto">
          {onDelete && (
            <Button variant="ghost" size="sm" icon={<Trash2 />} onClick={onDelete}>
              Delete this report
            </Button>
          )}
        </div>
      </div>
      <h2 className="font-display text-xl font-semibold text-fg">{formatWhen(report.startedAt)}</h2>
      <p className="mt-1 text-sm text-fg-2">
        {sessionKindLabel(report.sessionKind)} · {formatDuration(report.durationMs)} · {STRICTNESS_COPY[report.strictness].name},{" "}
        {delaySummary(report)}
      </p>

      <div className="mt-5 grid grid-cols-4 gap-3">
        <Stat label="Hidden" value={report.hiddenTotal} hint={`At most ${report.peakHidden} at once`} />
        <Stat label="Caught in the hold-back" value={report.nearMisses.heldBack} hint="Viewers never saw them" />
        <Stat
          label="Covered late"
          value={report.nearMisses.late}
          hint={report.nearMisses.late ? `Up to ${report.nearMisses.lateMaxMs} ms` : "None"}
        />
        <Stat label="Checking covers" value={formatDuration(report.nearMisses.checkingMs)} hint="While Veil read new things" />
      </div>

      <section className="mt-7" aria-label="Timeline">
        <h3 className="mb-2.5 px-1 text-sm font-semibold text-fg">Over the stream</h3>
        <Card className="px-5 pb-4 pt-5">
          <TimelineChart report={report} />
        </Card>
      </section>

      <div className="mt-7 grid grid-cols-2 gap-5">
        <section aria-label="What was hidden">
          <h3 className="mb-2.5 px-1 text-sm font-semibold text-fg">What was hidden</h3>
          <Card className="px-4 py-3">
            {kinds.length === 0 ? (
              <p className="py-2 text-sm text-fg-2">Nothing needed hiding.</p>
            ) : (
              <ul className="space-y-2.5">
                {kinds.map(([c, n]: [Category, number]) => (
                  <li key={c}>
                    <div className="flex items-baseline justify-between gap-3 text-sm">
                      <span className="text-fg">{CATEGORY_COPY[c].name}</span>
                      <span className="tabular font-semibold text-fg">{n}</span>
                    </div>
                    <div className="mt-1 h-1.5 rounded-full bg-surface-2">
                      <div className="h-full rounded-full bg-accent-fill" style={{ width: `${Math.max(4, (n / top) * 100)}%` }} />
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </section>
        <section aria-label="Near misses">
          <h3 className="mb-2.5 px-1 text-sm font-semibold text-fg">Near misses</h3>
          <Card className="px-4 py-3">
            {rows.length === 0 ? (
              <p className="py-2 text-sm text-fg-2">No near misses: nothing came close.</p>
            ) : (
              <ul className="divide-y divide-line">
                {rows.map((row) => (
                  <li key={row.key} className="py-2.5 first:pt-1 last:pb-1">
                    <div className="flex items-baseline justify-between gap-3 text-sm">
                      <span className="font-medium text-fg">{row.label}</span>
                      <span className={row.tone === "warn" ? "tabular font-semibold text-warn" : row.tone === "ok" ? "tabular font-semibold text-ok" : "tabular font-semibold text-fg"}>
                        {row.value}
                      </span>
                    </div>
                    <p className="mt-0.5 text-xs text-fg-2">{row.detail}</p>
                  </li>
                ))}
              </ul>
            )}
          </Card>
        </section>
      </div>
      <p className="mt-6 px-1 text-xs text-fg-3">
        Reports hold kinds, counts and times only: never what was on screen. They stay on this PC.
      </p>
    </div>
  );
}
