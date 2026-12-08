// Veil's own updates (docs/app.md#updates): the backend's status, what to say
// about it, and when the "Update ready" prompt shows. The backend checks,
// downloads and verifies; the UI only shows where it is and asks to restart.

import { useCallback, useEffect, useState } from "react";
import type { EngineState } from "@shared/protocol";
import { toEngineError, type UpdateStatus } from "@/engine/types";
import { useHost, useStore, useVeil } from "@/store/react";
import { UPDATE_COPY } from "./copy";

/** The line under "Check for updates". Errors are named by kind only. */
export function updateLine(s: UpdateStatus): string {
  const L = UPDATE_COPY.line;
  if (!s.supported) return L.unsupported;
  switch (s.state) {
    case "idle":
      return L.idle;
    case "checking":
      return L.checking;
    case "downloading":
      return L.downloading(s.version ?? "");
    case "up_to_date":
      return L.upToDate;
    case "ready":
      return L.ready(s.version ?? "");
    case "failed":
      return L.failed(UPDATE_COPY.errors[s.error ?? "network"]);
  }
}

/**
 * Restart now only while nothing is running: a stream or practice session
 * is never cut short for an update. The backend checks again before it
 * installs.
 */
export function mayRestart(engine: EngineState): boolean {
  return engine === "idle";
}

/** The version the ready prompt is about, or null: once per version per run. */
export function promptFor(s: UpdateStatus | null, dismissed: ReadonlySet<string>): string | null {
  if (!s || s.state !== "ready" || !s.version) return null;
  return dismissed.has(s.version) ? null : s.version;
}

/** While the backend is busy with a check, Check now waits. */
export function checkBusy(s: UpdateStatus | null): boolean {
  return s?.state === "checking" || s?.state === "downloading";
}

/** The updater's status, live, with Check now and Restart now. */
export function useUpdates() {
  const host = useHost();
  const store = useStore();
  const engine = useVeil((s) => s.status.state);
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [restarting, setRestarting] = useState(false);

  useEffect(() => {
    let alive = true;
    const off = host.updates.onStatus((s) => {
      if (alive) setStatus(s);
    });
    host.updates
      .status()
      // An event that came first is newer.
      .then((s) => alive && setStatus((prev) => prev ?? s))
      .catch(() => {});
    return () => {
      alive = false;
      off();
    };
  }, [host]);

  const check = useCallback(async () => {
    try {
      const s = await host.updates.check();
      // Progress comes as events; until the first one, say it's checking.
      setStatus((prev) => {
        const base = prev ?? s;
        return checkBusy(base) || base.state === "ready" ? base : { ...base, state: "checking", error: null };
      });
    } catch (e) {
      store.toast({ level: "error", title: "Couldn't check for updates", message: toEngineError(e).message });
    }
  }, [host, store]);

  const restart = useCallback(async () => {
    setRestarting(true);
    try {
      // On success Veil quits and the installer opens it again.
      await host.updates.restart();
    } catch (e) {
      const err = toEngineError(e);
      store.toast({ level: err.code === "busy" ? "warn" : "error", title: "Couldn't restart Veil", message: err.message });
    } finally {
      setRestarting(false);
    }
  }, [host, store]);

  return { status, check, restart, restarting, canRestart: mayRestart(engine) };
}
