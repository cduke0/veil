// Small DOM helpers for the UI. Discord classes are matched by prefix only.

/** `[class^="p_"], [class*=" p_"]` for each prefix. */
export function byClassPrefix(...prefixes: string[]): string {
  return prefixes.map((p) => `[class^="${p}_"], [class*=" ${p}_"]`).join(", ");
}

export function query(root: ParentNode, selector: string): Element | null {
  try {
    return root.querySelector(selector);
  } catch {
    return null;
  }
}

export function queryAll(root: ParentNode, selector: string): Element[] {
  try {
    return [...root.querySelectorAll(selector)];
  } catch {
    return [];
  }
}

/** Run once document.body exists (renderer.js can start before Discord's page does). */
export function whenBody(cb: () => void): void {
  if (document.body) {
    cb();
    return;
  }
  const done = () => {
    if (!document.body) return;
    document.removeEventListener("DOMContentLoaded", done);
    cb();
  };
  document.addEventListener("DOMContentLoaded", done);
}

/**
 * Calls `cb` whenever the DOM changes: at most once per animation frame, and
 * at most every `minIntervalMs` (the last change is always delivered).
 */
export function onDomChange(cb: () => void, minIntervalMs = 0): () => void {
  let queued = false;
  let last = 0;
  let stopped = false;
  const run = () => {
    queued = false;
    if (stopped) return;
    last = performance.now();
    try {
      cb();
    } catch (e) {
      console.warn("[veil] UI update failed", e instanceof Error ? e.name : typeof e);
    }
  };
  const mo = new MutationObserver(() => {
    if (queued) return;
    queued = true;
    const wait = last + minIntervalMs - performance.now();
    if (wait > 0) setTimeout(() => requestAnimationFrame(run), wait);
    else requestAnimationFrame(run);
  });
  mo.observe(document.body, { childList: true, subtree: true });
  return () => {
    stopped = true;
    mo.disconnect();
  };
}

export function prefersReducedMotion(configPref: boolean | null | undefined): boolean {
  if (configPref === true) return true;
  if (configPref === false) return false;
  try {
    return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
  } catch {
    return false;
  }
}

/** A Veil-owned root element (never inside React-managed lists unless asked). */
export function createRoot(className: string): HTMLDivElement {
  const el = document.createElement("div");
  el.className = className;
  el.setAttribute("data-veil", "");
  return el;
}

/**
 * Keep Tab inside a modal: from its last control back to the first (and
 * Shift+Tab the other way), and back in if focus somehow left it.
 */
export function trapTab(e: KeyboardEvent, modal: HTMLElement | null): void {
  if (e.key !== "Tab" || !modal) return;
  const items = [...modal.querySelectorAll<HTMLElement>("button:not([disabled]), [href], input:not([disabled]), [tabindex]:not([tabindex='-1'])")];
  const first = items[0];
  const last = items[items.length - 1];
  if (!first || !last) return;
  const active = document.activeElement;
  const inside = active instanceof Node && modal.contains(active);
  if (!inside || (e.shiftKey ? active === first : active === last)) {
    e.preventDefault();
    e.stopPropagation();
    (e.shiftKey ? last : first).focus();
  }
}
