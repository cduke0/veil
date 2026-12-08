// The main-process ipcMain handlers and the preload's VeilNative API, wired
// together through a fake in-memory Electron IPC.

import { describe, expect, it } from "vitest";
import { IPC, type ConnectionState, type HostInfo, type PreloadInit } from "@shared/bridge";
import type { EventMsg } from "@shared/protocol";
import { registerIpc, type EngineLike, type WebContentsLike } from "../src/main/ipc";
import type { WindowRecord } from "../src/main/patch";
import { createNativeApi } from "../src/preload/api";

type Handler = (event: { sender: WebContentsLike; returnValue: unknown }, ...args: unknown[]) => unknown;

function fakeElectron() {
  const handles = new Map<string, Handler>();
  const ons = new Map<string, Handler>();
  const rendererListeners = new Map<string, ((e: unknown, ...a: unknown[]) => void)[]>();
  let destroyedCb: (() => void) | null = null;
  const sender: WebContentsLike = {
    id: 7,
    send: (channel, ...args) => {
      for (const l of rendererListeners.get(channel) ?? []) l({}, ...args);
    },
    isDestroyed: () => false,
    once: (_e, cb) => {
      destroyedCb = cb;
    },
  };
  const ipcMain = {
    handle: (c: string, l: Handler) => void handles.set(c, l),
    on: (c: string, l: Handler) => void ons.set(c, l),
  };
  const ipcRenderer = {
    invoke: async (c: string, ...args: unknown[]) => handles.get(c)!({ sender, returnValue: undefined }, ...args),
    send: (c: string, ...args: unknown[]) => void ons.get(c)!({ sender, returnValue: undefined }, ...args),
    sendSync: (c: string, ...args: unknown[]) => {
      const ev: { sender: WebContentsLike; returnValue: unknown } = { sender, returnValue: undefined };
      ons.get(c)!(ev, ...args);
      return ev.returnValue;
    },
    on: (c: string, l: (e: unknown, ...a: unknown[]) => void) => {
      rendererListeners.set(c, [...(rendererListeners.get(c) ?? []), l]);
      return ipcRenderer;
    },
  };
  return { ipcMain, ipcRenderer, sender, destroy: () => destroyedCb?.() };
}

function fakeEngine() {
  let state: ConnectionState = "connected";
  const eventCbs: ((e: EventMsg) => void)[] = [];
  const stateCbs: ((s: ConnectionState) => void)[] = [];
  const notified: unknown[] = [];
  const engine: EngineLike & { emit(e: EventMsg): void; setState(s: ConnectionState): void; notified: unknown[] } = {
    get state() {
      return state;
    },
    capabilities: ["discord_gate", "paste_check"],
    call: async (method: string) => {
      if (method === "session.prepare") return { outputSourceId: "window:5:0", outputHwnd: "5" };
      if (method === "session.stop") throw { code: "no_session", message: "nothing to stop" };
      return { echoed: method };
    },
    notify: (method: string, params: unknown) => {
      notified.push({ method, params });
      return true;
    },
    onEvent: (cb) => {
      eventCbs.push(cb);
      return () => undefined;
    },
    onState: (cb) => {
      stateCbs.push(cb);
      return () => undefined;
    },
    emit: (e) => eventCbs.forEach((cb) => cb(e)),
    setState: (s) => {
      state = s;
      stateCbs.forEach((cb) => cb(s));
    },
    notified,
  };
  return engine;
}

function setup() {
  const el = fakeElectron();
  const engine = fakeEngine();
  const registry = new Map<number, WindowRecord>([[7, { previousPreload: "C:\\Discord\\mainScreenPreload.js" }]]);
  const opened: string[] = [];
  const handle = registerIpc({
    ipcMain: el.ipcMain,
    engine,
    registry,
    hostInfo: (_s, outputSourceId): HostInfo => ({
      hwnd: "123",
      pid: 1,
      discordVersion: "1.0.9271",
      channel: "stable",
      modVersion: "0.0.0-test",
      coexistingMods: [],
      outputSourceId,
    }),
    displayBounds: async (id) => (id === "screen:0:0" ? { x: 0, y: 0, w: 100, h: 100 } : null),
    openApp: (page) => (opened.push(page), true),
    readAssets: () => ({ js: "/* renderer */", css: ".veil{}" }),
    readPreloadSource: () => "/* original preload source */",
  });
  return { el, engine, handle, opened };
}

