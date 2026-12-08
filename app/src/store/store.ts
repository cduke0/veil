// The one store behind every screen: engine connection, status, health and
// the user's config. Config edits are optimistic (the UI updates at once) and
// saved with a debounced `config.set`; the engine's sanitised copy wins once
// it comes back, unless the user kept typing in the meantime.
//
// The PIN lock: when the engine answers `locked`, `call()` asks for the PIN
// (the PinPrompt dialog, through `unlockRequest`) and tries once more after
// it's unlocked. The PIN goes straight to `lock.unlock` and isn't kept.

import type { Config } from "@shared/config";
import {
  idleStatus,
  type EventMsg,
  type HealthReport,
  type HotkeyAction,
  type LifetimeStats,
  type LockAttempt,
  type LockInfo,
  type Method,
  type Notice,
  type Params,
  type ReportSummary,
  type Results,
  type Status,
} from "@shared/protocol";
import { toEngineError, type ConnectionInfo, type EngineTransport, type Unsubscribe } from "@/engine/types";
import { revealToast, spotlightToast } from "@/lib/live";
import { withConfigDefaults, withStatusDefaults } from "./defaults";

export type SaveState = "idle" | "pending" | "saving" | "saved" | "error";
export type ToastLevel = "info" | "success" | "warn" | "error";

export interface Toast {
  id: number;
  level: ToastLevel;
  title: string;
  message?: string | null;
}

/** Why the PIN prompt is open. */
export type UnlockReason = "settings" | "action" | "discord" | "tray" | "manual";

export interface UnlockRequest {
  reason: UnlockReason;
  /** Unlock Veil's buttons in Discord too (asked from Discord). */
  discord: boolean;
}

/** What the prompt hears back from a PIN it sent. */
export type UnlockOutcome = { ok: true } | { ok: false; retryMs: number | null; message?: string };

/** Without an engine answer yet, or from an engine with no lock: nothing is locked. */
export const NO_LOCK: LockInfo = { set: false, unlocked: true, unlockMs: null, retryMs: null, damaged: false };

export interface VeilState {
  connection: ConnectionInfo;
  /** The user's config as the UI shows it (includes unsaved edits). Null until loaded. */
  config: Config | null;
  status: Status;
  health: HealthReport | null;
  save: SaveState;
  toasts: Toast[];
  /** Last click-to-hide / drag-a-box result. */
  lastPick: { at: number; added: string | null } | null;
  /** The lifetime counter; null until loaded (or from an engine without one). */
  lifetime: LifetimeStats | null;
  /** The report of the stream that just ended, until the user dismisses it. */
  lastReport: ReportSummary | null;
  /** The PIN lock as this app's connection sees it. */
  lock: LockInfo;
  /** The PIN prompt is open for this. */
  unlockRequest: UnlockRequest | null;
}

export interface StoreOptions {
  /** Wait this long after the last edit before saving. */
  debounceMs?: number;
  /** Auto-dismiss toasts after this long (errors stay a bit longer). 0 = never. */
  toastMs?: number;
}

/** "" = no toast: the engine's own notice already says what happened. */
const HOTKEY_TOASTS: Record<HotkeyAction, string> = {
  panic: "Panic hotkey pressed",
  pause: "Pause hotkey pressed",
  pick_hide: "Click something to hide it",
  hide_front_app: "Hiding the app in front",
  preview: "Viewer preview toggled",
  highlights: "Highlights toggled",
  protection_off: "",
  spotlight: "",
  reveal: "Click what you want to show",
};

function noticeToast(n: Notice): Omit<Toast, "id"> {
  return {
    level: n.level === "error" ? "error" : n.level === "warn" ? "warn" : "info",
    title: n.message,
  };
}

export class VeilStore {
  private state: VeilState = {
    connection: { state: "connecting", engineVersion: null, protocolVersion: null, message: null },
    config: null,
    status: idleStatus(),
    health: null,
    save: "idle",
    toasts: [],
    lastPick: null,
    lifetime: null,
    lastReport: null,
    lock: NO_LOCK,
    unlockRequest: null,
  };
  private listeners = new Set<() => void>();
  private unsubs: Unsubscribe[] = [];
  private timers = new Set<ReturnType<typeof setTimeout>>();

