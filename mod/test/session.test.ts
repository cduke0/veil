// Session lifecycle: session.start/stop, post-start verification, own-stream
// detection, Auto Streamer Mode and the media-engine guard.

import { describe, expect, it } from "vitest";
import type { Notice } from "@shared/protocol";
import type { ActiveStream } from "../src/renderer/discord/modules";
import { methodNames, SETTER_NAME_RE, wrapSourceSetters, type SetterDecision } from "../src/renderer/stream/mediaEngine";
import { SessionController, VERIFY_AT_MS } from "../src/renderer/stream/session";
import {
  disableSoundsAction,
  MUTE_RETRIES,
  SAVED_KEY,
  storageChanges,
  StreamerModeController,
  streamerModeAction,
  type SavedChanges,
  type VeilChanges,
} from "../src/renderer/stream/streamerMode";
import { canVerify, collectStoreSourceIds, verdict } from "../src/renderer/stream/verify";

const OUT = "window:9001:0";

function setup() {
  const calls: { method: string; params: unknown }[] = [];
  const notices: Notice[] = [];
  const timers: { at: number; cb: () => void; id: number }[] = [];
  let t = 0;
  let id = 1;
  let active: ActiveStream | null | undefined = null;
  let storeIds: string[] = [];
  let stopped = 0;
  let streamerOn = false;
  const liveChanges: boolean[] = [];
  let ended = 0;
  const streamerMode = new StreamerModeController({
    isEnabled: () => streamerOn,
    setEnabled: (on) => {
      streamerOn = on;
      return true;
    },
    wanted: () => true,
  });
  const s = new SessionController({
    call: (async (method: string, params: unknown) => {
      calls.push({ method, params });
      if (method === "session.prepare") return { outputSourceId: OUT, outputHwnd: "9001" };
      if (method === "session.start") return { sessionId: "s1", outputSourceId: OUT, outputHwnd: "9001" };
      return {};
    }) as never,
    displayBounds: async (sid) => (sid === "screen:1:0" ? { x: 1920, y: 0, w: 2560, h: 1440 } : null),
    lookupChannel: (cid) => (cid === "dm1" ? { type: 1 } : { type: 2, guild_id: "g1" }),
    myUserId: () => "me",
    activeOwnStream: () => active,
    storeSourceIds: () => storeIds,
    stopOwnStream: () => {
      stopped++;
      return true;
    },
    notice: (n) => notices.push(n),
    setLive: (l) => liveChanges.push(l),
    veilEnabled: () => true,
    streamerMode,
    streamEnded: () => ended++,
    now: () => t,
    setTimeout: (cb, ms) => {
      const h = id++;
      timers.push({ at: t + ms, cb, id: h });
      return h;
    },
    clearTimeout: (h) => {
      const i = timers.findIndex((x) => x.id === h);
      if (i >= 0) timers.splice(i, 1);
    },
  });
  const advance = (ms: number) => {
    const end = t + ms;
    for (;;) {
      timers.sort((a, b) => a.at - b.at);
      const next = timers[0];
      if (!next || next.at > end) break;
      timers.shift();
      t = next.at;
      next.cb();
    }
    t = end;
  };
  return {
    s,
    calls,
    notices,
    advance,
    liveChanges,
    get stopped() {
      return stopped;
    },
    get streamerOn() {
      return streamerOn;
    },
    set streamerOn(v: boolean) {
      streamerOn = v;
    },
    get ended() {
      return ended;
    },
    setActive: (a: ActiveStream | null | undefined) => (active = a),
    setStoreIds: (ids: string[]) => (storeIds = ids),
    flush: () => new Promise((r) => setTimeout(r, 0)),
  };
}

const info = (realSourceId: string, extra: Record<string, unknown> = {}) => ({
  kind: "start" as const,
  realSourceId,
  sourceName: "Screen 2",
  pid: 1,
  guildId: "g1",
  channelId: "c1",
  streamType: "guild",
  at: 0,
  ...extra,
});

