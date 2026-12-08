// Home's report pieces: the "stream over" summary, the lifetime counter and
// the performance meter. Each has a plain view (props in) and a connected
// version that reads the store.

import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Copy, Cpu, Gauge, History, MemoryStick, ShieldCheck, X } from "lucide-react";
import type { LifetimeStats, PerfStats, ReportSummary } from "@shared/protocol";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/layout";
import { useNav } from "@/lib/nav";
import {
  formatBytes,
  formatDay,
  formatDuration,
  formatMs,
  formatPercent,
  lifetimeLine,
  lifetimeShareText,
  nearMissLine,
  perfHeadline,
  summaryLine,
  topCategoriesLine,
} from "@/lib/reports";
import { plural } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

// -- "stream over" ------------------------------------------------------------

export function LastReportView({ report, onOpen, onDismiss }: { report: ReportSummary; onOpen: () => void; onDismiss: () => void }) {
  const near = nearMissLine(report);
  const kinds = topCategoriesLine(report.byCategory);
  return (
    <motion.div
      initial={{ opacity: 0, y: -6 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -6, transition: { duration: 0.12 } }}
      role="status"
      className="flex items-start gap-3 rounded-xl border border-line bg-accent-soft px-4 py-3.5"
    >
      <span className="mt-0.5 text-accent [&_svg]:size-[18px]">
        <History aria-hidden="true" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold text-fg">Stream over. {summaryLine(report)}</div>
        <div className="mt-0.5 text-sm text-fg-2">
          {[kinds, near].filter(Boolean).join(" · ") || "No near misses."}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        <Button size="sm" variant="secondary" onClick={onOpen}>
          See report
        </Button>
        <Button size="icon-sm" variant="ghost" aria-label="Dismiss" onClick={onDismiss}>
          <X />
        </Button>
      </div>
    </motion.div>
  );
}

/** Shown once a stream ends, until dismissed or opened. */
export function LastReportCard() {
  const store = useStore();
  const report = useVeil((s) => s.lastReport);
  const { navigate } = useNav();
  return (
    <AnimatePresence initial={false}>
      {report && (
        <LastReportView
          key={report.id}
          report={report}
          onOpen={() => {
            store.dismissLastReport();
            navigate("reports");
          }}
          onDismiss={() => store.dismissLastReport()}
        />
      )}
    </AnimatePresence>
  );
}

// -- the lifetime counter -----------------------------------------------------

export function LifetimeView({
  lifetime,
  liveExtra = 0,
  onCopy,
  copied = false,
}: {
  lifetime: LifetimeStats | null;
  /** Things hidden in the stream running now (not counted until it ends). */
  liveExtra?: number;
  onCopy?: () => void;
  copied?: boolean;
}) {
  const total = (lifetime?.hiddenTotal ?? 0) + liveExtra;
  const shown: LifetimeStats | null = lifetime ? { ...lifetime, hiddenTotal: total } : total ? { hiddenTotal: total, byCategory: {}, heldBack: 0, streams: 0, protectedMs: 0, since: null } : null;
  const detail = lifetime?.streams
    ? `${plural(lifetime.streams, "stream")} · ${formatDuration(lifetime.protectedMs)} protected${lifetime.since ? ` · since ${formatDay(lifetime.since)}` : ""}`
    : "Counts what Veil hides across every protected stream. Only on this PC.";
  return (
    <Card className="flex items-center gap-4 px-4 py-3.5">
      <span className="grid size-10 shrink-0 place-items-center rounded-lg bg-ok-soft text-ok [&_svg]:size-5">
        <ShieldCheck aria-hidden="true" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="font-display text-lg font-semibold text-fg">{lifetimeLine(shown)}</div>
        <div className="mt-0.5 truncate text-sm text-fg-2">{detail}</div>
      </div>
      {onCopy && total > 0 && (
        <Button size="sm" variant="ghost" icon={<Copy />} onClick={onCopy}>
          {copied ? "Copied" : "Copy"}
        </Button>
      )}
    </Card>
  );
}

