// The Go Live Flux interceptor (critical path).
//
// Runs synchronously for every dispatched action. For Go Live actions it
// swaps the capture source id for Veil's protected output window, so Discord
// only ever captures, previews and clips protected frames.
//
//   disabled (config.enabled off, or discord.autoProtect off,  -> untouched
//   or the user turned Veil off in the app)
//   protection available                                       -> rewrite, then start a session
//   protection available, safe-start check on (new Go Live)    -> hold the action, check the screen
//                                                                (maybe ask); then re-dispatch the
//                                                                original, which is protected as usual
//   protection unavailable (self-test, engine down, no output)  -> block, ask the user;
//                                                                "go live anyway" re-dispatches
//                                                                the original action unmodified
//
// Anything unexpected on a Go Live action fails closed (block and ask).

import type { FluxAction } from "../discord/modules";
import { classifyAction, findSourceIds, findUnknownSources, num, rewriteSourceIdsInPlace, sameSource, str, type SourceRef } from "./actions";

export interface GoLiveInfo {
  /** "start" = STREAM_START; "source" = a later source change (media engine action). */
  kind: "start" | "source";
  realSourceId: string;
  sourceName: string | null;
  pid: number | null;
  guildId: string | null;
  channelId: string | null;
  streamType: string | null;
  /** When the source was swapped (ms timestamp); verification ignores older evidence. */
  at?: number;
}

export interface InterceptorDeps {
  /** config.enabled && config.discord.autoProtect, and Veil isn't turned off */
  protectionEnabled(): boolean;
  /** A new Go Live went ahead untouched because protection is disabled (after the dispatch). */
  onUnprotectedStart?(): void;
  /** Cached id from session.prepare; null when not known. */
  outputSourceId(): string | null;
  /** Synchronous pre-Go-Live self-test: [] when protection is available. */
  problems(): string[];
  /** The media engine's source setters are wrapped (they can swap late ids). */
  mediaEngineGuarded(): boolean;
  /** Protected start (or source change). Called after the dispatch finishes. */
  onProtected(info: GoLiveInfo): void;
  /**
   * Called synchronously, before Discord's stores see the action: the source
   * the user picked once it has been swapped for Veil's (the stream's sound
   * follows it), or null when a new Go Live starts.
   */
  onSourcePicked?(realSourceId: string | null): void;
  /** A STREAM_START without a recognisable source id was let through for the media-engine guard. */
  onUnresolvedStart?(action: FluxAction): void;
  onStreamStop(action: FluxAction): void;
  onStreamCreate(action: FluxAction): void;
  /** The user chose to go live without protection. */
  onUnprotectedApproved?(action: FluxAction): void;
  ask(problems: string[]): Promise<boolean>;
  /**
   * The safe-start check before a protected Go Live. Null: no check (off, or the engine can't), go
   * on at once. Otherwise resolves true to go live and false when the user cancelled; a rejection
   * goes live. The action waits meanwhile and is then re-dispatched unmodified.
   */
  safeStart?(info: { realSourceId: string }): Promise<boolean> | null;
  redispatch(action: FluxAction): void;
  defer?(fn: () => void): void;
  log?: { warn(m: string, e?: unknown): void };
}

export const PROBLEM_NO_OUTPUT = "Veil's protected window isn't ready yet.";
export const PROBLEM_UNKNOWN_SOURCE = "Veil couldn't tell which screen or window this stream would show.";
export const PROBLEM_REWRITE = "Veil couldn't switch this stream to its protected window.";
export const PROBLEM_INTERNAL = "Veil ran into an unexpected error while starting protection.";

export class GoLiveInterceptor {
  /** The user said "go live anyway" for the current stream. */
  approvedUnprotected = false;
  private promptOpen = false;
  /** A safe-start check is holding a Go Live. */
  private safeStartOpen = false;
  private readonly passThrough = new WeakSet<object>();
  /** Go Live actions the safe-start check let through (re-dispatched): protect, don't check again. */
  private readonly safeChecked = new WeakSet<object>();
  private readonly defer: (fn: () => void) => void;