  /** Last config the engine confirmed. */
  private serverConfig: Config | null = null;
  /** Local edits not yet sent. */
  private dirty = false;
  private inFlight: Promise<void> | null = null;
  private saveTimer: ReturnType<typeof setTimeout> | null = null;
  private nextToastId = 1;
  /** Waiting for the PIN prompt's answer (several calls can wait on one prompt). */
  private unlockWaiters: ((unlocked: boolean) => void)[] = [];
  private lockTimer: ReturnType<typeof setTimeout> | null = null;
  private toastsHeld = false;

  readonly debounceMs: number;
  readonly toastMs: number;

  constructor(
    readonly transport: EngineTransport,
    options: StoreOptions = {},
  ) {
    this.debounceMs = options.debounceMs ?? 350;
    this.toastMs = options.toastMs ?? 5000;
  }

  // -- subscription ----------------------------------------------------------

  getState = (): VeilState => this.state;

  subscribe = (listener: () => void): Unsubscribe => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private set(patch: Partial<VeilState>): void {
    this.state = { ...this.state, ...patch };
    for (const l of this.listeners) l();
  }

  private later(ms: number, fn: () => void): ReturnType<typeof setTimeout> {
    const t = setTimeout(() => {
      this.timers.delete(t);
      fn();
    }, ms);
    this.timers.add(t);
    return t;
  }

  // -- lifecycle -------------------------------------------------------------

  start(): void {
    this.unsubs.push(this.transport.onConnection((info) => this.onConnection(info)));
    this.unsubs.push(this.transport.onEvent((msg) => this.onEvent(msg)));
    this.transport
      .connection()
      .then((info) => this.onConnection(info))
      .catch(() => {});
  }

  stop(): void {
    for (const u of this.unsubs) u();
    this.unsubs = [];
    for (const t of this.timers) clearTimeout(t);
    this.timers.clear();
    if (this.saveTimer) clearTimeout(this.saveTimer);
    if (this.lockTimer) clearTimeout(this.lockTimer);
    this.finishUnlock(false);
  }

  private onConnection(info: ConnectionInfo): void {
    const was = this.state.connection.state;
    if (
      was === info.state &&
      this.state.connection.message === info.message &&
      this.state.connection.engineVersion === info.engineVersion
    ) {
      return;
    }
    this.set({ connection: info });
    if (info.state === "connected" && was !== "connected") void this.refresh();
    if (info.state !== "connected" && was === "connected") {
      // Live numbers mean nothing without an engine. Keep the config so the
      // settings pages stay readable; edits are queued until it's back.
      this.set({ status: idleStatus(), health: null });
    }
  }

  /** Reload everything from the engine (after connecting). */
  async refresh(): Promise<void> {
    try {
      const config = withConfigDefaults(await this.call("config.get", {}));
      this.serverConfig = config;
      if (this.dirty) this.scheduleSave(0);
      else if (!this.inFlight) this.set({ config });
    } catch {
      // connection events will tell the user
    }
    try {
      this.set({ status: withStatusDefaults(await this.call("status.get", {})) });
    } catch {
      // ignore
    }
    void this.refreshLock();
    void this.checkHealth();
    void this.loadLifetime();
  }

  /** Reload the lifetime counter (an older engine without one leaves it null). */
  async loadLifetime(): Promise<void> {
    try {
      this.set({ lifetime: await this.call("lifetime.get", {}) });
    } catch {
      // best effort
    }
  }

  /** Hide the "stream over" summary. */
  dismissLastReport(): void {
    if (this.state.lastReport) this.set({ lastReport: null });
  }

  async checkHealth(): Promise<void> {
    try {
      this.set({ health: await this.call("health.check", {}) });
    } catch {
      // health is best effort
    }
  }

