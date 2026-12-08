// How hidden things look to viewers, for the app's previews. A mirror of
// veil_core::compose (palette) and veil_core::compose::pixel (pixelate),
// step for step, so the preview shows what the stream shows. Change both
// together (app/test/hideStyle.test.ts pins the same numbers as the Rust
// tests). Drawing only: no detection logic lives here.

import type { ColorScheme, StyleConfig } from "@shared/config";

export type Rgba = [number, number, number, number];

/** Colours of labels and solid blocks (mirror of `compose::Palette`). */
export interface Palette {
  /** Solid blocks, "#rrggbb". */
  block: string;
  /** Label pill and text, 0..1 RGBA. */
  pill: Rgba;
  ink: Rgba;
}

/** The label pill viewers see with the classic look; the overlay's "blocks" tags use it too. */
export const STREAM_PILL: Rgba = [18 / 255, 19 / 255, 22 / 255, 0.82];

export const PALETTES: Record<ColorScheme, Palette> = {
  dark: { block: "#1e1f22", pill: STREAM_PILL, ink: [1, 1, 1, 0.94] },
  light: { block: "#e3e5e8", pill: [1, 1, 1, 0.9], ink: [0x31 / 255, 0x33 / 255, 0x38 / 255, 0.94] },
};

/** Mirror of `compose::palette`: the theme only counts with `matchTheme`. */
export function paletteFor(style: StyleConfig, scheme: ColorScheme): Palette {
  if (style.matchTheme) return PALETTES[scheme];
  const block = /^#[0-9a-fA-F]{6}$/.test(style.color) ? style.color : PALETTES.dark.block;
  return { ...PALETTES.dark, block };
}

export function rgbaCss([r, g, b, a]: Rgba): string {
  return `rgba(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)}, ${a})`;
}

// ---- Pixelate (mirror of veil_core::compose::pixel) ----------------------

export const STEP = 16;
export const DEAD_ZONE = 40;
export const TEXTURE = 12;
export const ROW_PX = 64;
export const MAX_COLS = 256;
export const MAX_ROWS = 128;

export interface Grid {
  cols: number;
  rows: number;
}

export function scale(sourceH: number): number {
  return Math.max(1, sourceH / 1080);
}

export function minBlock(strength: number): number {
  return 12 + 4 * Math.min(5, Math.max(1, Math.round(strength)));
}

export function grid(w: number, h: number, strength: number, sourceH: number): Grid {
  w = Math.max(1, w);
  h = Math.max(1, h);
  const s = scale(sourceH);
  const row = Math.round(ROW_PX * s);
  const rows = h < 2 * row ? 1 : Math.min(MAX_ROWS, Math.floor(h / row));
  const rowH = Math.ceil(h / rows);
  const minW = Math.round(minBlock(strength) * s);
  const target = Math.max(1, minW, rowH);
  const cols = Math.min(MAX_COLS, Math.max(1, Math.floor(w / target)));
  return { cols, rows };
}

/** Start and end (exclusive) of block `i` of `n` along `len` pixels. */
export function span(i: number, n: number, len: number): [number, number] {
  const at = (k: number) => Math.floor((k * len) / Math.max(1, n));
  return [at(i), at(i + 1)];
}

export function hash32(x: number): number {
  x >>>= 0;
  x ^= x >>> 16;
  x = Math.imul(x, 0x7feb352d) >>> 0;
  x ^= x >>> 15;
  x = Math.imul(x, 0x846ca68b) >>> 0;
  x ^= x >>> 16;
  return x >>> 0;
}

/** Texture seed of a `w`×`h` cover; `key` is the key's low 32 bits. */
export function seed(key: number, w: number, h: number): number {
  return hash32((key ^ hash32((Math.imul(w, 0x9e3779b1) ^ Math.imul(h, 0x85ebca77)) >>> 0)) >>> 0);
}

