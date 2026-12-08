// Resolve which monitor a "screen:<n>:0" source id means, in desktop physical
// pixels, so the engine captures the same monitor Discord's picker showed.
//
// The <n> in a desktop-capturer screen id is not reliably an index into
// screen.getAllDisplays(), so we ask desktopCapturer for the source's
// display_id first and only accept a direct display-id match as a fallback.
// Unresolvable ids return null and the engine decides on its own.

import type { Rect } from "@shared/protocol";

export interface DisplayLike {
  id: number;
  bounds: { x: number; y: number; width: number; height: number };
}

export interface CapturerSourceLike {
  id: string;
  display_id: string;
}

export function parseScreenSourceId(sourceId: string): string | null {
  const m = /^screen:(-?[\w.]+):\d+$/.exec(sourceId);
  return m?.[1] ?? null;
}

export function findDisplayForSource(
  sourceId: string,
  sources: readonly CapturerSourceLike[],
  displays: readonly DisplayLike[],
): DisplayLike | null {
  const n = parseScreenSourceId(sourceId);
  if (n === null) return null;
  const src = sources.find((s) => s.id === sourceId);
  if (src && src.display_id) {
    const d = displays.find((d) => String(d.id) === String(src.display_id));
    if (d) return d;
  }
  return displays.find((d) => String(d.id) === n) ?? null;
}

export function toPhysicalRect(
  display: DisplayLike,
  dipToScreenRect: (rect: DisplayLike["bounds"]) => DisplayLike["bounds"],
): Rect {
  const r = dipToScreenRect(display.bounds);
  return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
}
