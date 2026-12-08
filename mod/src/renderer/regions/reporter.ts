// Drives region measurement while live or practising: a requestAnimationFrame
// loop that only measures when a MutationObserver, ResizeObserver, scroll or
// resize said something changed (plus a slow safety re-measure), throttled,
// diffed, and sent as the `discord.regions` notification.

import type { ColorScheme } from "@shared/config";
import type { DiscordGate, DomRegion, Params } from "@shared/protocol";
import { RegionDiffer } from "./diff";

/** One measurement: what to hide, plus what's sent with it. */
export interface Measured {
  regions: DomRegion[];
  elements: Element[];
  /** What the DM / private channel gate knows. */
  gate?: DiscordGate | null;
  /** Discord's theme (null: can't tell). */
  theme?: ColorScheme | null;
}

export interface ReporterDeps {
  measure(): Measured;
  send(params: Params["discord.regions"]): void;
  dpr(): number;
  doc?: Document;
  win?: Window;
  now?(): number;
}

/** Minimum gap between measurements (~15 Hz). */
export const THROTTLE_MS = 66;
/** Re-measure at least this often while active, even without change signals. */
export const SAFETY_MS = 1000;

export class RegionReporter {
  private active = false;
  private dirty = true;
  private raf: number | null = null;
  private lastMeasure = -Infinity;
  private readonly differ = new RegionDiffer();
  private mo: MutationObserver | null = null;
  private ro: ResizeObserver | null = null;
  private observed = new Set<Element>();
  private readonly doc: Document;
  private readonly win: Window;
  private readonly now: () => number;
  private readonly onSignal = () => {
    this.dirty = true;
  };

  constructor(private readonly deps: ReporterDeps) {
    this.doc = deps.doc ?? document;
    this.win = deps.win ?? window;
    this.now = deps.now ?? (() => performance.now());
  }

  get isActive(): boolean {
    return this.active;
  }

  setActive(active: boolean): void {
    if (active === this.active) return;
    this.active = active;
    if (active) this.start();
    else this.stop();
  }

  markDirty(): void {
    this.dirty = true;
  }

  /** Resend the current snapshot (e.g. after the engine reconnected or re-attached). */
  resync(): void {
    this.differ.reset();
    this.dirty = true;
    if (!this.active) this.flushEmpty();
  }

  /** Measure and send now if anything changed (e.g. a channel was hidden again). */
  flush(): void {
    this.dirty = true;
    this.tick(true);
  }

  /** Run one measurement now (used by the loop and by tests). */
  tick(force = false): void {
    if (!this.active) return;
    const t = this.now();
    const due = this.dirty || t - this.lastMeasure >= SAFETY_MS;
    if (!force && (!due || t - this.lastMeasure < THROTTLE_MS)) return;
    this.dirty = false;
    this.lastMeasure = t;
    let m: Measured;
    try {
      m = this.deps.measure();
    } catch {
      return;
    }
    this.observeElements(m.elements);
    const msg = this.differ.next(m.regions, this.deps.dpr(), m.gate ?? null, m.theme ?? null);
    if (msg) this.deps.send(msg);
  }

  private start(): void {
    this.dirty = true;
    try {
      const MO = (this.win as Window & typeof globalThis).MutationObserver;
      if (MO && this.doc.body) {
        this.mo = new MO(this.onSignal);
        this.mo.observe(this.doc.body, {
          subtree: true,
          childList: true,
          attributes: true,
          attributeFilter: ["class", "style", "hidden", "aria-hidden", "open", "href", "value"],
        });
        // Discord's theme class lives on <html>.
        this.mo.observe(this.doc.documentElement, { attributes: true, attributeFilter: ["class"] });
      }
    } catch {
      this.mo = null;
    }
    try {
      const RO = (this.win as Window & typeof globalThis).ResizeObserver;
      if (RO) {
        this.ro = new RO(this.onSignal);
        this.ro.observe(this.doc.documentElement);
      }
    } catch {
      this.ro = null;
    }
    this.win.addEventListener("resize", this.onSignal, { passive: true });
    this.doc.addEventListener("scroll", this.onSignal, { capture: true, passive: true });
    this.loop();
  }

  private loop = () => {
    if (!this.active) return;
    this.tick();
    this.raf = this.win.requestAnimationFrame(this.loop);
  };

  private stop(): void {
    if (this.raf !== null) this.win.cancelAnimationFrame(this.raf);
    this.raf = null;
    this.mo?.disconnect();
    this.mo = null;
    this.ro?.disconnect();
    this.ro = null;
    this.observed.clear();
    this.win.removeEventListener("resize", this.onSignal);
    this.doc.removeEventListener("scroll", this.onSignal, { capture: true });
    this.flushEmpty();
  }

  /**
   * Tell the engine there's nothing to hide any more and that nothing is
   * being measured (once): it keeps the window covered until the next
   * measurement, so the next stream starts covered.
   */
  private flushEmpty(): void {
    if (!this.differ.hasRegions && !this.differ.hasGate) return;
    const msg = this.differ.next([], this.deps.dpr(), null);
    if (msg) this.deps.send(msg);
  }

  private observeElements(elements: Element[]): void {
    if (!this.ro) return;
    const next = new Set(elements);
    for (const el of this.observed) {
      if (!next.has(el)) {
        try {
          this.ro.unobserve(el);
        } catch {
          // ignore
        }
      }
    }
    for (const el of next) {
      if (!this.observed.has(el)) {
        try {
          this.ro.observe(el);
        } catch {
          // ignore
        }
      }
    }
    this.observed = next;
  }
}
