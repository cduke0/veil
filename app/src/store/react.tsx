import { createContext, useContext, useSyncExternalStore, type ReactNode } from "react";
import type { HostApi } from "@/engine/types";
import type { VeilState, VeilStore } from "./store";

const StoreContext = createContext<VeilStore | null>(null);
const HostContext = createContext<HostApi | null>(null);

export function VeilProvider({ store, host, children }: { store: VeilStore; host: HostApi; children: ReactNode }) {
  return (
    <StoreContext.Provider value={store}>
      <HostContext.Provider value={host}>{children}</HostContext.Provider>
    </StoreContext.Provider>
  );
}

export function useStore(): VeilStore {
  const store = useContext(StoreContext);
  if (!store) throw new Error("VeilProvider missing");
  return store;
}

export function useHost(): HostApi {
  const host = useContext(HostContext);
  if (!host) throw new Error("VeilProvider missing");
  return host;
}

/** Subscribe to a slice of the store. Select plain fields, derive in render. */
export function useVeil<T>(selector: (s: VeilState) => T): T {
  const store = useStore();
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()));
}
