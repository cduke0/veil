// Small focus helpers for keyboard users: where focus goes when the thing
// that had it goes away.

/** The id of the main content area (the page, or setup). */
export const MAIN_ID = "main";

/** Focus the page's heading, or the main area itself. */
export function focusMain(): void {
  const main = document.getElementById(MAIN_ID);
  if (!main) return;
  const heading = main.querySelector<HTMLElement>("h1[tabindex]");
  (heading ?? main).focus({ preventScroll: true });
}

/** Focus moved to <body> (or nowhere): the element that had it is gone. */
export function focusIsLost(): boolean {
  const a = document.activeElement;
  return !a || a === document.body || !a.isConnected;
}

/**
 * Something the user just used is about to go away (a removed row, a button
 * that swaps for another, a banner that closes). If focus falls to <body> in
 * the next moments (exit animations included), put it on `target()` instead.
 * Does nothing if the user has moved focus on by then.
 */
export function refocusIfLost(target: () => HTMLElement | null | undefined, withinMs = 700): void {
  const started = Date.now();
  const check = () => {
    if (focusIsLost()) {
      target()?.focus({ preventScroll: true });
      return;
    }
    if (Date.now() - started < withinMs) setTimeout(check, 60);
  };
  setTimeout(check, 0);
}