/** Keyed noise in [-0.5, 0.5), 16 bits. */
export function noise(s: number, n: number): number {
  const h = hash32((s ^ Math.imul(n, 0x27d4eb2f)) >>> 0);
  return (h >>> 16) / 65536 - 0.5;
}

/** The dither of every cover, in levels of 255; `keyHigh` is the key's high 32 bits. */
export function dither(keyHigh: number): number {
  return noise(hash32(keyHigh), 0) * STEP;
}

/** One block's colour (3 channels, levels of 255). */
export function shade(mixed: number[], mean: number[], dither: number, texture: number): number[] {
  const n = Math.max(...mixed.map((m, c) => Math.abs(m - (mean[c] ?? 0))));
  const base = n > DEAD_ZONE ? mixed : mean;
  return base.map((b) => {
    const level = STEP * Math.floor((b + dither) / STEP + 0.5);
    return Math.min(255, Math.max(0, Math.floor(level + texture + 0.5)));
  });
}

/**
 * Pixelate `rect` of an RGBA image (canvas `ImageData` layout) in place,
 * exactly like the engine. `sourceH`: the height of the whole picture the
 * cover is on (block sizes scale with it). `key` and `keyHigh`: the low and
 * high 32 bits of the engine's 64-bit key; any numbers for previews.
 */
export function pixelate(
  data: Uint8ClampedArray | Uint8Array,
  width: number,
  rect: { x: number; y: number; w: number; h: number },
  strength: number,
  sourceH: number,
  key: number,
  keyHigh = 0,
): void {
  const g = grid(rect.w, rect.h, strength, sourceH);
  const avg: number[][] = [];
  for (let j = 0; j < g.rows; j++) {
    const [y0, y1] = span(j, g.rows, rect.h);
    for (let i = 0; i < g.cols; i++) {
      const [x0, x1] = span(i, g.cols, rect.w);
      const sum = [0, 0, 0];
      for (let y = rect.y + y0; y < rect.y + y1; y++) {
        for (let x = rect.x + x0; x < rect.x + x1; x++) {
          const p = (y * width + x) * 4;
          for (let c = 0; c < 3; c++) sum[c]! += data[p + c]!;
        }
      }
      const n = Math.max(1, (x1 - x0) * (y1 - y0));
      avg.push(sum.map((s) => Math.floor((2 * s + n) / (2 * n))));
    }
  }
  const count = avg.length;
  const mean = [0, 1, 2].map((c) => Math.floor((2 * avg.reduce((t, a) => t + a[c]!, 0) + count) / (2 * count)));
  const sd = seed(key, rect.w, rect.h);
  const dith = dither(keyHigh);
  const at = (i: number, j: number) => avg[j * g.cols + i]!;
  const across = (i: number, j: number) => {
    const l = at(Math.max(0, i - 1), j);
    const c = at(i, j);
    const r = at(Math.min(g.cols - 1, i + 1), j);
    return [0, 1, 2].map((k) => (l[k]! + 2 * c[k]! + r[k]!) / 4);
  };
  for (let j = 0; j < g.rows; j++) {
    const [y0, y1] = span(j, g.rows, rect.h);
    for (let i = 0; i < g.cols; i++) {
      const [x0, x1] = span(i, g.cols, rect.w);
      const u = across(i, Math.max(0, j - 1));
      const c = across(i, j);
      const d = across(i, Math.min(g.rows - 1, j + 1));
      const mixed = [0, 1, 2].map((k) => (u[k]! + 2 * c[k]! + d[k]!) / 4);
      const texture = noise(sd, 1 + j * g.cols + i) * 2 * TEXTURE;
      const [a, b, e] = shade(mixed, mean, dith, texture);
      for (let y = rect.y + y0; y < rect.y + y1; y++) {
        for (let x = rect.x + x0; x < rect.x + x1; x++) {
          const p = (y * width + x) * 4;
          data[p] = a!;
          data[p + 1] = b!;
          data[p + 2] = e!;
          data[p + 3] = 255;
        }
      }
    }
  }
}