  constructor(private readonly deps: InterceptorDeps) {
    this.defer = deps.defer ?? ((fn) => setTimeout(fn, 0));
  }

  /** Give this to FluxDispatcher.addInterceptor. Returns true to drop the action. */
  readonly handle = (action: FluxAction): boolean => {
    let cls: ReturnType<typeof classifyAction> = "ignore";
    try {
      if (!action || typeof action !== "object" || typeof action.type !== "string") return false;
      cls = classifyAction(action.type);
      if (cls === "ignore") return false;
      if (this.passThrough.has(action)) {
        this.passThrough.delete(action);
        return false;
      }
      if (cls === "stop") {
        this.later(() => this.deps.onStreamStop(action));
        return false;
      }
      if (cls === "created") {
        this.later(() => this.deps.onStreamCreate(action));
        return false;
      }
      return this.onSourceAction(action, cls);
    } catch (e) {
      this.deps.log?.warn("interceptor error", e);
      if ((cls === "start" || cls === "maybe_source") && this.mustProtect()) {
        return this.block(action, [PROBLEM_INTERNAL]);
      }
      return false;
    }
  };

  /** Call when the stream ends so the next Go Live is judged afresh. */
  streamEnded(): void {
    this.approvedUnprotected = false;
  }

  private mustProtect(): boolean {
    try {
      return this.deps.protectionEnabled() && !this.approvedUnprotected;
    } catch {
      return true;
    }
  }

  private onSourceAction(action: FluxAction, cls: "start" | "maybe_source"): boolean {
    const refs = findSourceIds(action);
    const unknown = findUnknownSources(action);
    if (cls === "maybe_source" && refs.length === 0 && unknown.length === 0) return false;

    // A new Go Live is judged afresh.
    if (cls === "start") {
      this.approvedUnprotected = false;
      this.picked(null);
    }

    if (!this.deps.protectionEnabled()) {
      if (cls === "start") this.later(() => this.deps.onUnprotectedStart?.());
      return false;
    }
    if (this.approvedUnprotected) return false;

    const output = this.deps.outputSourceId();
    if (unknown.length > 0) {
      // A capture source in a format Veil can't read (e.g. the OS picker's
      // "prepicked:..."): Veil can't know which screen it is, so it can't
      // protect it. Fail closed.
      return this.block(action, this.withOutputProblem(this.deps.problems(), output, PROBLEM_UNKNOWN_SOURCE));
    }
    if (refs.length === 0) {
      // STREAM_START without a source id we recognise. The wrapped media-engine
      // setter can still swap it at capture time; without it we can't protect.
      if (this.deps.mediaEngineGuarded() && output && this.deps.problems().length === 0) {
        this.later(() => this.deps.onUnresolvedStart?.(action));
        return false;
      }
      return this.block(action, this.withOutputProblem(this.deps.problems(), output, PROBLEM_UNKNOWN_SOURCE));
    }
    if (output && refs.every((r) => sameSource(r.value, output))) return false; // already Veil's

    const problems = this.withOutputProblem(this.deps.problems(), output);
    if (problems.length > 0 || !output) return this.block(action, problems.length ? problems : [PROBLEM_NO_OUTPUT]);

    if (cls === "start") {
      if (this.safeChecked.has(action)) {
        this.safeChecked.delete(action);
      } else {
        const real = refs.find((r) => !sameSource(r.value, output))?.value;
        if (real && this.safeStart(action, real)) return true;
      }
    }

    const res = rewriteSourceIdsInPlace(action, refs, output);
    if (!res.ok || !res.realSourceId) {
      if (res.rewritten > 0) this.restore(action, refs);
      return this.block(action, [PROBLEM_REWRITE]);
    }
    this.picked(res.realSourceId);
    const info = this.infoFor(action, cls === "start" ? "start" : "source", res.realSourceId);
    this.later(() => this.deps.onProtected(info));
    return false;
  }

