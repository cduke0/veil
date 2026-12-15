// The Discord mod's connection to veil-engine: named pipe, NDJSON, token
// `hello` first, request/response by id, unsolicited events, and reconnect
// with exponential backoff. Transport, timers and engine discovery are
// injected so this is unit-tested with a mock socket (test/engineClient.test.ts).

import type { ConnectionState } from "@shared/bridge";
import {
  PROTOCOL_VERSION,
  type EngineInfo,
  type ErrorCode,
  type EventMsg,
  type Method,
  type Params,
  type Results,
} from "@shared/protocol";
import { encodeLine, LineDecoder } from "./ndjson";

/** The bits of net.Socket the client uses. */
export interface PipeSocket {
  write(data: string): boolean;
  destroy(): void;
  on(event: "connect", cb: () => void): unknown;
  on(event: "data", cb: (chunk: Uint8Array | string) => void): unknown;
  on(event: "error", cb: (err: Error & { code?: string }) => void): unknown;
  on(event: "close", cb: () => void): unknown;
}

/** `off`: the user turned Veil off, so the engine wasn't started. */
export type EnsureResult = "spawned" | "pending" | "missing" | "off";

export interface EngineClientDeps {
  connect(pipe: string): PipeSocket;
  readEngineInfo(): EngineInfo | null;
  isAlive(pid: number): boolean;
  /** Start the engine if needed (rate-limited by the launcher). */
  ensureEngine(): EnsureResult;
  clientVersion: string;
  setTimeout(cb: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
  random?(): number;
  log?: { info(m: string): void; warn(m: string, e?: unknown): void };
}

export interface CallError {
  code: ErrorCode;
  message: string;
}

interface Pending {
  resolve(v: unknown): void;
  reject(e: CallError): void;
  timer: unknown;
}

export const BACKOFF_MIN_MS = 250;
export const BACKOFF_MAX_MS = 10_000;
/** While the engine is starting up we poll engine.json quickly. */
export const STARTUP_POLL_MS = 400;
/** No engine installed: check again now and then (the user may install it). */
export const MISSING_POLL_MS = 15_000;
/** Veil is turned off: look now and then for it being turned on (the app starts the engine). */
export const OFF_POLL_MS = 2_000;
export const HELLO_TIMEOUT_MS = 5_000;
export const CALL_TIMEOUT_MS = 15_000;

export function backoffDelay(attempt: number, random: () => number = Math.random): number {
  const base = Math.min(BACKOFF_MAX_MS, BACKOFF_MIN_MS * 2 ** Math.max(0, attempt));
  // +-20% jitter so several Discord installs don't reconnect in lockstep.
  return Math.round(base * (0.8 + random() * 0.4));
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null;
}

export class EngineClient {
  private _state: ConnectionState = "disconnected";
  private socket: PipeSocket | null = null;
  private decoder = new LineDecoder();
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private helloId: number | null = null;
  private helloTimer: unknown = null;
  private retryTimer: unknown = null;
  private attempt = 0;
  private started = false;
  private stateListeners = new Set<(s: ConnectionState) => void>();
  private eventListeners = new Set<(e: EventMsg) => void>();
  engineVersion: string | null = null;
  capabilities: string[] = [];

  constructor(private readonly deps: EngineClientDeps) {}

  get state(): ConnectionState {
    return this._state;
  }

  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateListeners.add(cb);
    return () => this.stateListeners.delete(cb);
  }

  onEvent(cb: (e: EventMsg) => void): () => void {
    this.eventListeners.add(cb);
    return () => this.eventListeners.delete(cb);
  }

  start(): void {
    if (this.started) return;
    this.started = true;
    this.connectNow();
  }

  stop(): void {
    this.started = false;
    this.clearRetry();
    this.teardown();
    this.setState("disconnected");
  }

  /** Reconnect soon (e.g. the renderer asked for something while disconnected). */
  poke(): void {
    if (!this.started || this._state === "connected" || this.socket) return;
    this.clearRetry();
    this.connectNow();
  }

