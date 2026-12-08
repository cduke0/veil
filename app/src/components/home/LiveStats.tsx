import { AnimatePresence, motion } from "motion/react";
import type { ReactNode } from "react";
import { CATEGORY_LABEL, type Category } from "@shared/config";
import { RollingNumber, SpringNumber } from "@/components/ui/number";
import { CATEGORY_COPY } from "@/lib/copy";
import { spring } from "@/lib/motion";
import { categoryCounts } from "@/store/derive";
import { useVeil } from "@/store/react";
import { Tooltip } from "@/components/ui/overlay";

function Tile({ label, children, hint }: { label: string; children: ReactNode; hint?: string }) {
  return (
    <div className="rounded-xl border border-line bg-surface px-4 py-3.5 shadow-card">
      <div className="text-xs font-medium text-fg-2">{label}</div>
      <div className="mt-1.5 font-display text-2xl font-semibold text-fg">{children}</div>
      {hint && <div className="mt-0.5 text-2xs text-fg-3">{hint}</div>}
    </div>
  );
}

/** Live numbers while protecting or practising. */
export function LiveStats() {
  const status = useVeil((s) => s.status);
  const counts = categoryCounts(status.byCategory);
  const fpsHint = status.panic
    ? "Stream held by panic"
    : status.fps >= 50
      ? "Smooth"
      : status.fps === 0
        ? "Waiting for frames"
        : "Running behind";

  return (
    <section aria-label="Live numbers">
      <div className="grid grid-cols-4 gap-3">
        <Tile label="Hidden now">
          <RollingNumber value={status.hiddenCount} />
        </Tile>
        <Tile label="This session">
          <SpringNumber value={status.sessionHiddenTotal} />
        </Tile>
        <Tile label="Frame rate" hint={fpsHint}>
          <SpringNumber value={status.fps} suffix=" fps" />
        </Tile>
        <Tile label="Delay" hint="Includes the safety hold-back">
          <SpringNumber value={status.latencyMs} suffix=" ms" />
        </Tile>
      </div>
      <div className="mt-3 flex min-h-8 flex-wrap items-center gap-1.5" role="group" aria-label="Hidden by type">
        <AnimatePresence initial={false} mode="popLayout">
          {counts.length === 0 ? (
            <motion.span key="none" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} className="px-1 text-sm text-fg-3">
              Nothing to hide right now.
            </motion.span>
          ) : (
            counts.map(({ category, count }) => (
              <motion.span
                key={category}
                layout
                initial={{ opacity: 0, scale: 0.8 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.8, transition: { duration: 0.12 } }}
                transition={spring.pop}
              >
                <Tooltip content={CATEGORY_COPY[category as Category].name}>
                  <span className="inline-flex h-7 items-center gap-2 rounded-full border border-line bg-surface-2 pl-3 pr-1 text-sm text-fg">
                    {CATEGORY_LABEL[category as Category]}
                    <span className="sr-only">:</span>
                    <span className="tabular grid h-5 min-w-5 place-items-center rounded-full bg-accent-soft px-1.5 text-2xs font-bold text-accent">
                      {count}
                    </span>
                  </span>
                </Tooltip>
              </motion.span>
            ))
          )}
        </AnimatePresence>
      </div>
    </section>
  );
}
