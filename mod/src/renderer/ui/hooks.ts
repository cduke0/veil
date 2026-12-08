// Preact hooks over VeilClient's cached state and emitters.

import { useEffect, useState } from "preact/hooks";
import type { ConnectionState } from "@shared/bridge";
import type { Config } from "@shared/config";
import type { LockInfo, Status } from "@shared/protocol";
import type { RuntimeState, VeilClient } from "../client";
import { prefersReducedMotion } from "./dom";

function useEmitter<T>(get: () => T, subscribe: (cb: (v: T) => void) => () => void): T {
  const [value, setValue] = useState<T>(get);
  useEffect(() => {
    setValue(get());
    return subscribe((v) => setValue(() => v));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return value;
}

export const useStatus = (c: VeilClient): Status => useEmitter(() => c.status, (cb) => c.statusChanged.on(cb));
export const useConfig = (c: VeilClient): Config => useEmitter(() => c.config, (cb) => c.configChanged.on(cb));
export const useRuntime = (c: VeilClient): RuntimeState => useEmitter(() => c.runtime, (cb) => c.runtimeChanged.on(cb));
export const useConnection = (c: VeilClient): ConnectionState =>
  useEmitter(() => c.connection, (cb) => c.connectionChanged.on(cb));
export const useLock = (c: VeilClient): LockInfo => useEmitter(() => c.lock, (cb) => c.lockChanged.on(cb));

export function useReducedMotion(c: VeilClient): boolean {
  const config = useConfig(c);
  const [systemPref, setSystemPref] = useState(() => prefersReducedMotion(null));
  useEffect(() => {
    let mq: MediaQueryList | null = null;
    try {
      mq = window.matchMedia?.("(prefers-reduced-motion: reduce)") ?? null;
    } catch {
      mq = null;
    }
    if (!mq) return;
    const on = () => setSystemPref(mq!.matches);
    mq.addEventListener?.("change", on);
    return () => mq!.removeEventListener?.("change", on);
  }, []);
  const pref = config.app?.reduceMotion;
  return pref === true ? true : pref === false ? false : systemPref;
}
