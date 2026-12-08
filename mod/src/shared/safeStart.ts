// The safe-start check's flow and words, shared by the Veil app and the
// Discord mod (UI only: the engine decides what's private, in Rust; this
// decides when to ask, what to say and when to go live).
//
// It's a warning, never the protection: the stream is covered either way.
// So anything slow or broken here goes live (protected) rather than hold
// the user up: a check that fails or takes too long, a "Hide it" that
// fails, the hold running out. Only the user's Cancel stops a start.

import type { Category } from "./config";
import type { SafeStartReport } from "./protocol";

/** The longest the first check may take before Veil goes live without it (the engine's own budget is 1.5 s). */
export const SAFE_START_CHECK_TIMEOUT_MS = 2_500;
/** Hold until clean: the longest Veil waits for a clean screen before it goes live anyway. */
export const HOLD_MAX_MS = 60_000;
/** Hold until clean: how often the screen is checked again. */
export const HOLD_RECHECK_MS = 2_000;
/** The longest "Hide it" may take. */
export const HIDE_TIMEOUT_MS = 2_000;

export type SafeStartOutcome = "go" | "cancel";

/**
 * `checking`: the first check is running (nothing shown yet). `asking`: something was found and the
 * prompt is up. `hiding`: "Hide it" is minimizing windows. `done`: it went live or was cancelled.
 */
export type SafeStartPhase = "checking" | "asking" | "hiding" | "done";

export interface SafeStartState {
  phase: SafeStartPhase;
  /** The latest findings (kinds and counts only); null until the first check answers. */
  report: SafeStartReport | null;
  /** Hold until clean: when Veil goes live anyway (ms timestamp); null without hold. */
  holdEndsAt: number | null;
  /** How it ended; null until it has. */
  outcome: SafeStartOutcome | null;
}

export interface SafeStartFlowDeps {
  /** `safeStart.check` for what is about to be shared. */
  check(): Promise<SafeStartReport>;
  /** `safeStart.hide`: how many windows were minimized. */
  hide(checkId: string, ids: string[]): Promise<number>;
  /** `stream.holdUntilClean`. */
  hold: boolean;
  now?(): number;
  setTimeout?(cb: () => void, ms: number): unknown;
  clearTimeout?(handle: unknown): void;
  log?: { warn(m: string, e?: unknown): void };
}

/** Every window id the report offers to minimize. */
export function hideableIds(report: SafeStartReport | null): string[] {
  return report ? report.windows.flatMap((w) => w.ids) : [];
}

/** Resolves with `p`, or rejects after `ms`. */
function within<T>(p: Promise<T>, ms: number, st: (cb: () => void, ms: number) => unknown, ct: (h: unknown) => void): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = st(() => reject(new Error("timed out")), ms);
    p.then(
      (v) => {
        ct(timer);
        resolve(v);
      },
      (e: unknown) => {
        ct(timer);
        reject(e);
      },
    );
  });
}

/**
 * One safe start: check, maybe ask, maybe hold, then go live or not.
 * `start()` resolves "go" or "cancel" and never rejects.
 */
export class SafeStartFlow {
  private _state: SafeStartState = { phase: "checking", report: null, holdEndsAt: null, outcome: null };
  private readonly listeners = new Set<(s: SafeStartState) => void>();
  private readonly timers = new Set<unknown>();
  private resolveResult: (o: SafeStartOutcome) => void = () => {};
  private rechecking = false;
  private recheckTimer: unknown = null;
  private started: Promise<SafeStartOutcome> | null = null;
  private readonly now: () => number;
  private readonly st: (cb: () => void, ms: number) => unknown;
  private readonly ct: (h: unknown) => void;

  constructor(private readonly deps: SafeStartFlowDeps) {
    this.now = deps.now ?? (() => Date.now());
    this.st = deps.setTimeout ?? ((cb, ms) => setTimeout(cb, ms));
    this.ct = deps.clearTimeout ?? ((h) => clearTimeout(h as ReturnType<typeof setTimeout>));
  }

  get state(): SafeStartState {
    return this._state;
  }

  onChange(cb: (s: SafeStartState) => void): () => void {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  }

  /** Run it. Resolves once it went live ("go") or the user cancelled. */
  start(): Promise<SafeStartOutcome> {
    if (this.started) return this.started;
    this.started = new Promise<SafeStartOutcome>((resolve) => {
      this.resolveResult = resolve;
    });
    void this.firstCheck();
    return this.started;
  }

