import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultConfig, type Config } from "@shared/config";
import { idleStatus, type EventMsg, type Method } from "@shared/protocol";
import type { ConnectionInfo, EngineTransport } from "@/engine/types";
import { VeilStore } from "@/store/store";

const CONNECTED: ConnectionInfo = { state: "connected", engineVersion: "0.1.0", protocolVersion: 1, message: null };

/** A scriptable engine: records calls, lets tests answer them by hand. */
class FakeTransport implements EngineTransport {
  readonly kind = "mock" as const;
  calls: { method: Method; params: unknown; resolve: (v: unknown) => void; reject: (e: unknown) => void }[] = [];
  events = new Set<(m: EventMsg) => void>();
  conn = new Set<(c: ConnectionInfo) => void>();
  info: ConnectionInfo = CONNECTED;
  /** Answer immediately with this when set, instead of queueing. */
  auto: Partial<Record<Method, (params: unknown) => unknown>> = {};

  call(method: Method, params: unknown): Promise<never> {
    const handler = this.auto[method];
    if (handler) {
      try {
        return Promise.resolve(handler(params) as never);
      } catch (e) {
        return Promise.reject(e);
      }
    }
    return new Promise((resolve, reject) => this.calls.push({ method, params, resolve: resolve as (v: unknown) => void, reject }));
  }
  connection = async () => this.info;
  onEvent = (cb: (m: EventMsg) => void) => {
    this.events.add(cb);
    return () => this.events.delete(cb);
  };
  onConnection = (cb: (c: ConnectionInfo) => void) => {
    this.conn.add(cb);
    return () => this.conn.delete(cb);
  };
  emit(m: EventMsg) {
    for (const cb of this.events) cb(m);
  }
  setConnection(c: ConnectionInfo) {
    this.info = c;
    for (const cb of this.conn) cb(c);
  }
  take(method: Method) {
    const i = this.calls.findIndex((c) => c.method === method);
    if (i < 0) throw new Error(`no pending ${method}`);
    return this.calls.splice(i, 1)[0]!;
  }
}

async function settle() {
  for (let i = 0; i < 5; i++) await Promise.resolve();
}

let t: FakeTransport;
let store: VeilStore;

beforeEach(() => {
  vi.useFakeTimers();
  t = new FakeTransport();
  t.auto["status.get"] = () => idleStatus();
  t.auto["health.check"] = () => ({ ok: true, checks: [] });
  store = new VeilStore(t, { debounceMs: 300, toastMs: 0 });
});

afterEach(() => {
  store.stop();
  vi.useRealTimers();
});

async function startWith(config: Config) {
  t.auto["config.get"] = () => config;
  store.start();
  await settle();
  await vi.advanceTimersByTimeAsync(0);
}

