// Send discord.regions only when something changed. Each send is a full
// snapshot with an increasing seq (the engine drops stale ones).

import type { ColorScheme } from "@shared/config";
import type { DiscordGate, DomRegion } from "@shared/protocol";

export const RECT_TOLERANCE = 0.5;

export function sameRegions(a: readonly DomRegion[], b: readonly DomRegion[], tol = RECT_TOLERANCE): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i]!;
    const y = b[i]!;
    if (x.key !== y.key || x.category !== y.category) return false;
    if (
      Math.abs(x.rect.x - y.rect.x) > tol ||
      Math.abs(x.rect.y - y.rect.y) > tol ||
      Math.abs(x.rect.w - y.rect.w) > tol ||
      Math.abs(x.rect.h - y.rect.h) > tol
    ) {
      return false;
    }
  }
  return true;
}

export interface RegionsMessage {
  seq: number;
  dpr: number;
  regions: DomRegion[];
  /** null: not measuring (the engine keeps the Discord window covered). */
  gate: DiscordGate | null;
  /** Discord's theme; null when it can't be told (or not measuring). */
  theme: ColorScheme | null;
}

export function sameGate(a: DiscordGate | null, b: DiscordGate | null): boolean {
  if (a === null || b === null) return a === b;
  return a.kind === b.kind && a.shown === b.shown;
}

export class RegionDiffer {
  private last: DomRegion[] | null = null;
  private lastDpr = 0;
  private lastGate: DiscordGate | null = null;
  private lastTheme: ColorScheme | null = null;
  private seq = 0;

  /** The message to send, or null when nothing changed since the last one. */
  next(regions: DomRegion[], dpr: number, gate: DiscordGate | null = null, theme: ColorScheme | null = null): RegionsMessage | null {
    if (this.last && dpr === this.lastDpr && sameGate(this.lastGate, gate) && theme === this.lastTheme && sameRegions(this.last, regions)) return null;
    this.last = regions;
    this.lastDpr = dpr;
    this.lastGate = gate;
    this.lastTheme = theme;
    this.seq++;
    return { seq: this.seq, dpr, regions, gate, theme };
  }

  /** Whether the last message sent had any regions. */
  get hasRegions(): boolean {
    return (this.last?.length ?? 0) > 0;
  }

  /** Whether the last message sent said what the gate knows. */
  get hasGate(): boolean {
    return this.lastGate !== null;
  }

  /** Forget the last snapshot so the next one is always sent (seq keeps increasing). */
  reset(): void {
    this.last = null;
    this.lastDpr = 0;
    this.lastGate = null;
    this.lastTheme = null;
  }
}
