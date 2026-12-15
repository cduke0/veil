// End to end in the renderer: a fake Discord (webpack runtime, dispatcher,
// stores, media engine) and a fake bridge, driven through the real Runtime.

import { afterEach, describe, expect, it, vi } from "vitest";
import type { ConnectionState, VeilNativeApi } from "@shared/bridge";
import { defaultConfig } from "@shared/config";
import { idleStatus, type EventMsg, type Params, type SafeStartReport } from "@shared/protocol";
import type { SafeStartFlow } from "@shared/safeStart";
import { VeilClient } from "../src/renderer/client";
import type { FluxAction, Interceptor } from "../src/renderer/discord/modules";
import { isDiscordAppPage, mergeMods, modsFromGlobals, Runtime } from "../src/renderer/runtime";
import { SAVED_KEY } from "../src/renderer/stream/streamerMode";

const OUT = "window:9001:0";
const wait = (ms = 20) => new Promise((r) => setTimeout(r, ms));

class Store {
  constructor(
    private readonly name: string,
    extra: Record<string, unknown>,
  ) {
    Object.assign(this, extra);
  }
  getName() {
    return this.name;
  }
  listeners: (() => void)[] = [];
  addChangeListener(cb: () => void) {
    this.listeners.push(cb);
  }
  removeChangeListener() {}
  emitChange() {
    this.listeners.forEach((l) => l());
  }
}

interface FakeChannels {
  /** What SelectedChannelStore says. */
  selected?: () => string | null;
  channels?: Record<string, { type: number; name?: string; guild_id?: string }>;
  guilds?: Record<string, { name: string }>;
  /** RelationshipStore's getRelationships(): user id -> type (3 incoming request, 4 sent). Absent: no store. */
  relationships?: Record<string, number>;
}

/** Processes Discord's native utils resolve sources to (stream sound). */
const ENGINE_PID = 9999;
const APP_PID = 4242;
const OTHER_APP_PID = 5151;

/** Like Discord's intl message tables: a Proxy that answers every property with a function, `then` included. */
function catchAll(): unknown {
  return new Proxy({}, { get: (_t, p) => () => String(p) });
}

