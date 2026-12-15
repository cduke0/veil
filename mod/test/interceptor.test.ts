// The Go Live interceptor: protected rewrite, disabled pass-through, broken
// protection blocks and asks, "go live anyway" re-dispatches the original.

import { describe, expect, it } from "vitest";
import type { FluxAction, Interceptor } from "../src/renderer/discord/modules";
import {
  GoLiveInterceptor,
  PROBLEM_NO_OUTPUT,
  PROBLEM_REWRITE,
  PROBLEM_UNKNOWN_SOURCE,
  type GoLiveInfo,
  type InterceptorDeps,
} from "../src/renderer/stream/interceptor";

const OUT = "window:9001:0";

/** A dispatcher that behaves like Discord's: interceptors may drop (return true) or mutate. */
class FakeDispatcher {
  interceptors: Interceptor[] = [];
  delivered: FluxAction[] = [];
  addInterceptor(fn: Interceptor) {
    this.interceptors.push(fn);
  }
  dispatch(action: FluxAction) {
    if (this.interceptors.some((i) => i(action) === true)) return;
    this.delivered.push(action);
  }
}

function setup(over: Partial<InterceptorDeps> & { answer?: boolean } = {}) {
  const d = new FakeDispatcher();
  const protectedCalls: GoLiveInfo[] = [];
  const asked: string[][] = [];
  const stops: FluxAction[] = [];
  const creates: FluxAction[] = [];
  const unresolved: FluxAction[] = [];
  const unprotected: number[] = [];
  const deferred: (() => void)[] = [];
  let enabled = true;
  let output: string | null = OUT;
  let problems: string[] = [];
  let guarded = false;
  let resolveAsk: ((v: boolean) => void) | null = null;
  const deps: InterceptorDeps = {
    protectionEnabled: () => enabled,
    outputSourceId: () => output,
    problems: () => problems,
    mediaEngineGuarded: () => guarded,
    onProtected: (i) => protectedCalls.push(i),
    onUnresolvedStart: (a) => unresolved.push(a),
    onUnprotectedStart: () => unprotected.push(1),
    onStreamStop: (a) => stops.push(a),
    onStreamCreate: (a) => creates.push(a),
    ask: (p) => {
      asked.push(p);
      if (over.answer !== undefined) return Promise.resolve(over.answer);
      return new Promise<boolean>((r) => (resolveAsk = r));
    },
    redispatch: (a) => d.dispatch(a),
    defer: (fn) => deferred.push(fn),
    ...over,
  };
  const ic = new GoLiveInterceptor(deps);
  d.addInterceptor(ic.handle);
  return {
    d,
    ic,
    protectedCalls,
    asked,
    stops,
    creates,
    unresolved,
    unprotected,
    flush: () => {
      while (deferred.length) deferred.shift()!();
    },
    answer: (v: boolean) => resolveAsk?.(v),
    set: (s: { enabled?: boolean; output?: string | null; problems?: string[]; guarded?: boolean }) => {
      if (s.enabled !== undefined) enabled = s.enabled;
      if (s.output !== undefined) output = s.output;
      if (s.problems !== undefined) problems = s.problems;
      if (s.guarded !== undefined) guarded = s.guarded;
    },
  };
}

const startAction = (): FluxAction => ({
  type: "STREAM_START",
  streamType: "guild",
  guildId: "g1",
  channelId: "c1",
  appContext: "APP",
  pid: 1234,
  sourceId: "screen:0:0",
  sourceName: "Screen 1",
  sound: true,
});

const tick = () => new Promise((r) => setTimeout(r, 0));

