import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HOLD_RECHECK_MS, type SafeStartFlow } from "@shared/safeStart";
import { MockEngine } from "@/engine/mock";
import { startProtecting } from "@/engine/safeStart";
import { SAFE_START_COPY } from "@/lib/copy";
import { VeilStore } from "@/store/store";

let engine: MockEngine;
let store: VeilStore;
let methods: string[];

const REQ = { sourceId: "screen:0:0", sourceName: "Display 1", displayBounds: { x: 0, y: 0, w: 2560, h: 1440 } };

beforeEach(async () => {
  vi.useFakeTimers();
  engine = new MockEngine({ latencyMs: 0, connectDelayMs: 1, startDelayMs: 100, tickMs: 250 });
  const t = engine.transport();
  methods = [];
  const call = t.call;
  t.call = ((method, params) => (methods.push(method), call(method, params))) as typeof t.call;
  store = new VeilStore(t, { debounceMs: 0, toastMs: 0 });
  store.start();
  await vi.advanceTimersByTimeAsync(10);
  expect(store.getState().config).not.toBeNull();
});

afterEach(() => {
  store.stop();
  engine.dispose();
  vi.useRealTimers();
});

const passwordManagerOpen = () => {
  engine.safeStartFinds = { windows: [{ category: "password_manager", ids: ["mock-w1"] }], text: [] };
};

describe("starting from the app with the safe-start check", () => {
  it("a clean screen starts protecting without asking", async () => {
    const asked: SafeStartFlow[] = [];
    const outcome = await startProtecting(store, REQ, (f) => asked.push(f));
    expect(outcome.kind).toBe("started");
    expect(asked).toHaveLength(0);
    expect(methods.filter((m) => m.startsWith("safeStart") || m === "session.start")).toEqual(["safeStart.check", "session.start"]);
    expect(engine.status.state).toBe("starting");
  });

  it("asks when something private is open; Hide it minimizes, then protection starts", async () => {
    passwordManagerOpen();
    let flow: SafeStartFlow | null = null;
    const started = startProtecting(store, REQ, (f) => (flow = f));
    await vi.advanceTimersByTimeAsync(0);
    expect(flow).not.toBeNull();
    expect(flow!.state.report?.windows).toEqual([{ category: "password_manager", count: 1, ids: ["mock-w1"] }]);
    expect(engine.status.state).toBe("idle");
    flow!.hide();
    const outcome = await started;
    expect(outcome.kind).toBe("started");
    expect(methods).toContain("safeStart.hide");
    // Minimized: the next check is clean.
    expect(engine.safeStartFinds.windows[0]?.ids).toEqual([]);
  });

  it("cancel doesn't start anything", async () => {
    passwordManagerOpen();
    const outcome = await startProtecting(store, REQ, (f) => f.cancel());
    expect(outcome.kind).toBe("cancelled");
    expect(methods).not.toContain("session.start");
    expect(engine.status.state).toBe("idle");
  });

  it("switched off: no check at all", async () => {
    passwordManagerOpen();
    store.updateConfig((c) => (c.stream.safeStart = false));
    const asked: SafeStartFlow[] = [];
    const outcome = await startProtecting(store, REQ, (f) => asked.push(f));
    expect(outcome.kind).toBe("started");
    expect(asked).toHaveLength(0);
    expect(methods).not.toContain("safeStart.check");
  });

  it("hold until clean waits until it's closed, then starts by itself", async () => {
    passwordManagerOpen();
    store.updateConfig((c) => (c.stream.holdUntilClean = true));
    await vi.advanceTimersByTimeAsync(10);
    let flow: SafeStartFlow | null = null;
    let outcome: string | null = null;
    void startProtecting(store, REQ, (f) => (flow = f)).then((o) => (outcome = o.kind));
    await vi.advanceTimersByTimeAsync(0);
    expect(flow!.state.holdEndsAt).not.toBeNull();
    await vi.advanceTimersByTimeAsync(HOLD_RECHECK_MS * 2);
    expect(outcome).toBeNull();
    // The user closes it themselves.
    engine.safeStartFinds = { windows: [], text: [] };
    await vi.advanceTimersByTimeAsync(HOLD_RECHECK_MS);
    expect(outcome).toBe("started");
  });

  it("an engine without the check (or a failing one) still starts, protected", async () => {
    const t = engine.transport();
    const call = t.call;
    t.call = ((method, params) =>
      method === "safeStart.check" ? Promise.reject({ code: "unknown_method", message: "Unknown method." }) : call(method, params)) as typeof t.call;
    const s = new VeilStore(t, { debounceMs: 0, toastMs: 0 });
    s.start();
    await vi.advanceTimersByTimeAsync(10);
    const outcome = await startProtecting(s, REQ, () => {
      throw new Error("never asked");
    });
    expect(outcome.kind).toBe("started");
    s.stop();
  });

  it("the settings explain both switches", () => {
    expect(SAFE_START_COPY.check.title).toBe("Check before going live");
    expect(SAFE_START_COPY.hold.title).toBe("Hold until clean");
  });
});

describe("mock safe-start", () => {
  it("only hides windows of its latest check", async () => {
    passwordManagerOpen();
    const t = engine.transport();
    const first = await t.call("safeStart.check", {});
    const second = await t.call("safeStart.check", {});
    await expect(t.call("safeStart.hide", { checkId: first.checkId })).rejects.toMatchObject({ code: "bad_request" });
    await expect(t.call("safeStart.hide", { checkId: second.checkId, ids: ["made-up"] })).rejects.toMatchObject({ code: "bad_request" });
    await expect(t.call("safeStart.hide", { checkId: second.checkId })).resolves.toEqual({ hidden: 1 });
    await expect(t.call("safeStart.check", {})).resolves.toMatchObject({ clean: true });
  });
});
