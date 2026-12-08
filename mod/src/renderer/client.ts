// VeilClient: the renderer-side API shared by the runtime (stream/, regions/)
// and the UI (ui/). Wraps window.VeilNative with cached config/status and
// simple subscriptions. This file is a contract: the UI builds against it.

import type { AppPage, ConnectionState, HostInfo, VeilNativeApi } from "@shared/bridge";
import { defaultConfig, type Config } from "@shared/config";
import type { SafeStartFlow } from "@shared/safeStart";
import {
  idleStatus,
  type Check,
  type EventData,
  type EventName,
  type GateKind,
  type HealthReport,
  type LockInfo,
  type Method,
  type Notice,
  type Params,
  type PasteCategory,
  type Results,
  type Status,
} from "@shared/protocol";

type Listener<T> = (value: T) => void;

class Emitter<T> {
  private listeners = new Set<Listener<T>>();
  on(cb: Listener<T>): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }
  emit(value: T): void {
    for (const cb of this.listeners) {
      try {
        cb(value);
      } catch (e) {
        console.error("[veil] listener failed", e);
      }
    }
  }
}

export type { GateKind, LockInfo } from "@shared/protocol";

/** An engine error saying Veil is locked (a PIN is set and this Discord isn't unlocked). */
export function isLockedError(e: unknown): boolean {
  return typeof e === "object" && e !== null && (e as { code?: unknown }).code === "locked";
}

/** What Discord says when Veil is locked. The PIN is only ever typed in the Veil app. */
export const LOCKED_MESSAGE = "Veil is locked. Enter your PIN in the Veil app, then try again.";

/** The DM / private channel gate as the UI sees it (kinds only, never ids). */
export interface GateState {
  /** The open channel is one Veil hides on stream right now; null when there's nothing to show or hide. */
  kind: GateKind | null;
  /** Shown on stream for this visit. */
  shown: boolean;
  /** The Show button may be offered (allowed in settings, and Veil is sure what's open). */
  canShow: boolean;
}

/** Runtime-side facts the UI needs (filled in by the runtime, read by the UI). */
export interface RuntimeState {
  /** All critical Discord hooks were found; Veil can protect Go Live. */
  protectionAvailable: boolean;
  /** Human-readable reasons when protectionAvailable is false. */
  problems: string[];
  /** The user is live right now (Discord's view). */
  live: boolean;
  /** The DM / private channel gate (only set while live or practising). */
  gate: GateState;
}

/** A paste the paste guard holds: what was found and where it would go (never the text). */
export interface PasteWarning {
  /** The kinds of secret found, in PASTE_CATEGORIES order. */
  kinds: PasteCategory[];
  /** The kind of chat it would go to, e.g. "this channel" or "this DM" (never a name); null when unknown. */
  destination: string | null;
}

export type { PasteCategory } from "@shared/protocol";
export type { SafeStartFlow, SafeStartState } from "@shared/safeStart";

/** What the runtime does for the gate's UI (registered by the runtime). */
export interface GateActions {
  /** Show the open DM or private channel on stream for this visit. False if it can't. */
  show(): boolean;
  /** Hide it again. */
  hide(): void;
  /** Pick or unpick a server channel as private. Resolves the new state, or null if it couldn't. */
  togglePrivateChannel(channelId: string): Promise<boolean | null>;
}

export class VeilClient {
  private native: VeilNativeApi | null;
  private _config: Config = defaultConfig();
  private _status: Status = idleStatus();
  private _health: HealthReport | null = null;
  private _connection: ConnectionState = "connecting";
  /** The PIN lock for this Discord's connection (no PIN until the engine says otherwise). */
  private _lock: LockInfo = { set: false, unlocked: true };
  private _runtime: RuntimeState = {
    protectionAvailable: false,
    problems: [],
    live: false,
    gate: { kind: null, shown: false, canShow: false },
  };

  readonly configChanged = new Emitter<Config>();
  readonly statusChanged = new Emitter<Status>();
  readonly healthChanged = new Emitter<HealthReport>();
  readonly notices = new Emitter<Notice>();
  readonly connectionChanged = new Emitter<ConnectionState>();
  readonly runtimeChanged = new Emitter<RuntimeState>();
  readonly lockChanged = new Emitter<LockInfo>();
  private events = new Map<EventName, Emitter<unknown>>();

