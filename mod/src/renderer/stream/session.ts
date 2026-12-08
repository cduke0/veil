// The Go Live session lifecycle on the renderer side: keeps the cached output
// source id fresh (session.prepare), starts and stops engine sessions as
// Discord streams start and end, verifies the active source after a start,
// and drives Auto Streamer Mode.

import type { Notice, Params, Rect, Results } from "@shared/protocol";
import type { ActiveStream, FluxAction } from "../discord/modules";
import { isOwnStreamAction, sameSource, str } from "./actions";
import { streamContextFor, type ChannelInfo } from "./context";
import type { GoLiveInfo } from "./interceptor";
import type { StreamerModeController } from "./streamerMode";
import { verdict, type Verdict } from "./verify";

export interface SessionDeps {
  call<M extends "session.prepare" | "session.start" | "session.stop">(method: M, params: Params[M]): Promise<Results[M]>;
  displayBounds(sourceId: string): Promise<Rect | null>;
  lookupChannel(id: string): ChannelInfo | null | undefined;
  myUserId(): string | null;
  /** The current user's active stream; null = not streaming; undefined = store unavailable. */
  activeOwnStream(): ActiveStream | null | undefined;
  /** Source ids the streaming stores report right now. */
  storeSourceIds(): string[];
  /** Stop the current user's stream in Discord. Returns false if that wasn't possible. */
  stopOwnStream(): boolean;
  notice(n: Notice): void;
  setLive(live: boolean): void;
  /** Veil enabled at all (config.enabled): Streamer Mode is only touched then. */
  veilEnabled(): boolean;
  streamerMode: StreamerModeController;
  /** Tell the interceptor the stream is over. */
  streamEnded(): void;
  now?(): number;
  setTimeout?(cb: () => void, ms: number): unknown;
  clearTimeout?(h: unknown): void;
  log?: { info(m: string): void; warn(m: string, e?: unknown): void };
}

/** When to check the active source after a protected start (ms). The last one decides. */
export const VERIFY_AT_MS = [2_500, 6_000, 12_000];

interface Observation {
  ids: string[];
  at: number;
}

export class SessionController {
  outputSourceId: string | null = null;
  sessionId: string | null = null;
  realSourceId: string | null = null;
  private live = false;
  private seenActive = false;
  private goLiveAt = 0;
  private observations: Observation[] = [];
  private verifyTimers: unknown[] = [];
  private pendingMeta: FluxAction | null = null;
  private preparing: Promise<string | null> | null = null;
  private readonly now: () => number;
  private readonly st: (cb: () => void, ms: number) => unknown;
  private readonly ct: (h: unknown) => void;

  constructor(private readonly deps: SessionDeps) {
    this.now = deps.now ?? (() => Date.now());
    this.st = deps.setTimeout ?? ((cb, ms) => setTimeout(cb, ms));
    this.ct = deps.clearTimeout ?? ((h) => clearTimeout(h as ReturnType<typeof setTimeout>));
  }

  get isLive(): boolean {
    return this.live;
  }

  /** Refresh the cached output id. Safe to call often; concurrent calls share one request. */
  prepare(): Promise<string | null> {
    this.preparing ??= this.deps
      .call("session.prepare", {})
      .then(
        (r) => {
          this.outputSourceId = typeof r?.outputSourceId === "string" ? r.outputSourceId : null;
          return this.outputSourceId;
        },
        (e: unknown) => {
          this.deps.log?.warn("session.prepare failed", e);
          return this.outputSourceId;
        },
      )
      .finally(() => {
        this.preparing = null;
      });
    return this.preparing;
  }

  /** The engine went away: its output window is gone, never reuse that id. */
  engineDisconnected(): void {
    this.outputSourceId = null;
    this.sessionId = null;
  }

  /** The interceptor swapped the source (or a media-engine setter did). */
  onProtected(info: GoLiveInfo): void {
    void this.startSession(info);
  }

  /**
   * STREAM_START we couldn't read; the setter guard should tell us the real
   * id. Verification runs regardless: if nothing proves Discord is capturing
   * Veil's window, the stream is stopped.
   */
  onUnresolvedStart(action: FluxAction): void {
    this.pendingMeta = action;
    this.goLiveAt = this.now();
    if (!this.sessionId) this.scheduleVerify();
  }

  /**
   * Called (deferred) by the media-engine guard for every setter call it saw:
   * the ids Discord ends up capturing, the real id if the guard swapped one,
   * and when the call happened.
   */
  onSetterCall(ids: string[], swappedFrom: string | null, at: number = this.now()): void {
    this.observations.push({ ids, at });
    if (this.observations.length > 32) this.observations.shift();
    if (swappedFrom && !sameSource(swappedFrom, this.realSourceId)) {
      const meta = this.pendingMeta ?? ({} as FluxAction);
      this.onProtected({
        at,
        kind: this.sessionId ? "source" : "start",
        realSourceId: swappedFrom,
        sourceName: str(meta.sourceName),
        pid: typeof meta.pid === "number" ? meta.pid : null,
        guildId: str(meta.guildId),
        channelId: str(meta.channelId),
        streamType: str(meta.streamType),
      });
    }
  }

  onStreamCreate(action: FluxAction): void {
    const own = isOwnStreamAction(action, this.deps.myUserId());
    if (own === false) return;
    if (own === null && !this.deps.activeOwnStream()) return;
    this.markActive();
  }

