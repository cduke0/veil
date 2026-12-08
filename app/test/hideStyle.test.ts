// The preview's pixelate and palette mirror veil_core::compose. These tests
// use the same numbers as the Rust tests (compose/tests/pixelate.rs,
// golden_blocks_shared_with_the_app_preview) so the two can't drift apart.

import { describe, expect, it } from "vitest";
import { defaultConfig, type StyleConfig } from "@shared/config";
import { DEAD_ZONE, grid, hash32, noise, PALETTES, paletteFor, pixelate, shade, span, STEP, STREAM_PILL } from "@/lib/hideStyle";

/** The Rust test's image, in RGBA (the Rust one is BGRA). */
function goldenImage(): Uint8ClampedArray {
  const data = new Uint8ClampedArray(100 * 24 * 4);
  for (let y = 0; y < 24; y++) {
    for (let x = 0; x < 100; x++) {
      const base = x < 50 ? 30 : 200;
      const p = (y * 100 + x) * 4;
      data[p] = base + ((x + y * 2) % 16);
      data[p + 1] = base + ((x * 3 + y * 5) % 24);
      data[p + 2] = base + ((x * 7 + y * 3) % 20);
      data[p + 3] = 255;
    }
  }
  return data;
}

describe("pixelate mirror", () => {
  it("gives the Rust reference's blocks", () => {
    const data = goldenImage();
    // GOLDEN_KEY in the Rust test: texture half 7, dither half 3.
    pixelate(data, 100, { x: 0, y: 0, w: 100, h: 24 }, 1, 24, 7, 3);
    const g = grid(100, 24, 1, 24);
    expect(g).toEqual({ cols: 4, rows: 1 });
    const blocks = [0, 1, 2, 3].map((i) => {
      const p = span(i, g.cols, 100)[0] * 4;
      return Array.from(data.slice(p, p + 4));
    });
    // GOLDEN in the Rust test, B and R swapped.
    expect(blocks).toEqual([
      [31, 47, 31, 255],
      [90, 90, 90, 255],
      [153, 153, 153, 255],
      [206, 206, 206, 255],
    ]);
  });

  it("hashes like the engine (32-bit wrapping)", () => {
    expect(hash32(0)).toBe(0);
    expect(hash32(1)).toBe(hash32(1));
    expect(hash32(0xffffffff)).toBeLessThanOrEqual(0xffffffff);
    for (let n = 0; n < 50; n++) {
      const v = noise(hash32(n), n);
      expect(v).toBeGreaterThanOrEqual(-0.5);
      expect(v).toBeLessThan(0.5);
    }
  });

  it("lays a line out as one row of blocks as tall as it", () => {
    for (const [w, h] of [
      [300, 22],
      [120, 14],
      [40, 127],
    ] as const) {
      const g = grid(w, h, 3, 1080);
      expect(g.rows).toBe(1);
      const [a, b] = span(0, g.cols, w);
      expect(b - a).toBeGreaterThanOrEqual(Math.min(w, Math.max(h, 24)));
    }
    expect(grid(800, 600, 3, 1080).rows).toBe(9);
  });

  it("shows the mean inside the dead zone and keeps big structure", () => {
    // At the edge of the dead zone: the mean ([240, 200, 200]), snapped to levels.
    expect(shade([200, 200, 200], [200 + DEAD_ZONE, 200, 200], 0, 0)).toEqual([240, 208, 208]);
    expect(shade([40, 40, 40], [200, 200, 200], 0, 0)).toEqual([48, 48, 48]);
    for (const v of shade([123, 7, 250], [123, 7, 250], 3.5, -11.2)) expect(v % 1).toBe(0);
    expect(STEP).toBe(16);
  });
});

describe("palette mirror", () => {
  const style = (over: Partial<StyleConfig> = {}): StyleConfig => ({ ...defaultConfig().style, ...over });

  it("keeps the configured colour and the dark pill unless matching the theme", () => {
    for (const scheme of ["dark", "light"] as const) {
      const p = paletteFor(style({ color: "#336699" }), scheme);
      expect(p.block).toBe("#336699");
      expect(p.pill).toEqual(STREAM_PILL);
    }
    expect(paletteFor(style({ color: "nope" }), "dark").block).toBe("#1e1f22");
  });

  it("follows the theme when asked", () => {
    expect(paletteFor(style({ matchTheme: true }), "light")).toEqual(PALETTES.light);
    expect(paletteFor(style({ matchTheme: true }), "dark")).toEqual(PALETTES.dark);
    expect(PALETTES.light.block).toBe("#e3e5e8");
    // veil_core::compose::DARK's pill, 0..1.
    expect(STREAM_PILL).toEqual([18 / 255, 19 / 255, 22 / 255, 0.82]);
  });
});
