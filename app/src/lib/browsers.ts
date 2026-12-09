import type { HealthReport } from "@shared/protocol";
import type { BrowserIntegration, BrowserStatus } from "@/engine/types";

/** Engine names of the browsers with the extension connected right now: it lists a `browser.<kind>` check for each. */
export function connectedKinds(health: HealthReport | null): Set<string> {
  return new Set((health?.checks ?? []).filter((c) => c.id.startsWith("browser.") && c.ok).map((c) => c.id.slice("browser.".length)));
}

/** One browser, as the Browsers page shows it. */
export type BrowserRowState = "connected" | "added" | "off" | "missing";

export function browserRowState(b: BrowserStatus, all: readonly BrowserStatus[], connected: Set<string>): BrowserRowState {
  if (connected.has(b.kind)) {
    // Opera and Opera GX are both Opera to the engine: the one with Veil is the connected one.
    const twinHasIt = all.some((o) => o.id !== b.id && o.kind === b.kind && o.extension === "on");
    if (b.extension === "on" || !twinHasIt) return "connected";
  }
  return b.extension === "on" ? "added" : b.extension;
}

/** Where a browser's Developer mode switch is on its extensions page. */
export function devModeHint(id: string): string {
  return id === "edge" ? "The switch is on the left of the page." : "The switch is at the top right of the page.";
}

/** "Chrome", "Chrome and Edge", "Chrome, Edge and Brave". */
export function joinNames(names: readonly string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** The extension at a glance (Home, and the top of the Browsers page). */
export function browsersSummary(info: BrowserIntegration, connected: Set<string>): { tone: "ok" | "accent" | "warn"; title: string } {
  if (!info.available) return { tone: "warn", title: "Not included in this copy" };
  const rows = info.browsers.map((b) => ({ name: b.name, state: browserRowState(b, info.browsers, connected) }));
  const on = rows.filter((r) => r.state === "connected").map((r) => r.name);
  if (on.length > 0) return { tone: "ok", title: `Connected in ${joinNames(on)}` };
  const added = rows.filter((r) => r.state === "added").map((r) => r.name);
  if (added.length > 0) return { tone: "accent", title: `Added to ${joinNames(added)}` };
  if (rows.some((r) => r.state === "off")) return { tone: "warn", title: "Turned off in your browser" };
  if (rows.length === 0) return { tone: "accent", title: "No Chromium browser found" };
  return { tone: "accent", title: "Not added yet" };
}
