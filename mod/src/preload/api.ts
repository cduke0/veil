// window.VeilNative, built over ipcRenderer. Kept free of Node APIs so it
// works in sandboxed preloads too.

import { IPC, type AppPage, type CallReply, type ConnectionState, type HostInfo, type VeilNativeApi } from "@shared/bridge";
import type { EventMsg, Method, Params, Rect, Results } from "@shared/protocol";

export interface IpcRendererLike {
  invoke(channel: string, ...args: unknown[]): Promise<unknown>;
  send(channel: string, ...args: unknown[]): void;
  on(channel: string, listener: (event: unknown, ...args: unknown[]) => void): unknown;
}

const STATES: ReadonlySet<string> = new Set(["connecting", "connected", "disconnected", "engine_missing", "off"]);

function isState(v: unknown): v is ConnectionState {
  return typeof v === "string" && STATES.has(v);
}

function unwrap(reply: unknown): unknown {
  if (reply && typeof reply === "object" && "ok" in reply) {
    const r = reply as CallReply;
    if (r.ok) return r.result;
    const err = r.error && typeof r.error === "object" ? r.error : { code: "internal", message: "Veil error" };
    throw { code: err.code, message: err.message };
  }
  throw { code: "internal", message: "Unexpected reply from Veil" };
}

export function createNativeApi(ipc: IpcRendererLike, initial: ConnectionState): VeilNativeApi {
  let state: ConnectionState = initial;
  const eventCbs = new Set<(msg: EventMsg) => void>();
  const stateCbs = new Set<(s: ConnectionState) => void>();

  ipc.on(IPC.event, (_e, msg) => {
    if (!msg || typeof msg !== "object" || typeof (msg as { event?: unknown }).event !== "string") return;
    for (const cb of eventCbs) {
      try {
        cb(msg as EventMsg);
      } catch (e) {
        console.error("[veil] event listener failed", e);
      }
    }
  });
  ipc.on(IPC.connection, (_e, next) => {
    if (!isState(next) || next === state) return;
    state = next;
    for (const cb of stateCbs) {
      try {
        cb(next);
      } catch (e) {
        console.error("[veil] connection listener failed", e);
      }
    }
  });

  return {
    call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]> {
      return ipc.invoke(IPC.call, method, params).then(unwrap, () => {
        throw { code: "internal", message: "Veil's bridge isn't available" };
      }) as Promise<Results[M]>;
    },
    notify<M extends Method>(method: M, params: Params[M]): void {
      try {
        ipc.send(IPC.notify, method, params);
      } catch (e) {
        console.error("[veil] notify failed", e);
      }
    },
    onEvent(cb) {
      eventCbs.add(cb);
      return () => {
        eventCbs.delete(cb);
      };
    },
    onConnection(cb) {
      stateCbs.add(cb);
      return () => {
        stateCbs.delete(cb);
      };
    },
    connectionState: () => state,
    hostInfo: () => ipc.invoke(IPC.hostInfo) as Promise<HostInfo>,
    displayBounds: (sourceId: string) =>
      (ipc.invoke(IPC.displayBounds, sourceId) as Promise<Rect | null>).catch(() => null),
    openApp: (page?: AppPage) => (ipc.invoke(IPC.openApp, page ?? "dashboard") as Promise<boolean>).catch(() => false),
  };
}
