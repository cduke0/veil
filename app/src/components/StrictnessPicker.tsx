import { AnimatePresence, motion } from "motion/react";
import type { Config, Strictness } from "@shared/config";
import type { UpdateConfig } from "@/components/ConfigGate";
import { Segmented } from "@/components/ui/segmented";
import { STRICTNESS_COPY } from "@/lib/copy";
import { defaultHoldback } from "@/store/configEdit";

const LEVELS: Strictness[] = ["relaxed", "balanced", "paranoid"];

/** Relaxed, Balanced or Paranoid, with a line on what the choice means. What to hide and setup. */
export function StrictnessPicker({ config, update }: { config: Config; update: UpdateConfig }) {
  return (
    <>
      <Segmented
        stretch
        label="Strictness"
        value={config.strictness}
        onChange={(s) =>
          update((c) => {
            // Keep the hold-back in step unless the user tuned it by hand.
            if (c.stream.holdbackMs === defaultHoldback(c.strictness)) c.stream.holdbackMs = defaultHoldback(s);
            c.stream.maxDelayMs = Math.max(c.stream.maxDelayMs, c.stream.holdbackMs);
            c.strictness = s;
          })
        }
        options={LEVELS.map((l) => ({
          value: l,
          label: (
            <span>
              {STRICTNESS_COPY[l].name}
              <span className="ml-1.5 text-xs font-normal text-fg-3">{STRICTNESS_COPY[l].summary}</span>
            </span>
          ),
        }))}
      />
      <div className="relative mt-3 min-h-[40px]">
        <AnimatePresence mode="wait" initial={false}>
          <motion.p
            key={config.strictness}
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4, transition: { duration: 0.1 } }}
            className="px-1 text-sm text-fg-2"
          >
            {STRICTNESS_COPY[config.strictness].detail}
          </motion.p>
        </AnimatePresence>
      </div>
    </>
  );
}