  /** "Hide it": minimize the windows found, then go live (with hold: check again). */
  hide(): void {
    const report = this._state.report;
    const ids = hideableIds(report);
    if (this._state.phase !== "asking" || !report || ids.length === 0) return;
    this.set({ phase: "hiding" });
    within(this.deps.hide(report.checkId, ids), HIDE_TIMEOUT_MS, this.st, this.ct)
      .catch((e: unknown) => {
        this.deps.log?.warn("safe-start: hide failed", e);
        return 0;
      })
      .then(() => {
        if (this._state.phase !== "hiding") return;
        if (!this.deps.hold) {
          this.finish("go");
          return;
        }
        this.set({ phase: "asking" });
        this.scheduleRecheck(0);
      });
  }

  /** "Go live anyway". */
  goLive(): void {
    this.finish("go");
  }

  /** Cancel: don't go live. */
  cancel(): void {
    this.finish("cancel");
  }

  // ---------------------------------------------------------------------------

  private async firstCheck(): Promise<void> {
    let report: SafeStartReport;
    try {
      report = await within(this.deps.check(), SAFE_START_CHECK_TIMEOUT_MS, this.st, this.ct);
    } catch (e) {
      // Slow or broken: the stream is protected either way.
      this.deps.log?.warn("safe-start check unavailable; going live", e);
      this.finish("go");
      return;
    }
    if (this._state.phase === "done") return;
    if (!isReport(report) || report.clean) {
      this.finish("go");
      return;
    }
    if (this.deps.hold) {
      const endsAt = this.now() + HOLD_MAX_MS;
      this.later(HOLD_MAX_MS, () => this.finish("go"));
      this.set({ phase: "asking", report, holdEndsAt: endsAt });
      this.scheduleRecheck(HOLD_RECHECK_MS);
    } else {
      this.set({ phase: "asking", report });
    }
  }

  /** Hold until clean: look again; clean goes live, anything else waits. */
  private async recheck(): Promise<void> {
    // One at a time: the one running schedules the next.
    if (this._state.phase === "done" || this.rechecking) return;
    if (this._state.phase !== "asking") {
      this.scheduleRecheck(HOLD_RECHECK_MS);
      return;
    }
    this.rechecking = true;
    try {
      const report = await within(this.deps.check(), SAFE_START_CHECK_TIMEOUT_MS, this.st, this.ct);
      // The user may have answered meanwhile.
      if (this.phaseNow() === "asking" && isReport(report)) {
        if (report.clean) {
          this.finish("go");
          return;
        }
        this.set({ report });
      }
    } catch (e) {
      // Keep waiting: the countdown still ends the hold.
      this.deps.log?.warn("safe-start recheck failed", e);
    } finally {
      this.rechecking = false;
    }
    if (this.phaseNow() !== "done") this.scheduleRecheck(HOLD_RECHECK_MS);
  }

  /** The phase now (not as narrowed before an await). */
  private phaseNow(): SafeStartPhase {
    return this._state.phase;
  }

  /** The next look (only ever one scheduled). */
  private scheduleRecheck(ms: number): void {
    if (this.recheckTimer !== null) {
      this.ct(this.recheckTimer);
      this.timers.delete(this.recheckTimer);
    }
    const h = this.st(() => {
      this.timers.delete(h);
      if (this.recheckTimer === h) this.recheckTimer = null;
      void this.recheck();
    }, ms);
    this.recheckTimer = h;
    this.timers.add(h);
  }

  private later(ms: number, fn: () => void): void {
    const h = this.st(() => {
      this.timers.delete(h);
      fn();
    }, ms);
    this.timers.add(h);
  }

  private finish(outcome: SafeStartOutcome): void {
    if (this._state.phase === "done") return;
    for (const t of this.timers) this.ct(t);
    this.timers.clear();
    this.recheckTimer = null;
    this.set({ phase: "done", outcome });
    this.resolveResult(outcome);
  }

  private set(patch: Partial<SafeStartState>): void {
    this._state = { ...this._state, ...patch };
    for (const cb of this.listeners) {
      try {
        cb(this._state);
      } catch {
        // a broken listener must not stop a stream from starting
      }
    }
  }
}

function isReport(v: unknown): v is SafeStartReport {
  if (typeof v !== "object" || v === null) return false;
  const r = v as Partial<SafeStartReport>;
  return typeof r.checkId === "string" && typeof r.clean === "boolean" && Array.isArray(r.windows) && Array.isArray(r.text);
}

// -- words ---------------------------------------------------------------------

interface WindowWords {
  one: string;
  many: (n: number) => string;
}

