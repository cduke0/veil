// Messages between the content script and the background service worker
// (a runtime port named PORT_NAME per tab). Internal to the extension.

import type { BrowserBlock, BrowserHit, BrowserPageHit, BrowserPassword, CssRect, CssSize } from "./protocol";

export const PORT_NAME = "veil";

/** Sent with chrome.tabs.sendMessage to a tab whose port went away (the service worker restarted). */
export const RECONNECT = "veil:reconnect";

/** What a tab's content script measured. */
export interface TabReport {
  ready: boolean;
  complete: boolean;
  /** Wall clock (Unix ms) when the page was measured. */
  measuredAt: number;
  dpr: number;
  viewport: CssSize;
  hits: BrowserPageHit[];
  passwords: BrowserPassword[];
  media: CssRect[];
}

export type ToContent =
  /** Work only while Veil is active and this is its window's active tab. */
  | { type: "state"; work: boolean }
  | { type: "scanned"; req: number; hits: BrowserHit[] }
  | { type: "scanFailed"; req: number };

export type ToBackground =
  | { type: "scan"; req: number; blocks: BrowserBlock[] }
  | { type: "report"; report: TabReport };

export function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}