  constructor(native: VeilNativeApi | undefined = window.VeilNative) {
    this.native = native ?? null;
    if (!this.native) {
      this._connection = "engine_missing";
      return;
    }
    this._connection = this.native.connectionState();
    this.native.onConnection((state) => {
      this._connection = state;
      this.connectionChanged.emit(state);
      if (state === "connected") void this.refresh();
    });
    this.native.onEvent((msg) => {
      switch (msg.event) {
        case "status":
          this._status = msg.data;
          this.statusChanged.emit(msg.data);
          break;
        case "config":
          this._config = msg.data;
          this.configChanged.emit(msg.data);
          break;
        case "health":
          this._health = msg.data;
          this.healthChanged.emit(msg.data);
          break;
        case "notice":
          this.notices.emit(msg.data);
          break;
        case "lock":
          void this.refreshLock();
          break;
      }
      this.events.get(msg.event)?.emit(msg.data);
    });
    if (this._connection === "connected") void this.refresh();
  }

  get config(): Config {
    return this._config;
  }
  get status(): Status {
    return this._status;
  }
  get health(): HealthReport | null {
    return this._health;
  }
  get connection(): ConnectionState {
    return this._connection;
  }
  get runtime(): RuntimeState {
    return this._runtime;
  }
  get lock(): LockInfo {
    return this._lock;
  }
  /** A PIN is set and this Discord isn't unlocked: buttons that turn protection down open the Veil app instead. */
  get locked(): boolean {
    return this._lock.set && !this._lock.unlocked;
  }

  /** Called by the runtime only. */
  setRuntime(patch: Partial<RuntimeState>): void {
    this._runtime = { ...this._runtime, ...patch };
    this.runtimeChanged.emit(this._runtime);
  }

  onEvent<E extends EventName>(event: E, cb: Listener<EventData<E>>): () => void {
    let em = this.events.get(event);
    if (!em) {
      em = new Emitter<unknown>();
      this.events.set(event, em);
    }
    return em.on(cb as Listener<unknown>);
  }