describe("VeilStore", () => {
  it("loads config, status and health once connected", async () => {
    await startWith(defaultConfig());
    const s = store.getState();
    expect(s.connection.state).toBe("connected");
    expect(s.config).toEqual(defaultConfig());
    expect(s.health).toEqual({ ok: true, checks: [] });
  });

  it("fills in settings and status fields an older engine doesn't send", async () => {
    // An engine left running across an update knows nothing of newer settings.
    const old = structuredClone(defaultConfig()) as Partial<Config> & Record<string, unknown>;
    old.personalWords = ["Jordan"];
    delete old.blockedLinks;
    delete old.game;
    delete (old.viewer as Partial<Config["viewer"]>).headsUp;
    const oldStatus = { ...idleStatus() } as Partial<ReturnType<typeof idleStatus>>;
    delete oldStatus.gameInFront;
    delete oldStatus.discordShown;
    t.auto["status.get"] = () => oldStatus;
    await startWith(old as Config);
    const s = store.getState();
    expect(s.config?.blockedLinks).toEqual([]);
    expect(s.config?.game).toEqual(defaultConfig().game);
    expect(s.config?.viewer.headsUp).toBe(defaultConfig().viewer.headsUp);
    expect(s.config?.personalWords).toEqual(["Jordan"]);
    expect(s.status).toEqual(idleStatus());

    t.emit({ event: "config", data: old as Config });
    expect(store.getState().config?.blockedLinks).toEqual([]);
    t.emit({ event: "status", data: { ...oldStatus, state: "live" } as ReturnType<typeof idleStatus> });
    expect(store.getState().status).toEqual({ ...idleStatus(), state: "live" });
  });

  it("applies edits optimistically and saves once after the debounce", async () => {
    await startWith(defaultConfig());
    store.updateConfig((c) => c.personalWords.push("Jordan"));
    store.updateConfig((c) => c.personalWords.push("Riverside"));
    expect(store.getState().config?.personalWords).toEqual(["Jordan", "Riverside"]);
    expect(store.getState().save).toBe("pending");
    expect(t.calls.filter((c) => c.method === "config.set")).toHaveLength(0);

    await vi.advanceTimersByTimeAsync(300);
    const set = t.take("config.set");
    expect((set.params as { config: Config }).config.personalWords).toEqual(["Jordan", "Riverside"]);
    expect(store.getState().save).toBe("saving");

    // The engine sanitises (here: trims) and its copy wins.
    const stored = { ...defaultConfig(), personalWords: ["Jordan", "Riverside"], strictness: "paranoid" as const };
    set.resolve(stored);
    await settle();
    expect(store.getState().config).toEqual(stored);
    expect(store.getState().save).toBe("saved");
  });

  it("keeps edits made while a save is in flight, then saves again", async () => {
    await startWith(defaultConfig());
    store.updateConfig((c) => (c.strictness = "relaxed"));
    await vi.advanceTimersByTimeAsync(300);
    const first = t.take("config.set");

    store.updateConfig((c) => (c.style.kind = "solid"));
    first.resolve({ ...defaultConfig(), strictness: "relaxed" });
    await settle();
    // The newer local edit is not overwritten by the older server copy.
    expect(store.getState().config?.style.kind).toBe("solid");
    expect(store.getState().config?.strictness).toBe("relaxed");

    await vi.advanceTimersByTimeAsync(300);
    const second = t.take("config.set");
    expect((second.params as { config: Config }).config.style.kind).toBe("solid");
  });

  it("ignores config events while the user has unsaved edits", async () => {
    await startWith(defaultConfig());
    store.updateConfig((c) => (c.strictness = "paranoid"));
    t.emit({ event: "config", data: { ...defaultConfig(), strictness: "relaxed" } });
    expect(store.getState().config?.strictness).toBe("paranoid");
  });

  it("takes config events from other clients when idle", async () => {
    await startWith(defaultConfig());
    t.emit({ event: "config", data: { ...defaultConfig(), personalWords: ["from discord"] } });
    expect(store.getState().config?.personalWords).toEqual(["from discord"]);
  });

  it("reverts and shows a toast when the engine rejects a save", async () => {
    await startWith(defaultConfig());
    store.updateConfig((c) => (c.strictness = "paranoid"));
    await vi.advanceTimersByTimeAsync(300);
    t.take("config.set").reject({ code: "bad_request", message: "Nope." });
    await settle();
    expect(store.getState().config?.strictness).toBe("balanced");
    expect(store.getState().save).toBe("error");
    expect(store.getState().toasts[0]).toMatchObject({ level: "error", message: "Nope." });
  });

  it("keeps edits made while the engine is away and sends them on reconnect", async () => {
    await startWith(defaultConfig());
    store.updateConfig((c) => (c.strictness = "paranoid"));
    await vi.advanceTimersByTimeAsync(300);
    t.take("config.set").reject({ code: "not_ready", message: "away" });
    await settle();
    expect(store.getState().config?.strictness).toBe("paranoid");
    expect(store.getState().save).toBe("pending");

    t.setConnection({ ...CONNECTED, state: "disconnected" });
    t.setConnection(CONNECTED);
    await settle();
    await vi.advanceTimersByTimeAsync(0);
    const set = t.take("config.set");
    expect((set.params as { config: Config }).config.strictness).toBe("paranoid");
  });

  it("tracks status events and resets live numbers when the engine goes away", async () => {
    await startWith(defaultConfig());
    t.emit({ event: "status", data: { ...idleStatus(), state: "live", hiddenCount: 3 } });
    expect(store.getState().status.hiddenCount).toBe(3);
    t.setConnection({ ...CONNECTED, state: "disconnected", message: "Lost connection." });
    expect(store.getState().status).toEqual(idleStatus());
    expect(store.getState().config).not.toBeNull();
  });

  it("turns notices, hotkeys and pick results into toasts", async () => {
    await startWith(defaultConfig());
    t.emit({ event: "notice", data: { level: "warn", code: "discord_updated_restart_needed", message: "Restart Discord." } });
    t.emit({ event: "hotkey", data: { action: "panic" } });
    t.emit({ event: "pickResult", data: { added: "element" } });
    const toasts = store.getState().toasts;
    expect(toasts.map((x) => x.level)).toEqual(["warn", "info", "success"]);
    expect(store.getState().lastPick?.added).toBe("element");
    store.dismissToast(toasts[0]!.id);
    expect(store.getState().toasts).toHaveLength(2);
  });

  it("turns spotlight and reveal results into toasts", async () => {
    await startWith(defaultConfig());
    t.emit({ event: "spotlightResult", data: { spotlight: "window" } });
    t.emit({ event: "spotlightResult", data: { spotlight: null } });
    t.emit({ event: "revealResult", data: { outcome: "revealed", category: "email" } });
    t.emit({ event: "revealResult", data: { outcome: "not_allowed", category: "password" } });
    t.emit({ event: "revealResult", data: { outcome: "cancelled" } });
    expect(store.getState().toasts.map((x) => x.level)).toEqual(["success", "info", "success", "warn"]);
  });

  it("stays quiet for hotkeys whose engine notice already says it", async () => {
    await startWith(defaultConfig());
    t.emit({ event: "hotkey", data: { action: "protection_off" } });
    t.emit({ event: "hotkey", data: { action: "spotlight" } });
    expect(store.getState().toasts).toHaveLength(0);
    t.emit({ event: "hotkey", data: { action: "reveal" } });
    expect(store.getState().toasts.at(-1)?.title).toBe("Click what you want to show");
  });

  it("run() reports failures as a toast and resolves null", async () => {
    await startWith(defaultConfig());
    t.auto["control.panic"] = () => {
      throw { code: "no_session", message: "Start protecting first." };
    };
    await expect(store.run("control.panic", {})).resolves.toBeNull();
    expect(store.getState().toasts.at(-1)?.message).toBe("Start protecting first.");
  });
});

