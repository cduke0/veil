// Turning chrome.windows data and a tab's report into `browser.page`.

import type { ChromeWindow } from "../shared/chrome";
import { isObject, type TabReport } from "../shared/messages";
import {
  LIMITS,
  type BrowserPage,
  type BrowserPageHit,
  type BrowserPassword,
  type BrowserWindow,
  type CssRect,
} from "../shared/protocol";

/** Window types whose tabs show web pages. */
export const WINDOW_TYPES = ["normal", "popup"];

/** Chrome's "no tab" id. */
export const NO_TAB = -1;

export function windowInfo(w: ChromeWindow): BrowserWindow | null {
  if (w.id === undefined) return null;
  return {
    id: w.id,
    left: w.left ?? 0,
    top: w.top ?? 0,
    width: w.width ?? 0,
    height: w.height ?? 0,
    focused: w.focused,
    state: w.state ?? "normal",
    incognito: w.incognito,
  };
}

export function sameWindow(a: BrowserWindow, b: BrowserWindow): boolean {
  return (
    a.id === b.id &&
    a.left === b.left &&
    a.top === b.top &&
    a.width === b.width &&
    a.height === b.height &&
    a.focused === b.focused &&
    a.state === b.state &&
    a.incognito === b.incognito
  );
}

export function composePage(
  seq: number,
  window: BrowserWindow,
  tab: number,
  url: string | undefined,
  report: TabReport | null,
): BrowserPage {
  const page: BrowserPage = {
    seq,
    window,
    tab,
    url,
    ready: false,
    complete: false,
    measuredAt: 0,
    dpr: report?.dpr ?? 0,
    viewport: report?.viewport ?? { w: 0, h: 0 },
    hits: [],
    passwords: [],
    media: [],
  };
  if (!report?.ready) return page;
  const fits =
    report.hits.length <= LIMITS.maxHits &&
    report.passwords.length <= LIMITS.maxPasswords &&
    report.media.length <= LIMITS.maxMedia;
  return {
    ...page,
    ready: true,
    complete: report.complete && fits,
    measuredAt: report.measuredAt,
    hits: report.hits.slice(0, LIMITS.maxHits),
    passwords: report.passwords.slice(0, LIMITS.maxPasswords),
    media: report.media.slice(0, LIMITS.maxMedia),
  };
}

/** A content script's report, or null when it isn't one. */
export function readReport(raw: unknown): TabReport | null {
  if (!isObject(raw)) return null;
  const viewport = isObject(raw.viewport) ? raw.viewport : null;
  if (
    typeof raw.ready !== "boolean" ||
    typeof raw.complete !== "boolean" ||
    !finite(raw.dpr) ||
    !viewport ||
    !finite(viewport.w) ||
    !finite(viewport.h) ||
    !Array.isArray(raw.hits) ||
    !Array.isArray(raw.passwords) ||
    !Array.isArray(raw.media)
  ) {
    return null;
  }
  const hits: BrowserPageHit[] = [];
  for (const h of raw.hits) {
    const rect = isObject(h) ? readRect(h.rect) : null;
    if (!rect || !isObject(h) || typeof h.category !== "string" || !finite(h.confidence)) return null;
    hits.push({ rect, category: h.category, confidence: h.confidence });
  }
  const passwords: BrowserPassword[] = [];
  for (const p of raw.passwords) {
    const rect = isObject(p) ? readRect(p.rect) : null;
    if (!rect || !isObject(p)) return null;
    passwords.push({ rect, revealed: p.revealed === true });
  }
  const media: CssRect[] = [];
  for (const m of raw.media) {
    const rect = readRect(m);
    if (!rect) return null;
    media.push(rect);
  }
  return {
    ready: raw.ready,
    complete: raw.complete,
    measuredAt: finite(raw.measuredAt) && raw.measuredAt > 0 ? raw.measuredAt : 0,
    dpr: raw.dpr,
    viewport: { w: viewport.w, h: viewport.h },
    hits,
    passwords,
    media,
  };
}

function readRect(v: unknown): CssRect | null {
  if (!isObject(v) || !finite(v.x) || !finite(v.y) || !finite(v.w) || !finite(v.h)) return null;
  return { x: v.x, y: v.y, w: v.w, h: v.h };
}

function finite(v: unknown): v is number {
  return typeof v === "number" && Number.isFinite(v);
}
