// The page's local storage, for the few flags the mod keeps across restarts
// (never private content). Discord removes `window.localStorage` once it has
// loaded, so it's taken early when it's still there, and otherwise through a
// fresh frame's getter called on this window (the same storage, same origin).

let cached: Storage | null = null;

function usable(s: unknown): s is Storage {
  return !!s && typeof (s as Storage).getItem === "function" && typeof (s as Storage).setItem === "function";
}

/** The page's local storage, or null when it can't be reached. Never throws. */
export function pageStorage(win: Window = window): Storage | null {
  if (cached) return cached;
  try {
    const direct = (win as Window & { localStorage?: unknown }).localStorage;
    if (usable(direct)) return (cached = direct);
  } catch {
    // removed or blocked: try a frame below
  }
  let frame: HTMLIFrameElement | null = null;
  try {
    const doc = win.document;
    frame = doc.createElement("iframe");
    frame.style.display = "none";
    (doc.head ?? doc.documentElement).appendChild(frame);
    const fw = frame.contentWindow;
    const get = fw ? Object.getOwnPropertyDescriptor(fw, "localStorage")?.get : undefined;
    const s: unknown = get ? get.call(win) : null;
    if (usable(s)) cached = s;
  } catch {
    // not reachable: nothing is kept across restarts
  } finally {
    try {
      frame?.remove();
    } catch {
      // ignore
    }
  }
  return cached;
}

/** Tests only. */
export function resetPageStorage(): void {
  cached = null;
}