export function LifetimeCard() {
  const lifetime = useVeil((s) => s.lifetime);
  const enabled = useVeil((s) => s.config?.reports.lifetime ?? true);
  const live = useVeil((s) => (s.status.state === "live" ? s.status.sessionHiddenTotal : 0));
  const [copied, setCopied] = useState(false);
  if (!enabled) return null;
  const copy = () => {
    void navigator.clipboard
      ?.writeText(lifetimeShareText(lifetime ? { ...lifetime, hiddenTotal: lifetime.hiddenTotal + live } : null))
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1600);
      })
      .catch(() => {});
  };
  return <LifetimeView lifetime={lifetime} liveExtra={live} onCopy={copy} copied={copied} />;
}

// -- the performance meter ----------------------------------------------------

/** `perf.get` once a second while mounted and connected. */
export function usePerf(): PerfStats | null {
  const store = useStore();
  const connected = useVeil((s) => s.connection.state === "connected");
  const [perf, setPerf] = useState<PerfStats | null>(null);
  useEffect(() => {
    if (!connected) return;
    let alive = true;
    const poll = () =>
      void store
        .call("perf.get", {})
        .then((p) => alive && setPerf(p))
        .catch(() => {});
    poll();
    const t = setInterval(poll, 1000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [store, connected]);
  return perf;
}

function Figure({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0">
      <div className="text-2xs font-medium text-fg-3">{label}</div>
      <div className="tabular mt-0.5 truncate text-sm font-semibold text-fg">{value}</div>
    </div>
  );
}

export function PerfView({ perf, detailed = false }: { perf: PerfStats | null; detailed?: boolean }) {
  const ready = perf !== null && perf.intervalMs > 0;
  const engine = perf?.processes.find((p) => p.kind === "engine");
  const app = perf?.processes.find((p) => p.kind === "app");
  return (
    <Card className="px-4 py-3.5" as="section">
      <div className="flex items-center gap-3">
        <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-surface-2 text-fg-2 [&_svg]:size-4">
          <Gauge aria-hidden="true" />
        </span>
        <div className="min-w-0 flex-1 text-base font-medium text-fg" aria-live="polite">
          {perfHeadline(perf)}
        </div>
      </div>
      {ready && (
        <div className="mt-3 grid grid-cols-4 gap-3 border-t border-line pt-3">
          {engine && <Figure label="Engine" value={`${formatPercent(engine.cpuPercent)} · ${formatBytes(engine.memoryBytes)}`} />}
          {app && <Figure label={`App${app.count > 1 ? ` (${app.count} processes)` : ""}`} value={`${formatPercent(app.cpuPercent)} · ${formatBytes(app.memoryBytes)}`} />}
          {perf.capturing ? (
            <>
              <Figure label="Frames in / out" value={`${Math.round(perf.captureFps)} / ${Math.round(perf.outputFps)} fps`} />
              <Figure label="Compose (p50 / p95)" value={`${formatMs(perf.composeMs.p50)} / ${formatMs(perf.composeMs.p95)}`} />
              {detailed && (
                <>
                  <Figure label="Capture (p50 / p95)" value={`${formatMs(perf.captureMs.p50)} / ${formatMs(perf.captureMs.p95)}`} />
                  <Figure label="Text reading" value={perf.ocrRoundsPerSec > 0 ? `${formatMs(perf.ocrRoundMs)} a round · ${perf.ocrRoundsPerSec.toFixed(1)}/s` : "Idle"} />
                  <Figure label="Delay" value={formatMs(perf.latencyMs)} />
                  <Figure label="Dropped frames" value={String(perf.droppedFrames)} />
                </>
              )}
            </>
          ) : (
            <Figure label="Frames" value="Idle until you protect or practise" />
          )}
        </div>
      )}
      {detailed && (
        <p className="mt-3 flex items-center gap-1.5 text-xs text-fg-3">
          <Cpu className="size-3.5" aria-hidden="true" />
          <MemoryStick className="size-3.5" aria-hidden="true" />
          Share of your whole PC's CPU; memory in use. GPU use isn't measured.
        </p>
      )}
    </Card>
  );
}

export function PerfCard({ detailed = false }: { detailed?: boolean }) {
  const perf = usePerf();
  return <PerfView perf={perf} detailed={detailed} />;
}
