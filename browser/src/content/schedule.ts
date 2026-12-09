// When the content script gets to run. Idle time for walking and scanning
// (but at most ~50 ms after a change), animation frames for measuring.

export interface Scheduler {
  /** Soon, when the page is idle, within ~50 ms. */
  idle(cb: () => void): void;
  /** Before the next frame is painted (a hidden page has none: soon instead). */
  frame(cb: () => void): void;
  later(cb: () => void, ms: number): void;
  now(): number;
}

export const IDLE_TIMEOUT_MS = 50;

export function pageScheduler(win: Window): Scheduler {
  const doc = win.document;
  return {
    idle: (cb) => {
      if (typeof win.requestIdleCallback === "function") win.requestIdleCallback(() => cb(), { timeout: IDLE_TIMEOUT_MS });
      else win.setTimeout(cb, 16);
    },
    frame: (cb) => {
      if (doc.visibilityState === "visible") win.requestAnimationFrame(() => cb());
      else win.setTimeout(cb, 100);
    },
    later: (cb, ms) => void win.setTimeout(cb, ms),
    now: () => win.performance.now(),
  };
}
