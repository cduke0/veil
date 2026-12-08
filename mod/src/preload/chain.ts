// Loading the preload Veil replaced. Unsandboxed (Discord's main window):
// a plain `require`. Sandboxed: `require` can't load files, so the main
// process sends the source and we run it with the sandbox's own `require`,
// which is all a sandboxed preload can use anyway.

import { decodePrevPreloadArg, samePath } from "@shared/chain";
import type { PreloadInit } from "@shared/bridge";

export function resolvePreviousPreload(
  init: PreloadInit | null,
  argv: readonly string[],
  ownPath: string | null,
): string | null {
  const prev = init?.previousPreload ?? decodePrevPreloadArg(argv);
  if (!prev) return null;
  // Never chain to ourselves (would recurse).
  if (ownPath && samePath(prev, ownPath)) return null;
  return prev;
}

export interface ChainEnv {
  sandboxed: boolean;
  require: (id: string) => unknown;
  /** Source text for sandboxed chaining (PreloadInit.previousPreloadSource). */
  source: string | null;
  /** Extra wrapper arguments a sandboxed preload expects. */
  globals?: Record<string, unknown>;
}

/**
 * Run the previous preload. Errors thrown by that preload propagate exactly
 * as they would without Veil; only a missing sandbox source is reported.
 */
export function runPreviousPreload(path: string, env: ChainEnv): "required" | "evaluated" | "unavailable" {
  if (!env.sandboxed) {
    env.require(path);
    return "required";
  }
  if (env.source === null) return "unavailable";
  const names = ["require", "module", "exports", "__filename", "__dirname", ...Object.keys(env.globals ?? {})];
  const mod = { exports: {} as unknown };
  const dir = path.replace(/[\\/][^\\/]*$/, "");
  const url = `file:///${path.replace(/\\/g, "/").replace(/^\/+/, "")}`;
  // eslint-disable-next-line @typescript-eslint/no-implied-eval
  const fn = new Function(...names, `${env.source}\n//# sourceURL=${url}`) as (...a: unknown[]) => void;
  fn(env.require, mod, mod.exports, path, dir, ...Object.values(env.globals ?? {}));
  return "evaluated";
}
