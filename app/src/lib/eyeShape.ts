// The Veil eye as moving eyelids, for the blink. Same 1024-unit square and
// circles as app/src-tauri/icons/source/build_icons.py: each lid is an arc
// through the eye's corners, so a lid can be described by where it crosses the
// middle (its peak). Open, the shapes match the logo exactly.

const MID = 512;
/** Half the width of the outer lids (corners at 64 and 960) and the inner ones (the opening). */
export const OUTER_HALF = 448;
export const INNER_HALF = 309.6;

/** Lid peaks, open and closed. Closed, the top lid comes down onto the bottom one and leaves a single curve. */
export const OPEN = { outerTop: 192, innerTop: 320, innerBottom: 704, outerBottom: 832 } as const;
export const CLOSED = { outerTop: 672, innerTop: 672, innerBottom: 672, outerBottom: 800 } as const;

export type Lids = { outerTop: number; innerTop: number; innerBottom: number; outerBottom: number };

/** Lid peaks at `t` (0 open, 1 closed). */
export function lidsAt(t: number): Lids {
  const k = Math.min(1, Math.max(0, t));
  const mix = (a: number, b: number) => a + (b - a) * k;
  const innerTop = mix(OPEN.innerTop, CLOSED.innerTop);
  // The top lid keeps its thickness for most of the way down, then folds onto the bottom one.
  const lidThickness = (OPEN.innerTop - OPEN.outerTop) * (1 - k ** 3);
  return {
    outerTop: innerTop - lidThickness,
    innerTop,
    innerBottom: mix(OPEN.innerBottom, CLOSED.innerBottom),
    outerBottom: mix(OPEN.outerBottom, CLOSED.outerBottom),
  };
}

const r1 = (v: number) => Math.round(v * 10) / 10;

/** Arc from one corner to the other, bowing `bulge` units outward (negative bows back across the middle). */
function lidSegment(half: number, bulge: number, toX: number): string {
  if (Math.abs(bulge) < 0.05) return `L${r1(toX)} ${MID}`;
  const r = (half * half + bulge * bulge) / (2 * Math.abs(bulge));
  const large = Math.abs(bulge) > half ? 1 : 0;
  return `A${r1(r)} ${r1(r)} 0 ${large} ${bulge > 0 ? 1 : 0} ${r1(toX)} ${MID}`;
}

/** The lens between a top lid and a bottom lid. */
export function lensPath(half: number, top: number, bottom: number): string {
  const left = MID - half;
  const right = MID + half;
  return `M${r1(left)} ${MID}${lidSegment(half, MID - top, right)}${lidSegment(half, bottom - MID, left)}Z`;
}

/** Where a lid with this peak crosses `x` (flat outside the corners). */
export function lidY(half: number, peak: number, x: number): number {
  const s = MID - peak;
  if (Math.abs(s) < 0.05) return MID;
  const dx = Math.min(Math.abs(x - MID), half);
  const r = (half * half + s * s) / (2 * Math.abs(s));
  const k = Math.sqrt(Math.max(0, r * r - dx * dx));
  return s > 0 ? peak + r - k : peak - r + k;
}

/**
 * How far a loose pixel centred at (x, y) moves at `t`: it keeps its place
 * relative to the outer lids, so the pixels are carried down with the top lid
 * and settle on the closed eye. Pixels past the corners stay put.
 */
export function pixelShift(x: number, y: number, t: number): number {
  if (Math.abs(x - MID) >= OUTER_HALF) return 0;
  const top0 = lidY(OUTER_HALF, OPEN.outerTop, x);
  const bottom0 = lidY(OUTER_HALF, OPEN.outerBottom, x);
  const lids = lidsAt(t);
  const top = lidY(OUTER_HALF, lids.outerTop, x);
  const bottom = lidY(OUTER_HALF, lids.outerBottom, x);
  const f = Math.min(1.25, Math.max(-1.25, (y - top0) / Math.max(1, bottom0 - top0)));
  return top + f * (bottom - top) - (top0 + f * (bottom0 - top0));
}