describe("session controller", () => {
  it("prepares, starts with display bounds and context, and turns on Streamer Mode", async () => {
    const h = setup();
    await h.s.prepare();
    expect(h.s.outputSourceId).toBe(OUT);
    h.s.onProtected(info("screen:1:0"));
    await h.flush();
    const start = h.calls.find((c) => c.method === "session.start")!;
    expect(start.params).toEqual({
      realSourceId: "screen:1:0",
      sourceName: "Screen 2",
      displayBounds: { x: 1920, y: 0, w: 2560, h: 1440 },
      outputSourceId: OUT,
      context: { kind: "guild_voice", guildId: "g1", channelId: "c1" },
    });
    expect(h.s.sessionId).toBe("s1");
    expect(h.liveChanges).toEqual([true]);
    expect(h.streamerOn).toBe(true);
  });

  it("verification passes when the stores report Veil's output", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onProtected(info("window:42:0"));
    await h.flush();
    h.setActive({ streamType: "guild", guildId: "g1", channelId: "c1", ownerId: "me" });
    h.setStoreIds([OUT]);
    h.advance(VERIFY_AT_MS[0]!);
    expect(h.stopped).toBe(0);
    h.advance(60_000);
    expect(h.stopped).toBe(0);
    expect(h.notices).toHaveLength(0);
  });

  it("verification stops the stream on a mismatch", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onProtected(info("window:42:0"));
    await h.flush();
    h.setActive({ streamType: "guild", guildId: "g1", channelId: "c1", ownerId: "me" });
    h.setStoreIds(["window:42:0"]);
    h.advance(VERIFY_AT_MS[0]!);
    expect(h.stopped).toBe(1);
    expect(h.notices[0]).toMatchObject({ level: "error", code: "mod_source_mismatch" });
    await h.flush();
    expect(h.calls.some((c) => c.method === "session.stop")).toBe(true);
  });

  it("setter evidence counts; no evidence at all stops the stream at the last check", async () => {
    const ok = setup();
    await ok.s.prepare();
    ok.s.onSetterCall([OUT], null, 0);
    ok.s.onProtected(info("window:42:0"));
    await ok.flush();
    ok.setActive({ channelId: "c1", ownerId: "me" });
    ok.advance(VERIFY_AT_MS.at(-1)!);
    expect(ok.stopped).toBe(0);

    const none = setup();
    await none.s.prepare();
    none.s.onProtected(info("window:42:0"));
    await none.flush();
    none.setActive({ channelId: "c1", ownerId: "me" });
    none.advance(VERIFY_AT_MS[1]!);
    expect(none.stopped).toBe(0); // still waiting
    none.advance(VERIFY_AT_MS.at(-1)!);
    expect(none.stopped).toBe(1);
    expect(none.notices[0]?.code).toBe("mod_source_unverified");
  });

  it("ends the session when the own stream stops, ignores other people's streams", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onProtected(info("screen:0:0"));
    await h.flush();
    h.s.onStreamStop({ type: "STREAM_DELETE", streamKey: "guild:g1:c1:someone-else" });
    expect(h.s.sessionId).toBe("s1");
    h.s.onStreamStop({ type: "STREAM_STOP", streamKey: "guild:g1:c1:me" });
    expect(h.s.sessionId).toBeNull();
    expect(h.liveChanges).toEqual([true, false]);
    expect(h.streamerOn).toBe(false); // Veil turned it on, so Veil turns it off
    expect(h.ended).toBe(1);
    await h.flush();
    expect(h.calls.filter((c) => c.method === "session.stop")).toEqual([{ method: "session.stop", params: { sessionId: "s1" } }]);
    expect(h.calls.filter((c) => c.method === "session.prepare")).toHaveLength(2); // refreshed after the stream
  });

  it("ends the session when the streaming store says the stream is gone", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onProtected(info("screen:0:0"));
    await h.flush();
    h.s.onStoreChange(); // not seen active yet: nothing happens
    expect(h.s.sessionId).toBe("s1");
    h.setActive({ channelId: "c1", ownerId: "me" });
    h.s.onStoreChange();
    h.setActive(null);
    h.s.onStoreChange();
    expect(h.s.sessionId).toBeNull();
  });

  it("starts a session from the media-engine guard when the action had no readable source", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onUnresolvedStart({ type: "STREAM_START", channelId: "dm1", streamType: "call", sourceName: "Window" });
    h.s.onSetterCall([OUT], "window:77:0", 5);
    await h.flush();
    const start = h.calls.find((c) => c.method === "session.start")!;
    expect(start.params).toMatchObject({ realSourceId: "window:77:0", context: { kind: "dm", channelId: "dm1" } });
  });

  it("a Go Live it couldn't read is still verified: no evidence stops the stream at the first check", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.onUnresolvedStart({ type: "STREAM_START", streamType: "guild", guildId: "g1", channelId: "c1", pid: 4242 });
    h.setActive({ channelId: "c1", ownerId: "me" });
    h.advance(VERIFY_AT_MS[0]!);
    expect(h.stopped).toBe(1);
    expect(h.notices[0]?.code).toBe("mod_source_unverified");

    // With the guard's swap as evidence it passes.
    const ok = setup();
    await ok.s.prepare();
    ok.s.onUnresolvedStart({ type: "STREAM_START", streamType: "guild", guildId: "g1", channelId: "c1", pid: 4242 });
    ok.s.onSetterCall(["window:9001"], "window:77", 1);
    await ok.flush();
    ok.setActive({ channelId: "c1", ownerId: "me" });
    ok.advance(VERIFY_AT_MS.at(-1)!);
    expect(ok.stopped).toBe(0);
  });

  it("forgets the output id when the engine disconnects", async () => {
    const h = setup();
    await h.s.prepare();
    h.s.engineDisconnected();
    expect(h.s.outputSourceId).toBeNull();
  });

  it("warns when session.start fails (viewers see the black standby)", async () => {
    const h = setup();
    await h.s.prepare();
    (h.s as unknown as { deps: { call: unknown } }).deps.call = async (m: string) => {
      if (m === "session.start") throw { code: "internal", message: "x" };
      return {};
    };
    h.s.onProtected(info("screen:0:0"));
    await h.flush();
    await h.flush();
    expect(h.notices[0]).toMatchObject({ level: "error", code: "mod_session_start_failed" });
  });
});