function fakeDiscord(
  opts: {
    lateApp?: boolean;
    hookCapture?: boolean;
    streamerOn?: boolean;
    soundsOff?: boolean;
    /** Catch-all Proxies ahead of the dispatcher in the module cache, as on Discord since late 2026. */
    intl?: boolean;
    /** A dispatcher whose interceptor list can't be seen. */
    opaqueInterceptors?: boolean;
  } & FakeChannels = {},
) {
  let active: { streamType: string; guildId: string; channelId: string; ownerId: string } | null = null;
  let goLiveSource: { id: string } | null = null;
  /** Discord keeps both of these across restarts. */
  let streamerOn = opts.streamerOn ?? false;
  /** Streamer Mode's "Disable Sounds" setting. */
  let soundsOff = opts.soundsOff ?? false;
  const engine = {
    calls: [] as unknown[],
    setGoLiveSource(desc: { id: string }) {
      this.calls.push(desc);
      goLiveSource = { ...desc };
    },
  };
  // Discord's native utils: which process a capture source belongs to (1 = a whole screen).
  const nativeUtils = {
    getPidFromDesktopSource(id: string): number | null {
      const [kind, handle] = id.split(":");
      if (kind?.startsWith("screen")) return 1;
      return { "9001": ENGINE_PID, "198540": APP_PID, "198541": OTHER_APP_PID, "65793": 4321 }[handle ?? ""] ?? null;
    },
    getAudioPid: (pid: number) => pid,
    getDesktopSourceFromPid: () => null,
  };
  const streaming = new Store("ApplicationStreamingStore", { getCurrentUserActiveStream: () => active });
  const mediaEngine = new Store("MediaEngineStore", { getMediaEngine: () => engine, getGoLiveSource: () => goLiveSource });
  const streamerMode = new Store("StreamerModeStore", {});
  Object.defineProperty(streamerMode, "enabled", { get: () => streamerOn });
  // Like Discord's store: the getter says whether it's in effect (only while Streamer Mode is on).
  Object.defineProperty(streamerMode, "disableSounds", { get: () => streamerOn && soundsOff });
  const selectedChannel = new Store("SelectedChannelStore", { getChannelId: () => (opts.selected ? opts.selected() : null) });
  const interceptors: Interceptor[] = [];
  const dispatcher = {
    _interceptors: opts.opaqueInterceptors ? undefined : interceptors,
    delivered: [] as FluxAction[],
    subscribers: new Map<string, ((a: FluxAction) => void)[]>(),
    addInterceptor(fn: Interceptor) {
      interceptors.push(fn);
    },
    subscribe(type: string, cb: (a: FluxAction) => void) {
      this.subscribers.set(type, [...(this.subscribers.get(type) ?? []), cb]);
    },
    unsubscribe() {},
    dispatch(action: FluxAction) {
      if (interceptors.some((i) => i(action) === true)) return;
      this.delivered.push(action);
      for (const cb of this.subscribers.get(action.type) ?? []) cb(action);
      if (action.type === "CHANNEL_SELECT") selectedChannel.emitChange();
      // What Discord's stores do with these actions, in miniature.
      if (action.type === "STREAM_START") {
        engine.setGoLiveSource({ id: action.sourceId as string });
        active = { streamType: "guild", guildId: action.guildId as string, channelId: action.channelId as string, ownerId: "me" };
        streaming.emitChange();
      } else if (action.type === "MEDIA_ENGINE_SET_GO_LIVE_SOURCE") {
        // Discord's media engine store: the sound comes from whichever process owns the source.
        const ds = (action.settings as { desktopSettings?: { sourceId: string; sound: boolean } } | undefined)?.desktopSettings;
        if (ds) {
          const pid = nativeUtils.getPidFromDesktopSource(ds.sourceId);
          const useLoopback = opts.hookCapture !== true;
          const soundshareId = ds.sound && pid !== null ? (useLoopback ? pid : nativeUtils.getAudioPid(pid)) : null;
          engine.setGoLiveSource({ desktopDescription: { id: ds.sourceId, soundshareId, useLoopback } } as never);
        }
      } else if (action.type === "STREAM_STOP") {
        active = null;
        streaming.emitChange();
      } else if (action.type === "STREAMER_MODE_UPDATE") {
        if (action.key === "enabled") streamerOn = action.value === true;
        if (action.key === "disableSounds") soundsOff = action.value === true;
      }
    },
  };
  const cache: Record<string, { exports: unknown }> = {
    ...(opts.intl ? { "8": { exports: catchAll() }, "9": { exports: { Z: catchAll() } } } : {}),
    "10": { exports: { Z: dispatcher } },
    "11": { exports: { default: streaming } },
    "12": { exports: { ZP: mediaEngine } },
    "13": { exports: streamerMode },
    "14": {
      exports: new Store("ChannelStore", {
        getChannel: (id: string) => (opts.channels ? opts.channels[id] : { type: 2, guild_id: "g" }),
      }),
    },
    "15": { exports: selectedChannel },
    "16": { exports: new Store("UserStore", { getCurrentUser: () => ({ id: "me" }) }) },
    "17": { exports: new Store("GuildStore", { getGuild: (id: string) => opts.guilds?.[id] }) },
    "18": { exports: { A: nativeUtils } },
    ...(opts.relationships
      ? { "19": { exports: new Store("RelationshipStore", { getRelationships: () => opts.relationships }) } }
      : {}),
  };
  // Discord's page runs several webpack runtimes on one chunk array: small
  // bundles (Sentry, fast-connect, a wasm loader) boot first and the app's own
  // runtime wraps their push. Every runtime hands a pushed chunk's callback its
  // own require, the app's first and the smallest last.
  const req = Object.assign((id: string) => cache[id]?.exports, { c: cache, m: Object.fromEntries(Object.keys(cache).map((k) => [k, () => undefined])) });
  const sideCache: Record<string, { exports: unknown }> = { "900": { exports: { init() {} } } };
  const sideReq = Object.assign((id: string) => sideCache[id]?.exports, { c: sideCache, m: { "900": () => undefined } });
  type Chunk = [unknown[], object, ((r: unknown) => void)?];
  const arr: unknown[] = [];
  const sidePush = (chunk: Chunk) => {
    chunk[2]?.(sideReq);
    return Array.prototype.push.call(arr, chunk);
  };
  const mainPush = (chunk: Chunk) => {
    chunk[2]?.(req);
    return sidePush(chunk);
  };
  Object.defineProperty(arr, "push", { value: sidePush, configurable: true, writable: true });
  const bootMain = () => Object.defineProperty(arr, "push", { value: mainPush, configurable: true, writable: true });
  if (!opts.lateApp) bootMain();
  (window as unknown as Record<string, unknown>).webpackChunkdiscord_app = arr;
  /** A module that loads late. */
  const addModule = (id: string, exports: unknown) => {
    cache[id] = { exports };
    (req.m as Record<string, () => undefined>)[id] = () => undefined;
  };
  return { dispatcher, engine, isStreamerOn: () => streamerOn, soundsOff: () => soundsOff, bootMain, addModule };
}

/** What the fake engine's safe-start check finds (clean unless a test says otherwise). */
let safeStartReport: SafeStartReport = { checkId: "c1", clean: true, complete: true, windows: [], text: [] };

/** Streamer Mode and the sound mute are off by default; these tests drive both. */
function streamerModeConfig() {
  const c = defaultConfig();
  c.stream.autoStreamerMode = true;
  c.discord.muteSoundsLive = true;
  return c;
}

