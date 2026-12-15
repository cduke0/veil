import { describe, expect, it } from "vitest";
import type { ConnectionState } from "@shared/bridge";
import type { EngineInfo, EventMsg } from "@shared/protocol";
import {
  backoffDelay,
  BACKOFF_MAX_MS,
  BACKOFF_MIN_MS,
  EngineClient,
  HELLO_TIMEOUT_MS,
  MISSING_POLL_MS,
  OFF_POLL_MS,
  STARTUP_POLL_MS,
  type EngineClientDeps,
  type EnsureResult,
  type PipeSocket,
} from "../src/main/engineClient";

/** A manual clock: timers fire only when advanced. */
class Clock {
  t = 0;
  private timers = new Map<number, { at: number; cb: () => void }>();
  private next = 1;
  setTimeout = (cb: () => void, ms: number) => {
    const id = this.next++;
    this.timers.set(id, { at: this.t + ms, cb });
    return id;
  };
  clearTimeout = (h: unknown) => {
    this.timers.delete(h as number);
  };
  advance(ms: number) {
    const end = this.t + ms;
    for (;;) {
      const due = [...this.timers.entries()].filter(([, v]) => v.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      this.timers.delete(due[0]);
      this.t = due[1].at;
      due[1].cb();
    }
    this.t = end;
  }
  pending() {
    return [...this.timers.values()].map((v) => v.at - this.t).sort((a, b) => a - b);
  }
}

class MockSocket implements PipeSocket {
  written: string[] = [];
  destroyed = false;
  private handlers: Record<string, ((...a: unknown[]) => void)[]> = {};
  on(event: string, cb: (...a: never[]) => void) {
    (this.handlers[event] ??= []).push(cb as (...a: unknown[]) => void);
    return this;
  }
  emit(event: string, ...args: unknown[]) {
    for (const cb of this.handlers[event] ?? []) cb(...args);
  }
  write(data: string) {
    if (this.destroyed) throw new Error("EPIPE");
    this.written.push(data);
    return true;
  }
  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.emit("close");
  }
  messages(): Record<string, unknown>[] {
    return this.written.flatMap((w) => w.split("\n").filter(Boolean)).map((l) => JSON.parse(l) as Record<string, unknown>);
  }
  reply(msg: unknown) {
    this.emit("data", Buffer.from(`${JSON.stringify(msg)}\n`));
  }
}

const INFO: EngineInfo = {
  pipe: "\\\\.\\pipe\\veil-engine-test",
  token: "test-token-not-a-secret",
  pid: 4242,
  engineVersion: "0.1.0",
  protocolVersion: 1,
};

function setup(over: Partial<EngineClientDeps> & { info?: EngineInfo | null; alive?: boolean; ensure?: EnsureResult } = {}) {
  const clock = new Clock();
  const sockets: MockSocket[] = [];
  const ensureCalls: number[] = [];
  let info = over.info === undefined ? INFO : over.info;
  let alive = over.alive ?? true;
  const deps: EngineClientDeps = {
    connect: () => {
      const s = new MockSocket();
      sockets.push(s);
      return s;
    },
    readEngineInfo: () => info,
    isAlive: () => alive,
    ensureEngine: () => {
      ensureCalls.push(clock.t);
      return over.ensure ?? "spawned";
    },
    clientVersion: "0.0.0-test",
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    random: () => 0.5,
    ...over,
  };
  const client = new EngineClient(deps);
  const states: ConnectionState[] = [];
  client.onState((s) => states.push(s));
  return {
    clock,
    sockets,
    client,
    states,
    ensureCalls,
    setInfo: (i: EngineInfo | null) => (info = i),
    setAlive: (a: boolean) => (alive = a),
  };
}

function handshake(s: MockSocket) {
  s.emit("connect");
  const hello = s.messages().find((m) => m.method === "hello")!;
  s.reply({ id: hello.id, ok: true, result: { engineVersion: "0.1.0", protocolVersion: 1, capabilities: ["regions"] } });
  return hello;
}