describe("Auto Streamer Mode", () => {
  it("only turns it off again if Veil turned it on", () => {
    let on = true;
    const sets: boolean[] = [];
    const c = new StreamerModeController({ isEnabled: () => on, setEnabled: (v) => (sets.push(v), (on = v), true), wanted: () => true });
    c.onLive();
    c.onEnded();
    expect(sets).toEqual([]); // the user had it on already
    on = false;
    c.onLive();
    expect(sets).toEqual([true]);
    on = false; // the user switched it off during the stream
    c.onEnded();
    expect(sets).toEqual([true]);
  });

  it("respects the setting and a missing store", () => {
    const sets: boolean[] = [];
    new StreamerModeController({ isEnabled: () => false, setEnabled: (v) => (sets.push(v), true), wanted: () => false }).onLive();
    new StreamerModeController({ isEnabled: () => null, setEnabled: (v) => (sets.push(v), true), wanted: () => true }).onLive();
    expect(sets).toEqual([]);
    expect(streamerModeAction(true)).toEqual({ type: "STREAMER_MODE_UPDATE", key: "enabled", value: true });
  });
});

describe("muting Discord's sounds while live", () => {
  /**
   * A Streamer Mode store in miniature: "Disable Sounds" only reads back once
   * Streamer Mode is on, and changes land a tick later (Veil dispatches outside
   * Discord's own dispatch).
   */
  function fake(
    opts: {
      mode?: boolean;
      sounds?: boolean;
      readable?: "settings" | "getter" | "never";
      auto?: boolean;
      mute?: boolean;
      stuck?: boolean;
      saved?: SavedChanges;
    } = {},
  ) {
    let mode = opts.mode ?? false;
    let sounds = opts.sounds ?? false;
    const sets: string[] = [];
    const timers: (() => void)[] = [];
    let failed = 0;
    const c = new StreamerModeController({
      isEnabled: () => mode,
      setEnabled: (v) => (sets.push(`mode:${v}`), timers.push(() => (mode = v)), true),
      wanted: () => opts.auto ?? false,
      soundsDisabled: () => {
        const r = opts.readable ?? "settings";
        return r === "settings" ? sounds : r === "getter" && mode ? sounds : null;
      },
      setSoundsDisabled: (v) => (sets.push(`sounds:${v}`), timers.push(() => (opts.stuck ? undefined : (sounds = v))), true),
      muteWanted: () => opts.mute ?? true,
      muteFailed: () => void failed++,
      later: (fn) => void timers.push(fn),
      saved: opts.saved,
    });
    const run = () => {
      while (timers.length > 0) timers.shift()!();
    };
    return {
      c,
      sets,
      run,
      failed: () => failed,
      state: () => ({ mode, sounds }),
      userSets: (m: boolean, s: boolean) => ((mode = m), (sounds = s)),
    };
  }

  it("turns Disable Sounds and Streamer Mode on for the stream, then puts both back", () => {
    const f = fake();
    f.c.onLive();
    f.run();
    expect(f.sets).toEqual(["mode:true", "sounds:true"]);
    expect(f.c.veilMutedSounds).toBe(true);
    f.c.onEnded();
    f.run();
    expect(f.sets).toEqual(["mode:true", "sounds:true", "sounds:false", "mode:false"]);
    expect(f.state()).toEqual({ mode: false, sounds: false });
    expect(f.failed()).toBe(0);
  });

  it("waits until the setting can be read (only while Streamer Mode is on)", () => {
    const f = fake({ readable: "getter" });
    f.c.onLive();
    expect(f.sets).toEqual(["mode:true"]);
    f.run();
    expect(f.sets).toEqual(["mode:true", "sounds:true"]);

    // The user's own setting is left as it was.
    const mine = fake({ readable: "getter", sounds: true });
    mine.c.onLive();
    mine.run();
    mine.c.onEnded();
    mine.run();
    expect(mine.sets).toEqual(["mode:true", "mode:false"]);
    expect(mine.state()).toEqual({ mode: false, sounds: true });
  });

  it("leaves what the user already had, or changed during the stream", () => {
    const f = fake({ mode: true, sounds: true });
    f.c.onLive();
    f.run();
    f.c.onEnded();
    expect(f.sets).toEqual([]);

    const g = fake();
    g.c.onLive();
    g.run();
    g.userSets(true, false); // sounds back on by hand mid-stream
    g.c.onEnded();
    expect(g.sets).toEqual(["mode:true", "sounds:true", "mode:false"]);
  });

  it("is off when switched off, and says so when it can't mute", () => {
    const off = fake({ mute: false });
    off.c.onLive();
    off.run();
    expect(off.sets).toEqual([]);

    const stuck = fake({ stuck: true });
    stuck.c.onLive();
    stuck.run();
    expect(stuck.failed()).toBe(1);

    const never = fake({ readable: "getter" });
    (never.c as unknown as { deps: { setEnabled: () => boolean } }).deps.setEnabled = () => false;
    never.c.onLive();
    for (let i = 0; i <= MUTE_RETRIES; i++) never.run();
    expect(never.failed()).toBe(1);
    expect(disableSoundsAction(true)).toEqual({ type: "STREAMER_MODE_UPDATE", key: "disableSounds", value: true });
  });

  /** What Veil changed, kept like Discord's local storage would across a reload. */
  function memory(start: VeilChanges | null = null) {
    let v = start;
    return { load: () => v, save: (c: VeilChanges | null) => void (v = c), get: () => v };
  }

  it("keeps what it changed while live, so a reload puts it back at the next start", () => {
    const disk = memory();
    const before = fake({ saved: disk });
    before.c.onLive();
    before.run();
    expect(disk.get()).toEqual({ streamerMode: true, sounds: true });
    // Discord reloads mid-stream: onEnded never runs. Discord kept both settings.
    const after = fake({ mode: true, sounds: true, saved: disk });
    after.c.resume();
    expect(after.sets).toEqual(["sounds:false", "mode:false"]);
    after.run();
    expect(after.state()).toEqual({ mode: false, sounds: false });
    expect(disk.get()).toBeNull();
    // Once per start.
    after.c.resume();
    expect(after.sets).toEqual(["sounds:false", "mode:false"]);
    // A normal end clears it too.
    const normal = fake({ saved: disk });
    normal.c.onLive();
    normal.run();
    normal.c.onEnded();
    expect(disk.get()).toBeNull();
  });

  it("a start that is already live puts them back at the end of that stream", () => {
    const disk = memory({ streamerMode: true, sounds: true });
    const f = fake({ mode: true, sounds: true, saved: disk });
    f.c.onLive();
    f.c.resume();
    expect(f.sets).toEqual([]);
    f.c.onEnded();
    expect(f.sets).toEqual(["sounds:false", "mode:false"]);
    expect(disk.get()).toBeNull();
  });

  it("leaves what the user changed back by hand, and nothing when nothing was saved", () => {
    const disk = memory({ streamerMode: true, sounds: true });
    const f = fake({ mode: false, sounds: false, saved: disk });
    f.c.resume();
    expect(f.sets).toEqual([]);
    expect(disk.get()).toBeNull();
    const none = fake({ mode: true, sounds: true, saved: memory() });
    none.c.resume();
    expect(none.sets).toEqual([]);
  });

  it("puts Disable Sounds back even when it can't be read at the end", () => {
    const disk = memory();
    const f = fake({ readable: "never", saved: disk });
    // Readable at the start only (say the settings getter went away).
    (f.c as unknown as { deps: { soundsDisabled: () => boolean | null } }).deps.soundsDisabled = () => false;
    f.c.onLive();
    f.run();
    expect(f.c.veilMutedSounds).toBe(true);
    (f.c as unknown as { deps: { soundsDisabled: () => boolean | null } }).deps.soundsDisabled = () => null;
    f.c.onEnded();
    expect(f.sets).toEqual(["mode:true", "sounds:true", "sounds:false", "mode:false"]);
    expect(disk.get()).toBeNull();
  });

  it("keeps what it couldn't put back for the next try", () => {
    const disk = memory();
    const f = fake({ saved: disk });
    f.c.onLive();
    f.run();
    const deps = (f.c as unknown as { deps: { setSoundsDisabled: () => boolean; setEnabled: () => boolean } }).deps;
    deps.setSoundsDisabled = () => false;
    deps.setEnabled = () => false;
    f.c.onEnded();
    expect(disk.get()).toEqual({ streamerMode: true, sounds: true });
    const next = fake({ mode: true, sounds: true, saved: disk });
    next.c.resume();
    expect(next.sets).toEqual(["sounds:false", "mode:false"]);
    expect(disk.get()).toBeNull();
  });

  it("saves only two flags in local storage, and shrugs off a broken entry", () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    } as unknown as Storage;
    const saved = storageChanges(() => storage);
    saved.save({ streamerMode: false, sounds: true });
    expect(store.get(SAVED_KEY)).toBe('{"streamerMode":false,"sounds":true}');
    expect(saved.load()).toEqual({ streamerMode: false, sounds: true });
    saved.save(null);
    expect(store.has(SAVED_KEY)).toBe(false);
    store.set(SAVED_KEY, "{not json");
    const f = fake({ mode: true, sounds: true, saved });
    expect(() => f.c.resume()).not.toThrow();
    expect(f.sets).toEqual([]);
    expect(storageChanges(() => null).load()).toBeNull();
  });

  it("ending the stream stops a pending retry", () => {
    const f = fake({ readable: "getter" });
    (f.c as unknown as { deps: { setEnabled: () => boolean } }).deps.setEnabled = () => false;
    f.c.onLive();
    f.c.onEnded();
    f.run();
    expect(f.sets).toEqual([]);
  });
});

