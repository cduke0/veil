// Post-start verification: after Discord starts a protected stream, prove the
// source it is actually capturing is Veil's output window. Evidence comes from
// the streaming stores' source getters and from the wrapped media-engine
// setters. A different id, or no evidence at all, stops the stream.

import { findSourceIds, isSourceId, sameSource } from "./actions";
import { methodNames } from "./mediaEngine";

/** Zero-argument getters that may describe the active capture source. */
export const SOURCE_GETTER_RE = /^get\w*(?:GoLiveSource|DesktopSource|StreamerActiveStreamMetadata|ActiveStreamSource|StreamSource|CaptureSource)\w*$/i;

export function sourceGetterNames(store: object | null | undefined): string[] {
  if (!store) return [];
  return methodNames(store).filter((n) => {
    if (!SOURCE_GETTER_RE.test(n)) return false;
    try {
      const fn = (store as Record<string, unknown>)[n];
      return typeof fn === "function" && (fn as (...a: unknown[]) => unknown).length === 0;
    } catch {
      return false;
    }
  });
}

/** Source ids the stores currently report (deduplicated). */
export function collectStoreSourceIds(stores: readonly (object | null | undefined)[]): string[] {
  const out = new Set<string>();
  for (const store of stores) {
    if (!store) continue;
    for (const name of sourceGetterNames(store)) {
      let v: unknown;
      try {
        v = (store as Record<string, () => unknown>)[name]!();
      } catch {
        continue;
      }
      if (isSourceId(v)) out.add(v);
      else for (const r of findSourceIds(v, { contextAtRoot: true, maxDepth: 4 })) out.add(r.value);
    }
  }
  return [...out];
}

export type Verdict = "ok" | "mismatch" | "unproven";

export function verdict(observed: readonly string[], outputId: string | null): Verdict {
  if (!outputId) return "unproven";
  if (observed.length === 0) return "unproven";
  return observed.every((id) => sameSource(id, outputId)) ? "ok" : "mismatch";
}

/** Can this build be verified at all? (self-test check "stream_verify") */
export function canVerify(stores: readonly (object | null | undefined)[], settersWrapped: number): boolean {
  return settersWrapped > 0 || stores.some((s) => sourceGetterNames(s).length > 0);
}
