// Pure view-model helpers: what the dashboard, title bar and tray-like
// status pill should say for a given connection + status + health.

import type { Config } from "@shared/config";
import type { HealthReport, NotSurePrompt, Status } from "@shared/protocol";
import type { ConnectionInfo } from "@/engine/types";
import { TURN_OFF_COPY } from "@/lib/copy";
import { formatRemaining } from "@/lib/live";

export type HeroKind =
  | "connecting"
  | "off"
  | "offline"
  | "idle"
  | "starting"
  | "protecting"
  | "practice"
  | "live_discord"
  | "paused"
  | "panic"
  | "protection_off"
  | "attention";

/** Visual tone: drives colour, icon and motion. */
export type Tone = "neutral" | "active" | "warn" | "danger";

export interface HeroState {
  kind: HeroKind;
  tone: Tone;
  title: string;
  detail: string;
  /** Short label for the title-bar pill. */
  short: string;
}

export function isActive(status: Status): boolean {
  return status.state === "live" || status.state === "practice" || status.state === "starting";
}

/** The open "not sure" prompt, while protecting or practising. */
export function openNotSure(status: Status): NotSurePrompt | null {
  return isActive(status) ? (status.notSure ?? null) : null;
}

/** Protection is off for a while: ms left, or null while it's on. */
export function protectionOffMs(status: Status): number | null {
  return isActive(status) && typeof status.protectionOffMs === "number" ? status.protectionOffMs : null;
}

export function isLive(status: Status): boolean {
  return status.state === "live" || status.state === "starting";
}

/** A session the Veil app started (as opposed to Discord's Go Live). */
export function isStandalone(status: Status): boolean {
  return isLive(status) && (status.sessionKind ?? "standalone") === "standalone";
}

/** Failing health checks, critical first. */
export function healthProblems(health: HealthReport | null): HealthReport["checks"] {
  if (!health) return [];
  return health.checks.filter((c) => !c.ok).sort((a, b) => Number(b.critical) - Number(a.critical));
}

export function heroState(
  connection: ConnectionInfo,
  status: Status,
  health: HealthReport | null,
  config: Config | null,
): HeroState {
  if (connection.state === "connecting") {
    return {
      kind: "connecting",
      tone: "neutral",
      title: "Starting Veil",
      detail: "Connecting to the Veil engine…",
      short: "Starting",
    };
  }
  if (connection.state === "off") {
    const C = TURN_OFF_COPY.off;
    return { kind: "off", tone: "warn", title: C.title, detail: C.detail, short: C.short };
  }
  if (connection.state !== "connected") {
    return {
      kind: "offline",
      tone: "warn",
      title: "Veil's engine isn't running",
      detail: connection.message ?? "Veil keeps trying to start it. Your streams aren't being protected right now.",
      short: "Engine offline",
    };
  }
  if (status.panic) {
    const black = (config?.stream.panicMode ?? "black") === "black";
    return {
      kind: "panic",
      tone: "danger",
      title: "Panic is on",
      detail: black ? "Viewers see a black screen until you turn it off." : "Viewers see a frozen frame until you turn it off.",
      short: "Panic",
    };
  }
  if (status.failsafe) {
    return {
      kind: "attention",
      tone: "danger",
      title: "Safety cover is on",
      detail: "Veil fell behind, so the stream is covered until it catches up. Nothing private got through.",
      short: "Safety cover",
    };
  }
  const offMs = protectionOffMs(status);
  if (offMs !== null) {
    return {
      kind: "protection_off",
      tone: "warn",
      title: "Protection is off",
      detail: `Viewers see your screen as it is${status.paused ? " once you resume" : ""}. It turns back on by itself in ${formatRemaining(offMs)}.`,
      short: "Protection off",
    };
  }
  if (status.paused) {
    return {
      kind: "paused",
      tone: "warn",
      title: "Paused",
      detail:
        config?.stream.pauseImage || !config?.stream.pauseText.trim()
          ? "Viewers see your pause screen."
          : `Viewers see your “${config.stream.pauseText.trim()}” screen.`,
      short: "Paused",
    };
  }
  if (status.state === "starting") {
    return { kind: "starting", tone: "active", title: "Starting protection", detail: "Getting the protected window ready…", short: "Starting" };
  }
  if (status.state === "live") {
    if ((status.sessionKind ?? "standalone") !== "standalone") {
      return {
        kind: "live_discord",
        tone: "active",
        title: "Live in Discord",
        detail: "Your Go Live is protected. Discord is streaming Veil's protected window.",
        short: "Live in Discord",
      };
    }
    return {
      kind: "protecting",
      tone: "active",
      title: "Protecting",
      detail: "Share “Veil — Protected Stream” in any app. Private things are covered before anyone sees them.",
      short: "Protecting",
    };
  }
  if (status.state === "practice") {
    return {
      kind: "practice",
      tone: "active",
      title: "Practice mode",
      detail: "Nothing is being shared. Open the practice sheet in your browser and watch the viewer preview.",
      short: "Practice",
    };
  }
  const critical = healthProblems(health).find((c) => c.critical);
  if (critical) {
    return { kind: "attention", tone: "warn", title: "Needs attention", detail: critical.message, short: "Needs attention" };
  }
  return {
    kind: "idle",
    tone: "neutral",
    title: "Ready when you are",
    detail: "Pick a screen or window. Veil covers anything private before it reaches your viewers.",
    short: "Idle",
  };
}

/** byCategory as a list, biggest first, zeros dropped. */
export function categoryCounts<C extends string>(byCategory: Partial<Record<C, number>>): { category: C; count: number }[] {
  return (Object.entries(byCategory) as [C, number | undefined][])
    .filter((e): e is [C, number] => typeof e[1] === "number" && e[1] > 0)
    .map(([category, count]) => ({ category, count }))
    .sort((a, b) => b.count - a.count || a.category.localeCompare(b.category));
}

/** "4 hidden" / "1 hidden" style counts. */
export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}