function fakeNative(state: ConnectionState) {
  const calls: { method: string; params: unknown }[] = [];
  const notified: unknown[] = [];
  const eventCbs: ((e: EventMsg) => void)[] = [];
  const native: VeilNativeApi = {
    call: (async (method: string, params: unknown) => {
      calls.push({ method, params });
      switch (method) {
        case "config.get":
          return streamerModeConfig();
        case "config.set":
          return (params as Params["config.set"]).config;
        case "status.get":
          return idleStatus();
        case "session.prepare":
          return { outputSourceId: OUT, outputHwnd: "9001" };
        case "session.start":
          return { sessionId: "s1", outputSourceId: OUT, outputHwnd: "9001" };
        case "safeStart.check":
          return safeStartReport;
        case "safeStart.hide":
          return { hidden: 1 };
        default:
          return {};
      }
    }) as never,
    notify: (method, params) => void notified.push({ method, params }),
    onEvent: (cb) => (eventCbs.push(cb), () => undefined),
    onConnection: () => () => undefined,
    connectionState: () => state,
    hostInfo: async () => ({
      hwnd: "65793",
      pid: 4321,
      discordVersion: "1.0.9271",
      channel: "stable",
      modVersion: "0.0.0-test",
      coexistingMods: ["betterdiscord"],
      outputSourceId: null,
    }),
    displayBounds: async (id) => (id === "screen:0:0" ? { x: 0, y: 0, w: 1920, h: 1080 } : null),
    openApp: async () => true,
  };
  window.VeilNative = native;
  const emit = (e: EventMsg) => eventCbs.forEach((cb) => cb(e));
  return { native, calls, notified, emit };
}

afterEach(() => {
  delete (window as unknown as Record<string, unknown>).webpackChunkdiscord_app;
  delete window.VeilNative;
  localStorage.clear();
  safeStartReport = { checkId: "c1", clean: true, complete: true, windows: [], text: [] };
});

