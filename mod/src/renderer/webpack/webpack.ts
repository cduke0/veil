// Getting Discord's webpack (rspack) require without touching the global.
//
// Discord's bundles register themselves with
//   (self.webpackChunkdiscord_app ||= []).push([chunkIds, modules, runtime?])
// Once a webpack runtime has booted, `push` is replaced by its JSONP
// callback, which calls a chunk's `runtime(__webpack_require__)`. We push a
// tiny chunk with a unique id to receive that require, then pop it again.
// Several runtimes share the array (each wraps the last one's push), so every
// one of them answers; the app's own is the one with the most modules.
// We never defineProperty the global: Vencord does, and two definitions fight.

export interface ModuleRecord {
  exports?: unknown;
}

export interface WebpackRequire {
  (id: string | number): unknown;
  /** module cache: id -> { exports } */
  c?: Record<string | number, ModuleRecord | undefined>;
  /** module factories */
  m?: Record<string | number, unknown>;
}

export const CHUNK_GLOBAL = "webpackChunkdiscord_app";

type ChunkEntry = [unknown[], Record<string, unknown>, ((r: WebpackRequire) => void)?];

/**
 * Every webpack runtime currently sharing the chunk array, in the order their
 * callbacks ran (the last-loaded runtime first). Discord's page runs several:
 * the app itself plus small separate bundles (Sentry, fast-connect, a wasm
 * loader). Each one wraps the previous runtime's `push`, so a pushed chunk's
 * runtime callback runs once per runtime. Empty until a runtime has booted.
 * Never throws.
 */
export function collectWebpackRequires(host: object, globalName = CHUNK_GLOBAL): WebpackRequire[] {
  let arr: unknown;
  try {
    arr = (host as Record<string, unknown>)[globalName];
  } catch {
    return [];
  }
  if (!Array.isArray(arr)) return [];
  // Before the runtime boots, push is the plain Array push: a chunk pushed now
  // would only run later, and popping it would lose it. Wait instead.
  if (arr.push === Array.prototype.push) return [];
  const found: WebpackRequire[] = [];
  const id = Symbol("veil");
  const chunk: ChunkEntry = [[id], {}, (r) => {
    if (typeof r === "function" && !found.includes(r)) found.push(r);
  }];
  try {
    arr.push(chunk);
  } catch {
    // keep whatever runtimes already answered
  }
  try {
    if (arr[arr.length - 1] === chunk) arr.pop();
  } catch {
    // leaving our empty chunk in the array is harmless
  }
  return found;
}

/** How many modules a runtime knows (factories, else cached). 0 on any failure. */
export function moduleCount(req: WebpackRequire): number {
  try {
    const table = req.m ?? req.c;
    return table && typeof table === "object" ? Object.keys(table).length : 0;
  } catch {
    return 0;
  }
}

/** Runtimes ordered biggest bundle first: the app's own runtime leads. */
export function largestFirst(reqs: readonly WebpackRequire[]): WebpackRequire[] {
  return reqs
    .map((r) => ({ r, n: moduleCount(r) }))
    .sort((a, b) => b.n - a.n)
    .map((x) => x.r);
}

/**
 * The app's webpack require (the runtime with the most modules) if any runtime
 * is up, else null. Never throws.
 */
export function tryGetWebpackRequire(host: object, globalName = CHUNK_GLOBAL): WebpackRequire | null {
  return largestFirst(collectWebpackRequires(host, globalName))[0] ?? null;
}

export interface WaitOptions {
  timeoutMs: number;
  intervalMs?: number;
  globalName?: string;
  setTimeout?: (cb: () => void, ms: number) => unknown;
  now?: () => number;
}

/** Poll until webpack's require is available or the timeout passes (resolves null). */
export function waitForWebpackRequire(host: object, opts: WaitOptions): Promise<WebpackRequire | null> {
  const st = opts.setTimeout ?? ((cb: () => void, ms: number) => setTimeout(cb, ms));
  const now = opts.now ?? (() => Date.now());
  const interval = opts.intervalMs ?? 50;
  const deadline = now() + opts.timeoutMs;
  return new Promise((resolve) => {
    const tick = () => {
      const req = tryGetWebpackRequire(host, opts.globalName);
      if (req) return resolve(req);
      if (now() >= deadline) return resolve(null);
      st(tick, interval);
    };
    tick();
  });
}