  call<M extends Method>(method: M, params: Params[M], timeoutMs = CALL_TIMEOUT_MS): Promise<Results[M]> {
    if (this._state !== "connected" || !this.socket) {
      this.poke();
      return Promise.reject<Results[M]>({ code: "not_ready", message: "The Veil engine isn't connected" } satisfies CallError);
    }
    return this.request(method, params, timeoutMs) as Promise<Results[M]>;
  }

  /** Fire-and-forget. Returns false when not connected (the message is dropped). */
  notify<M extends Method>(method: M, params: Params[M]): boolean {
    if (this._state !== "connected" || !this.socket) return false;
    return this.write({ method, params });
  }

  // ---------------------------------------------------------------------------

  private setState(s: ConnectionState): void {
    if (this._state === s) return;
    this._state = s;
    for (const cb of this.stateListeners) {
      try {
        cb(s);
      } catch (e) {
        this.deps.log?.warn("state listener failed", e);
      }
    }
  }

  private connectNow(): void {
    if (!this.started) return;
    const info = this.deps.readEngineInfo();
    if (!info || !this.deps.isAlive(info.pid)) {
      // engine.json missing or stale: start the engine and wait for it.
      const r = this.deps.ensureEngine();
      if (r === "missing") {
        this.setState("engine_missing");
        this.scheduleRetry(MISSING_POLL_MS);
      } else if (r === "off") {
        this.attempt = 0;
        this.setState("off");
        this.scheduleRetry(OFF_POLL_MS);
      } else {
        this.setState("connecting");
        this.scheduleRetry(STARTUP_POLL_MS);
      }
      return;
    }
    this.setState("connecting");
    let sock: PipeSocket;
    try {
      sock = this.deps.connect(info.pipe);
    } catch (e) {
      this.deps.log?.warn("pipe connect threw", e);
      this.scheduleBackoff();
      return;
    }
    this.socket = sock;
    this.decoder = new LineDecoder();
    sock.on("connect", () => {
      if (this.socket !== sock) return;
      this.sendHello(info);
    });
    sock.on("data", (chunk) => {
      if (this.socket !== sock) return;
      this.onData(chunk);
    });
    sock.on("error", (err) => {
      if (this.socket !== sock) return;
      // ENOENT: the pipe is gone although engine.json says it's alive; let the
      // next attempt re-check (and respawn if the pid is dead).
      this.deps.log?.warn("engine pipe error", err);
    });
    sock.on("close", () => {
      if (this.socket !== sock) return;
      this.socket = null;
      this.failPending("not_ready", "The Veil engine disconnected");
      this.setState("disconnected");
      this.scheduleBackoff();
    });
  }

  private sendHello(info: EngineInfo): void {
    const id = this.nextId++;
    this.helloId = id;
    this.write({
      id,
      method: "hello",
      params: {
        token: info.token,
        client: "discord_mod",
        clientVersion: this.deps.clientVersion,
        protocolVersion: PROTOCOL_VERSION,
      },
    });
    this.helloTimer = this.deps.setTimeout(() => {
      this.deps.log?.warn("engine hello timed out");
      this.dropSocket();
    }, HELLO_TIMEOUT_MS);
  }

  private onData(chunk: Uint8Array | string): void {
    let lines: string[];
    try {
      lines = this.decoder.push(chunk);
    } catch (e) {
      this.deps.log?.warn("engine sent an oversized line", e);
      this.dropSocket();
      return;
    }
    for (const line of lines) {
      let msg: unknown;
      try {
        msg = JSON.parse(line);
      } catch {
        this.deps.log?.warn("engine sent invalid JSON");
        continue;
      }
      this.route(msg);
    }
  }