describe("bridge", () => {
  it("serves the preload's sync init, with the previous preload from Veil's own registry", () => {
    const { el, handle } = setup();
    const init = el.ipcRenderer.sendSync(IPC.preloadInit, { sandboxed: false }) as PreloadInit;
    expect(init).toEqual({
      previousPreload: "C:\\Discord\\mainScreenPreload.js",
      previousPreloadSource: null,
      connection: "connected",
      rendererJs: "/* renderer */",
      rendererCss: ".veil{}",
    });
    expect(handle.targets.has(7)).toBe(true);
    const sandboxed = el.ipcRenderer.sendSync(IPC.preloadInit, { sandboxed: true }) as PreloadInit;
    expect(sandboxed.previousPreloadSource).toBe("/* original preload source */");
    el.destroy();
    expect(handle.targets.has(7)).toBe(false);
  });

  it("calls the engine and rejects with {code,message}", async () => {
    const { el } = setup();
    const api = createNativeApi(el.ipcRenderer, "connected");
    await expect(api.call("status.get", {})).resolves.toEqual({ echoed: "status.get" });
    await expect(api.call("session.stop", {})).rejects.toEqual({ code: "no_session", message: "nothing to stop" });
    await expect(api.call("hello" as never, {} as never)).rejects.toMatchObject({ code: "bad_request" });
  });

  it("remembers the output id from session.prepare for hostInfo, and forgets it on disconnect", async () => {
    const { el, engine } = setup();
    const api = createNativeApi(el.ipcRenderer, "connected");
    expect((await api.hostInfo()).outputSourceId).toBeNull();
    await api.call("session.prepare", {});
    expect((await api.hostInfo()).outputSourceId).toBe("window:5:0");
    engine.setState("disconnected");
    expect((await api.hostInfo()).outputSourceId).toBeNull();
  });

  it("tells the page what the connected engine can do, and nothing while it's away", async () => {
    const { el, engine } = setup();
    const api = createNativeApi(el.ipcRenderer, "connected");
    expect((await api.hostInfo()).engineCapabilities).toEqual(["discord_gate", "paste_check"]);
    engine.setState("disconnected");
    expect((await api.hostInfo()).engineCapabilities).toEqual([]);
  });

  it("relays engine events and connection changes to the page", () => {
    const { el, engine } = setup();
    el.ipcRenderer.sendSync(IPC.preloadInit, {});
    const api = createNativeApi(el.ipcRenderer, "connected");
    const events: EventMsg[] = [];
    const states: ConnectionState[] = [];
    api.onEvent((e) => events.push(e));
    const off = api.onConnection((s) => states.push(s));
    engine.emit({ event: "hotkey", data: { action: "pause" } });
    engine.setState("disconnected");
    off();
    engine.setState("connecting");
    expect(events).toEqual([{ event: "hotkey", data: { action: "pause" } }]);
    expect(states).toEqual(["disconnected"]);
    expect(api.connectionState()).toBe("connecting");
  });

  it("forwards notifications, display bounds and Open Veil", async () => {
    const { el, engine, opened } = setup();
    const api = createNativeApi(el.ipcRenderer, "connected");
    api.notify("discord.regions", { seq: 1, dpr: 1, regions: [] });
    expect(engine.notified).toEqual([{ method: "discord.regions", params: { seq: 1, dpr: 1, regions: [] } }]);
    await expect(api.displayBounds("screen:0:0")).resolves.toEqual({ x: 0, y: 0, w: 100, h: 100 });
    await expect(api.displayBounds("window:1:0")).resolves.toBeNull();
    await expect(api.openApp("live")).resolves.toBe(true);
    await expect(el.ipcRenderer.invoke(IPC.openApp, "../../evil")).resolves.toBe(true);
    expect(opened).toEqual(["live", "dashboard"]); // unknown pages fall back to the dashboard
  });
});