const WINDOW_WORDS: Partial<Record<Category, WindowWords>> = {
  password_manager: { one: "Your password manager is open.", many: (n) => `${n} password manager windows are open.` },
  two_factor_code: { one: "Your authenticator app is open.", many: (n) => `${n} authenticator windows are open.` },
  banking_site: { one: "A banking page is open.", many: (n) => `${n} banking pages are open.` },
  checkout_page: { one: "A checkout page is open.", many: (n) => `${n} checkout pages are open.` },
  credential_file: { one: "A secrets file is open.", many: (n) => `${n} secrets files are open.` },
  blocked_app: { one: "An app you always hide is open.", many: (n) => `${n} apps you always hide are open.` },
  blocked_site: { one: "A site you always hide is open.", many: (n) => `${n} sites you always hide are open.` },
  private_window: { one: "A private browser window is open.", many: (n) => `${n} private browser windows are open.` },
  email_inbox: { one: "Your email is open.", many: (n) => `${n} email windows are open.` },
  chat_messages: { one: "A chat app is open.", many: (n) => `${n} chat apps are open.` },
  phone_mirror: { one: "Phone Link is open.", many: (n) => `${n} phone mirroring windows are open.` },
  game_account: { one: "A game launcher sign-in is open.", many: (n) => `${n} game launcher sign-ins are open.` },
  browser_account: { one: "A browser account page is open.", many: (n) => `${n} browser account pages are open.` },
};

/** `plural`: the sentence's subject is plural ("Backup codes are..."). */
const TEXT_WORDS: Partial<Record<Category, { text: string; plural?: boolean }>> = {
  seed_phrase: { text: "A seed phrase is on screen." },
  private_key: { text: "A private key is on screen." },
  api_key: { text: "A key or token is on screen." },
  password: { text: "A password is on screen." },
  recovery_code: { text: "Backup codes are on screen.", plural: true },
  two_factor_code: { text: "A 2FA code is on screen." },
  payment_card: { text: "Card details are on screen.", plural: true },
  bank_account: { text: "Bank details are on screen.", plural: true },
  crypto_wallet: { text: "A crypto wallet is on screen." },
  connection_string: { text: "A database connection string is on screen." },
  credential_file: { text: "A secret from a credentials file is on screen." },
  private_link: { text: "A private link is in your address bar." },
  login_qr: { text: "A login QR code is on screen." },
  personal_word: { text: "One of your personal words is on screen." },
  street_address: { text: "An address is on screen." },
  date_of_birth: { text: "A date of birth is on screen." },
};

const IT = " It'll be hidden on stream.";
const THEY = " They'll be hidden on stream.";

/** At most this many lines; the rest is summed up in one. */
export const MAX_LINES = 5;

/** One plain sentence per finding, most important first: "Your password manager is open. It'll be hidden on stream." */
export function safeStartLines(report: SafeStartReport | null): string[] {
  if (!report) return [];
  const lines: string[] = [];
  for (const w of report.windows) {
    const n = Math.max(1, w.count);
    const words = WINDOW_WORDS[w.category];
    if (n === 1) lines.push((words?.one ?? "Something private is open.") + IT);
    else lines.push((words ? words.many(n) : `${n} private things are open.`) + THEY);
  }
  for (const t of report.text) {
    const words = TEXT_WORDS[t.category];
    lines.push((words?.text ?? "Something private is on screen.") + (words?.plural ? THEY : IT));
  }
  if (lines.length <= MAX_LINES) return lines;
  const rest = lines.length - (MAX_LINES - 1);
  return [...lines.slice(0, MAX_LINES - 1), `And ${rest} more things. They'll be hidden on stream too.`];
}

/** "0:42" */
export function countdownLabel(ms: number): string {
  const s = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

export interface SafeStartCopy {
  title: string;
  lines: string[];
  /** Under the lines: what happens next. */
  note: string;
  /** "Hide it" is offered (windows that can be minimized). */
  canHide: boolean;
  hideLabel: string;
  goLabel: string;
  cancelLabel: string;
}

/** Everything the prompt says, for a state and the time now. */
export function safeStartCopy(state: SafeStartState, now: number): SafeStartCopy {
  const canHide = hideableIds(state.report).length > 0;
  const holding = state.holdEndsAt !== null;
  let note: string;
  if (holding) {
    const left = countdownLabel((state.holdEndsAt ?? now) - now);
    note = `Close or minimize them and Veil goes live by itself. Going live anyway in ${left}.`;
  } else if (canHide) {
    note = "Hide it minimizes those windows, then you go live. Veil covers everything it finds either way.";
  } else {
    note = "Veil covers everything it finds either way. Close it first if you'd rather viewers didn't see a cover.";
  }
  return {
    title: holding ? "Waiting for a clean screen" : "Before you go live",
    lines: safeStartLines(state.report),
    note,
    canHide,
    hideLabel: state.phase === "hiding" ? "Hiding…" : "Hide it",
    goLabel: "Go live anyway",
    cancelLabel: "Cancel",
  };
}
