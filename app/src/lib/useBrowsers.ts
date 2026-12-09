import { useCallback, useEffect, useState } from "react";
import { toEngineError, type BrowserIntegration } from "@/engine/types";
import { useHost, useStore } from "@/store/react";

export type BrowsersLoad = { state: "loading" } | { state: "error"; message: string } | { state: "ready"; info: BrowserIntegration };

/** How often to look again while the user is adding the extension. */
export const WATCH_MS = 2_500;

const FRIENDLY: Record<string, string> = {
  not_found: "Veil's browser extension is missing. Reinstall Veil to fix this.",
};

/**
 * The browsers on this PC and Veil's extension in each (backend: veil-inject).
 * Looks again when Veil's window gets focus back, and every few seconds
 * while `watch` is on.
 */
export function useBrowsers({ watch = false }: { watch?: boolean } = {}) {
  const host = useHost();
  const store = useStore();
  const [load, setLoad] = useState<BrowsersLoad>({ state: "loading" });
  const [busy, setBusy] = useState<string | null>(null);

  const refresh = useCallback(() => {
    host.integrations
      .browser()
      .then((info) => setLoad({ state: "ready", info }))
      // A failed second look keeps what's shown.
      .catch((e) => setLoad((l) => (l.state === "ready" ? l : { state: "error", message: toEngineError(e).message })));
  }, [host]);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  useEffect(() => {
    if (!watch) return;
    const timer = setInterval(refresh, WATCH_MS);
    return () => clearInterval(timer);
  }, [watch, refresh]);

  const run = async (kind: string, fn: () => Promise<void>) => {
    setBusy(kind);
    try {
      await fn();
    } catch (e) {
      const err = toEngineError(e);
      store.toast({ level: "error", title: "Browser extension", message: FRIENDLY[err.code] ?? err.message });
    } finally {
      setBusy(null);
    }
  };

  return {
    load,
    busy,
    refresh,
    /** Point every browser at Veil's host again. */
    repair: () =>
      run("repair", async () => {
        setLoad({ state: "ready", info: await host.integrations.browserConnect() });
        store.toast({ level: "success", title: "Browsers can reach Veil now" });
      }),
    /** The extension's folder, selected in Explorer, to drag onto the extensions page. */
    showFolder: () => run("folder", () => host.openExternal("browser_extension_folder")),
    /** Veil's store page, in browser `id`. */
    openStore: (id: string) => run(`store:${id}`, () => host.integrations.browserStore(id)),
    copy: async (text: string, what: string) => {
      try {
        await navigator.clipboard.writeText(text);
        store.toast({ level: "success", title: `${what} copied` });
      } catch {
        store.toast({ level: "error", title: `Couldn't copy the ${what.toLowerCase()}` });
      }
    },
  };
}

export type BrowsersApi = ReturnType<typeof useBrowsers>;
