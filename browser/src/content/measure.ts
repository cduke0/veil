// From text offsets to rectangles on screen (CSS px, relative to the top
// frame's viewport), and telling one report from the next.

import type { TabReport } from "../shared/messages";
import type { CssRect } from "../shared/protocol";

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Padding around a text hit, so anti-aliased edges stay covered. */
export const HIT_PAD = 2;

/** Index of the last `starts[i] <= offset` (0 when none). */
export function nodeAt(starts: readonly number[], offset: number): number {
  let lo = 0;
  let hi = starts.length - 1;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if ((starts[mid] ?? 0) <= offset) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/**
 * The client rects of [start, end) of a block's text, one range per text
 * node (a block can span shadow trees, and a range can't). Offsets past a
 * node's current length are clamped: the page may have changed it since.
 */
export function textRects(
  nodes: readonly Text[],
  starts: readonly number[],
  start: number,
  end: number,
  range: Range,
): Box[] {
  const out: Box[] = [];
  for (let i = nodeAt(starts, start); i < nodes.length; i++) {
    const node = nodes[i] as Text;
    const at = starts[i] ?? 0;
    if (at >= end) break;
    const a = Math.max(0, start - at);
    const b = Math.min(node.data.length, end - at);
    if (b <= a) continue;
    try {
      range.setStart(node, a);
      range.setEnd(node, b);
    } catch {
      continue;
    }
    for (const r of Array.from(range.getClientRects())) {
      if (r.width > 0 && r.height > 0) out.push({ left: r.left, top: r.top, right: r.right, bottom: r.bottom });
    }
  }
  return out;
}

/** One box per line: boxes that overlap vertically by half the smaller one's height are joined. */
export function mergeLines(boxes: readonly Box[]): Box[] {
  const sorted = [...boxes].sort((a, b) => a.top - b.top || a.left - b.left);
  const lines: Box[] = [];
  for (const b of sorted) {
    const line = lines.find((l) => {
      const overlap = Math.min(l.bottom, b.bottom) - Math.max(l.top, b.top);
      return overlap >= 0.5 * Math.min(l.bottom - l.top, b.bottom - b.top);
    });
    if (line) {
      line.left = Math.min(line.left, b.left);
      line.top = Math.min(line.top, b.top);
      line.right = Math.max(line.right, b.right);
      line.bottom = Math.max(line.bottom, b.bottom);
    } else {
      lines.push({ ...b });
    }
  }
  return lines;
}

/** Grow by `pad`, clip to the viewport; null when nothing is left on screen. */
export function clipToViewport(b: Box, vw: number, vh: number, pad = 0): CssRect | null {
  const left = Math.max(0, b.left - pad);
  const top = Math.max(0, b.top - pad);
  const right = Math.min(vw, b.right + pad);
  const bottom = Math.min(vh, b.bottom + pad);
  if (right <= left || bottom <= top) return null;
  return { x: left, y: top, w: right - left, h: bottom - top };
}

export function boxOf(r: DOMRect): Box {
  return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
}

function near(a: number, b: number, tol: number): boolean {
  return Math.abs(a - b) <= tol;
}

function sameRect(a: CssRect, b: CssRect, tol: number): boolean {
  return near(a.x, b.x, tol) && near(a.y, b.y, tol) && near(a.w, b.w, tol) && near(a.h, b.h, tol);
}

/** Equal for the engine's purposes: rects within `tol` CSS px. */
export function sameReport(a: TabReport, b: TabReport, tol = 0.5): boolean {
  if (
    a.ready !== b.ready ||
    a.complete !== b.complete ||
    !near(a.dpr, b.dpr, 1e-3) ||
    !near(a.viewport.w, b.viewport.w, tol) ||
    !near(a.viewport.h, b.viewport.h, tol) ||
    a.hits.length !== b.hits.length ||
    a.passwords.length !== b.passwords.length ||
    a.media.length !== b.media.length
  ) {
    return false;
  }
  for (let i = 0; i < a.hits.length; i++) {
    const x = a.hits[i];
    const y = b.hits[i];
    if (!x || !y || x.category !== y.category || x.confidence !== y.confidence || !sameRect(x.rect, y.rect, tol)) {
      return false;
    }
  }
  for (let i = 0; i < a.passwords.length; i++) {
    const x = a.passwords[i];
    const y = b.passwords[i];
    if (!x || !y || x.revealed !== y.revealed || !sameRect(x.rect, y.rect, tol)) return false;
  }
  for (let i = 0; i < a.media.length; i++) {
    const x = a.media[i];
    const y = b.media[i];
    if (!x || !y || !sameRect(x, y, tol)) return false;
  }
  return true;
}