  private route(msg: unknown): void {
    if (!isObj(msg)) return;
    if (typeof msg.event === "string") {
      for (const cb of this.eventListeners) {
        try {
          cb(msg as unknown as EventMsg);
        } catch (e) {
          this.deps.log?.warn("event listener failed", e);
        }
      }
      return;
    }
    if (typeof msg.id !== "number") return;
    if (msg.id === this.helloId) {
      this.onHelloReply(msg);
      return;
    }
    const p = this.pending.get(msg.id);
    if (!p) return;
    this.pending.delete(msg.id);
    this.deps.clearTimeout(p.timer);
    if (msg.ok === true) {
      p.resolve(msg.result ?? {});
    } else {
      const err = isObj(msg.error) ? msg.error : {};
      p.reject({
        code: (typeof err.code === "string" ? err.code : "internal") as ErrorCode,
        message: typeof err.message === "string" ? err.message : "The Veil engine reported an error",
      });
    }
  }

  private onHelloReply(msg: Record<string, unknown>): void {
    this.helloId = null;
    this.deps.clearTimeout(this.helloTimer);
    this.helloTimer = null;
    if (msg.ok !== true) {
      // Usually a stale token: the engine restarted and rewrote engine.json.
      this.deps.log?.warn("engine rejected hello");
      this.dropSocket();
      return;
    }
    const result = isObj(msg.result) ? msg.result : {};
    this.engineVersion = typeof result.engineVersion === "string" ? result.engineVersion : null;
    this.capabilities = Array.isArray(result.capabilities)
      ? result.capabilities.filter((c): c is string => typeof c === "string")
      : [];
    if (result.protocolVersion !== PROTOCOL_VERSION) {
      this.deps.log?.warn(`engine protocol ${String(result.protocolVersion)} differs from ${PROTOCOL_VERSION}`);
    }
    this.attempt = 0;
    this.setState("connected");
  }

  private request(method: string, params: unknown, timeoutMs: number): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      const timer = this.deps.setTimeout(() => {
        if (this.pending.delete(id)) reject({ code: "internal", message: "The Veil engine didn't answer in time" });
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      if (!this.write({ id, method, params })) {
        this.pending.delete(id);
        this.deps.clearTimeout(timer);
        reject({ code: "not_ready", message: "The Veil engine isn't connected" });
      }
    });
  }

  private write(msg: unknown): boolean {
    const sock = this.socket;
    if (!sock) return false;
    try {
      sock.write(encodeLine(msg));
      return true;
    } catch (e) {
      this.deps.log?.warn("pipe write failed", e);
      return false;
    }
  }

  private failPending(code: ErrorCode, message: string): void {
    for (const [, p] of this.pending) {
      this.deps.clearTimeout(p.timer);
      p.reject({ code, message });
    }
    this.pending.clear();
  }

  /** Close the socket; the "close" handler schedules the reconnect. */
  private dropSocket(): void {
    const sock = this.socket;
    if (!sock) return;
    try {
      sock.destroy();
    } catch {
      // ignore
    }
  }

  private teardown(): void {
    this.deps.clearTimeout(this.helloTimer);
    this.helloTimer = null;
    this.helloId = null;
    const sock = this.socket;
    this.socket = null;
    if (sock) {
      try {
        sock.destroy();
      } catch {
        // ignore
      }
    }
    this.failPending("not_ready", "The Veil engine disconnected");
  }

  private scheduleBackoff(): void {
    this.deps.clearTimeout(this.helloTimer);
    this.helloTimer = null;
    this.helloId = null;
    const delay = backoffDelay(this.attempt, this.deps.random);
    this.attempt++;
    this.scheduleRetry(delay);
  }

  private scheduleRetry(ms: number): void {
    if (!this.started) return;
    this.clearRetry();
    this.retryTimer = this.deps.setTimeout(() => {
      this.retryTimer = null;
      this.connectNow();
    }, ms);
  }

  private clearRetry(): void {
    if (this.retryTimer !== null) this.deps.clearTimeout(this.retryTimer);
    this.retryTimer = null;
  }
}
