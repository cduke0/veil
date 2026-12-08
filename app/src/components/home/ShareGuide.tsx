import { useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { AppWindow, Check, Copy, ScreenShare } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/layout";
import { Segmented } from "@/components/ui/segmented";
import { announce } from "@/lib/announce";
import { OUTPUT_WINDOW_NAME, SHARE_GUIDES } from "@/lib/copy";
import { spring } from "@/lib/motion";
import { useStore } from "@/store/react";

/** "Share this in any app": the protected window's name and short how-tos. */
export function ShareGuide({ compact = false }: { compact?: boolean }) {
  const store = useStore();
  const [app, setApp] = useState(SHARE_GUIDES[0]?.id ?? "discord");
  const [copied, setCopied] = useState(false);
  const guide = SHARE_GUIDES.find((g) => g.id === app) ?? SHARE_GUIDES[0];

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(OUTPUT_WINDOW_NAME);
      setCopied(true);
      announce("Copied the window's name");
      setTimeout(() => setCopied(false), 1600);
    } catch {
      store.toast({ level: "warn", title: "Couldn't copy the name" });
    }
  };

  return (
    <Card as="section" className="p-5">
      <div className="flex items-start gap-3">
        <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent-soft text-accent">
          <ScreenShare className="size-[18px]" aria-hidden="true" />
        </div>
        <div className="min-w-0 flex-1">
          <h2 className="text-md font-semibold text-fg">Share this in any app</h2>
          <p className="mt-0.5 text-sm text-fg-2">
            Pick this window in your app's screen-share list. It's your screen with private things covered.
          </p>
        </div>
      </div>

      <div className="mt-4 flex items-center gap-3 rounded-lg border border-line bg-surface-2 py-2 pl-3 pr-2">
        <AppWindow className="size-4 shrink-0 text-accent" aria-hidden="true" />
        <span className="flex-1 truncate text-base font-semibold text-fg" data-selectable>
          {OUTPUT_WINDOW_NAME}
        </span>
        <Button size="sm" variant="ghost" onClick={() => void copy()} icon={copied ? <Check className="text-ok" /> : <Copy />}>
          {copied ? "Copied" : "Copy name"}
        </Button>
      </div>

      {!compact && guide && (
        <>
          <Segmented
            className="mt-4"
            label="Show steps for"
            size="sm"
            value={app}
            onChange={setApp}
            options={SHARE_GUIDES.map((g) => ({ value: g.id, label: g.name }))}
          />
          <AnimatePresence mode="wait" initial={false}>
            <motion.ol
              key={guide.id}
              initial={{ opacity: 0, x: 8 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: -8, transition: { duration: 0.1 } }}
              transition={spring.page}
              className="mt-3 space-y-2"
            >
              {guide.steps.map((step, i) => (
                <li key={step} className="flex gap-3 text-sm text-fg-2">
                  <span className="tabular grid size-5 shrink-0 place-items-center rounded-full bg-surface-3 text-2xs font-bold text-fg">
                    {i + 1}
                  </span>
                  <span className="pt-px">{step}</span>
                </li>
              ))}
            </motion.ol>
          </AnimatePresence>
          <p className="mt-4 text-xs text-fg-3">
            Don't see it, or it's black? The app is using an old capture method. Pick window sharing, or in OBS choose “Windows 10 (1903 and up)”.
          </p>
        </>
      )}
    </Card>
  );
}
