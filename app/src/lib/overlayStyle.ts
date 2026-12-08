// The highlight overlay's look, for the app's live preview. A line-for-line
// mirror of crates/veil-capture/src/highlight_style.rs (paint ops) and the
// executor in win/highlight_paint.rs (drawOps), so the preview draws what
// the real overlay draws. Change both together. This is drawing only: no
// detection logic lives here.

import { CATEGORY_GROUP, CATEGORY_LABEL, OVERLAY_RANGES, type Category, type CategoryGroup, type OverlayConfig } from "@shared/config";
import { STREAM_PILL } from "./hideStyle";

export type Rgba = [number, number, number, number];

/** New highlights fade in over this long (ms). */
export const FADE_MS = 220;
/** The pulse ring grows and fades over this long (ms). */
export const PULSE_MS = 900;
export const PULSE_TRAVEL = 16;
/** Dash and gap in multiples of the stroke width, round caps. */
export const DASHES: readonly [number, number] = [3, 2.5];
export const TRACK_SLACK = 8;
export const TAG_FONT_PX = 11;
export const BADGE_RADIUS = 8.5;
const KEYLINE: Rgba = [0, 0, 0, 0.22];

function rgb(hex: number): Rgba {
  return [((hex >> 16) & 0xff) / 255, ((hex >> 8) & 0xff) / 255, (hex & 0xff) / 255, 1];
}

/** Colours for colorMode "by_group" (Okabe-Ito where possible). Mirror of veil-capture's GROUP_COLORS. */
export const GROUP_COLORS: Record<CategoryGroup, Rgba> = {
  logins_and_secrets: rgb(0xd55e00),
  personal_details: rgb(0x56b4e9),
  money: rgb(0x009e73),
  notifications: rgb(0xf0e442),
  discord: rgb(0xcc79a7),
  browser: rgb(0x0072b2),
  coding: rgb(0xd55e00),
  whole_apps_and_sites: rgb(0x8e7cff),
  gaming: rgb(0xee6677),
};
export const CHECKING_COLOR: Rgba = rgb(0xe69f00);
/**
 * Colours for "by_group" with colorBlindSafe on: Okabe-Ito only, plus a light
 * grey. Two pairs share a colour on purpose; their marks tell them apart.
 * Mirror of veil-capture's SAFE_GROUP_COLORS.
 */
export const SAFE_GROUP_COLORS: Record<CategoryGroup, Rgba> = {
  logins_and_secrets: rgb(0xd55e00),
  personal_details: rgb(0x56b4e9),
  money: rgb(0x009e73),
  notifications: rgb(0xf0e442),
  discord: rgb(0xcc79a7),
  browser: rgb(0x0072b2),
  coding: rgb(0xd55e00),
  whole_apps_and_sites: rgb(0x0072b2),
  gaming: rgb(0xdddddd),
};
const INK_DARK: Rgba = rgb(0x141418);
const INK_LIGHT: Rgba = rgb(0xffffff);

/** Segoe Fluent Icons / Segoe MDL2 Assets glyphs. */
const GROUP_GLYPHS: Record<CategoryGroup, string> = {
  logins_and_secrets: "",
  personal_details: "",
  money: "",
  notifications: "",
  discord: "",
  browser: "",
  coding: "",
  whole_apps_and_sites: "",
  gaming: "",
};

export function iconGlyph(c: Category): string {
  return c === "unverified" ? "" : GROUP_GLYPHS[CATEGORY_GROUP[c]];
}

/** The shape on a highlight's mark in colour-blind-safe mode. Mirror of veil-capture's Mark. */
export type Mark = "asterisk" | "dot" | "diamond" | "triangle" | "square" | "ring" | "bars" | "cross" | "plus" | "ellipsis";

export const GROUP_MARKS: Record<CategoryGroup, Mark> = {
  logins_and_secrets: "asterisk",
  personal_details: "dot",
  money: "diamond",
  notifications: "triangle",
  discord: "square",
  browser: "ring",
  coding: "bars",
  whole_apps_and_sites: "cross",
  gaming: "plus",
};

/** The mark for a kind of thing ("checking" has its own). */
export function markFor(c: Category): Mark {
  return c === "unverified" ? "ellipsis" : GROUP_MARKS[CATEGORY_GROUP[c]];
}

