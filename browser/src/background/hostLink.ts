// The connection to veil-browser-host.exe over Chrome native messaging:
// requests by id, the host's events, and reconnecting with backoff.

import type { Port } from "../shared/chrome";
import { isObject } from "../shared/messages";
import type { CallError, ErrorCode, Method, Methods } from "../shared/protocol";

export const BACKOFF_MIN_MS = 1_000;
export const BACKOFF_MAX_MS = 30_000;
export const CALL_TIMEOUT_MS = 10_000;

export interface Timers {
  setTimeout(cb: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export interface HostLinkDeps extends Timers {
  connectNative(): Port;
  /** Reads (and so clears) chrome.runtime.lastError after a disconnect: its message. */
  consumeLastError(): string | undefined;
  /** The host is up: attach now. Fires on connect and on `hostConnected`. */
  onReady(): void;
  /** `browserActive` from the engine, or false when the host goes away. */
  onActive(active: boolean): void;
  /** The host went away (or never started), with the browser's reason. */
  onDown(reason: string | undefined): void;
}

interface Pending {
  resolve(v: unknown): void;
  reject(e: CallError): void;
  timer: unknown;
}

export function backoffDelay(attempt: number): number {
  return Math.min(BACKOFF_MAX_MS, BACKOFF_MIN_MS * 2 ** Math.max(0, attempt));
}

export class HostLink {
  private port: Port | null = null;
  private pending = new Map<number, Pending>();
  private nextId = 1;
  private attempt = 0;
  private retry: unknown = null;

  constructor(private readonly deps: HostLinkDeps) {}

  get connected(): boolean {
    return this.port !== null;
  }

  start(): void {
    if (!this.port && this.retry === null) this.connect();
  }

  request<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    return new Promise((resolve, reject) => {
      const port = this.port;
      if (!port) {
        reject(failure("not_ready", "The Veil host isn't connected"));
        return;
      }
      const id = this.nextId++;
      const timer = this.deps.setTimeout(() => {
        if (this.pending.delete(id)) reject(failure("internal", "The Veil host didn't answer in time"));
      }, CALL_TIMEOUT_MS);
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject, timer });
      try {
        port.postMessage({ id, method, params });
      } catch {
        this.pending.delete(id);
        this.deps.clearTimeout(timer);
        reject(failure("not_ready", "The Veil host isn't connected"));
      }
    });
  }

  /** Fire and forget; false when there's no host. */
  notify<M extends Method>(method: M, params: Methods[M]["params"]): boolean {
    if (!this.port) return false;
    try {
      this.port.postMessage({ method, params });
      return true;
    } catch {
      return false;
    }
  }

  private connect(): void {
    this.retry = null;
    let port: Port;
    try {
      port = this.deps.connectNative();
    } catch {
      this.scheduleRetry();
      return;
    }
    this.port = port;
    port.onMessage.addListener((msg) => {
      if (this.port === port) this.onMessage(msg);
    });
    port.onDisconnect.addListener(() => {
      const reason = this.deps.consumeLastError();
      if (this.port !== port) return;
      this.port = null;
      this.failPending();
      this.deps.onActive(false);
      this.deps.onDown(reason);
      this.scheduleRetry();
    });
    this.deps.onReady();
  }

  private onMessage(msg: unknown): void {
    if (!isObject(msg)) return;
    // Anything from the host means it runs: start the backoff over.
    this.attempt = 0;
    if (msg.event === "browserActive") {
      this.deps.onActive(isObject(msg.data) && msg.data.active === true);
      return;
    }
    if (msg.event === "hostConnected") {
      this.deps.onReady();
      return;
    }
    if (typeof msg.id !== "number") return;
    const p = this.pending.get(msg.id);
    if (!p) return;
    this.pending.delete(msg.id);
    this.deps.clearTimeout(p.timer);
    if (msg.ok === true) {
      p.resolve(msg.result ?? {});
      return;
    }
    const err = isObject(msg.error) ? msg.error : {};
    p.reject(
      failure(
        (typeof err.code === "string" ? err.code : "internal") as ErrorCode,
        typeof err.message === "string" ? err.message : "The Veil engine reported an error",
      ),
    );
  }

  private failPending(): void {
    for (const p of this.pending.values()) {
      this.deps.clearTimeout(p.timer);
      p.reject(failure("not_ready", "The Veil host disconnected"));
    }
    this.pending.clear();
  }

  private scheduleRetry(): void {
    const delay = backoffDelay(this.attempt);
    this.attempt++;
    this.retry = this.deps.setTimeout(() => this.connect(), delay);
  }
}

function failure(code: ErrorCode, message: string): CallError {
  return { code, message };
}
