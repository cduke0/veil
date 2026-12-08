// Preload bridge. Runs in place of Discord's (or the previous mod's) preload:
//   1. exposes window.VeilNative (shared/bridge.ts),
//   2. injects renderer.js (webFrame.executeJavaScript) and renderer.css
//      (webFrame.insertCSS); neither is affected by the page's CSP,
//   3. loads the preload it replaced, so Discord and other mods keep working.
// Steps 1-2 never throw: whatever happens, step 3 runs.

import { contextBridge, ipcRenderer, webFrame } from "electron";
import { IPC, type PreloadInit } from "@shared/bridge";
import { createNativeApi } from "./api";
import { resolvePreviousPreload, runPreviousPreload } from "./chain";

const RAN = Symbol.for("veil.preload.ran");

type SandboxProcess = { sandboxed?: boolean; argv?: string[] };
const proc: SandboxProcess = typeof process !== "undefined" ? (process as unknown as SandboxProcess) : {};
const sandboxed = proc.sandboxed === true;
const ownPath = typeof __filename === "string" ? __filename : null;

let init: PreloadInit | null = null;
try {
  const reply = ipcRenderer.sendSync(IPC.preloadInit, { sandboxed });
  init = reply && typeof reply === "object" ? (reply as PreloadInit) : null;
} catch (e) {
  console.error("[veil] preload init failed", e);
}

const g = globalThis as typeof globalThis & { [RAN]?: boolean };
if (!g[RAN]) {
  g[RAN] = true;

  try {
    const api = createNativeApi(ipcRenderer, init?.connection ?? "connecting");
    try {
      contextBridge.exposeInMainWorld("VeilNative", api);
    } catch {
      // contextIsolation off: the preload shares the page's window.
      (window as Window).VeilNative = api;
    }
  } catch (e) {
    console.error("[veil] could not expose VeilNative", e);
  }

  try {
    if (init?.rendererJs) {
      void webFrame
        .executeJavaScript(`${init.rendererJs}\n//# sourceURL=veil://renderer.js`)
        .catch((e: unknown) => console.error("[veil] renderer failed to start", e));
    } else {
      console.warn("[veil] renderer bundle missing");
    }
  } catch (e) {
    console.error("[veil] could not inject renderer", e);
  }

  try {
    const css = init?.rendererCss;
    if (css) {
      const insert = () => {
        try {
          webFrame.insertCSS(css);
        } catch (e) {
          console.error("[veil] could not insert styles", e);
        }
      };
      if (document.readyState === "loading") window.addEventListener("DOMContentLoaded", insert, { once: true });
      else insert();
    }
  } catch (e) {
    console.error("[veil] could not schedule styles", e);
  }
}

let previous: string | null = null;
try {
  previous = resolvePreviousPreload(init, proc.argv ?? [], ownPath);
} catch (e) {
  console.error("[veil] could not resolve the original preload", e);
}
if (previous) {
  const outcome = runPreviousPreload(previous, {
    sandboxed,
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    require: (id: string) => require(id),
    source: init?.previousPreloadSource ?? null,
  });
  if (outcome === "unavailable") console.error("[veil] the original preload couldn't be loaded in this sandboxed window");
}
