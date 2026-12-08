// Start protecting from the app, with the safe-start check first
// (`stream.safeStart`): the engine looks at what is about to be shared and,
// when something private is open, the app asks before the session starts
// (with `stream.holdUntilClean` it waits for a clean screen). The flow and
// its words are shared with the Discord mod (@shared/safeStart); the
// engine decides what's private.

import type { Params, Rect, Results } from "@shared/protocol";
import { SafeStartFlow } from "@shared/safeStart";
import type { VeilStore } from "@/store/store";

export interface StartRequest {
  sourceId: string;
  sourceName: string | null;
  displayBounds: Rect | null;
}

/** The check for a session about to start; null when it's switched off. */
export function appSafeStart(store: VeilStore, req: Pick<StartRequest, "sourceId" | "displayBounds">): SafeStartFlow | null {
  const config = store.getState().config;
  if (!config || config.stream.safeStart === false) return null;
  return new SafeStartFlow({
    hold: config.stream.holdUntilClean === true,
    check: () => store.call("safeStart.check", { sourceId: req.sourceId, displayBounds: req.displayBounds }),
    hide: async (checkId, ids) => (await store.call("safeStart.hide", { checkId, ids })).hidden,
    log: { warn: (m) => console.warn(`[veil] ${m}`) },
  });
}

export type StartOutcome = { kind: "started"; result: Results["session.start"] } | { kind: "cancelled" } | { kind: "failed" };

/**
 * Check, ask through `ask(flow)` when something private is open, then
 * `session.start`. A check that's off, slow or broken never stops the
 * start: the session covers everything either way.
 */
export async function startProtecting(store: VeilStore, req: StartRequest, ask: (flow: SafeStartFlow) => void): Promise<StartOutcome> {
  const flow = appSafeStart(store, req);
  if (flow) {
    let shown = false;
    flow.onChange((s) => {
      if (s.phase !== "asking" || shown) return;
      shown = true;
      try {
        ask(flow);
      } catch {
        flow.goLive();
      }
    });
    if ((await flow.start()) === "cancel") return { kind: "cancelled" };
  }
  const params: Params["session.start"] = {
    realSourceId: req.sourceId,
    // Monitor names are generic ("Display 1"); window titles stay out of it.
    sourceName: req.sourceName,
    displayBounds: req.displayBounds,
    context: { kind: "standalone" },
  };
  const result = await store.run("session.start", params, "Couldn't start protecting");
  return result ? { kind: "started", result } : { kind: "failed" };
}
