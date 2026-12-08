// ipcMain handlers for every channel in shared/bridge.ts, plus the relay of
// engine events to every webContents running Veil's preload.

import type { AppPage, CallReply, ConnectionState, HostInfo, PreloadInit } from "@shared/bridge";
import { IPC } from "@shared/bridge";
import type { ErrorCode, EventMsg, Method, Rect } from "@shared/protocol";
import type { CallError } from "./engineClient";
import type { WindowRecord } from "./patch";

export interface WebContentsLike {
  readonly id: number;
  send(channel: string, ...args: unknown[]): void;
  isDestroyed(): boolean;
  once(event: "destroyed", cb: () => void): unknown;
}

export interface IpcMainLike {
  handle(channel: string, listener: (event: { sender: WebContentsLike }, ...args: unknown[]) => unknown): void;
  on(channel: string, listener: (event: { sender: WebContentsLike; returnValue: unknown }, ...args: unknown[]) => void): unknown;
}

export interface EngineLike {
  readonly state: ConnectionState;
  call(method: Method, params: never): Promise<unknown>;
  notify(method: Method, params: never): boolean;
  onEvent(cb: (e: EventMsg) => void): () => void;
  onState(cb: (s: ConnectionState) => void): () => void;
  /** What the engine said it can do at hello. */
  readonly capabilities?: readonly string[];
}

export interface IpcDeps {
  ipcMain: IpcMainLike;
  engine: EngineLike;
  registry: Map<number, WindowRecord>;
  hostInfo(sender: WebContentsLike, outputSourceId: string | null): HostInfo;
  displayBounds(sourceId: string): Promise<Rect | null>;
  openApp(page: AppPage): boolean;
  readAssets(): { js: string | null; css: string | null };
  readPreloadSource(path: string): string | null;
  log?: { warn(m: string, e?: unknown): void };
}

const APP_PAGES: ReadonlySet<string> = new Set<AppPage>(["dashboard", "live", "rules", "integrations", "settings", "reports", "security", "unlock"]);
const METHOD_RE = /^[a-z]+(\.[a-zA-Z]+)?$/;

export function isAppPage(v: unknown): v is AppPage {
  return typeof v === "string" && APP_PAGES.has(v);
}

function toCallError(e: unknown): CallError {
  if (e && typeof e === "object" && typeof (e as CallError).code === "string") {
    const ce = e as CallError;
    return { code: ce.code, message: typeof ce.message === "string" ? ce.message : "Veil engine error" };
  }
  return { code: "internal", message: "Veil couldn't reach its engine" };
}

export interface IpcHandle {
  /** webContents that loaded Veil's preload. */
  readonly targets: Map<number, WebContentsLike>;
  broadcast(channel: string, payload: unknown): void;
  outputSourceId(): string | null;
}

export function registerIpc(deps: IpcDeps): IpcHandle {
  const targets = new Map<number, WebContentsLike>();
  let outputSourceId: string | null = null;

  const broadcast = (channel: string, payload: unknown) => {
    for (const [id, wc] of targets) {
      try {
        if (wc.isDestroyed()) {
          targets.delete(id);
          continue;
        }
        wc.send(channel, payload);
      } catch (e) {
        deps.log?.warn("relay to renderer failed", e);
      }
    }
  };

  const track = (wc: WebContentsLike) => {
    if (targets.get(wc.id) === wc) return;
    targets.set(wc.id, wc);
    try {
      wc.once("destroyed", () => {
        if (targets.get(wc.id) === wc) targets.delete(wc.id);
      });
    } catch {
      // ignore
    }
  };

  deps.engine.onEvent((msg) => {
    if (msg.event === "status" && typeof msg.data?.outputSourceId === "string") outputSourceId = msg.data.outputSourceId;
    broadcast(IPC.event, msg);
  });
  deps.engine.onState((state) => {
    // A new engine run has a new output window; never hand out a stale id.
    if (state !== "connected") outputSourceId = null;
    broadcast(IPC.connection, state);
  });

  deps.ipcMain.on(IPC.preloadInit, (event, arg) => {
    const init: PreloadInit = {
      previousPreload: null,
      previousPreloadSource: null,
      connection: deps.engine.state,
      rendererJs: null,
      rendererCss: null,
    };
    try {
      track(event.sender);
      const record = deps.registry.get(event.sender.id);
      // No record (e.g. a window Veil didn't construct): the preload falls back to its argv switch.
      init.previousPreload = record?.previousPreload ?? null;
      const sandboxed = !!(arg && typeof arg === "object" && (arg as { sandboxed?: unknown }).sandboxed === true);
      if (sandboxed && init.previousPreload) init.previousPreloadSource = deps.readPreloadSource(init.previousPreload);
      const assets = deps.readAssets();
      init.rendererJs = assets.js;
      init.rendererCss = assets.css;
    } catch (e) {
      deps.log?.warn("preload init failed", e);
    }
    event.returnValue = init;
  });

  deps.ipcMain.handle(IPC.call, async (event, method, params): Promise<CallReply> => {
    track(event.sender);
    if (typeof method !== "string" || !METHOD_RE.test(method) || method === "hello") {
      return { ok: false, error: { code: "bad_request" satisfies ErrorCode, message: "Unknown Veil method" } };
    }
    try {
      const result = await deps.engine.call(method as Method, (params ?? {}) as never);
      if ((method === "session.prepare" || method === "session.start") && result && typeof result === "object") {
        const id = (result as { outputSourceId?: unknown }).outputSourceId;
        if (typeof id === "string") outputSourceId = id;
      }
      return { ok: true, result };
    } catch (e) {
      return { ok: false, error: toCallError(e) };
    }
  });

  deps.ipcMain.on(IPC.notify, (event, method, params) => {
    if (typeof method !== "string" || !METHOD_RE.test(method) || method === "hello") return;
    track(event.sender);
    deps.engine.notify(method as Method, (params ?? {}) as never);
  });

  deps.ipcMain.handle(IPC.hostInfo, (event) => {
    track(event.sender);
    const engineCapabilities = deps.engine.state === "connected" ? [...(deps.engine.capabilities ?? [])] : [];
    return { ...deps.hostInfo(event.sender, outputSourceId), engineCapabilities };
  });

  deps.ipcMain.handle(IPC.displayBounds, async (_event, sourceId) => {
    if (typeof sourceId !== "string") return null;
    try {
      return await deps.displayBounds(sourceId);
    } catch (e) {
      deps.log?.warn("display bounds failed", e);
      return null;
    }
  });

  deps.ipcMain.handle(IPC.openApp, (_event, page) => {
    try {
      return deps.openApp(isAppPage(page) ? page : "dashboard");
    } catch (e) {
      deps.log?.warn("open app failed", e);
      return false;
    }
  });

  return { targets, broadcast, outputSourceId: () => outputSourceId };
}