describe("renderer runtime", () => {
  it("hooks Discord, attaches with a passing self-test, and protects Go Live end to end", async () => {
    const d = fakeDiscord();
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    let uiStarted = false;
    await rt.start(() => {
      uiStarted = true;
    });
    await wait(600); // past the debounced re-attach
    expect(uiStarted).toBe(true);
    expect(rt.session.outputSourceId).toBe(OUT);
    expect(client.runtime.protectionAvailable).toBe(true);

    const attach = calls.filter((c) => c.method === "discord.attach").at(-1)!.params as Params["discord.attach"];
    expect(attach).toMatchObject({ hwnd: "65793", pid: 4321, discordVersion: "1.0.9271", channel: "stable", coexistingMods: ["betterdiscord"] });
    expect(attach.selfTest.checks.filter((c) => c.critical && !c.ok)).toEqual([]);

    d.dispatcher.dispatch({
      type: "STREAM_START",
      streamType: "guild",
      guildId: "g",
      channelId: "c",
      pid: 77,
      sourceId: "screen:0:0",
      sourceName: "Screen 1",
    });
    // Held for the safe-start check (the engine looks at the screen first), then let through.
    expect(d.dispatcher.delivered).toHaveLength(0);
    await wait();
    expect(calls.find((c) => c.method === "safeStart.check")?.params).toEqual({
      sourceId: "screen:0:0",
      displayBounds: { x: 0, y: 0, w: 1920, h: 1080 },
    });
    // Discord's own handlers (and the media engine) only ever saw Veil's output window.
    expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: OUT, pid: 77, sourceName: "Screen 1" });
    expect(d.engine.calls).toEqual([{ id: OUT }]);
    await wait();
    expect(calls.find((c) => c.method === "session.start")?.params).toEqual({
      realSourceId: "screen:0:0",
      sourceName: "Screen 1",
      displayBounds: { x: 0, y: 0, w: 1920, h: 1080 },
      outputSourceId: OUT,
      context: { kind: "guild_voice", guildId: "g", channelId: "c" },
    });
    expect(client.runtime.live).toBe(true);
    expect(d.isStreamerOn()).toBe(true);
    // Discord's sounds are muted for the stream (Streamer Mode's Disable Sounds).
    await wait(150);
    expect(d.soundsOff()).toBe(true);
    // Kept in case Discord reloads mid-stream (Discord keeps both settings).
    expect(JSON.parse(localStorage.getItem(SAVED_KEY) ?? "null")).toEqual({ streamerMode: true, sounds: true });

    // A late raw id straight into the media engine is swapped too.
    d.engine.setGoLiveSource({ id: "window:66:0" });
    expect(d.engine.calls.at(-1)).toEqual({ id: OUT });

    d.dispatcher.dispatch({ type: "STREAM_STOP", streamKey: "guild:g:c:me" });
    await wait();
    expect(calls.some((c) => c.method === "session.stop")).toBe(true);
    expect(client.runtime.live).toBe(false);
    // Put back through Discord's dispatcher a timer or two later (later still on a busy machine).
    await vi.waitFor(() => expect(d.isStreamerOn()).toBe(false));
    expect(d.soundsOff()).toBe(false);
    expect(localStorage.getItem(SAVED_KEY)).toBeNull();
    const attached = calls.filter((c) => c.method === "discord.attach").at(-1)!.params as Params["discord.attach"];
    expect(attached.selfTest.checks.find((c) => c.id === "mute_sounds")).toMatchObject({ ok: true });
  });

  it("puts back Streamer Mode and Disable Sounds that a reload mid-stream left on", async () => {
    localStorage.setItem(SAVED_KEY, JSON.stringify({ streamerMode: true, sounds: true }));
    const d = fakeDiscord({ streamerOn: true, soundsOff: true });
    const { native } = fakeNative("connected");
    const rt = new Runtime(new VeilClient(native));
    await rt.start(() => undefined);
    await wait();
    expect(d.isStreamerOn()).toBe(false);
    expect(d.soundsOff()).toBe(false);
    expect(localStorage.getItem(SAVED_KEY)).toBeNull();
  });

  it("leaves the user's own Streamer Mode settings alone at start", async () => {
    const d = fakeDiscord({ streamerOn: true, soundsOff: true });
    const { native } = fakeNative("connected");
    const rt = new Runtime(new VeilClient(native));
    await rt.start(() => undefined);
    await wait();
    expect(d.isStreamerOn()).toBe(true);
    expect(d.soundsOff()).toBe(true);
  });

  it("doesn't wait for RelationshipStore at startup (it's optional)", async () => {
    fakeDiscord();
    const { native } = fakeNative("connected");
    const rt = new Runtime(new VeilClient(native));
    await rt.start(() => undefined);
    const late = (rt as unknown as { resolveLateModules(): Promise<void> }).resolveLateModules();
    const first = await Promise.race([late.then(() => "done"), wait(1_000).then(() => "still waiting")]);
    expect(first).toBe("done");
  });

  it("isn't fooled by catch-all Proxies ahead of Discord's dispatcher", async () => {
    // One used to pass as the dispatcher, and waiting on it never finished, so Veil never attached.
    fakeDiscord({ intl: true });
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    expect(client.runtime.protectionAvailable).toBe(true);
    const attach = calls.filter((c) => c.method === "discord.attach").at(-1)!.params as Params["discord.attach"];
    expect(attach.selfTest.checks.filter((c) => c.critical && !c.ok)).toEqual([]);
  });

  it("doesn't count a Go Live hook it can't see in the dispatcher's list (fail closed)", async () => {
    fakeDiscord({ opaqueInterceptors: true });
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    expect(client.runtime.protectionAvailable).toBe(false);
    const attach = calls.filter((c) => c.method === "discord.attach").at(-1)!.params as Params["discord.attach"];
    expect(attach.selfTest.checks.find((c) => c.id === "flux_interceptor")).toMatchObject({ ok: false, critical: true });
  });

  it("finds Discord's modules when the app's webpack runtime boots after a smaller one", async () => {
    const d = fakeDiscord({ lateApp: true });
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    const started = rt.start(() => undefined);
    await wait(150);
    d.bootMain();
    await started;
    await wait(600);
    expect(client.runtime.protectionAvailable).toBe(true);
    // Never a failing report while Discord was still loading: that used to
    // make Veil warn "restart Discord" on every launch.
    const attaches = calls.filter((c) => c.method === "discord.attach").map((c) => c.params as Params["discord.attach"]);
    expect(attaches.length).toBeGreaterThan(0);
    for (const a of attaches) expect(a.selfTest.checks.filter((c) => c.critical && !c.ok)).toEqual([]);
  }, 10_000);

  it("protects Discord's 2026 application picker (2-part window ids), as recorded on a real client", async () => {
    const d = fakeDiscord();
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    expect(client.runtime.protectionAvailable).toBe(true);
    // The shape Discord 1.0.9271 dispatched when an app was picked.
    d.dispatcher.dispatch({
      type: "STREAM_START",
      streamType: "guild",
      guildId: "g",
      channelId: "c",
      appContext: "APP",
      sourceId: "window:198540",
      sourceName: "Practice sheet",
      sourceIcon: "",
      sourcePid: null,
      sound: true,
      previewDisabled: false,
    });
    await wait();
    // Discord and its capturer only ever see Veil's window, in Discord's own format.
    expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "window:9001" });
    expect(d.engine.calls).toEqual([{ id: "window:9001" }]);
    await wait();
    expect(calls.find((c) => c.method === "session.start")?.params).toMatchObject({ realSourceId: "window:198540", outputSourceId: OUT });
    // A later raw 2-part id straight into the media engine is swapped too.
    d.engine.setGoLiveSource({ id: "window:198540" });
    expect(d.engine.calls.at(-1)).toEqual({ id: "window:9001" });
  });

  it("protects Discord's 2026 Entire Screen tab (screen-handle ids)", async () => {
    const d = fakeDiscord();
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "screen-handle:65673", sourceName: "Screen 1", sourceIcon: "" });
    await wait();
    expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "window:9001" });
    expect(d.engine.calls).toEqual([{ id: "window:9001" }]);
    await wait();
    expect(calls.find((c) => c.method === "session.start")?.params).toMatchObject({ realSourceId: "screen-handle:65673", outputSourceId: OUT });
  });

  it("blocks a Go Live whose source Veil can't identify (OS picker)", async () => {
    const d = fakeDiscord();
    const { native } = fakeNative("connected");
    const client = new VeilClient(native);
    const asked: string[][] = [];
    client.setUnprotectedPrompt(async (p) => (asked.push(p), false));
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "prepicked:screen" });
    expect(d.dispatcher.delivered).toHaveLength(0);
    expect(d.engine.calls).toHaveLength(0);
    await wait();
    expect(asked[0]?.join(" ")).toContain("couldn't tell which screen or window");
    // And the media engine never captures it either.
    d.engine.setGoLiveSource({ id: "prepicked:screen" });
    expect(d.engine.calls).toHaveLength(0);
  });

  it("with the engine down, blocks Go Live and asks; Cancel keeps Discord from streaming", async () => {
    const d = fakeDiscord();
    const { native } = fakeNative("disconnected");
    const client = new VeilClient(native);
    const asked: string[][] = [];
    client.setUnprotectedPrompt(async (p) => (asked.push(p), false));
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    expect(client.runtime.protectionAvailable).toBe(false);
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "screen:0:0" });
    expect(d.dispatcher.delivered).toHaveLength(0);
    expect(d.engine.calls).toHaveLength(0);
    await wait();
    expect(asked[0]).toContain("The Veil engine isn't running.");
    expect(d.dispatcher.delivered).toHaveLength(0);
  });

  it("with Veil turned off, Go Live goes ahead as Discord made it and says it isn't protected", async () => {
    const d = fakeDiscord();
    const { native, calls } = fakeNative("off");
    const client = new VeilClient(native);
    const asked: string[][] = [];
    client.setUnprotectedPrompt(async (p) => (asked.push(p), false));
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "screen:0:0" });
    expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "screen:0:0" });
    expect(d.engine.calls).toEqual([{ id: "screen:0:0" }]);
    await wait();
    expect(asked).toHaveLength(0);
    expect(notices).toEqual(["mod_veil_off"]);
    expect(calls.some((c) => c.method === "session.start")).toBe(false);
  });

  describe("safe-start check", () => {
    async function ready(opts: { prompt?: (flow: SafeStartFlow) => void; safeStart?: boolean } = {}) {
      const d = fakeDiscord();
      const { native, calls } = fakeNative("connected");
      const client = new VeilClient(native);
      if (opts.prompt) client.setSafeStartPrompt(opts.prompt);
      const rt = new Runtime(client);
      await rt.start(() => undefined);
      await wait(600);
      if (opts.safeStart === false) client.config.stream.safeStart = false;
      return { d, client, calls, rt };
    }
    const goLive = (d: ReturnType<typeof fakeDiscord>) =>
      d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "window:198540", sourceName: "x" });

    it("asks before going live when something private is open; Hide it minimizes, then it's protected", async () => {
      safeStartReport = { checkId: "c9", clean: false, complete: true, windows: [{ category: "password_manager", count: 1, ids: ["w1"] }], text: [] };
      let shown: SafeStartFlow | null = null;
      const { d, calls } = await ready({ prompt: (f) => (shown = f) });
      goLive(d);
      await wait();
      expect(shown).not.toBeNull();
      expect(d.dispatcher.delivered).toHaveLength(0);
      expect(calls.some((c) => c.method === "session.start")).toBe(false);
      shown!.hide();
      await wait();
      expect(calls.find((c) => c.method === "safeStart.hide")?.params).toEqual({ checkId: "c9", ids: ["w1"] });
      expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "window:9001" });
      await wait();
      expect(calls.find((c) => c.method === "session.start")?.params).toMatchObject({ realSourceId: "window:198540", outputSourceId: OUT });
    });

    it("Cancel keeps Discord from streaming", async () => {
      safeStartReport = { checkId: "c9", clean: false, complete: true, windows: [], text: [{ category: "api_key", count: 1 }] };
      const { d, calls } = await ready({ prompt: (f) => f.cancel() });
      goLive(d);
      await wait();
      expect(d.dispatcher.delivered).toHaveLength(0);
      expect(d.engine.calls).toHaveLength(0);
      expect(calls.some((c) => c.method === "session.start")).toBe(false);
    });

    it("without a prompt to show, goes live (protected)", async () => {
      safeStartReport = { checkId: "c9", clean: false, complete: true, windows: [], text: [{ category: "api_key", count: 1 }] };
      const { d } = await ready();
      goLive(d);
      await wait();
      expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "window:9001" });
    });

    it("switched off: no check, protected at once", async () => {
      const { d, calls } = await ready({ safeStart: false });
      goLive(d);
      expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "window:9001" });
      expect(calls.some((c) => c.method === "safeStart.check")).toBe(false);
    });
  });

  it("with auto-protect off, stays out of the way", async () => {
    const d = fakeDiscord();
    const { native } = fakeNative("disconnected");
    const client = new VeilClient(native);
    client.config.discord.autoProtect = false;
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId: "screen:0:0" });
    expect(d.dispatcher.delivered[0]).toMatchObject({ sourceId: "screen:0:0" });
    expect(d.engine.calls).toEqual([{ id: "screen:0:0" }]);
  });
});