describe("Go Live interceptor", () => {
  it("passes unrelated actions straight through", () => {
    const t = setup();
    const msg = { type: "MESSAGE_CREATE", message: { content: "hi" } };
    t.d.dispatch(msg);
    expect(t.d.delivered).toEqual([msg]);
    expect(t.asked).toHaveLength(0);
  });

  it("protected: swaps the source synchronously, keeps pid/sourceName, then starts a session", () => {
    const t = setup();
    const a = startAction();
    t.d.dispatch(a);
    expect(t.d.delivered).toHaveLength(1);
    expect(t.d.delivered[0]).toMatchObject({ sourceId: OUT, pid: 1234, sourceName: "Screen 1" });
    expect(t.protectedCalls).toHaveLength(0); // deferred until after the dispatch
    t.flush();
    expect(t.protectedCalls[0]).toMatchObject({
      kind: "start",
      realSourceId: "screen:0:0",
      pid: 1234,
      sourceName: "Screen 1",
      guildId: "g1",
      channelId: "c1",
      streamType: "guild",
    });
  });

  it("reports the picked source synchronously, before Discord's stores see the action", () => {
    const picked: (string | null)[] = [];
    let seenByStore: (string | null)[] = [];
    const t = setup({ onSourcePicked: (id) => picked.push(id) });
    t.d.addInterceptor(() => {
      seenByStore = [...picked]; // runs after Veil's interceptor, like Discord's stores
      return false;
    });
    t.d.dispatch(startAction());
    expect(seenByStore).toEqual([null, "screen:0:0"]);
    // A later source change reports the new source; one already Veil's reports nothing.
    t.d.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId: "window:77:0", sound: true } } });
    t.d.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId: OUT, sound: true } } });
    expect(picked).toEqual([null, "screen:0:0", "window:77:0"]);
    // A Go Live of Veil's own window forgets the last stream's source.
    t.d.dispatch({ ...startAction(), sourceId: OUT });
    expect(picked.at(-1)).toBeNull();
  });

  it("a failing source listener never changes the Go Live decision", () => {
    const t = setup({
      onSourcePicked: () => {
        throw new Error("boom");
      },
    });
    t.d.dispatch(startAction());
    expect(t.d.delivered[0]).toMatchObject({ sourceId: OUT });
    expect(t.asked).toHaveLength(0);
  });

  it("also rewrites later media-engine source actions", () => {
    const t = setup();
    t.d.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId: "window:77:0", sound: true } } });
    expect((t.d.delivered[0] as unknown as { settings: { desktopSettings: { sourceId: string } } }).settings.desktopSettings.sourceId).toBe(OUT);
    t.flush();
    expect(t.protectedCalls[0]).toMatchObject({ kind: "source", realSourceId: "window:77:0" });
  });

  it("disabled (Veil off or auto-protect off): passes through untouched, even when broken", () => {
    const t = setup();
    t.set({ enabled: false, output: null, problems: ["engine down"] });
    const a = startAction();
    t.d.dispatch(a);
    expect(t.d.delivered[0]).toMatchObject({ sourceId: "screen:0:0" });
    expect(t.asked).toHaveLength(0);
    // Said once the dispatch is done, for a new Go Live only.
    expect(t.unprotected).toHaveLength(0);
    t.flush();
    expect(t.unprotected).toHaveLength(1);
  });

  it("unavailable: blocks, asks, and Cancel keeps it blocked", async () => {
    const t = setup({ answer: false });
    t.set({ problems: ["The Veil engine isn't running."] });
    t.d.dispatch(startAction());
    expect(t.d.delivered).toHaveLength(0);
    expect(t.asked).toEqual([["The Veil engine isn't running."]]);
    await tick();
    expect(t.d.delivered).toHaveLength(0);
  });

  it("unavailable: 'go live anyway' re-dispatches the original action unmodified", async () => {
    const t = setup({ answer: true });
    t.set({ output: null });
    const a = startAction();
    const snapshot = { ...a };
    t.d.dispatch(a);
    expect(t.asked).toEqual([[PROBLEM_NO_OUTPUT]]);
    await tick();
    expect(t.d.delivered).toEqual([snapshot]);
    expect(t.d.delivered[0]).toBe(a);
    expect(t.ic.approvedUnprotected).toBe(true);
    // Follow-up source actions for this stream pass untouched too.
    t.d.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId: "screen:0:0" } } });
    expect(t.d.delivered).toHaveLength(2);
    expect(t.asked).toHaveLength(1);
    // The next Go Live is judged afresh.
    t.ic.streamEnded();
    t.set({ output: OUT });
    t.d.dispatch(startAction());
    expect(t.d.delivered[2]).toMatchObject({ sourceId: OUT });
  });

  it("asks only once while a prompt is open", () => {
    const t = setup();
    t.set({ problems: ["x"] });
    t.d.dispatch(startAction());
    t.d.dispatch(startAction());
    expect(t.asked).toHaveLength(1);
    expect(t.d.delivered).toHaveLength(0);
  });

  it("STREAM_START without a recognisable source: lets the media-engine guard handle it, else blocks", () => {
    const t = setup({ answer: false });
    const a = { type: "STREAM_START", streamType: "call", channelId: "c", pid: 5 };
    t.set({ guarded: true });
    t.d.dispatch(a);
    expect(t.d.delivered).toEqual([a]);
    t.flush();
    expect(t.unresolved).toEqual([a]);
    t.set({ guarded: false });
    t.d.dispatch({ ...a });
    expect(t.asked[0]).toContain(PROBLEM_UNKNOWN_SOURCE);
  });

  it("fails closed when the rewrite can't be applied (frozen payload)", () => {
    const t = setup();
    const a = { type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: Object.freeze({ desktopSettings: Object.freeze({ sourceId: "screen:0:0" }) }) };
    t.d.dispatch(a);
    expect(t.d.delivered).toHaveLength(0);
    expect(t.asked).toEqual([[PROBLEM_REWRITE]]);
  });

  it("an id that's already Veil's passes without a new session", () => {
    const t = setup();
    t.d.dispatch({ ...startAction(), sourceId: OUT });
    t.flush();
    expect(t.d.delivered).toHaveLength(1);
    expect(t.protectedCalls).toHaveLength(0);
  });

  it("routes stream stop / delete / create without blocking", () => {
    const t = setup();
    t.d.dispatch({ type: "STREAM_STOP", streamKey: "guild:g1:c1:me" });
    t.d.dispatch({ type: "STREAM_DELETE", streamKey: "guild:g1:c1:me" });
    t.d.dispatch({ type: "STREAM_CREATE", streamKey: "guild:g1:c1:me" });
    expect(t.d.delivered).toHaveLength(3);
    t.flush();
    expect(t.stops).toHaveLength(2);
    expect(t.creates).toHaveLength(1);
  });

  it("an internal error on a Go Live action fails closed", () => {
    const t = setup({
      problems: () => {
        throw new Error("boom");
      },
    });
    t.d.dispatch(startAction());
    expect(t.d.delivered).toHaveLength(0);
    expect(t.asked).toHaveLength(1);
  });

  it("an internal error elsewhere never blocks Discord", () => {
    const t = setup({
      onStreamStop: () => {
        throw new Error("boom");
      },
    });
    t.d.dispatch({ type: "STREAM_STOP", streamKey: "x" });
    expect(() => t.flush()).not.toThrow();
    expect(t.d.delivered).toHaveLength(1);
  });
});

