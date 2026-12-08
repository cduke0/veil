// The safe-start flow (shared by the Veil app and the Discord mod) and its
// words. Timers are a manual clock; the engine is a fake.

import { describe, expect, it } from "vitest";
import type { SafeStartReport } from "@shared/protocol";
import {
  countdownLabel,
  hideableIds,
  HIDE_TIMEOUT_MS,
  HOLD_MAX_MS,
  HOLD_RECHECK_MS,
  MAX_LINES,
  SAFE_START_CHECK_TIMEOUT_MS,
  SafeStartFlow,
  safeStartCopy,
  safeStartLines,
  type SafeStartFlowDeps,
} from "@shared/safeStart";

class ManualClock {
  t = 1_000_000;
  private next = 1;
  private timers = new Map<number, { at: number; cb: () => void }>();
  setTimeout = (cb: () => void, ms: number): unknown => {
    const id = this.next++;
    this.timers.set(id, { at: this.t + ms, cb });
    return id;
  };
  clearTimeout = (h: unknown): void => {
    this.timers.delete(h as number);
  };
  now = () => this.t;
  get pending(): number {
    return this.timers.size;
  }
  /** Move time on, running every timer that comes due (in order), with promises settled between. */
  async advance(ms: number): Promise<void> {
    const end = this.t + ms;
    for (;;) {
      await settle();
      const due = [...this.timers.entries()].filter(([, v]) => v.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      this.timers.delete(due[0]);
      this.t = Math.max(this.t, due[1].at);
      due[1].cb();
    }
    this.t = end;
    await settle();
  }
}

async function settle(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve();
}

const clean = (): SafeStartReport => ({ checkId: "c-clean", clean: true, complete: true, windows: [], text: [] });

const found = (checkId = "c1"): SafeStartReport => ({
  checkId,
  clean: false,
  complete: true,
  windows: [{ category: "password_manager", count: 1, ids: ["w-a"] }],
  text: [{ category: "api_key", count: 1 }],
});

function setup(opts: { hold?: boolean; reports?: (SafeStartReport | Error | "never")[]; hide?: () => Promise<number> } = {}) {
  const clock = new ManualClock();
  const reports = [...(opts.reports ?? [found()])];
  const checks: number[] = [];
  const hides: { checkId: string; ids: string[] }[] = [];
  const deps: SafeStartFlowDeps = {
    hold: opts.hold ?? false,
    check: () => {
      checks.push(clock.t);
      const next = reports.length > 1 ? reports.shift()! : reports[0]!;
      if (next === "never") return new Promise(() => {});
      if (next instanceof Error) return Promise.reject(next);
      return Promise.resolve(next);
    },
    hide: (checkId, ids) => {
      hides.push({ checkId, ids });
      return opts.hide ? opts.hide() : Promise.resolve(ids.length);
    },
    now: clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
  };
  const flow = new SafeStartFlow(deps);
  const phases: string[] = [];
  flow.onChange((s) => phases.push(s.phase));
  let outcome: string | null = null;
  void flow.start().then((o) => (outcome = o));
  return { flow, clock, checks, hides, phases, outcome: () => outcome };
}

describe("safe-start flow", () => {
  it("a clean screen goes live without asking", async () => {
    const t = setup({ reports: [clean()] });
    await t.clock.advance(0);
    expect(t.outcome()).toBe("go");
    expect(t.phases).toEqual(["done"]);
  });

  it("a check that fails, times out or answers nonsense goes live (protected anyway)", async () => {
    for (const r of [new Error("unknown_method"), "never" as const, { nonsense: true } as unknown as SafeStartReport]) {
      const t = setup({ reports: [r] });
      await t.clock.advance(SAFE_START_CHECK_TIMEOUT_MS - 1);
      if (r === "never") {
        expect(t.outcome()).toBeNull();
        await t.clock.advance(1);
      }
      expect(t.outcome()).toBe("go");
      expect(t.phases).not.toContain("asking");
      expect(t.clock.pending).toBe(0);
    }
  });

  it("findings ask; go live anyway goes, cancel doesn't", async () => {
    const t = setup();
    await t.clock.advance(0);
    expect(t.flow.state.phase).toBe("asking");
    expect(t.flow.state.report?.windows[0]?.category).toBe("password_manager");
    expect(t.flow.state.holdEndsAt).toBeNull();
    // Without hold nothing else happens however long it waits: the user decides.
    await t.clock.advance(10 * HOLD_MAX_MS);
    expect(t.outcome()).toBeNull();
    expect(t.checks).toHaveLength(1);
    t.flow.goLive();
    await settle();
    expect(t.outcome()).toBe("go");

    const u = setup();
    await u.clock.advance(0);
    u.flow.cancel();
    u.flow.goLive(); // too late: it's over
    await settle();
    expect(u.outcome()).toBe("cancel");
  });

  it("Hide it minimizes the windows found, then goes live", async () => {
    const t = setup();
    await t.clock.advance(0);
    t.flow.hide();
    expect(t.flow.state.phase).toBe("hiding");
    await t.clock.advance(0);
    expect(t.hides).toEqual([{ checkId: "c1", ids: ["w-a"] }]);
    expect(t.outcome()).toBe("go");
  });

  it("a Hide it that fails or hangs still goes live", async () => {
    const t = setup({ hide: () => Promise.reject(new Error("bad_request")) });
    await t.clock.advance(0);
    t.flow.hide();
    await t.clock.advance(0);
    expect(t.outcome()).toBe("go");

    const u = setup({ hide: () => new Promise(() => {}) });
    await u.clock.advance(0);
    u.flow.hide();
    await u.clock.advance(HIDE_TIMEOUT_MS);
    expect(u.outcome()).toBe("go");
  });

  it("Hide it does nothing when there's nothing to minimize", async () => {
    const report = found();
    report.windows = [];
    const t = setup({ reports: [report] });
    await t.clock.advance(0);
    expect(hideableIds(t.flow.state.report)).toEqual([]);
    t.flow.hide();
    expect(t.flow.state.phase).toBe("asking");
    expect(t.hides).toHaveLength(0);
  });

  it("hold until clean: checks again until the screen is clean, then goes live by itself", async () => {
    const t = setup({ hold: true, reports: [found("c1"), found("c2"), clean()] });
    await t.clock.advance(0);
    expect(t.flow.state.phase).toBe("asking");
    expect(t.flow.state.holdEndsAt).toBe(t.clock.t + HOLD_MAX_MS);
    await t.clock.advance(HOLD_RECHECK_MS);
    expect(t.checks).toHaveLength(2);
    expect(t.flow.state.report?.checkId).toBe("c2");
    expect(t.outcome()).toBeNull();
    await t.clock.advance(HOLD_RECHECK_MS);
    expect(t.checks).toHaveLength(3);
    expect(t.outcome()).toBe("go");
    expect(t.clock.pending).toBe(0);
  });

  it("hold until clean never holds longer than its countdown, and keeps one recheck going", async () => {
    const t = setup({ hold: true, reports: [found(), found(), new Error("busy"), found()] });
    await t.clock.advance(0);
    await t.clock.advance(HOLD_MAX_MS - 1);
    expect(t.outcome()).toBeNull();
    // One look every couple of seconds, failures included, never piling up.
    const expected = Math.floor((HOLD_MAX_MS - 1) / HOLD_RECHECK_MS) + 1;
    expect(t.checks.length).toBe(expected);
    await t.clock.advance(1);
    expect(t.outcome()).toBe("go");
    expect(t.clock.pending).toBe(0);
  });

  it("hold until clean: Hide it checks again at once", async () => {
    const t = setup({ hold: true, reports: [found("c1"), clean()] });
    await t.clock.advance(0);
    t.flow.hide();
    await t.clock.advance(0);
    expect(t.hides).toEqual([{ checkId: "c1", ids: ["w-a"] }]);
    expect(t.checks).toHaveLength(2);
    expect(t.outcome()).toBe("go");
  });

  it("hold until clean: cancel stops it, and nothing runs afterwards", async () => {
    const t = setup({ hold: true });
    await t.clock.advance(0);
    t.flow.cancel();
    await settle();
    expect(t.outcome()).toBe("cancel");
    expect(t.clock.pending).toBe(0);
    await t.clock.advance(HOLD_MAX_MS * 2);
    expect(t.checks).toHaveLength(1);
  });

  it("a broken listener doesn't stop a start", async () => {
    const t = setup({ reports: [clean()] });
    t.flow.onChange(() => {
      throw new Error("listener");
    });
    await t.clock.advance(0);
    expect(t.outcome()).toBe("go");
  });
});

describe("safe-start words", () => {
  it("one plain sentence per kind, never what was found", () => {
    expect(safeStartLines(found())).toEqual([
      "Your password manager is open. It'll be hidden on stream.",
      "A key or token is on screen. It'll be hidden on stream.",
    ]);
    const many: SafeStartReport = {
      ...found(),
      windows: [
        { category: "chat_messages", count: 2, ids: [] },
        { category: "banking_site", count: 1, ids: ["x"] },
      ],
      text: [{ category: "payment_card", count: 3 }],
    };
    expect(safeStartLines(many)).toEqual([
      "2 chat apps are open. They'll be hidden on stream.",
      "A banking page is open. It'll be hidden on stream.",
      "Card details are on screen. They'll be hidden on stream.",
    ]);
  });

  it("kinds it has no words for still get a sentence", () => {
    const r: SafeStartReport = {
      ...found(),
      windows: [{ category: "discord_dms", count: 1, ids: [] }],
      text: [{ category: "email", count: 1 }],
    };
    expect(safeStartLines(r)).toEqual([
      "Something private is open. It'll be hidden on stream.",
      "Something private is on screen. It'll be hidden on stream.",
    ]);
  });

  it("long lists are summed up", () => {
    const r: SafeStartReport = {
      ...found(),
      windows: [],
      text: (["seed_phrase", "private_key", "api_key", "password", "recovery_code", "payment_card", "bank_account"] as const).map((category) => ({
        category,
        count: 1,
      })),
    };
    const lines = safeStartLines(r);
    expect(lines).toHaveLength(MAX_LINES);
    expect(lines.at(-1)).toBe("And 3 more things. They'll be hidden on stream too.");
  });

  it("the prompt's copy follows the state", () => {
    const asking = { phase: "asking" as const, report: found(), holdEndsAt: null, outcome: null };
    const c = safeStartCopy(asking, 0);
    expect(c.title).toBe("Before you go live");
    expect(c.canHide).toBe(true);
    expect(c.hideLabel).toBe("Hide it");
    expect(c.goLabel).toBe("Go live anyway");
    expect(c.note).toContain("Hide it minimizes those windows");
    expect(safeStartCopy({ ...asking, phase: "hiding" }, 0).hideLabel).toBe("Hiding…");
    const noWindows = safeStartCopy({ ...asking, report: { ...found(), windows: [] } }, 0);
    expect(noWindows.canHide).toBe(false);
    const holding = safeStartCopy({ ...asking, holdEndsAt: 42_000 }, 0);
    expect(holding.title).toBe("Waiting for a clean screen");
    expect(holding.note).toBe("Close or minimize them and Veil goes live by itself. Going live anyway in 0:42.");
  });

  it("countdown labels", () => {
    expect(countdownLabel(60_000)).toBe("1:00");
    expect(countdownLabel(59_001)).toBe("1:00");
    expect(countdownLabel(5_000)).toBe("0:05");
    expect(countdownLabel(-10)).toBe("0:00");
  });
});
