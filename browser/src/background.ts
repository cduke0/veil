// Service worker entry. See background/controller.ts.

import { currentBrowser } from "./background/browserKind";
import { Background } from "./background/controller";
import type { BackgroundChrome } from "./shared/chrome";

declare const chrome: BackgroundChrome;

new Background({
  chrome,
  browser: currentBrowser(navigator as Navigator & Parameters<typeof currentBrowser>[0]),
  now: () => Date.now(),
  setTimeout: (cb, ms) => setTimeout(cb, ms),
  clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
  setInterval: (cb, ms) => setInterval(cb, ms),
  clearInterval: (h) => clearInterval(h as ReturnType<typeof setInterval>),
}).start();