describe("EngineClient", () => {
  it("sends hello with the token first, then reports connected", () => {
    const { client, sockets, states } = setup();
    client.start();
    expect(states).toEqual(["connecting"]);
    const hello = handshake(sockets[0]!);
    expect(hello).toMatchObject({
      method: "hello",
      params: { token: INFO.token, client: "discord_mod", clientVersion: "0.0.0-test", protocolVersion: 1 },
    });
    expect(sockets[0]!.messages()[0]!.method).toBe("hello");
    expect(client.state).toBe("connected");
    expect(client.capabilities).toEqual(["regions"]);
  });

  it("matches responses to requests by id, including split and batched chunks", async () => {
    const { client, sockets } = setup();
    client.start();
    const s = sockets[0]!;
    handshake(s);
    const a = client.call("status.get", {});
    const b = client.call("session.prepare", {});
    const [ma, mb] = s.messages().slice(1);
    const both = `${JSON.stringify({ id: mb!.id, ok: true, result: { outputSourceId: "window:99:0", outputHwnd: "99" } })}\n${JSON.stringify({ id: ma!.id, ok: true, result: { state: "idle" } })}\n`;
    s.emit("data", Buffer.from(both.slice(0, 20)));
    s.emit("data", Buffer.from(both.slice(20)));
    await expect(b).resolves.toEqual({ outputSourceId: "window:99:0", outputHwnd: "99" });
    await expect(a).resolves.toEqual({ state: "idle" });
  });

  it("rejects with the engine's error code", async () => {
    const { client, sockets } = setup();
    client.start();
    const s = sockets[0]!;
    handshake(s);
    const p = client.call("session.stop", {});
    const m = s.messages()[1]!;
    s.reply({ id: m.id, ok: false, error: { code: "no_session", message: "nothing running" } });
    await expect(p).rejects.toEqual({ code: "no_session", message: "nothing running" });
  });

  it("delivers engine events", () => {
    const { client, sockets } = setup();
    const events: EventMsg[] = [];
    client.onEvent((e) => events.push(e));
    client.start();
    handshake(sockets[0]!);
    sockets[0]!.reply({ event: "hotkey", data: { action: "panic" } });
    expect(events).toEqual([{ event: "hotkey", data: { action: "panic" } }]);
  });

  it("rejects calls immediately while disconnected", async () => {
    const { client } = setup();
    await expect(client.call("status.get", {})).rejects.toMatchObject({ code: "not_ready" });
  });

  it("fails pending calls and reconnects with growing backoff after a drop", async () => {
    const { client, sockets, clock, states } = setup();
    client.start();
    handshake(sockets[0]!);
    const p = client.call("status.get", {});
    sockets[0]!.destroy();
    await expect(p).rejects.toMatchObject({ code: "not_ready" });
    expect(client.state).toBe("disconnected");
    expect(clock.pending()[0]).toBe(backoffDelay(0, () => 0.5));
    clock.advance(backoffDelay(0, () => 0.5));
    expect(sockets).toHaveLength(2);
    // Second failure without a successful hello: the delay doubles.
    sockets[1]!.emit("error", Object.assign(new Error("gone"), { code: "ENOENT" }));
    sockets[1]!.destroy();
    expect(clock.pending()[0]).toBe(backoffDelay(1, () => 0.5));
    clock.advance(backoffDelay(1, () => 0.5));
    handshake(sockets[2]!);
    expect(client.state).toBe("connected");
    expect(states).toEqual(["connecting", "connected", "disconnected", "connecting", "disconnected", "connecting", "connected"]);
  });

  it("drops the connection if hello isn't answered", () => {
    const { client, sockets, clock } = setup();
    client.start();
    sockets[0]!.emit("connect");
    clock.advance(HELLO_TIMEOUT_MS);
    expect(sockets[0]!.destroyed).toBe(true);
    expect(client.state).toBe("disconnected");
  });

  it("re-reads engine.json after a rejected hello (stale token)", () => {
    const { client, sockets, clock, setInfo } = setup();
    client.start();
    const s = sockets[0]!;
    s.emit("connect");
    const hello = s.messages()[0]!;
    setInfo({ ...INFO, token: "new-test-token" });
    s.reply({ id: hello.id, ok: false, error: { code: "unauthorized", message: "bad token" } });
    expect(s.destroyed).toBe(true);
    clock.advance(BACKOFF_MAX_MS);
    sockets[1]!.emit("connect");
    expect(sockets[1]!.messages()[0]).toMatchObject({ params: { token: "new-test-token" } });
  });

  it("starts the engine when engine.json is missing or its pid is dead", () => {
    const { client, sockets, clock, ensureCalls, setInfo, setAlive } = setup({ info: null });
    client.start();
    expect(ensureCalls).toHaveLength(1);
    expect(client.state).toBe("connecting");
    expect(sockets).toHaveLength(0);
    clock.advance(STARTUP_POLL_MS);
    expect(ensureCalls).toHaveLength(2);
    setInfo(INFO);
    setAlive(false);
    clock.advance(STARTUP_POLL_MS);
    expect(ensureCalls).toHaveLength(3);
    setAlive(true);
    clock.advance(STARTUP_POLL_MS);
    expect(sockets).toHaveLength(1);
  });

  it("reports engine_missing when nothing is installed and polls slowly", () => {
    const { client, clock, ensureCalls } = setup({ info: null, ensure: "missing" });
    client.start();
    expect(client.state).toBe("engine_missing");
    expect(clock.pending()).toEqual([MISSING_POLL_MS]);
    clock.advance(MISSING_POLL_MS);
    expect(ensureCalls).toHaveLength(2);
  });

  it("while Veil is turned off, starts nothing and waits for it to be turned on", () => {
    const opts: { info: EngineInfo | null; ensure: EnsureResult } = { info: null, ensure: "off" };
    const { client, clock, sockets, setInfo } = setup(opts);
    client.start();
    expect(client.state).toBe("off");
    expect(clock.pending()).toEqual([OFF_POLL_MS]);
    clock.advance(OFF_POLL_MS);
    expect(client.state).toBe("off");
    expect(sockets).toHaveLength(0);
    // The user opened Veil: the app started the engine.
    opts.ensure = "pending";
    setInfo(INFO);
    clock.advance(OFF_POLL_MS);
    expect(client.state).toBe("connecting");
    handshake(sockets[0]!);
    expect(client.state).toBe("connected");
  });

  it("an engine that was turned off goes from connected to off", () => {
    const opts: { ensure: EnsureResult } = { ensure: "spawned" };
    const { client, clock, sockets, states, setInfo } = setup(opts);
    client.start();
    handshake(sockets[0]!);
    // engine.shutdown: off.json first, then the pipe closes and engine.json goes.
    opts.ensure = "off";
    setInfo(null);
    sockets[0]!.emit("close");
    expect(client.state).toBe("disconnected");
    clock.advance(BACKOFF_MAX_MS);
    expect(client.state).toBe("off");
    expect(states.slice(-3)).toEqual(["connected", "disconnected", "off"]);
  });

  it("notify is fire-and-forget and only sent when connected", () => {
    const { client, sockets } = setup();
    expect(client.notify("discord.regions", { seq: 1, dpr: 1, regions: [] })).toBe(false);
    client.start();
    handshake(sockets[0]!);
    expect(client.notify("discord.regions", { seq: 2, dpr: 1.5, regions: [] })).toBe(true);
    const n = sockets[0]!.messages().at(-1)!;
    expect(n).toEqual({ method: "discord.regions", params: { seq: 2, dpr: 1.5, regions: [] } });
    expect("id" in n).toBe(false);
  });

  it("stop() closes the socket and stays down", () => {
    const { client, sockets, clock } = setup();
    client.start();
    handshake(sockets[0]!);
    client.stop();
    expect(sockets[0]!.destroyed).toBe(true);
    clock.advance(60_000);
    expect(sockets).toHaveLength(1);
  });

  it("caps the backoff", () => {
    expect(backoffDelay(0, () => 0.5)).toBe(BACKOFF_MIN_MS);
    expect(backoffDelay(30, () => 0.5)).toBe(BACKOFF_MAX_MS);
    expect(backoffDelay(30, () => 1)).toBeLessThanOrEqual(BACKOFF_MAX_MS * 1.2);
  });
});