describe("stream sound", () => {
  async function started(opts: { hookCapture?: boolean; autoProtect?: boolean } = {}) {
    const d = fakeDiscord({ hookCapture: opts.hookCapture });
    const { native, calls } = fakeNative("connected");
    const client = new VeilClient(native);
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    // After start: the connected client has loaded the engine's config by now.
    if (opts.autoProtect === false) client.config.discord.autoProtect = false;
    return { d, rt, client, calls, notices };
  }
  /** Discord's Go Live: the stream starts, then its media engine store sets the source. */
  const goLive = (d: ReturnType<typeof fakeDiscord>, sourceId: string, sound = true) => {
    d.dispatcher.dispatch({ type: "STREAM_START", streamType: "guild", guildId: "g", channelId: "c", sourceId, sourceName: "Practice", sound });
    d.dispatcher.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId, sound }, context: "stream" } });
  };
  const changeSource = (d: ReturnType<typeof fakeDiscord>, sourceId: string) =>
    d.dispatcher.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId, sound: true }, context: "stream" } });
  const lastDescription = (d: ReturnType<typeof fakeDiscord>) =>
    (d.engine.calls.at(-1) as { desktopDescription?: Record<string, unknown> }).desktopDescription;

  it("a window share: viewers get the app's sound while Discord captures Veil's window", async () => {
    const { d, client } = await started();
    goLive(d, "window:198540");
    expect(lastDescription(d)).toEqual({ id: "window:9001", soundshareId: APP_PID, useLoopback: true });
    // Change Windows mid-stream: the sound follows the new window.
    changeSource(d, "window:198541");
    expect(lastDescription(d)).toEqual({ id: "window:9001", soundshareId: OTHER_APP_PID, useLoopback: true });
    await wait();
    expect(client.runtime.live).toBe(true);
  });

  it("a screen share: viewers get the PC's sound (Discord's own screen sound, without Discord)", async () => {
    const { d } = await started();
    goLive(d, "screen-handle:65673");
    expect(lastDescription(d)).toEqual({ id: "window:9001", soundshareId: 1, useLoopback: true });
  });

  it("sound turned off in Discord's Go Live stays off", async () => {
    const { d } = await started();
    goLive(d, "window:198540", false);
    expect(lastDescription(d)).toEqual({ id: "window:9001", soundshareId: null, useLoopback: true });
  });

  it("after the stream ends, a Go Live of Veil's own window doesn't reuse the old source", async () => {
    const { d } = await started();
    goLive(d, "window:198540");
    d.dispatcher.dispatch({ type: "STREAM_STOP", streamKey: "guild:g:c:me" });
    await wait();
    goLive(d, "window:9001");
    expect(lastDescription(d)).toEqual({ id: "window:9001", soundshareId: ENGINE_PID, useLoopback: true });
  });

  it("Discord's older hook capture: a window's sound is left alone and the user is told once; a screen still works", async () => {
    const { d, notices } = await started({ hookCapture: true });
    goLive(d, "window:198540");
    changeSource(d, "window:198541");
    expect(lastDescription(d)).toMatchObject({ id: "window:9001", soundshareId: ENGINE_PID });
    await wait();
    expect(notices.filter((c) => c === "mod_stream_sound")).toHaveLength(1);
    changeSource(d, "screen-handle:65673");
    expect(lastDescription(d)).toMatchObject({ id: "window:9001", soundshareId: 1 });
  });

  it("with auto-protect off, Discord's own sound handling is untouched", async () => {
    const { d } = await started({ autoProtect: false });
    goLive(d, "window:198540");
    expect(lastDescription(d)).toEqual({ id: "window:198540", soundshareId: APP_PID, useLoopback: true });
  });

  it("reports stream sound in the self-test", async () => {
    const { calls } = await started();
    const attach = calls.filter((c) => c.method === "discord.attach").at(-1)!.params as Params["discord.attach"];
    expect(attach.selfTest.checks.find((c) => c.id === "stream_sound")).toMatchObject({ ok: true, critical: false });
  });
});