  onStreamStop(action: FluxAction): void {
    const own = isOwnStreamAction(action, this.deps.myUserId());
    if (own === false) return;
    if (own === null) {
      const active = this.deps.activeOwnStream();
      if (active) return; // someone else's stream ended
    }
    this.ended("stream_stop");
  }

  /** ApplicationStreamingStore changed. */
  onStoreChange(): void {
    const active = this.deps.activeOwnStream();
    if (active) this.markActive();
    else if (active === null && this.seenActive) this.ended("store");
  }

  // ---------------------------------------------------------------------------

  private markActive(): void {
    this.seenActive = true;
    this.setLive(true);
  }

  private setLive(live: boolean): void {
    if (this.live === live) return;
    this.live = live;
    try {
      if (live && this.deps.veilEnabled()) this.deps.streamerMode.onLive();
      if (!live) this.deps.streamerMode.onEnded();
    } catch (e) {
      this.deps.log?.warn("streamer mode update failed", e);
    }
    this.deps.setLive(live);
  }

  private async startSession(info: GoLiveInfo): Promise<void> {
    if (this.sessionId && sameSource(this.realSourceId, info.realSourceId)) return;
    const output = this.outputSourceId;
    if (!output) return;
    const first = !this.sessionId && this.realSourceId === null;
    this.realSourceId = info.realSourceId;
    if (first) this.goLiveAt = info.at ?? (this.pendingMeta ? this.goLiveAt : this.now());
    if (info.kind === "start" || first) this.setLive(true);
    const context = streamContextFor(info, (id) => this.deps.lookupChannel(id));
    let bounds: Rect | null = null;
    if (info.realSourceId.startsWith("screen:")) {
      try {
        bounds = await this.deps.displayBounds(info.realSourceId);
      } catch {
        bounds = null;
      }
    }
    try {
      const res = await this.deps.call("session.start", {
        realSourceId: info.realSourceId,
        sourceName: info.sourceName,
        displayBounds: bounds,
        outputSourceId: output,
        context,
      });
      this.sessionId = typeof res?.sessionId === "string" ? res.sessionId : null;
      if (typeof res?.outputSourceId === "string" && res.outputSourceId !== output) {
        // Discord captures `output`; verification will catch the mismatch.
        this.deps.log?.warn("engine output id changed at session start");
        this.outputSourceId = res.outputSourceId;
      }
      this.deps.log?.info(`protected session started (${context.kind})`);
    } catch (e) {
      this.deps.log?.warn("session.start failed", e);
      this.deps.notice({
        level: "error",
        code: "mod_session_start_failed",
        message: "Veil couldn't start protecting this stream. Viewers see a black screen until you stop the stream or fix Veil.",
      });
    }
    this.scheduleVerify();
  }

  private scheduleVerify(): void {
    this.clearVerify();
    VERIFY_AT_MS.forEach((ms, i) => {
      const last = i === VERIFY_AT_MS.length - 1;
      this.verifyTimers.push(this.st(() => this.verifyNow(last), ms));
    });
  }

  private clearVerify(): void {
    for (const t of this.verifyTimers) this.ct(t);
    this.verifyTimers = [];
  }

  /** Exposed for tests. Returns the verdict it acted on, or null if it waited. */
  verifyNow(last: boolean): Verdict | null {
    // A Go Live the interceptor couldn't read has no real source yet; it is
    // verified all the same, and with no evidence at all it fails at once.
    const unresolved = this.realSourceId === null;
    if (unresolved && !this.pendingMeta) return null;
    const active = this.deps.activeOwnStream();
    if (active === null) {
      if (last) {
        // The stream never came up; don't leave a session running.
        this.ended("never_started");
      }
      return null;
    }
    const since = this.goLiveAt - 50;
    const observed = [...this.deps.storeSourceIds(), ...this.observations.filter((o) => o.at >= since).flatMap((o) => o.ids)];
    const v = verdict(observed, this.outputSourceId);
    if (v === "ok") {
      this.clearVerify();
      return v;
    }
    if (v === "unproven" && !last && !(unresolved && observed.length === 0)) return null;
    this.clearVerify();
    const stopped = this.deps.stopOwnStream();
    this.deps.notice({
      level: "error",
      code: v === "mismatch" ? "mod_source_mismatch" : "mod_source_unverified",
      message:
        (v === "mismatch"
          ? "Discord was capturing something other than Veil's protected window"
          : "Veil couldn't confirm Discord is capturing its protected window") +
        (stopped ? ", so Veil stopped your stream." : ". Stop your stream now."),
    });
    if (stopped) this.ended("verify_failed");
    return v;
  }

  private ended(reason: string): void {
    const sessionId = this.sessionId;
    const hadSession = sessionId !== null || this.realSourceId !== null;
    this.clearVerify();
    this.sessionId = null;
    this.realSourceId = null;
    this.seenActive = false;
    this.pendingMeta = null;
    this.observations = [];
    this.deps.streamEnded();
    this.setLive(false);
    if (hadSession) {
      this.deps.log?.info(`session ended (${reason})`);
      void this.deps
        .call("session.stop", { sessionId })
        .catch((e: unknown) => this.deps.log?.warn("session.stop failed", e))
        .finally(() => void this.prepare());
    }
  }
}
