import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { MockEngine } from "@/engine/mock";
import { createMockHost, type MockHost } from "@/engine/mockHost";
import { askTurnOff, onAskTurnOff, turnVeilOff, turnVeilOn } from "@/lib/power";
import { VeilStore } from "@/store/store";

let engine: MockEngine;
let store: VeilStore;
let host: MockHost;
let turnOff: Mock<() => void>;

beforeEach(async () => {
  vi.useFakeTimers();
  engine = new MockEngine({ latencyMs: 0, connectDelayMs: 10, startDelayMs: 100, tickMs: 250 });
  store = new VeilStore(engine.transport());
  store.start();
  turnOff = vi.fn(() => engine.debug.turnOff());
  host = createMockHost(null, new URLSearchParams(), {
    engineState: () => engine.status.state,
    turnOff,
    turnOn: () => engine.debug.reconnect(),
  });
  await vi.advanceTimersByTimeAsync(10);
  expect(store.getState().connection.state).toBe("connected");
});

afterEach(() => {
  store.stop();
  engine.dispose();
  vi.useRealTimers();
});

/** Run a turn-off or turn-on to the end, timers included. */
async function finish<T>(p: Promise<T>): Promise<T> {
  await vi.advanceTimersByTimeAsync(500);
  return p;
}

describe("turning Veil off", () => {
  it("asks the engine first, ends the stream and then the app", async () => {
    const shutdown = vi.spyOn(engine.transport(), "call");
    await engine.transport().call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await vi.advanceTimersByTimeAsync(100);
    expect(engine.status.state).toBe("live");

    await expect(finish(turnVeilOff(store, host))).resolves.toBe("off");
    expect(shutdown).not.toHaveBeenCalled(); // a fresh transport() object: the store's is its own
    expect(engine.status.state).toBe("idle");
    expect(store.getState().connection.state).toBe("off");
    expect(turnOff).toHaveBeenCalledTimes(1);
  });

  it("asks for the PIN when Veil is locked, and stays on when that's cancelled", async () => {
    await store.call("lock.set", { pin: "1234" });
    await store.call("lock.lock", {});
    const pending = turnVeilOff(store, host);
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getState().unlockRequest).not.toBeNull();
    store.cancelUnlock();
    await expect(finish(pending)).resolves.toBe("cancelled");
    expect(turnOff).not.toHaveBeenCalled();
    expect(store.getState().connection.state).toBe("connected");
    expect(store.getState().toasts).toEqual([]);
  });

  it("turns off after the PIN when Veil is locked", async () => {
    await store.call("lock.set", { pin: "1234" });
    await store.call("lock.lock", {});
    const pending = turnVeilOff(store, host);
    await vi.advanceTimersByTimeAsync(0);
    await store.submitPin("1234");
    await expect(finish(pending)).resolves.toBe("off");
    expect(turnOff).toHaveBeenCalledTimes(1);
  });

  it("without an engine, the app turns Veil off by itself", async () => {
    engine.debug.engineMissing();
    await expect(finish(turnVeilOff(store, host))).resolves.toBe("off");
    expect(turnOff).toHaveBeenCalledTimes(1);
  });

  it("says so when it couldn't", async () => {
    host.turnOff = () => Promise.reject({ code: "internal", message: "Couldn't save that Veil is off, so it stays on." });
    engine.debug.disconnect();
    await expect(finish(turnVeilOff(store, host))).resolves.toBe("failed");
    expect(store.getState().toasts).toMatchObject([
      { level: "error", title: "Couldn't turn Veil off", message: "Couldn't save that Veil is off, so it stays on." },
    ]);
  });

  it("turns back on", async () => {
    await finish(turnVeilOff(store, host));
    expect(store.getState().connection.state).toBe("off");
    await expect(finish(turnVeilOn(store, host))).resolves.toBe(true);
    expect(store.getState().connection.state).toBe("connected");

    host.turnOn = () => Promise.reject({ code: "internal", message: "Couldn't turn Veil back on." });
    await expect(finish(turnVeilOn(store, host))).resolves.toBe(false);
    expect(store.getState().toasts.at(-1)).toMatchObject({ level: "error", title: "Couldn't turn Veil on" });
  });

  it("opens the confirm dialog from anywhere", () => {
    const open = vi.fn();
    const off = onAskTurnOff(open);
    askTurnOff();
    expect(open).toHaveBeenCalledTimes(1);
    off();
    askTurnOff();
    expect(open).toHaveBeenCalledTimes(1);
  });
});
