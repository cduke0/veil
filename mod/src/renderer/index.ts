// Renderer runtime entry, runs in Discord's page (main world), injected by
// the preload with webFrame.executeJavaScript. Nothing here may throw into
// Discord: every failure ends in "protection unavailable", never a crash.

import { veil } from "./client";
import { log } from "./log";
import { isDiscordAppPage, Runtime } from "./runtime";
import { startUi } from "./ui";
import "./ui/styles.css";

const STARTED = Symbol.for("veil.renderer.started");
const g = window as Window & { [STARTED]?: boolean };

if (!g[STARTED] && isDiscordAppPage(location)) {
  g[STARTED] = true;
  try {
    const runtime = new Runtime(veil());
    runtime.start(startUi).catch((e: unknown) => log.error("runtime failed to start", e));
  } catch (e) {
    log.error("runtime failed to start", e);
  }
}