/** Mark chip radius, px at 100% scale. */
export const MARK_RADIUS = 7.5;
const MARK_RING = 1.5;
const MARK_OFFSET = 1.5;
const markReach = (s: number) => (MARK_OFFSET + MARK_RADIUS + MARK_RING) * s;

/** The tag text: the kind of thing, never the thing itself. */
export function labelText(c: Category): string {
  return CATEGORY_LABEL[c];
}

export function parseHex(s: string): Rgba {
  const m = /^#([0-9a-fA-F]{6})$/.exec(s.trim());
  return m?.[1] ? rgb(parseInt(m[1], 16)) : [30 / 255, 31 / 255, 34 / 255, 1];
}

function withAlpha(c: Rgba, a: number): Rgba {
  return [c[0], c[1], c[2], Math.min(1, Math.max(0, c[3] * a))];
}

function linear(v: number): number {
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
}

export function luminance(c: Rgba): number {
  return 0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2]);
}

/** Dark or white text, whichever contrasts more. */
export function contrastInk(bg: Rgba): Rgba {
  const l = luminance(bg);
  const onWhite = 1.05 / (l + 0.05);
  const onDark = (l + 0.05) / (luminance(INK_DARK) + 0.05);
  return onDark >= onWhite ? INK_DARK : INK_LIGHT;
}

export function cssColor(c: Rgba): string {
  return `rgba(${Math.round(c[0] * 255)}, ${Math.round(c[1] * 255)}, ${Math.round(c[2] * 255)}, ${Number(c[3].toFixed(4))})`;
}

/** OverlayConfig with numbers resolved and the colour parsed. */
export interface OverlayLook {
  style: OverlayConfig["style"];
  colorMode: OverlayConfig["colorMode"];
  color: Rgba;
  opacity: number;
  thickness: number;
  roundness: number;
  padding: number;
  unverified: OverlayConfig["unverified"];
  labels: OverlayConfig["labels"];
  animation: OverlayConfig["animation"];
  reduceMotion: boolean;
  colorBlindSafe: boolean;
}

const clampTo = (v: number, [lo, hi]: readonly [number, number]) => Math.min(hi, Math.max(lo, Math.round(v)));

export function resolveLook(cfg: OverlayConfig, reduceMotion: boolean): OverlayLook {
  return {
    style: cfg.style,
    colorMode: cfg.colorMode,
    color: parseHex(cfg.color),
    opacity: clampTo(cfg.opacity, OVERLAY_RANGES.opacity) / 100,
    thickness: clampTo(cfg.thickness, OVERLAY_RANGES.thickness),
    roundness: clampTo(cfg.roundness, OVERLAY_RANGES.roundness),
    padding: clampTo(cfg.padding, OVERLAY_RANGES.padding),
    unverified: cfg.unverified,
    labels: cfg.labels,
    animation: cfg.animation,
    reduceMotion,
    colorBlindSafe: cfg.colorBlindSafe === true,
  };
}

export function colorFor(look: OverlayLook, c: Category): Rgba {
  if (look.colorMode === "single") return look.color;
  if (c === "unverified") return CHECKING_COLOR;
  return (look.colorBlindSafe ? SAFE_GROUP_COLORS : GROUP_COLORS)[CATEGORY_GROUP[c]];
}

export function animationMs(look: OverlayLook): number {
  switch (look.animation) {
    case "none":
      return 0;
    case "fade":
      return FADE_MS;
    default:
      return look.reduceMotion ? FADE_MS : PULSE_MS;
  }
}

export interface Appear {
  alpha: number;
  pulse: number | null;
}

function easeOutCubic(t: number): number {
  const c = Math.min(1, Math.max(0, t));
  return 1 - (1 - c) ** 3;
}

