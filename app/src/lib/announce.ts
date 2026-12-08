// What screen readers hear. Two live regions (components/shell/Announcer.tsx)
// say whatever announce() is given: toasts, "Copied", and a few status
// changes. statusAnnouncement decides which status changes are worth a
// sentence, so a ticking countdown never talks every second.

import type { HeroKind } from "@/store/derive";

type Listener = (text: string, assertive: boolean) => void;
const listeners = new Set<Listener>();

/** Say `text` through the app's live region. Assertive interrupts; use it for panic and errors only. */
export function announce(text: string, opts: { assertive?: boolean } = {}): void {
  const t = text.trim();
  if (!t) return;
  for (const l of listeners) l(t, opts.assertive ?? false);
}

export function onAnnounce(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The parts of the hero state that announcements follow. */
export interface AnnounceSnapshot {
  kind: HeroKind;
  title: string;
  detail: string;
  /** Protection off: time left. */
  offMs: number | null;
}

export interface Announcement {
  text: string;
  assertive: boolean;
}

/** Kinds where protection runs (what "back on" returns to). */
const RUNNING: ReadonlySet<HeroKind> = new Set(["protecting", "practice", "live_discord"]);

/** "1 minute", "5 minutes"; under a minute, the seconds. */
function timeLeft(ms: number): string {
  if (ms < 60_000) {
    const s = Math.max(1, Math.ceil(ms / 1000));
    return `${s} second${s === 1 ? "" : "s"}`;
  }
  const m = Math.ceil(ms / 60_000);
  return m >= 60 && m % 60 === 0 ? `${m / 60} hour${m === 60 ? "" : "s"}` : `${m} minute${m === 1 ? "" : "s"}`;
}

/**
 * What to say when the status goes from `prev` to `next`, or null to stay
 * quiet. Nothing on the first snapshot, while starting or connecting, or
 * while the protection-off countdown simply ticks: only when it starts, when
 * it's restarted, a minute before it ends, and when protection is back on.
 */
export function statusAnnouncement(prev: AnnounceSnapshot | null, next: AnnounceSnapshot): Announcement | null {
  if (!prev) return null;
  if (prev.kind === next.kind) {
    if (next.kind !== "protection_off" || prev.offMs === null || next.offMs === null) return null;
    if (next.offMs > prev.offMs + 5_000) {
      return { text: `Protection stays off for ${timeLeft(next.offMs)} more.`, assertive: false };
    }
    if (prev.offMs > 60_000 && next.offMs <= 60_000) {
      return { text: "Protection turns back on in 1 minute.", assertive: false };
    }
    return null;
  }
  switch (next.kind) {
    case "connecting":
    case "starting":
      return null;
    case "panic":
      return { text: `${next.title}. ${next.detail}`, assertive: true };
    case "protection_off":
      return {
        text: `Protection is off. Viewers see your screen as it is. It turns back on in ${next.offMs === null ? "a while" : timeLeft(next.offMs)}.`,
        assertive: false,
      };
    case "attention":
      return { text: `${next.title}. ${next.detail}`, assertive: next.title === "Safety cover is on" };
    case "idle":
      if (prev.kind === "practice") return { text: "Practice stopped.", assertive: false };
      return RUNNING.has(prev.kind) || prev.kind === "paused" || prev.kind === "protection_off" || prev.kind === "panic"
        ? { text: "Stopped protecting.", assertive: false }
        : null;
    default:
      if (prev.kind === "protection_off" && RUNNING.has(next.kind)) return { text: "Protection is back on.", assertive: false };
      if (prev.kind === "panic" && RUNNING.has(next.kind)) return { text: `Panic ended. ${next.title}.`, assertive: false };
      if (prev.kind === "paused" && RUNNING.has(next.kind)) return { text: `Resumed. ${next.title}.`, assertive: false };
      return { text: `${next.title}. ${next.detail}`, assertive: false };
  }
}