  private onEvent(msg: EventMsg): void {
    switch (msg.event) {
      case "status":
        this.set({ status: withStatusDefaults(msg.data) });
        break;
      case "config": {
        const config = withConfigDefaults(msg.data);
        this.serverConfig = config;
        if (!this.dirty && !this.inFlight) this.set({ config });
        break;
      }
      case "health":
        this.set({ health: msg.data });
        break;
      case "notice":
        this.toast(noticeToast(msg.data));
        break;
      case "hotkey": {
        const title = HOTKEY_TOASTS[msg.data.action];
        if (title) this.toast({ level: "info", title });
        break;
      }
      case "pickResult":
        this.set({ lastPick: { at: Date.now(), added: msg.data.added } });
        this.toast(
          msg.data.added
            ? { level: "success", title: "Hidden for the rest of this stream" }
            : { level: "info", title: "Nothing hidden" },
        );
        break;
      case "spotlightResult":
        this.toast(spotlightToast(msg.data.spotlight));
        break;
      case "revealResult": {
        const t = revealToast(msg.data);
        if (t) this.toast(t);
        break;
      }
      case "reportReady":
        this.set({ lastReport: msg.data });
        break;
      case "lifetime":
        this.set({ lifetime: msg.data });
        break;
      case "lock":
        void this.refreshLock();
        break;
    }
  }

  // -- engine calls ----------------------------------------------------------