describe("runtime helpers", () => {
  it("only runs on Discord's app origins", () => {
    expect(isDiscordAppPage({ protocol: "https:", hostname: "discord.com" })).toBe(true);
    expect(isDiscordAppPage({ protocol: "https:", hostname: "canary.discord.com" })).toBe(true);
    expect(isDiscordAppPage({ protocol: "https:", hostname: "ptb.discordapp.com" })).toBe(true);
    expect(isDiscordAppPage({ protocol: "https:", hostname: "discord.com.evil.example" })).toBe(false);
    expect(isDiscordAppPage({ protocol: "http:", hostname: "discord.com" })).toBe(false);
  });

  it("names mods from page globals and merges lists", () => {
    expect(modsFromGlobals({ Vencord: {}, BdApi: {} })).toEqual(["vencord", "betterdiscord"]);
    expect(modsFromGlobals({ Vencord: {}, Equicord: {} })).toEqual(["equicord"]);
    expect(mergeMods(["vencord"], ["equicord", "replugged"])).toEqual(["equicord", "replugged"]);
  });
});

describe("the DM / private channel gate, end to end", () => {
  const DM = "100000000000000001";
  const MODS = "200000000000000001";
  const GENERAL = "200000000000000002";
  const GUILD = "300000000000000001";

  /** jsdom has no layout: data-rect="x,y,w,h" stands in for it. */
  const realRect = Element.prototype.getBoundingClientRect;
  function withLayout() {
    Element.prototype.getBoundingClientRect = function (this: Element) {
      const r = this.getAttribute("data-rect");
      const [x, y, w, h] = (r ? r.split(",").map(Number) : [0, 0, 0, 0]) as [number, number, number, number];
      return { x, y, width: w, height: h, left: x, top: y, right: x + w, bottom: y + h, toJSON() {} } as DOMRect;
    };
  }
  afterEach(() => {
    Element.prototype.getBoundingClientRect = realRect;
    document.body.innerHTML = "";
    history.replaceState(null, "", "/");
  });

  const DOM = `
    <nav class="privateChannels_p" data-rect="72,0,240,700"></nav>
    <div class="chat_c" data-rect="312,0,700,720">
      <section class="upperContainer_u" aria-label="Channel header" data-rect="312,0,700,48"><div class="toolbar_t"></div></section>
      <main class="chatContent_cc" data-rect="312,48,700,600"></main>
    </div>`;

  type Regions = Params["discord.regions"];
  const lastRegions = (notified: unknown[]) =>
    (notified.filter((n) => (n as { method: string }).method === "discord.regions").at(-1) as { params: Regions }).params;
  const keys = (r: Regions) => r.regions.map((x) => x.key);

  it("hides an open DM unless shown, and only for that visit", async () => {
    withLayout();
    document.body.innerHTML = DOM;
    let selected: string | null = DM;
    history.replaceState(null, "", `/channels/@me/${DM}`);
    const d = fakeDiscord({
      selected: () => selected,
      channels: { [DM]: { type: 1 }, [GENERAL]: { type: 0, name: "general", guild_id: GUILD } },
    });
    const { native, notified, emit } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);

    // Not streaming: nothing measured, nothing to show.
    expect(client.runtime.gate).toEqual({ kind: null, shown: false, canShow: false });

    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    let r = lastRegions(notified);
    expect(keys(r)).toEqual(expect.arrayContaining(["dm_list:0", "dm_chat:0", "dm_header:0"]));
    expect(r.gate).toEqual({ kind: "dm", shown: false });
    expect(client.runtime.gate).toEqual({ kind: "dm", shown: false, canShow: true });

    // Show: the chat reaches the stream; the DM list stays hidden.
    expect(client.showOnStream()).toBe(true);
    await wait(120);
    r = lastRegions(notified);
    expect(keys(r)).toEqual(["dm_list:0"]);
    expect(r.gate).toEqual({ kind: "dm", shown: true });
    expect(client.runtime.gate.shown).toBe(true);

    // Leave and come back: hidden again, at once.
    selected = GENERAL;
    history.replaceState(null, "", `/channels/${GUILD}/${GENERAL}`);
    d.dispatcher.dispatch({ type: "CHANNEL_SELECT", channelId: GENERAL, guildId: GUILD });
    expect(lastRegions(notified).gate).toEqual({ kind: null, shown: false });
    selected = DM;
    history.replaceState(null, "", `/channels/@me/${DM}`);
    d.dispatcher.dispatch({ type: "CHANNEL_SELECT", channelId: DM, guildId: null });
    await wait(120);
    r = lastRegions(notified);
    expect(r.gate).toEqual({ kind: "dm", shown: false });
    expect(keys(r)).toContain("dm_chat:0");

    // The Veil app's "hide again".
    client.showOnStream();
    await wait(120);
    expect(lastRegions(notified).gate?.shown).toBe(true);
    emit({ event: "discordHideShown", data: {} });
    r = lastRegions(notified);
    expect(r.gate).toEqual({ kind: "dm", shown: false });
    expect(keys(r)).toContain("dm_chat:0");

    // Show turned off in the app: no Show, and a shown DM is hidden.
    client.showOnStream();
    emit({ event: "config", data: { ...defaultConfig(), discord: { ...defaultConfig().discord, allowShow: false } } });
    await wait(120);
    expect(lastRegions(notified).gate?.shown).toBe(false);
    expect(client.runtime.gate.canShow).toBe(false);
    expect(client.showOnStream()).toBe(false);
    emit({ event: "config", data: defaultConfig() });

    // The stream ends: the engine hears "not measuring"; the next one starts hidden.
    client.showOnStream();
    emit({ event: "status", data: idleStatus() });
    r = lastRegions(notified);
    expect(r).toMatchObject({ regions: [], gate: null });
    expect(client.runtime.gate.kind).toBeNull();
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    expect(lastRegions(notified).gate).toEqual({ kind: "dm", shown: false });

    // Nothing private leaves the page.
    const sent = JSON.stringify(notified);
    expect(sent).not.toContain(DM);
    expect(sent).not.toContain(GENERAL);
    emit({ event: "status", data: idleStatus() });
  });

  it("picks a server channel as private by id with its name, and hides it whole", async () => {
    withLayout();
    document.body.innerHTML = DOM;
    let selected: string | null = MODS;
    history.replaceState(null, "", `/channels/${GUILD}/${MODS}`);
    fakeDiscord({
      selected: () => selected,
      channels: { [MODS]: { type: 0, name: "mods", guild_id: GUILD } },
      guilds: { [GUILD]: { name: "Test server" } },
    });
    const { native, calls, notified, emit } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    expect(lastRegions(notified).gate).toEqual({ kind: null, shown: false });

    await expect(client.togglePrivateChannel(MODS)).resolves.toBe(true);
    const saved = calls.filter((c) => c.method === "config.set").at(-1)!.params as Params["config.set"];
    expect(saved.config.discord.privateChannels).toEqual([{ id: MODS, name: "#mods (Test server)" }]);
    await wait(120);
    const r = lastRegions(notified);
    expect(r.gate).toEqual({ kind: "private_channel", shown: false });
    expect(r.regions.find((x) => x.key === "dm_chat:0")?.category).toBe("discord_private_channel");

    await expect(client.togglePrivateChannel(MODS)).resolves.toBe(false);
    expect((calls.filter((c) => c.method === "config.set").at(-1)!.params as Params["config.set"]).config.discord.privateChannels).toEqual([]);
    await expect(client.togglePrivateChannel("not-an-id")).resolves.toBeNull();
    selected = null;
    emit({ event: "status", data: idleStatus() });
  });

  it("warns about Discord's QR login while practising, unless switched off", async () => {
    document.body.innerHTML = `<div class="authBox_a"><div class="qrCodeContainer_q"></div></div>`;
    fakeDiscord({ selected: () => null });
    const { native, emit } = fakeNative("connected");
    const client = new VeilClient(native);
    const codes: string[] = [];
    client.notices.on((n) => void codes.push(n.code));
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    expect(codes).not.toContain("mod_qr_login"); // not live: nothing
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    expect(codes.filter((c) => c === "mod_qr_login")).toHaveLength(1);
    emit({ event: "status", data: idleStatus() });
    emit({ event: "config", data: { ...defaultConfig(), discord: { ...defaultConfig().discord, qrLoginWarning: false } } });
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    expect(codes.filter((c) => c === "mod_qr_login")).toHaveLength(1);
    emit({ event: "status", data: idleStatus() });
  });

  it("covers friend requests (only those rows) and notes while practising", async () => {
    withLayout();
    const INCOMING = "400000000000000001";
    const FRIEND = "400000000000000003";
    document.body.innerHTML = `
      <div class="peopleList_pl">
        <div class="peopleListItem_r" data-list-item-id="people-list___${INCOMING}" data-rect="320,100,600,62"></div>
        <div class="peopleListItem_r" data-list-item-id="people-list___${FRIEND}" data-rect="320,162,600,62"></div>
      </div>
      <div class="userPopoutOuter_o" data-rect="600,100,300,400"><div class="noteFrame_n" data-rect="610,380,280,60"><textarea></textarea></div></div>`;
    history.replaceState(null, "", "/channels/@me");
    fakeDiscord({ selected: () => null, relationships: { [INCOMING]: 3, [FRIEND]: 1 } });
    const { native, notified, emit } = fakeNative("connected");
    const client = new VeilClient(native);
    const rt = new Runtime(client);
    await rt.start(() => undefined);
    await wait(600);
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    const r = lastRegions(notified);
    expect(r.regions.filter((x) => x.category === "discord_friend_request").map((x) => x.rect.y)).toEqual([98]);
    expect(r.regions.filter((x) => x.category === "discord_note").map((x) => x.rect)).toEqual([{ x: 608, y: 378, w: 284, h: 64 }]);
    // Rects and categories only: no user ids leave the page.
    expect(JSON.stringify(notified)).not.toContain(INCOMING);
    emit({ event: "status", data: idleStatus() });
  });

  it("covers every friend row until RelationshipStore turns up, then only pending ones", async () => {
    withLayout();
    const INCOMING = "400000000000000001";
    const FRIEND = "400000000000000003";
    document.body.innerHTML = `
      <div class="peopleList_pl">
        <div class="peopleListItem_r" data-list-item-id="people-list___${INCOMING}" data-rect="320,100,600,62"></div>
        <div class="peopleListItem_r" data-list-item-id="people-list___${FRIEND}" data-rect="320,162,600,62"></div>
      </div>`;
    history.replaceState(null, "", "/channels/@me");
    const d = fakeDiscord({ selected: () => null });
    const { native, notified, emit } = fakeNative("connected");
    const rt = new Runtime(new VeilClient(native));
    await rt.start(() => undefined);
    await wait(600);
    emit({ event: "status", data: { ...idleStatus(), state: "practice" } });
    await wait();
    const rows = () => lastRegions(notified).regions.filter((x) => x.category === "discord_friend_request").map((x) => x.rect.y);
    expect(rows()).toEqual([98, 160]);
    d.addModule("19", new Store("RelationshipStore", { getRelationships: () => ({ [INCOMING]: 3, [FRIEND]: 1 }) }));
    // Looked for again a few seconds later.
    (rt as unknown as { relationshipsAt: number }).relationshipsAt = 0;
    rt.reporter.markDirty();
    await wait(100);
    expect(rows()).toEqual([98]);
    emit({ event: "status", data: idleStatus() });
  });
});