describe("media-engine guard", () => {
  class FakeEngine {
    calls: unknown[][] = [];
    setGoLiveSource(desc: unknown, quality: unknown) {
      this.calls.push([desc, quality]);
    }
    setDesktopSource(id: string, sound: boolean) {
      this.calls.push([id, sound]);
    }
    setAudioInputDevice(id: string) {
      this.calls.push([id]);
    }
  }

  it("finds setters by name shape on the prototype chain", () => {
    const names = methodNames(new FakeEngine()).filter((n) => SETTER_NAME_RE.test(n)).sort();
    expect(names).toEqual(["setDesktopSource", "setGoLiveSource"]);
  });

  it("swaps, passes or drops per decision, idempotently", () => {
    const e = new FakeEngine();
    let decision: SetterDecision = { kind: "swap", to: OUT };
    const seen: string[][] = [];
    const hooks = { decide: () => decision, observe: (ids: string[]) => seen.push(ids) };
    expect(wrapSourceSetters(e, hooks).sort()).toEqual(["setDesktopSource", "setGoLiveSource"]);
    expect(wrapSourceSetters(e, hooks)).toHaveLength(2); // already wrapped: no double wrap
    e.setGoLiveSource({ id: "screen:0:0", soundshareId: 3 }, { fps: 60 });
    e.setDesktopSource("window:5:0", true);
    expect(e.calls[0]).toEqual([{ id: OUT, soundshareId: 3 }, { fps: 60 }]);
    expect(e.calls[1]).toEqual([OUT, true]);
    decision = { kind: "pass" };
    e.setDesktopSource("window:5:0", true);
    expect(e.calls[2]).toEqual(["window:5:0", true]);
    decision = { kind: "drop" };
    e.setDesktopSource("window:5:0", true);
    expect(e.calls).toHaveLength(3);
    e.setAudioInputDevice("mic");
    expect(e.calls).toHaveLength(4);
    expect(seen[0]).toEqual([OUT]);
  });

  it("a broken decision never breaks Discord's call", () => {
    const e = new FakeEngine();
    wrapSourceSetters(e, {
      decide: () => {
        throw new Error("boom");
      },
    });
    e.setDesktopSource("screen:0:0", false);
    expect(e.calls).toEqual([["screen:0:0", false]]);
  });
});

describe("verification helpers", () => {
  it("collects ids from zero-arg source getters on stores", () => {
    const store = {
      getName: () => "MediaEngineStore",
      getGoLiveSource: () => ({ desktopSource: { id: OUT, soundshareId: 1 }, quality: {} }),
      getDesktopSource: () => "screen:0:0",
      getSomethingElse: () => "window:1:0",
      getStreamSourceFor: (_x: string) => "window:2:0",
    };
    expect(collectStoreSourceIds([store, null]).sort()).toEqual(["screen:0:0", OUT].sort());
    expect(canVerify([store], 0)).toBe(true);
    expect(canVerify([{ getName: () => "x" }], 0)).toBe(false);
    expect(canVerify([null], 2)).toBe(true);
  });

  it("decides ok / mismatch / unproven", () => {
    expect(verdict([OUT, OUT], OUT)).toBe("ok");
    expect(verdict([OUT, "screen:0:0"], OUT)).toBe("mismatch");
    expect(verdict([], OUT)).toBe("unproven");
    expect(verdict([OUT], null)).toBe("unproven");
  });
});
