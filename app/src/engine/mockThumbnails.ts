// Made-up pictures for the source picker in the browser preview: a gradient
// with a few flat UI blocks, obviously not a real screen. A small part moves
// on every refresh, so the 2-second updates are visible.

import { MOCK_SOURCES } from "./mock";

/** Pretend this one is minimized: it gets no picture, like the real thing. */
export const MOCK_MINIMIZED = "window:1004:0";

/** The id's own number, so every source looks a little different. */
function seed(id: string): number {
  let h = 2166136261;
  for (let i = 0; i < id.length; i++) h = Math.imul(h ^ id.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Same fit as the backend: shrink into maxWidth x 16:9, keep the shape, never grow. */
export function fitWithin(w: number, h: number, maxW: number, maxH: number): { w: number; h: number } {
  const sw = Math.max(1, w);
  const sh = Math.max(1, h);
  const scale = Math.min(1, maxW / sw, maxH / sh);
  return { w: Math.max(1, Math.round(sw * scale)), h: Math.max(1, Math.round(sh * scale)) };
}

const r = (n: number) => Math.round(n * 10) / 10;

function screenSvg(w: number, h: number, hue: number, s: number, tick: number): string {
  const bar = Math.max(6, h * 0.07);
  const drift = ((tick * 7) % 20) / 100;
  const win = (x: number, y: number, ww: number, wh: number, tone: number) =>
    `<rect x="${r(x)}" y="${r(y)}" width="${r(ww)}" height="${r(wh)}" rx="${r(h * 0.015)}" fill="hsl(${hue} 20% ${tone}%)"/>` +
    `<rect x="${r(x)}" y="${r(y)}" width="${r(ww)}" height="${r(wh * 0.09)}" fill="hsl(${hue} 18% ${tone - 8}%)"/>` +
    [0.25, 0.38, 0.51].map((f, i) => `<rect x="${r(x + ww * 0.08)}" y="${r(y + wh * f)}" width="${r(ww * (0.7 - i * 0.15))}" height="${r(wh * 0.05)}" rx="1" fill="hsl(${hue} 10% ${tone - 22}%)"/>`).join("");
  const icons = [0, 1, 2, 3, 4]
    .map((i) => `<rect x="${r(w / 2 + (i - 2.5) * bar * 1.1 + bar * 0.15)}" y="${r(h - bar * 0.8)}" width="${r(bar * 0.6)}" height="${r(bar * 0.6)}" rx="1.5" fill="hsl(${(hue + i * 50) % 360} 60% 62%)"/>`)
    .join("");
  return (
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue} 55% 42%)"/><stop offset="1" stop-color="hsl(${(hue + 60) % 360} 60% 24%)"/></linearGradient></defs>` +
    `<rect width="${w}" height="${h}" fill="url(#g)"/>` +
    win(w * (0.08 + (s % 5) / 100), h * 0.1, w * 0.5, h * 0.55, 92) +
    win(w * (0.42 + drift), h * (0.3 + (s % 7) / 100), w * 0.45, h * 0.5, 84) +
    `<rect y="${r(h - bar)}" width="${w}" height="${r(bar)}" fill="hsl(${hue} 25% 12%)" fill-opacity="0.85"/>` +
    icons
  );
}

function windowSvg(w: number, h: number, hue: number, s: number, tick: number): string {
  const title = Math.max(6, h * 0.08);
  const side = w * (0.18 + (s % 6) / 100);
  const lines = [0, 1, 2, 3, 4, 5]
    .map((i) => {
      const lw = (0.35 + ((s >>> (i * 3)) % 40) / 100) * (w - side);
      const on = i === tick % 6;
      return `<rect x="${r(side + w * 0.04)}" y="${r(title + h * (0.12 + i * 0.12))}" width="${r(lw)}" height="${r(h * 0.045)}" rx="1.5" fill="${on ? `hsl(${hue} 70% 58%)` : `hsl(${hue} 12% 30%)`}"/>`;
    })
    .join("");
  const items = [0, 1, 2, 3]
    .map((i) => `<rect x="${r(w * 0.025)}" y="${r(title + h * (0.08 + i * 0.1))}" width="${r(side - w * 0.05)}" height="${r(h * 0.05)}" rx="1.5" fill="hsl(${hue} 15% ${i === 0 ? 34 : 22}%)"/>`)
    .join("");
  return (
    `<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue} 22% 16%)"/><stop offset="1" stop-color="hsl(${(hue + 40) % 360} 26% 11%)"/></linearGradient></defs>` +
    `<rect width="${w}" height="${h}" fill="url(#g)"/>` +
    `<rect width="${r(side)}" y="${r(title)}" height="${r(h - title)}" fill="hsl(${hue} 18% 12%)"/>` +
    `<rect width="${w}" height="${r(title)}" fill="hsl(${hue} 20% 9%)"/>` +
    [0, 1, 2].map((i) => `<circle cx="${r(w - title * (0.7 + i * 0.9))}" cy="${r(title / 2)}" r="${r(title * 0.18)}" fill="hsl(0 0% 55%)"/>`).join("") +
    items +
    lines
  );
}

/**
 * A synthetic picture of a mock source as a data URL, or null for an
 * unknown id and the "minimized" window. `tick` counts refreshes.
 */
export function mockThumbnail(id: string, maxWidth: number, tick: number): string | null {
  if (id === MOCK_MINIMIZED) return null;
  const monitor = MOCK_SOURCES.monitors.find((m) => m.sourceId === id);
  const win = MOCK_SOURCES.windows.find((x) => x.sourceId === id);
  const rect = monitor?.rect ?? win?.rect;
  if (!rect) return null;
  const width = Math.max(96, Math.min(480, Math.round(maxWidth)));
  const { w, h } = fitWithin(rect.w, rect.h, width, Math.round((width * 9) / 16));
  const s = seed(id);
  const hue = s % 360;
  const body = monitor ? screenSvg(w, h, hue, s, tick) : windowSvg(w, h, hue, s, tick);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${body}</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}