describe("VeilStore and the PIN lock", () => {
  const LOCKED = { code: "locked", message: "Veil is locked. Enter your PIN to change this." };

  it("asks for the PIN when the engine says locked, then tries again", async () => {
    t.auto["lock.status"] = () => ({ set: true, unlocked: false, unlockMs: null, retryMs: null, damaged: false });
    await startWith(defaultConfig());
    expect(store.getState().lock.set).toBe(true);
    let calls = 0;
    t.auto["control.protectionOff"] = () => {
      calls += 1;
      if (calls === 1) throw LOCKED;
      return { remainingMs: 300_000 };
    };
    const result = store.call("control.protectionOff", {});
    await settle();
    expect(store.getState().unlockRequest).toEqual({ reason: "action", discord: false });

    // A wrong PIN keeps the prompt open.
    t.auto["lock.unlock"] = (p) => ((p as { pin: string }).pin === "2468" ? { ok: true, retryMs: null } : { ok: false, retryMs: null });
    expect(await store.submitPin("1111")).toEqual({ ok: false, retryMs: null });
    expect(store.getState().unlockRequest).not.toBeNull();

    t.auto["lock.status"] = () => ({ set: true, unlocked: true, unlockMs: 300_000, retryMs: null, damaged: false });
    expect(await store.submitPin("2468")).toEqual({ ok: true });
    await expect(result).resolves.toEqual({ remainingMs: 300_000 });
    expect(calls).toBe(2);
    expect(store.getState().unlockRequest).toBeNull();
    expect(store.getState().lock.unlocked).toBe(true);
  });

  it("rejects with locked when the prompt is cancelled, and reverts a locked save", async () => {
    t.auto["lock.status"] = () => ({ set: true, unlocked: false, unlockMs: null, retryMs: null, damaged: false });
    await startWith(defaultConfig());
    t.auto["config.set"] = () => {
      throw LOCKED;
    };
    store.updateConfig((c) => (c.strictness = "relaxed"));
    await vi.advanceTimersByTimeAsync(300);
    expect(store.getState().unlockRequest?.reason).toBe("settings");
    store.cancelUnlock();
    await settle();
    expect(store.getState().config?.strictness).toBe("balanced");
    expect(store.getState().save).toBe("error");
  });

  it("shares one prompt between calls, and passes a wait after wrong PINs on", async () => {
    t.auto["lock.status"] = () => ({ set: true, unlocked: false, unlockMs: null, retryMs: null, damaged: false });
    await startWith(defaultConfig());
    const a = store.requestUnlock({ reason: "action", discord: false });
    const b = store.requestUnlock({ reason: "discord", discord: true });
    expect(store.getState().unlockRequest).toEqual({ reason: "action", discord: true });
    const sent: unknown[] = [];
    t.auto["lock.unlock"] = (p) => (sent.push(p), { ok: false, retryMs: 30_000 });
    expect(await store.submitPin("0000")).toEqual({ ok: false, retryMs: 30_000 });
    t.auto["lock.unlock"] = (p) => (sent.push(p), { ok: true, retryMs: null });
    await store.submitPin("2468");
    await expect(a).resolves.toBe(true);
    await expect(b).resolves.toBe(true);
    expect(sent.at(-1)).toEqual({ pin: "2468", discord: true });
    // The PIN isn't kept anywhere in the store.
    expect(JSON.stringify(store.getState())).not.toContain("2468");
  });

  it("treats an engine without a lock as unlocked, and needs no PIN without one", async () => {
    t.auto["lock.status"] = () => {
      throw { code: "unknown_method", message: "unknown method" };
    };
    await startWith(defaultConfig());
    expect(store.getState().lock).toMatchObject({ set: false, unlocked: true });
    await expect(store.requestUnlock({ reason: "manual", discord: false })).resolves.toBe(true);
    expect(store.getState().unlockRequest).toBeNull();
  });

  it("follows lock events and looks again when the unlock runs out", async () => {
    let lock = { set: false, unlocked: true, unlockMs: null as number | null, retryMs: null, damaged: false };
    t.auto["lock.status"] = () => lock;
    await startWith(defaultConfig());
    lock = { ...lock, set: true, unlocked: true, unlockMs: 1_000 };
    t.emit({ event: "lock", data: { set: true } });
    await settle();
    expect(store.getState().lock.unlockMs).toBe(1_000);
    lock = { ...lock, unlocked: false, unlockMs: null };
    await vi.advanceTimersByTimeAsync(1_300);
    expect(store.getState().lock.unlocked).toBe(false);
  });
});

describe("toast timing", () => {
  it("keeps toasts while they're held (pointer or focus on them), then lets them go", () => {
    const s = new VeilStore(t, { toastMs: 1000 });
    s.toast({ level: "info", title: "One" });
    s.holdToasts(true);
    vi.advanceTimersByTime(5000);
    expect(s.getState().toasts).toHaveLength(1);
    s.holdToasts(false);
    vi.advanceTimersByTime(1600);
    expect(s.getState().toasts).toHaveLength(0);
    s.stop();
  });
});