/** Reduce motion keeps the fade and drops the moving ring. */
export function appear(animation: OverlayConfig["animation"], ageMs: number, reduceMotion: boolean): Appear {
  const fade = easeOutCubic(ageMs / FADE_MS);
  if (animation === "none") return { alpha: 1, pulse: null };
  if (animation === "fade") return { alpha: fade, pulse: null };
  return { alpha: fade, pulse: !reduceMotion && ageMs < PULSE_MS ? ageMs / PULSE_MS : null };
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

const area = (r: Rect) => (r.w <= 0 || r.h <= 0 ? 0 : r.w * r.h);

function intersect(a: Rect, b: Rect): Rect {
  const x = Math.max(a.x, b.x);
  const y = Math.max(a.y, b.y);
  return { x, y, w: Math.max(0, Math.min(a.x + a.w, b.x + b.w) - x), h: Math.max(0, Math.min(a.y + a.h, b.y + b.h) - y) };
}

export interface Tracked {
  rect: Rect;
  category: Category;
  bornMs: number;
}

/** Mirror of AppearTracker: moved or re-sent highlights keep their age. */
export class AppearTracker {
  private known: Tracked[] = [];

  update(items: readonly { rect: Rect; category: Category }[], nowMs: number): Tracked[] {
    const same =
      items.length === this.known.length &&
      items.every((a, i) => {
        const b = this.known[i]!;
        return a.category === b.category && a.rect.x === b.rect.x && a.rect.y === b.rect.y && a.rect.w === b.rect.w && a.rect.h === b.rect.h;
      });
    if (same) return this.known;
    this.known = items.map(({ rect, category }) => {
      const grown = { x: rect.x - TRACK_SLACK, y: rect.y - TRACK_SLACK, w: rect.w + 2 * TRACK_SLACK, h: rect.h + 2 * TRACK_SLACK };
      let best: Tracked | null = null;
      let bestArea = 0;
      for (const k of this.known) {
        if (k.category !== category) continue;
        const a = area(intersect(grown, k.rect));
        if (a <= 0) continue;
        if (!best || a > bestArea || (a === bestArea && k.bornMs < best.bornMs)) {
          best = k;
          bestArea = a;
        }
      }
      return { rect, category, bornMs: best ? best.bornMs : nowMs };
    });
    return this.known;
  }

  reset(): void {
    this.known = [];
  }
}

export interface RectF {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

const inflate = (r: RectF, d: number): RectF => ({ left: r.left - d, top: r.top - d, right: r.right + d, bottom: r.bottom + d });
const width = (r: RectF) => r.right - r.left;
const height = (r: RectF) => r.bottom - r.top;
export const rectsIntersect = (a: RectF, b: RectF) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
const contains = (a: RectF, b: RectF) => b.left >= a.left && b.top >= a.top && b.right <= a.right && b.bottom <= a.bottom;

export type PaintOp =
  | { op: "fill"; rect: RectF; radius: number; color: Rgba }
  | { op: "stroke"; rect: RectF; radius: number; width: number; color: Rgba; dashed: boolean }
  | { op: "line"; x0: number; y0: number; x1: number; y1: number; width: number; color: Rgba; dashed: boolean }
  | { op: "dot"; cx: number; cy: number; r: number; color: Rgba }
  | { op: "pushClip"; rect: RectF }
  | { op: "popClip" }
  | {
      op: "tag";
      x: number;
      top: number;
      height: number;
      align: "left" | "center";
      text: string;
      fontPx: number;
      padX: number;
      radius: number;
      bg: Rgba;
      fg: Rgba;
      fit: RectF | null;
    }
  | { op: "badge"; cx: number; cy: number; r: number; glyph: string; glyphPx: number; bg: Rgba; fg: Rgba; ring: Rgba; ringWidth: number };

export interface PaintItem {
  rect: Rect;
  category: Category;
  bornMs: number;
}

interface Ctx {
  s: number;
  t: number;
  rad: number;
  r: RectF;
  c: Rgba;
  m: number;
  ml: number;
  dashed: boolean;
}

const col = (cx: Ctx, a: number) => withAlpha(cx.c, cx.m * a);

function edge(cx: Ctx): [RectF, number] {
  return [inflate(cx.r, cx.t / 2), cx.rad > 0 ? cx.rad + cx.t / 2 : 0];
}

function keylineStroke(cx: Ctx, out: PaintOp[], rect: RectF, radius: number) {
  if (!cx.dashed) out.push({ op: "stroke", rect, radius, width: cx.t + 2 * cx.s, color: withAlpha(KEYLINE, cx.m), dashed: false });
}

function dashedOutline(cx: Ctx, out: PaintOp[], radius: number) {
  if (!cx.dashed) return;
  const w = Math.max(1, Math.round(1.5 * cx.s));
  out.push({ op: "stroke", rect: inflate(cx.r, w / 2), radius: radius > 0 ? radius + w / 2 : 0, width: w, color: col(cx, 0.9), dashed: true });
}

function underlineBar(cx: Ctx): [number, number] {
  const h = Math.max(2, Math.round(cx.t + cx.s));
  const gap = Math.round(2 * cx.s);
  return [cx.r.bottom + gap + h / 2, h];
}

const dotRadius = (look: OverlayLook, s: number) => (2.5 + look.thickness) * s;

function shapes(look: OverlayLook, cx: Ctx, out: PaintOp[]) {
  const { s, t, r } = cx;
  switch (look.style) {
    case "outline": {
      const [e, er] = edge(cx);
      out.push({ op: "fill", rect: r, radius: cx.rad, color: col(cx, 0.08) });
      keylineStroke(cx, out, e, er);
      out.push({ op: "stroke", rect: e, radius: er, width: t, color: col(cx, 1), dashed: cx.dashed });
      break;
    }
    case "corners": {
      const [e, er] = edge(cx);
      const short = Math.min(width(e), height(e));
      const arm = Math.min(Math.max(Math.min(Math.max(short * 0.28, 6 * s), 24 * s), er + 3 * s), short / 2);
      const m = t + s;
      const boxes: RectF[] = [
        { left: e.left - m, top: e.top - m, right: e.left + arm, bottom: e.top + arm },
        { left: e.right - arm, top: e.top - m, right: e.right + m, bottom: e.top + arm },
        { left: e.left - m, top: e.bottom - arm, right: e.left + arm, bottom: e.bottom + m },
        { left: e.right - arm, top: e.bottom - arm, right: e.right + m, bottom: e.bottom + m },
      ];
      for (const b of boxes) {
        out.push({ op: "pushClip", rect: b });
        keylineStroke(cx, out, e, er);
        out.push({ op: "stroke", rect: e, radius: er, width: t, color: col(cx, 1), dashed: cx.dashed });
        out.push({ op: "popClip" });
      }
      break;
    }
    case "underline": {
      const [y, h] = underlineBar(cx);
      const x0 = r.left + h / 2;
      const x1 = Math.max(r.right - h / 2, x0);
      if (!cx.dashed) out.push({ op: "line", x0, y0: y, x1, y1: y, width: h + 2 * s, color: withAlpha(KEYLINE, cx.m * 0.8), dashed: false });
      out.push({ op: "line", x0, y0: y, x1, y1: y, width: h, color: col(cx, 1), dashed: cx.dashed });
      break;
    }
    case "tint":
      out.push({ op: "fill", rect: r, radius: cx.rad, color: col(cx, 0.3) });
      dashedOutline(cx, out, cx.rad);
      break;
    case "glow": {
      const [e, er] = edge(cx);
      const spread = (6 + 2 * look.thickness) * s;
      const layers = 6;
      const band = spread / layers;
      for (let i = 0; i < layers; i++) {
        const off = t + band * (i + 0.5);
        const fall = 1 - i / layers;
        out.push({ op: "stroke", rect: inflate(r, off), radius: cx.rad + off, width: band + 0.5, color: col(cx, 0.2 * fall * fall), dashed: false });
      }
      out.push({ op: "fill", rect: r, radius: cx.rad, color: col(cx, 0.1) });
      out.push({ op: "stroke", rect: e, radius: er, width: t, color: col(cx, 1), dashed: cx.dashed });
      if (!cx.dashed) {
        out.push({ op: "stroke", rect: e, radius: er, width: Math.max(1, Math.round(t * 0.4)), color: withAlpha(INK_LIGHT, cx.m * 0.55), dashed: false });
      }
      break;
    }
    case "stripes": {
      const rad = Math.min(cx.rad, 4 * s);
      out.push({ op: "fill", rect: r, radius: rad, color: col(cx, 0.1) });
      let period = (6 + 2 * look.thickness) * s;
      const span = width(r) + height(r);
      if (span / period > 600) period = span / 600;
      const w = Math.max(1, period * 0.42);
      out.push({ op: "pushClip", rect: r });
      for (let x = r.left - height(r); x < r.right; x += period) {
        out.push({ op: "line", x0: x, y0: r.bottom, x1: x + height(r), y1: r.top, width: w, color: col(cx, 0.32), dashed: false });
      }
      out.push({ op: "popClip" });
      out.push({ op: "stroke", rect: inflate(r, t / 2), radius: rad > 0 ? rad + t / 2 : 0, width: t, color: col(cx, 1), dashed: cx.dashed });
      break;
    }
    case "blocks":
      out.push({ op: "fill", rect: r, radius: cx.rad, color: col(cx, 1) });
      if (cx.dashed) {
        const w = Math.max(1, Math.round(1.5 * s));
        out.push({
          op: "stroke",
          rect: inflate(r, -w / 2),
          radius: Math.max(0, cx.rad - w / 2),
          width: w,
          color: withAlpha(contrastInk(cx.c), cx.m * 0.85),
          dashed: true,
        });
      }
      break;
    case "dots":
      out.push({ op: "fill", rect: r, radius: cx.rad, color: col(cx, 0.07) });
      dashedOutline(cx, out, cx.rad);
      if (look.labels !== "icon") {
        const d = dotRadius(look, s);
        out.push({ op: "dot", cx: r.left, cy: r.top, r: d + 2.5 * s, color: withAlpha(KEYLINE, cx.m) });
        out.push({ op: "dot", cx: r.left, cy: r.top, r: d + 1.5 * s, color: withAlpha(INK_LIGHT, cx.m * 0.95) });
        out.push({ op: "dot", cx: r.left, cy: r.top, r: d, color: col(cx, 1) });
      }
      break;
  }
}

function pulseRing(look: OverlayLook, cx: Ctx, q: number, out: PaintOp[]) {
  const travel = PULSE_TRAVEL * cx.s * easeOutCubic(q);
  const fade = (1 - q) * (1 - q);
  const w = Math.max(1, cx.t * (1 - q));
  let rect: RectF;
  let radius: number;
  if (look.style === "dots") {
    const base = look.labels === "icon" ? BADGE_RADIUS * cx.s : dotRadius(look, cx.s) + 1.5 * cx.s;
    const rr = base + travel;
    rect = { left: cx.r.left - rr, top: cx.r.top - rr, right: cx.r.left + rr, bottom: cx.r.top + rr };
    radius = rr;
  } else {
    const off = cx.t / 2 + travel;
    rect = inflate(cx.r, off);
    radius = cx.rad + off;
  }
  out.push({ op: "stroke", rect, radius, width: w, color: withAlpha(cx.c, cx.m * 0.6 * fade), dashed: false });
}

function reachAbove(look: OverlayLook, cx: Ctx): number {
  switch (look.style) {
    case "outline":
    case "corners":
    case "stripes":
      return cx.t;
    case "glow":
      return cx.t + 2 * cx.s;
    case "dots":
      return dotRadius(look, cx.s) + 1.5 * cx.s;
    default:
      return 0;
  }
}

function label(look: OverlayLook, cx: Ctx, cat: Category, bounds: RectF, out: PaintOp[]) {
  const { s, r } = cx;
  if (look.labels === "tag") {
    const fontPx = Math.max(9, Math.round(TAG_FONT_PX * s));
    const h = Math.round(fontPx * 1.34 + 4 * s);
    const gap = Math.round(2 * s);
    const [bg, fg] =
      look.style === "blocks"
        ? [withAlpha(STREAM_PILL, cx.ml), withAlpha(INK_LIGHT, cx.ml * 0.94)]
        : [withAlpha(cx.c, cx.ml * 0.95), withAlpha(contrastInk(cx.c), cx.ml)];
    const radius = Math.min(Math.max(cx.rad, 2 * s), h / 2);
    const tag = (x: number, top: number, align: "left" | "center", fit: RectF | null): PaintOp => ({
      op: "tag",
      x,
      top,
      height: h,
      align,
      text: labelText(cat),
      fontPx,
      padX: Math.round(6 * s),
      radius,
      bg,
      fg,
      fit,
    });
    const reach = reachAbove(look, cx);
    const above = r.top - reach - gap - h;
    // A line of text gets its tag beside it instead of over the line above.
    let side = r.right + (look.style === "dots" ? 0 : reach) + Math.round(3 * s);
    // Clear of the mark on the top-right corner.
    if (look.colorBlindSafe) side += markReach(s);
    const estimate = [...labelText(cat)].length * fontPx * 0.6 + 12 * s;
    const lineLike = height(r) <= h * 2.5;
    if (look.style === "blocks") {
      out.push(tag((r.left + r.right) / 2, (r.top + r.bottom - h) / 2, "center", inflate(r, -2 * s)));
    } else if (lineLike && side + estimate <= bounds.right) {
      out.push(tag(side, Math.round((r.top + r.bottom - h) / 2), "left", null));
    } else if (look.style === "dots") {
      const d = dotRadius(look, s) + 1.5 * s;
      out.push(tag(r.left + d + 3 * s, r.top - h / 2, "left", null));
    } else if (look.style === "underline") {
      const [y, bh] = underlineBar(cx);
      const below = y + bh / 2 + gap;
      out.push(tag(r.left, below + h <= bounds.bottom ? below : above, "left", null));
    } else if (above < bounds.top) {
      out.push(tag(r.left + 2 * s, r.top + 2 * s, "left", null));
    } else {
      out.push(tag(r.left - reach, above, "left", null));
    }
  } else if (look.labels === "icon") {
    const rr = BADGE_RADIUS * s;
    let bx = r.left;
    let by = r.top;
    if (look.style === "blocks") {
      if (width(r) < 2 * rr || height(r) < 2 * rr) return;
      bx = (r.left + r.right) / 2;
      by = (r.top + r.bottom) / 2;
    } else if (look.style === "underline") {
      by = underlineBar(cx)[0];
    }
    out.push({
      op: "badge",
      cx: bx,
      cy: by,
      r: rr,
      glyph: iconGlyph(cat),
      glyphPx: Math.round(10 * s),
      bg: withAlpha(cx.c, cx.ml),
      fg: withAlpha(contrastInk(cx.c), cx.ml),
      ring: withAlpha(KEYLINE, cx.ml * 1.2),
      ringWidth: 1.5 * s,
    });
  }
}

/**
 * Ops for one mark: a chip in `color` with a dark ring, and the shape in
 * whichever ink contrasts with the chip. Mirror of veil-capture's mark_ops;
 * the Highlights legend draws marks with it too.
 */
export function markOps(mark: Mark, cx: number, cy: number, s: number, color: Rgba, alpha: number, out: PaintOp[] = []): PaintOp[] {
  const r = MARK_RADIUS * s;
  out.push({ op: "dot", cx, cy, r: r + MARK_RING * s, color: withAlpha(KEYLINE, alpha * 1.2) });
  out.push({ op: "dot", cx, cy, r, color: withAlpha(color, alpha) });
  const ink = withAlpha(contrastInk(color), alpha);
  const g = 0.5 * r;
  const w = Math.max(1, Math.round(1.5 * s));
  const line = (x0: number, y0: number, x1: number, y1: number) => out.push({ op: "line", x0, y0, x1, y1, width: w, color: ink, dashed: false });
  const poly = (pts: [number, number][]) =>
    pts.forEach((a, i) => {
      const b = pts[(i + 1) % pts.length]!;
      line(a[0], a[1], b[0], b[1]);
    });
  switch (mark) {
    case "asterisk": {
      const [dx, dy] = [g * 0.866, g * 0.5];
      line(cx, cy - g, cx, cy + g);
      line(cx - dx, cy - dy, cx + dx, cy + dy);
      line(cx - dx, cy + dy, cx + dx, cy - dy);
      break;
    }
    case "dot":
      out.push({ op: "dot", cx, cy, r: g * 0.8, color: ink });
      break;
    case "diamond":
      poly([
        [cx, cy - g],
        [cx + g, cy],
        [cx, cy + g],
        [cx - g, cy],
      ]);
      break;
    case "triangle":
      poly([
        [cx, cy - g],
        [cx + g, cy + 0.8 * g],
        [cx - g, cy + 0.8 * g],
      ]);
      break;
    case "square": {
      const h = 0.75 * g;
      out.push({ op: "fill", rect: { left: cx - h, top: cy - h, right: cx + h, bottom: cy + h }, radius: 0, color: ink });
      break;
    }
    case "ring": {
      const h = 0.8 * g;
      out.push({ op: "stroke", rect: { left: cx - h, top: cy - h, right: cx + h, bottom: cy + h }, radius: h, width: w, color: ink, dashed: false });
      break;
    }
    case "bars": {
      const d = 0.5 * g;
      line(cx - g, cy - d, cx + g, cy - d);
      line(cx - g, cy + d, cx + g, cy + d);
      break;
    }
    case "cross": {
      const d = 0.8 * g;
      line(cx - d, cy - d, cx + d, cy + d);
      line(cx - d, cy + d, cx + d, cy - d);
      break;
    }
    case "plus":
      line(cx - g, cy, cx + g, cy);
      line(cx, cy - g, cx, cy + g);
      break;
    case "ellipsis": {
      const dr = Math.max(1, 0.3 * g);
      for (const k of [-1, 0, 1]) out.push({ op: "dot", cx: cx + k * 0.85 * g, cy, r: dr, color: ink });
      break;
    }
  }
  return out;
}

/** The mark sits just outside the top-right corner (the right end of an underline). */
function markOf(look: OverlayLook, cx: Ctx, cat: Category, out: PaintOp[]) {
  const off = MARK_OFFSET * cx.s;
  const y = look.style === "underline" ? underlineBar(cx)[0] : cx.r.top - off;
  markOps(markFor(cat), cx.r.right + off, y, cx.s, cx.c, cx.ml, out);
}

function ctxFor(look: OverlayLook, item: PaintItem, scale: number, nowMs: number): [Ctx, Appear] | null {
  const unverified = item.category === "unverified";
  if (unverified && look.unverified === "hidden") return null;
  const a = appear(look.animation, Math.max(0, nowMs - item.bornMs), look.reduceMotion);
  const ml = look.opacity * a.alpha;
  const m = unverified && look.unverified === "dimmer" ? ml * 0.5 : ml;
  const s = Math.max(0.5, scale);
  const pad = look.padding * s;
  return [
    {
      s,
      t: Math.max(1, Math.round(look.thickness * s)),
      rad: look.roundness * s,
      r: { left: item.rect.x - pad, top: item.rect.y - pad, right: item.rect.x + item.rect.w + pad, bottom: item.rect.y + item.rect.h + pad },
      c: colorFor(look, item.category),
      m,
      ml,
      dashed: unverified && look.unverified === "dashed",
    },
    a,
  ];
}

/**
 * Mirror of build_ops. Items are in surface pixels; they get sorted in place
 * ("checking" first, then bigger before smaller). Returns when the last
 * entrance animation ends, or null.
 */
export function buildOps(look: OverlayLook, items: PaintItem[], bounds: RectF, scale: number, nowMs: number, out: PaintOp[] = []): { ops: PaintOp[]; until: number | null } {
  out.length = 0;
  items.sort((a, b) => Number(a.category !== "unverified") - Number(b.category !== "unverified") || area(b.rect) - area(a.rect));
  const reach = inflate(bounds, 48 * Math.max(0.5, scale));
  const anim = animationMs(look);
  let until: number | null = null;
  for (const item of items) {
    const got = ctxFor(look, item, scale, nowMs);
    if (!got) continue;
    const [cx, a] = got;
    if (!rectsIntersect(cx.r, reach)) continue;
    const end = item.bornMs + anim;
    if (end > nowMs) until = until === null ? end : Math.max(until, end);
    shapes(look, cx, out);
    if (a.pulse !== null) pulseRing(look, cx, a.pulse, out);
  }
  if (look.colorBlindSafe) {
    // Marks over every shape, under the labels.
    for (const item of items) {
      const got = ctxFor(look, item, scale, nowMs);
      if (got && rectsIntersect(got[0].r, reach)) markOf(look, got[0], item.category, out);
    }
  }
  if (look.labels !== "off") {
    const labelOne = (item: PaintItem) => {
      const got = ctxFor(look, item, scale, nowMs);
      if (got && rectsIntersect(got[0].r, reach)) label(look, got[0], item.category, bounds, out);
    };
    items.filter((i) => i.category !== "unverified").forEach(labelOne);
    items.filter((i) => i.category === "unverified").forEach(labelOne);
  }
  return { ops: out, until };
}

// ---------------------------------------------------------------------------
// Canvas executor (mirror of HighlightPainter::execute)

/** The 2D-context calls drawOps uses (a real canvas context satisfies it). */
export type OpsContext = Pick<
  CanvasRenderingContext2D,
  | "save"
  | "restore"
  | "beginPath"
  | "rect"
  | "roundRect"
  | "clip"
  | "fill"
  | "stroke"
  | "fillRect"
  | "moveTo"
  | "lineTo"
  | "arc"
  | "setLineDash"
  | "measureText"
  | "fillText"
  | "fillStyle"
  | "strokeStyle"
  | "lineWidth"
  | "lineCap"
  | "lineJoin"
  | "font"
  | "textAlign"
  | "textBaseline"
>;

export const TAG_FONT = '"Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", system-ui, sans-serif';
export const ICON_FONT = '"Segoe Fluent Icons", "Segoe MDL2 Assets"';

function shape(ctx: OpsContext, r: RectF, radius: number) {
  ctx.beginPath();
  const rad = Math.min(radius, width(r) / 2, height(r) / 2);
  if (rad > 0) ctx.roundRect(r.left, r.top, width(r), height(r), rad);
  else ctx.rect(r.left, r.top, width(r), height(r));
}

function dash(ctx: OpsContext, dashed: boolean, w: number, round: boolean) {
  ctx.setLineDash(dashed ? [DASHES[0] * w, DASHES[1] * w] : []);
  ctx.lineCap = dashed || round ? "round" : "butt";
  ctx.lineJoin = dashed ? "round" : "miter";
}

/** Draw ops onto a canvas. Returns the pills and badges it placed. */
export function drawOps(ctx: OpsContext, ops: readonly PaintOp[], bounds: RectF): RectF[] {
  const placed: RectF[] = [];
  let clips = 0;
  for (const o of ops) {
    switch (o.op) {
      case "fill":
        ctx.fillStyle = cssColor(o.color);
        shape(ctx, o.rect, o.radius);
        ctx.fill();
        break;
      case "stroke":
        ctx.strokeStyle = cssColor(o.color);
        ctx.lineWidth = o.width;
        dash(ctx, o.dashed, o.width, false);
        shape(ctx, o.rect, o.radius);
        ctx.stroke();
        break;
      case "line":
        ctx.strokeStyle = cssColor(o.color);
        ctx.lineWidth = o.width;
        dash(ctx, o.dashed, o.width, true);
        ctx.beginPath();
        ctx.moveTo(o.x0, o.y0);
        ctx.lineTo(o.x1, o.y1);
        ctx.stroke();
        break;
      case "dot":
        ctx.fillStyle = cssColor(o.color);
        ctx.beginPath();
        ctx.arc(o.cx, o.cy, o.r, 0, Math.PI * 2);
        ctx.fill();
        break;
      case "pushClip":
        ctx.save();
        ctx.beginPath();
        ctx.rect(o.rect.left, o.rect.top, width(o.rect), height(o.rect));
        ctx.clip();
        clips++;
        break;
      case "popClip":
        if (clips > 0) {
          ctx.restore();
          clips--;
        }
        break;
      case "tag": {
        ctx.font = `600 ${o.fontPx}px ${TAG_FONT}`;
        const w = Math.ceil(ctx.measureText(o.text).width + 2 * o.padX);
        let left = o.align === "left" ? o.x : o.x - w / 2;
        if (o.align === "left") left = Math.max(bounds.left, Math.min(left, bounds.right - w));
        const pill = { left, top: o.top, right: left + w, bottom: o.top + o.height };
        if ((o.fit && !contains(o.fit, pill)) || placed.some((p) => rectsIntersect(p, pill))) break;
        placed.push(pill);
        ctx.fillStyle = cssColor(o.bg);
        shape(ctx, pill, o.radius);
        ctx.fill();
        ctx.fillStyle = cssColor(o.fg);
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        ctx.fillText(o.text, Math.round(left + o.padX), o.top + o.height / 2 + 0.5);
        break;
      }
      case "badge": {
        const outer = o.r + o.ringWidth;
        const square = { left: o.cx - outer, top: o.cy - outer, right: o.cx + outer, bottom: o.cy + outer };
        if (placed.some((p) => rectsIntersect(p, square))) break;
        placed.push(square);
        for (const [rad, c] of [
          [outer, o.ring],
          [o.r, o.bg],
        ] as const) {
          ctx.fillStyle = cssColor(c);
          ctx.beginPath();
          ctx.arc(o.cx, o.cy, rad, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.fillStyle = cssColor(o.fg);
        ctx.font = `${o.glyphPx}px ${ICON_FONT}`;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(o.glyph, o.cx, o.cy + 0.5);
        break;
      }
    }
  }
  while (clips-- > 0) ctx.restore();
  return placed;
}