  async call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]> {
    if (!this.native) throw { code: "not_ready", message: "Veil engine bridge is missing" };
    try {
      return await this.native.call(method, params);
    } catch (e) {
      if (isLockedError(e) && !this.locked) this.setLock({ ...this._lock, set: true, unlocked: false, unlockMs: null });
      throw e;
    }
  }

  private setLock(lock: LockInfo): void {
    this._lock = lock;
    this.lockChanged.emit(lock);
  }

  /** Ask the engine how the PIN lock stands for this Discord. Older engines have no lock. */
  async refreshLock(): Promise<LockInfo> {
    try {
      const info: unknown = await this.call("lock.status", {});
      if (typeof info === "object" && info !== null && typeof (info as LockInfo).set === "boolean") {
        const l = info as LockInfo;
        this.setLock({ ...l, unlocked: l.unlocked === true || !l.set });
      }
    } catch (e) {
      if ((e as { code?: unknown } | null)?.code === "unknown_method") this.setLock({ set: false, unlocked: true });
    }
    return this._lock;
  }

  /**
   * Veil is locked: say so and open the Veil app's PIN prompt (excluded from capture, so viewers never
   * see it). Discord never asks for the PIN. Resolves false if the app isn't installed.
   */
  openUnlock(): Promise<boolean> {
    this.notices.emit({ level: "warn", code: "mod_locked", message: LOCKED_MESSAGE });
    return this.openApp("unlock");
  }

  notify<M extends Method>(method: M, params: Params[M]): void {
    this.native?.notify(method, params);
  }

  hostInfo(): Promise<HostInfo> | null {
    return this.native?.hostInfo() ?? null;
  }

  /** Launch or focus the Veil app on a page. Resolves false if it isn't installed. */
  openApp(page: AppPage = "dashboard"): Promise<boolean> {
    if (!this.native || typeof this.native.openApp !== "function") return Promise.resolve(false);
    return this.native.openApp(page).catch(() => false);
  }

  // -- UI self-test checks: the UI reports its mount points, the runtime folds
  //    them into the self-test it sends with discord.attach. ------------------

  private _uiChecks = new Map<string, Check>();
  readonly uiChecksChanged = new Emitter<Check[]>();

  /** Called by the UI only. Checks are always non-critical. */
  reportUiCheck(check: Check): void {
    const prev = this._uiChecks.get(check.id);
    if (prev && prev.ok === check.ok && prev.message === check.message) return;
    this._uiChecks.set(check.id, { ...check, critical: false });
    this.uiChecksChanged.emit(this.uiChecks);
  }

  get uiChecks(): Check[] {
    return [...this._uiChecks.values()];
  }

  async refresh(): Promise<void> {
    try {
      this._config = await this.call("config.get", {});
      this.configChanged.emit(this._config);
      this._status = await this.call("status.get", {});
      this.statusChanged.emit(this._status);
    } catch (e) {
      console.warn("[veil] refresh failed", e);
    }
    await this.refreshLock();
  }

  /** Save a whole config. The engine validates and returns the stored version. */
  async saveConfig(next: Config): Promise<Config> {
    const stored = await this.call("config.set", { config: next });
    this._config = stored;
    this.configChanged.emit(stored);
    return stored;
  }

  // -- prompts: the runtime asks, the UI answers (registered by ui/). --------

  private unprotectedPrompt: ((problems: string[]) => Promise<boolean>) | null = null;

  /** UI registers the "Veil can't protect this stream" dialog. */
  setUnprotectedPrompt(handler: (problems: string[]) => Promise<boolean>): void {
    this.unprotectedPrompt = handler;
  }

  /**
   * Runtime calls this when the user tries to go live but protection isn't
   * available. Resolves true for "go live anyway", false for "cancel".
   * Without a registered UI it falls back to window.confirm.
   */
  askGoLiveUnprotected(problems: string[]): Promise<boolean> {
    if (this.unprotectedPrompt) return this.unprotectedPrompt(problems);
    return Promise.resolve(
      window.confirm(`Veil can't protect this stream:\n\n${problems.join("\n")}\n\nGo live without protection?`),
    );
  }

  private pastePrompt: ((warning: PasteWarning) => Promise<boolean>) | null = null;

  /** UI registers the paste guard's "Paste ... into this channel?" confirm. */
  setPastePrompt(handler: (warning: PasteWarning) => Promise<boolean>): void {
    this.pastePrompt = handler;
  }

  /**
   * Runtime calls this when a paste into a message box holds a secret.
   * Resolves true for "Paste anyway", false for "Cancel". Without a
   * registered UI it falls back to window.confirm.
   */
  askPasteSecret(warning: PasteWarning): Promise<boolean> {
    if (this.pastePrompt) return this.pastePrompt(warning);
    return Promise.resolve(window.confirm("This looks like a password, key or secret phrase. Paste it into this chat anyway?"));
  }

  private loginLinkPrompt: (() => Promise<boolean>) | null = null;

  /** UI registers the "Open this Discord login link?" confirm. */
  setLoginLinkPrompt(handler: () => Promise<boolean>): void {
    this.loginLinkPrompt = handler;
  }

  /**
   * Runtime calls this when a Discord login link (`discord.com/ra/...`) is
   * clicked while live. Resolves true for "Open anyway".
   */
  askOpenLoginLink(): Promise<boolean> {
    if (this.loginLinkPrompt) return this.loginLinkPrompt();
    return Promise.resolve(
      window.confirm("This is a Discord login link. Opening it can sign someone else's device in to your account. Open it anyway?"),
    );
  }

  // -- the DM / private channel gate: the runtime acts, the UI asks. ----------

  private safeStartPrompt: ((flow: SafeStartFlow) => void) | null = null;

  /** UI registers the safe-start prompt ("Your password manager is open. It'll be hidden on stream."). */
  setSafeStartPrompt(handler: (flow: SafeStartFlow) => void): void {
    this.safeStartPrompt = handler;
  }

  /**
   * Runtime calls this when the safe-start check found something before a Go Live. The UI shows the
   * prompt and answers through the flow (hide, go live anyway, cancel). False when there is no UI or
   * it couldn't show it: the caller then goes live (protected anyway).
   */
  showSafeStart(flow: SafeStartFlow): boolean {
    if (!this.safeStartPrompt) return false;
    try {
      this.safeStartPrompt(flow);
      return true;
    } catch {
      return false;
    }
  }

  private gateActions: GateActions | null = null;

  /** Called by the runtime only. */
  setGateActions(actions: GateActions): void {
    this.gateActions = actions;
  }

  /** Show the open DM or private channel on stream for this visit (the Show button). */
  showOnStream(): boolean {
    try {
      return this.gateActions?.show() ?? false;
    } catch {
      return false;
    }
  }

  /** Hide it again (the Hide button). */
  hideOnStream(): void {
    try {
      this.gateActions?.hide();
    } catch {
      // the runtime's own error handling logs it
    }
  }

  /** Is this server channel one the user picked as private? */
  isPrivateChannel(channelId: string): boolean {
    return (this._config.discord?.privateChannels ?? []).some((c) => c.id === channelId);
  }

  /** Pick or unpick a server channel as private (Discord's channel menu). */
  togglePrivateChannel(channelId: string): Promise<boolean | null> {
    if (!this.gateActions) return Promise.resolve(null);
    return this.gateActions.togglePrivateChannel(channelId).catch(() => null);
  }

  /** Convenience: modify the current config with a function and save it. */
  updateConfig(mutate: (draft: Config) => void): Promise<Config> {
    const draft = structuredClone(this._config);
    mutate(draft);
    return this.saveConfig(draft);
  }
}

let instance: VeilClient | null = null;

export function veil(): VeilClient {
  instance ??= new VeilClient();
  return instance;
}