  /** Never lets a listener's failure reach the Go Live decision. */
  private picked(realSourceId: string | null): void {
    try {
      this.deps.onSourcePicked?.(realSourceId);
    } catch (e) {
      this.deps.log?.warn("source listener failed", e);
    }
  }

  private withOutputProblem(problems: string[], output: string | null, extra?: string): string[] {
    const out = [...problems];
    if (!output && !out.includes(PROBLEM_NO_OUTPUT)) out.push(PROBLEM_NO_OUTPUT);
    if (extra && !out.includes(extra)) out.push(extra);
    return out;
  }

  /** Undo a partial rewrite so a re-dispatch after "go live anyway" is the original. */
  private restore(action: FluxAction, refs: readonly SourceRef[]): void {
    for (const r of refs) {
      let parent: unknown = action;
      for (const k of r.path.slice(0, -1)) parent = (parent as Record<string | number, unknown>)?.[k];
      try {
        (parent as Record<string | number, unknown>)[r.path[r.path.length - 1]!] = r.value;
      } catch {
        // frozen: nothing we can do, and nothing was changed there either
      }
    }
  }

  private infoFor(action: FluxAction, kind: GoLiveInfo["kind"], realSourceId: string): GoLiveInfo {
    const settings = action.settings as Record<string, unknown> | undefined;
    return {
      at: Date.now(),
      kind,
      realSourceId,
      sourceName: str(action.sourceName) ?? str(settings?.sourceName),
      pid: num(action.pid) ?? num(action.sourcePid),
      guildId: str(action.guildId),
      channelId: str(action.channelId),
      streamType: str(action.streamType),
    };
  }

  private block(action: FluxAction, problems: string[]): boolean {
    if (this.promptOpen) return true; // already asking; swallow repeats
    this.promptOpen = true;
    let answer: Promise<boolean>;
    try {
      answer = Promise.resolve(this.deps.ask(problems));
    } catch {
      answer = Promise.resolve(false);
    }
    answer
      .then((goAnyway) => {
        this.promptOpen = false;
        if (!goAnyway) return;
        this.approvedUnprotected = true;
        this.deps.onUnprotectedApproved?.(action);
        this.passThrough.add(action);
        try {
          this.deps.redispatch(action);
        } catch (e) {
          this.passThrough.delete(action);
          this.deps.log?.warn("re-dispatch failed", e);
        }
      })
      .catch(() => {
        this.promptOpen = false;
      });
    return true;
  }

  /**
   * Hold a new Go Live for the safe-start check. False: no check, go on now.
   * The original action is re-dispatched once the check says go.
   */
  private safeStart(action: FluxAction, realSourceId: string): boolean {
    if (this.safeStartOpen) return true; // already checking: swallow repeats
    let gate: Promise<boolean> | null = null;
    try {
      gate = this.deps.safeStart?.({ realSourceId }) ?? null;
    } catch (e) {
      this.deps.log?.warn("safe-start check failed to start", e);
      gate = null;
    }
    if (!gate) return false;
    this.safeStartOpen = true;
    this.safeChecked.add(action);
    Promise.resolve(gate)
      .then(
        (go) => go !== false,
        () => true,
      )
      .then((go) => {
        this.safeStartOpen = false;
        if (!go) {
          this.safeChecked.delete(action);
          return;
        }
        try {
          this.deps.redispatch(action);
        } catch (e) {
          this.safeChecked.delete(action);
          this.deps.log?.warn("re-dispatch after the safe-start check failed", e);
        }
      });
    return true;
  }

  private later(fn: () => void): void {
    this.defer(() => {
      try {
        fn();
      } catch (e) {
        this.deps.log?.warn("stream handler failed", e);
      }
    });
  }
}