describe("Go Live interceptor: the safe-start check", () => {
  function withCheck(gate: (info: { realSourceId: string }) => Promise<boolean> | null) {
    const seen: string[] = [];
    const t = setup({
      safeStart: (info) => {
        seen.push(info.realSourceId);
        return gate(info);
      },
    });
    return { ...t, seen };
  }

  it("no check wanted: protected at once, as before", () => {
    const t = withCheck(() => null);
    t.d.dispatch(startAction());
    expect(t.seen).toEqual(["screen:0:0"]);
    expect(t.d.delivered[0]).toMatchObject({ sourceId: OUT });
  });

  it("holds a new Go Live until the check says go, then protects the original", async () => {
    let go: (v: boolean) => void = () => {};
    const t = withCheck(() => new Promise<boolean>((r) => (go = r)));
    const a = startAction();
    t.d.dispatch(a);
    // Held: Discord sees nothing yet, and nothing was rewritten.
    expect(t.d.delivered).toHaveLength(0);
    expect(a.sourceId).toBe("screen:0:0");
    // Pressing Go Live again while it checks does nothing more.
    t.d.dispatch(startAction());
    expect(t.seen).toHaveLength(1);
    go(true);
    await tick();
    expect(t.d.delivered).toHaveLength(1);
    expect(t.d.delivered[0]).toMatchObject({ sourceId: OUT, pid: 1234 });
    t.flush();
    expect(t.protectedCalls).toHaveLength(1);
    expect(t.protectedCalls[0]).toMatchObject({ kind: "start", realSourceId: "screen:0:0" });
    // The re-dispatch wasn't checked again.
    expect(t.seen).toHaveLength(1);
  });

  it("cancel keeps Discord from streaming; the next Go Live is checked again", async () => {
    let answer: (v: boolean) => void = () => {};
    const t = withCheck(() => new Promise<boolean>((r) => (answer = r)));
    t.d.dispatch(startAction());
    answer(false);
    await tick();
    expect(t.d.delivered).toHaveLength(0);
    t.flush();
    expect(t.protectedCalls).toHaveLength(0);
    t.d.dispatch(startAction());
    expect(t.seen).toHaveLength(2);
  });

  it("a check that fails or throws goes live (protected)", async () => {
    const t = withCheck(() => Promise.reject(new Error("engine gone")));
    t.d.dispatch(startAction());
    await tick();
    expect(t.d.delivered[0]).toMatchObject({ sourceId: OUT });

    const u = setup({
      safeStart: () => {
        throw new Error("boom");
      },
    });
    u.d.dispatch(startAction());
    expect(u.d.delivered[0]).toMatchObject({ sourceId: OUT });
  });

  it("protection that broke while it checked still fails closed on the re-dispatch", async () => {
    let go: (v: boolean) => void = () => {};
    const t = withCheck(() => new Promise<boolean>((r) => (go = r)));
    t.d.dispatch(startAction());
    t.set({ output: null });
    go(true);
    await tick();
    expect(t.d.delivered).toHaveLength(0);
    expect(t.asked[0]).toContain(PROBLEM_NO_OUTPUT);
  });

  it("only new protected Go Lives are checked: not source changes, not unprotected ones", () => {
    const t = withCheck(() => new Promise<boolean>(() => {}));
    t.d.dispatch({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE", settings: { desktopSettings: { sourceId: "window:77:0", sound: true } } });
    expect(t.d.delivered[0]).toMatchObject({ type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE" });
    t.set({ problems: ["The Veil engine isn't running."] });
    t.d.dispatch(startAction());
    expect(t.asked).toHaveLength(1);
    expect(t.seen).toHaveLength(0);
  });
});