  /**
   * Typed engine call. Rejects with {code, message}. When Veil is locked, asks for the PIN and tries
   * once more after it's unlocked (rejects with `locked` if the prompt was cancelled).
   */
  async call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]> {
    try {
      return await this.transport.call(method, params);
    } catch (e) {
      const err = toEngineError(e);
      if (err.code !== "locked" || method.startsWith("lock.")) throw err;
      this.set({ lock: { ...this.state.lock, set: true, unlocked: false, unlockMs: null } });
      const reason: UnlockReason = method === "config.set" || method === "config.import" ? "settings" : "action";
      if (!(await this.requestUnlock({ reason, discord: false }))) throw err;
      try {
        return await this.transport.call(method, params);
      } catch (again) {
        throw toEngineError(again);
      }
    }
  }

  // -- the PIN lock --------------------------------------------------------------

  /** Ask the engine how the lock stands for this app. Older engines have none. */
  async refreshLock(): Promise<LockInfo> {
    try {
      const info = await this.transport.call("lock.status", {});
      this.set({ lock: { ...NO_LOCK, ...info, unlocked: info.unlocked || !info.set } });
    } catch (e) {
      if (toEngineError(e).code === "unknown_method") this.set({ lock: NO_LOCK });
    }
    this.scheduleLockRefresh();
    return this.state.lock;
  }

  /** Look again when this connection's unlock runs out, so the lock button tells the truth. */
  private scheduleLockRefresh(): void {
    if (this.lockTimer) clearTimeout(this.lockTimer);
    this.lockTimer = null;
    const ms = this.state.lock.unlockMs;
    if (this.state.lock.set && typeof ms === "number") {
      this.lockTimer = setTimeout(() => void this.refreshLock(), ms + 250);
    }
  }

  /**
   * Open the PIN prompt. Resolves true once unlocked, false when cancelled. Calls that hit `locked`
   * meanwhile wait on the same prompt. Without a PIN there's nothing to unlock: resolves true.
   */
  requestUnlock(req: UnlockRequest): Promise<boolean> {
    if (!this.state.lock.set) return Promise.resolve(true);
    return new Promise((resolve) => {
      this.unlockWaiters.push(resolve);
      const open = this.state.unlockRequest;
      // Discord asking widens a prompt that's already open.
      if (!open || (req.discord && !open.discord)) this.set({ unlockRequest: open ? { ...open, discord: true } : req });
    });
  }

  private finishUnlock(unlocked: boolean): void {
    const waiters = this.unlockWaiters;
    this.unlockWaiters = [];
    if (this.state.unlockRequest) this.set({ unlockRequest: null });
    for (const w of waiters) w(unlocked);
  }

  /** The prompt's PIN. Never kept: it goes to the engine and is dropped. */
  async submitPin(pin: string): Promise<UnlockOutcome> {
    const discord = this.state.unlockRequest?.discord ?? false;
    let attempt: LockAttempt;
    try {
      attempt = await this.transport.call("lock.unlock", { pin, discord });
    } catch (e) {
      return { ok: false, retryMs: null, message: toEngineError(e).message };
    }
    if (!attempt.ok) {
      void this.refreshLock();
      return { ok: false, retryMs: attempt.retryMs ?? null };
    }
    await this.refreshLock();
    this.finishUnlock(true);
    return { ok: true };
  }

  /** The prompt was closed without unlocking. */
  cancelUnlock(): void {
    this.finishUnlock(false);
  }

  /** Lock Veil again now (every connection, Discord's too). */
  async lockNow(): Promise<void> {
    try {
      await this.transport.call("lock.lock", {});
    } catch (e) {
      this.toast({ level: "error", title: "Couldn't lock Veil", message: toEngineError(e).message });
    }
    await this.refreshLock();
  }

  /** Set or change the PIN (`oldPin` when one is set). */
  async setPin(pin: string, oldPin: string | null): Promise<LockAttempt> {
    const r = await this.call("lock.set", { pin, oldPin });
    await this.refreshLock();
    return r;
  }

  /** Remove the PIN. */
  async clearPin(pin: string): Promise<LockAttempt> {
    const r = await this.call("lock.clear", { pin });
    await this.refreshLock();
    return r;
  }

  /** Like call(), but failures become an error toast and resolve to null. */
  async run<M extends Method>(method: M, params: Params[M], failTitle = "That didn't work"): Promise<Results[M] | null> {
    try {
      return await this.call(method, params);
    } catch (e) {
      this.toast({ level: "error", title: failTitle, message: toEngineError(e).message });
      return null;
    }
  }

  // -- config editing ----------------------------------------------------------

  /** Optimistically edit the config; saved after a short pause. */
  updateConfig(mutate: (draft: Config) => void): void {
    const current = this.state.config;
    if (!current) return;
    const draft = structuredClone(current);
    mutate(draft);
    this.dirty = true;
    this.set({ config: draft, save: "pending" });
    this.scheduleSave();
  }

  private scheduleSave(ms = this.debounceMs): void {
    if (this.saveTimer) clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => {
      this.saveTimer = null;
      void this.flush();
    }, ms);
  }

  /** Save pending edits now. Resolves when the engine has answered. */
  async flush(): Promise<void> {
    if (this.saveTimer) {
      clearTimeout(this.saveTimer);
      this.saveTimer = null;
    }
    if (this.inFlight) {
      await this.inFlight;
      if (this.dirty) return this.flush();
      return;
    }
    if (!this.dirty || !this.state.config) return;
    const snapshot = this.state.config;
    this.dirty = false;
    this.set({ save: "saving" });
    this.inFlight = this.save(snapshot);
    try {
      await this.inFlight;
    } finally {
      this.inFlight = null;
    }
    if (this.dirty && this.state.connection.state === "connected") this.scheduleSave();
  }

  private async save(snapshot: Config): Promise<void> {
    try {
      const stored = withConfigDefaults(await this.call("config.set", { config: snapshot }));
      this.serverConfig = stored;
      if (!this.dirty) {
        this.set({ config: stored, save: "saved" });
        this.later(1600, () => {
          if (this.state.save === "saved") this.set({ save: "idle" });
        });
      }
    } catch (e) {
      const err = toEngineError(e);
      if (err.code === "not_ready") {
        // Engine is away: keep the edit and send it when it's back.
        this.dirty = true;
        this.set({ save: "pending" });
        return;
      }
      this.dirty = false;
      this.set({ config: this.serverConfig ?? snapshot, save: "error" });
      if (err.code === "locked") {
        this.toast({ level: "warn", title: "Veil is locked, so that wasn't saved", message: "Enter your PIN to change settings." });
      } else {
        this.toast({ level: "error", title: "Couldn't save that change", message: err.message });
      }
    }
  }

  /** True while edits are waiting to be saved. */
  get hasPendingEdits(): boolean {
    return this.dirty || this.inFlight !== null;
  }

  // -- toasts ----------------------------------------------------------------

  toast(t: Omit<Toast, "id">): number {
    const id = this.nextToastId++;
    const toasts = [...this.state.toasts, { ...t, id }].slice(-4);
    this.set({ toasts });
    if (this.toastMs > 0) {
      // While held (pointer or focus on the toasts), check again a moment later.
      const expire = () => (this.toastsHeld ? void this.later(1500, expire) : this.dismissToast(id));
      this.later(t.level === "error" ? this.toastMs * 1.6 : this.toastMs, expire);
    }
    return id;
  }

  /** Toasts don't time out while held: the pointer or keyboard focus is on them. */
  holdToasts(held: boolean): void {
    this.toastsHeld = held;
  }

  dismissToast(id: number): void {
    if (!this.state.toasts.some((t) => t.id === id)) return;
    this.set({ toasts: this.state.toasts.filter((t) => t.id !== id) });
  }
}
