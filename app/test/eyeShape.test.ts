import { describe, expect, it } from "vitest";
import { CLOSED, INNER_HALF, lensPath, lidsAt, lidY, OPEN, OUTER_HALF, pixelShift } from "@/lib/eyeShape";

describe("eye shape", () => {
  it("draws the logo's exact lids when open", () => {
    const l = lidsAt(0);
    expect(lensPath(OUTER_HALF, l.outerTop, l.outerBottom)).toBe("M64 512A473.6 473.6 0 0 1 960 512A473.6 473.6 0 0 1 64 512Z");
    expect(lensPath(INNER_HALF, l.innerTop, l.innerBottom)).toBe("M202.4 512A345.6 345.6 0 0 1 821.6 512A345.6 345.6 0 0 1 202.4 512Z");
  });

  it("shuts the opening when closed and leaves a curve below the middle", () => {
    const l = lidsAt(1);
    expect(l).toEqual(CLOSED);
    expect(l.innerTop).toBe(l.innerBottom);
    // Both outer lids now bow downwards: the top one is drawn back across the middle.
    expect(lensPath(OUTER_HALF, l.outerTop, l.outerBottom)).toMatch(/^M64 512A[\d.]+ [\d.]+ 0 0 0 960 512A[\d.]+ [\d.]+ 0 0 1 64 512Z$/);
  });

  it("never lets the top lid pass the bottom one", () => {
    for (let t = 0; t <= 1.0001; t += 0.05) {
      const l = lidsAt(t);
      expect(l.outerTop).toBeLessThanOrEqual(l.innerTop + 1e-9);
      expect(l.innerTop).toBeLessThanOrEqual(l.innerBottom + 1e-9);
      expect(l.innerBottom).toBeLessThanOrEqual(l.outerBottom);
    }
  });

  it("clamps t", () => {
    expect(lidsAt(-1)).toEqual(lidsAt(0));
    expect(lidsAt(2)).toEqual(CLOSED);
    expect(lidsAt(0)).toEqual(OPEN);
  });

  it("finds where a lid crosses x", () => {
    expect(lidY(OUTER_HALF, OPEN.outerTop, 512)).toBeCloseTo(192);
    expect(lidY(OUTER_HALF, OPEN.outerTop, 64)).toBeCloseTo(512);
    expect(lidY(OUTER_HALF, CLOSED.outerTop, 512)).toBeCloseTo(672);
    expect(lidY(OUTER_HALF, 512, 300)).toBe(512);
  });

  it("moves loose pixels only while blinking, and leaves those past the corner alone", () => {
    expect(pixelShift(736, 160, 0)).toBeCloseTo(0);
    expect(pixelShift(928, 288, 0)).toBeCloseTo(0);
    expect(pixelShift(736, 160, 1)).toBeGreaterThan(300);
    expect(pixelShift(992, 416, 1)).toBe(0);
  });
});
