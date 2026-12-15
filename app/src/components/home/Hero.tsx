import { useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { BellRing, FileText, FlaskConical, Play, Power, RefreshCw, ShieldCheck, Square } from "lucide-react";
import { TurnOnButton } from "@/components/TurnOffDialog";
import { VeilMark, type Glyph } from "@/components/VeilMark";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/feedback";
import { RollingNumber } from "@/components/ui/number";
import { sendTestNotification, startPractice } from "@/engine/practice";
import { cn } from "@/lib/cn";
import { TURN_OFF_COPY } from "@/lib/copy";
import { spring } from "@/lib/motion";
import { askTurnOff } from "@/lib/power";
import { heroState, isActive, type HeroKind, type Tone } from "@/store/derive";
import { useHost, useStore, useVeil } from "@/store/react";
import { SourcePicker } from "./SourcePicker";

const GLYPH: Record<HeroKind, Glyph> = {
  connecting: "eye",
  off: "pause",
  offline: "alert",
  idle: "eye",
  starting: "eye",
  protecting: "eye",
  practice: "eye",
  live_discord: "eye",
  paused: "pause",
  panic: "alert",
  protection_off: "alert",
  attention: "alert",
};

const BACKDROP: Record<Tone, string> = {
  neutral: "transparent",
  active: "var(--accent-soft)",
  warn: "var(--warn-soft)",
  danger: "var(--danger-soft)",
};

/** The dashboard's headline: what Veil is doing right now, and the next action. */
export function Hero() {
  const store = useStore();
  const host = useHost();
  const connection = useVeil((s) => s.connection);
  const status = useVeil((s) => s.status);
  const health = useVeil((s) => s.health);
  const config = useVeil((s) => s.config);
  const hero = heroState(connection, status, health, config);
  const [picker, setPicker] = useState<"start" | "switch" | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const active = isActive(status);

  const act = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } finally {
      setBusy(null);
    }
  };

  const stop = () => act("stop", () => store.run("session.stop", {}, "Couldn't stop protecting"));
  const practice = (enabled: boolean) =>
    act("practice", () => (enabled ? startPractice(store, host) : store.run("practice.set", { enabled }, "Couldn't change practice mode")));

  let actions: React.ReactNode = null;
  switch (hero.kind) {
    case "idle":
    case "attention":
      actions = active ? (
        <Button size="lg" icon={<Square />} loading={busy === "stop"} onClick={() => void stop()}>
          Stop protecting
        </Button>
      ) : (
        <>
          <Button variant="primary" size="lg" icon={<ShieldCheck />} onClick={() => setPicker("start")}>
            Start protecting
          </Button>
          <Button size="lg" icon={<FlaskConical />} loading={busy === "practice"} onClick={() => void practice(true)}>
            Practice
          </Button>
        </>
      );
      break;
    case "starting":
      actions = (
        <Button size="lg" icon={<Square />} loading={busy === "stop"} onClick={() => void stop()}>
          Cancel
        </Button>
      );
      break;
    case "protecting":
      actions = (
        <>
          <Button size="lg" icon={<Square />} loading={busy === "stop"} onClick={() => void stop()}>
            Stop protecting
          </Button>
          <Button size="lg" variant="ghost" icon={<RefreshCw />} onClick={() => setPicker("switch")}>
            Switch source
          </Button>
        </>
      );
      break;
    case "practice":
      actions = (
        <>
          <Button variant="primary" size="lg" icon={<FileText />} onClick={() => void host.openTestSheet().catch(() => {})}>
            Open practice sheet
          </Button>
          <Button size="lg" variant="ghost" icon={<BellRing />} onClick={() => void sendTestNotification(store, host)}>
            Test notification
          </Button>
          <Button size="lg" icon={<Square />} loading={busy === "practice"} onClick={() => void practice(false)}>
            Stop practice
          </Button>
        </>
      );
      break;
    case "live_discord":
      actions = <p className="text-sm text-fg-2">End the stream in Discord when you're done.</p>;
      break;
    case "paused":
      actions = (
        <Button variant="primary" size="lg" icon={<Play />} onClick={() => void store.run("control.pause", { on: false })}>
          Resume
        </Button>
      );
      break;
    case "protection_off":
      actions = (
        <Button
          variant="primary"
          size="lg"
          icon={<ShieldCheck />}
          onClick={() => void store.run("control.protectionOn", {}, "Couldn't turn protection back on")}
        >
          Turn back on
        </Button>
      );
      break;
    case "panic":
      actions = (
        <Button variant="danger" size="lg" onClick={() => void store.run("control.panic", { on: false }, "Couldn't end panic")}>
          End panic
        </Button>
      );
      break;
    case "connecting":
      actions = (
        <span className="inline-flex items-center gap-2 text-sm text-fg-2">
          <Spinner className="size-4" />
          Connecting
        </span>
      );
      break;
    case "offline":
      // An engine that keeps failing can be stopped for good from here too.
      actions = (
        <>
          <span className="inline-flex items-center gap-2 text-sm text-fg-2">
            <Spinner className="size-4" />
            Retrying automatically
          </span>
          <Button size="lg" variant="ghost" icon={<Power />} onClick={askTurnOff}>
            {TURN_OFF_COPY.row.title}
          </Button>
        </>
      );
      break;
    case "off":
      actions = <TurnOnButton size="lg" />;
      break;
  }

  const showCount = active && hero.kind !== "starting";

  return (
    <section aria-label="Protection status" className="relative overflow-clip rounded-2xl border border-line bg-surface shadow-card">
      {/* Tinted glow per tone: stacked layers crossfade (opacity only). */}
      {(["active", "warn", "danger"] as const).map((tone) => (
        <motion.div
          key={tone}
          aria-hidden="true"
          className="pointer-events-none absolute -left-24 -top-24 size-[420px] rounded-full blur-3xl"
          style={{ backgroundColor: BACKDROP[tone] }}
          initial={false}
          animate={{ opacity: hero.tone === tone ? 1 : 0 }}
          transition={{ duration: hero.tone === "danger" ? 0.1 : 0.5 }}
        />
      ))}
      <div className="relative flex items-center gap-4 py-5 pl-3 pr-7">
        <VeilMark tone={hero.tone} glyph={GLYPH[hero.kind]} size={92} className="-my-4" />
        <div className="min-w-0 flex-1">
          <AnimatePresence mode="wait" initial={false}>
            <motion.div
              key={hero.kind + hero.title}
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -6, transition: { duration: 0.1 } }}
              transition={hero.tone === "danger" ? { duration: 0.1 } : spring.page}
            >
              <h2
                className={cn(
                  "font-display text-3xl font-semibold tracking-[-0.015em]",
                  hero.tone === "danger" ? "text-danger" : "text-fg",
                )}
              >
                {hero.title}
              </h2>
              <p className="mt-1.5 max-w-[46ch] text-md text-fg-2">{hero.detail}</p>
            </motion.div>
          </AnimatePresence>
          <div className="mt-5 flex flex-wrap items-center gap-2.5">{actions}</div>
        </div>
        <AnimatePresence>
          {showCount && (
            <motion.div
              initial={{ opacity: 0, scale: 0.9 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.9, transition: { duration: 0.12 } }}
              transition={spring.pop}
              className="shrink-0 text-right"
            >
              <RollingNumber value={status.hiddenCount} className="font-display text-[64px] font-semibold tracking-[-0.03em] text-fg" />
              <div className="mt-2 text-sm font-medium text-fg-2">hidden right now</div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
      <SourcePicker open={picker !== null} onOpenChange={(o) => !o && setPicker(null)} mode={picker ?? "start"} />
    </section>
  );
}
