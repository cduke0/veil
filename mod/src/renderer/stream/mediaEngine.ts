// Defense in depth: wrap the media engine's desktop / Go Live source setters
// (found by name shape on the object MediaEngineStore.getMediaEngine()
// returns) so a source id that isn't Veil's output is swapped even if it got
// past the Flux interceptor. This wraps methods on one object instance; it
// never patches webpack module code.

import { findSourceIdsInArgs, findUnknownSources, getAt, sameFormatAs, sameSource, type SourceRef } from "./actions";

export const SETTER_NAME_RE = /^set\w*(?:GoLive|Desktop|Screen|Capture)\w*Source$/i;
const WRAPPED = Symbol.for("veil.wrappedSetter");

export type SetterDecision =
  | { kind: "pass" }
  | { kind: "swap"; to: string }
  /** Don't call the original at all (fail closed: no capture beats raw capture). */
  | { kind: "drop" };

export interface SetterHooks {
  decide(ids: string[], method: string): SetterDecision;
  /** A capture source Veil can't identify: "drop" (fail closed) or "pass". */
  decideUnknown?(method: string): SetterDecision["kind"];
  /** Every observed call with ids (after the decision): for post-start verification. */
  observe?(ids: string[], method: string, decision: SetterDecision["kind"]): void;
  /**
   * A call let through unchanged (decision "pass") with these source ids,
   * right before Discord's method runs. May adjust other fields of `args` in
   * place (the stream's sound source), never the source ids.
   */
  adjust?(args: unknown[], ids: string[], method: string): void;
  log?: { warn(m: string, e?: unknown): void };
}

/** Function-valued property names on obj and its prototype chain (not Object.prototype). */
export function methodNames(obj: object): string[] {
  const names = new Set<string>();
  let cur: object | null = obj;
  for (let depth = 0; cur && cur !== Object.prototype && depth < 8; depth++) {
    for (const n of Object.getOwnPropertyNames(cur)) {
      if (n === "constructor") continue;
      try {
        const d = Object.getOwnPropertyDescriptor(cur, n);
        if (d && typeof d.value === "function") names.add(n);
      } catch {
        // ignore
      }
    }
    cur = Object.getPrototypeOf(cur) as object | null;
  }
  return [...names];
}

function writeArg(args: unknown[], ref: SourceRef, value: string): void {
  if (ref.path.length === 1) {
    args[ref.path[0] as number] = value;
    return;
  }
  const parent = getAt(args, ref.path.slice(0, -1));
  if (parent && typeof parent === "object") {
    (parent as Record<string | number, unknown>)[ref.path[ref.path.length - 1]!] = value;
  }
}

/** Wrap every matching setter on `target`. Returns the names now wrapped (idempotent). */
export function wrapSourceSetters(target: object, hooks: SetterHooks): string[] {
  const wrapped: string[] = [];
  for (const name of methodNames(target)) {
    if (!SETTER_NAME_RE.test(name)) continue;
    let orig: unknown;
    try {
      orig = (target as Record<string, unknown>)[name];
    } catch {
      continue;
    }
    if (typeof orig !== "function") continue;
    if ((orig as { [WRAPPED]?: unknown })[WRAPPED]) {
      wrapped.push(name);
      continue;
    }
    const original = orig as (...a: unknown[]) => unknown;
    const wrapper = function (this: unknown, ...args: unknown[]): unknown {
      let decision: SetterDecision = { kind: "pass" };
      try {
        const refs = findSourceIdsInArgs(args);
        const unknown = args.some((a) => typeof a === "object" && a !== null && findUnknownSources(a, { contextAtRoot: true }).length > 0);
        if (unknown) {
          const kind = hooks.decideUnknown?.(name) ?? "pass";
          decision = kind === "drop" ? { kind: "drop" } : { kind: "pass" };
        } else if (refs.length > 0) {
          const ids = refs.map((r) => r.value);
          decision = hooks.decide(ids, name);
          if (decision.kind === "swap") {
            const to = decision.to;
            const written: string[] = [];
            for (const r of refs) {
              const value = sameFormatAs(to, r.value);
              if (!sameSource(r.value, to) || r.value !== value) writeArg(args, r, value);
              written.push(value);
            }
            hooks.observe?.(written, name, "swap");
          } else {
            hooks.observe?.(ids, name, decision.kind);
            if (decision.kind === "pass") hooks.adjust?.(args, ids, name);
          }
        }
      } catch (e) {
        hooks.log?.warn("source setter guard failed", e);
      }
      if (decision.kind === "drop") return undefined;
      return original.apply(this, args);
    };
    Object.defineProperty(wrapper, WRAPPED, { value: original });
    Object.defineProperty(wrapper, "name", { value: name, configurable: true });
    try {
      Object.defineProperty(target, name, { value: wrapper, configurable: true, writable: true, enumerable: false });
      wrapped.push(name);
    } catch (e) {
      hooks.log?.warn("could not wrap a source setter", e);
    }
  }
  return wrapped;
}
