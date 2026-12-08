// Shape-based search of webpack's module cache. Discord internals are found by
// what they look like (props, code, store names), never by minified export
// names or module ids, which change every build.

import type { ModuleRecord, WebpackRequire } from "./webpack";

export type Filter = (m: unknown) => boolean;
export type ModuleCache = Record<string | number, ModuleRecord | undefined>;

function isObjOrFn(m: unknown): m is Record<string, unknown> {
  return (typeof m === "object" && m !== null) || typeof m === "function";
}

function get(m: Record<string, unknown>, key: string): unknown {
  try {
    return m[key];
  } catch {
    return undefined;
  }
}

/** Objects/functions that have every one of `props`. */
export function byProps(...props: string[]): Filter {
  return (m) => isObjOrFn(m) && props.every((p) => get(m, p) !== undefined);
}

const sourceCache = new WeakMap<object, string>();
export function fnSource(fn: unknown): string {
  if (typeof fn !== "function") return "";
  let s = sourceCache.get(fn);
  if (s === undefined) {
    try {
      s = Function.prototype.toString.call(fn);
    } catch {
      s = "";
    }
    sourceCache.set(fn, s);
  }
  return s;
}

/** Functions whose source contains every needle. */
export function byCode(...needles: string[]): Filter {
  return (m) => typeof m === "function" && needles.every((n) => fnSource(m).includes(n));
}

export interface FluxStore {
  getName(): string;
  addChangeListener(cb: () => void): void;
  removeChangeListener(cb: () => void): void;
}

export function isStore(m: unknown): m is FluxStore {
  return (
    typeof m === "object" &&
    m !== null &&
    typeof get(m as Record<string, unknown>, "getName") === "function" &&
    typeof get(m as Record<string, unknown>, "addChangeListener") === "function"
  );
}

export function storeName(m: FluxStore): string | null {
  try {
    const n = m.getName();
    return typeof n === "string" ? n : null;
  } catch {
    return null;
  }
}

export function byStoreName(name: string): Filter {
  return (m) => isStore(m) && storeName(m) === name;
}

const MAX_NAMED_EXPORTS = 64;

const CATCH_ALL_PROBE = Symbol("veil.catchAll");

/**
 * Proxies that answer every property, like Discord's intl message tables.
 * They pass any shape test, and since they answer `then` too, a promise
 * resolved with one takes it for a thenable and never settles. A real module
 * has nothing under a symbol only Veil knows.
 */
export function isCatchAll(v: unknown): boolean {
  if (!isObjOrFn(v)) return false;
  try {
    return (v as Record<symbol, unknown>)[CATCH_ALL_PROBE] !== undefined;
  } catch {
    return true;
  }
}

/**
 * Every value a module exports that's worth testing: the exports object
 * itself, `default`, and each named export (ESM modules export minified names).
 */
export function* moduleCandidates(cache: ModuleCache | null | undefined): Generator<unknown> {
  if (!cache) return;
  let ids: string[];
  try {
    ids = Object.keys(cache);
  } catch {
    return;
  }
  for (const id of ids) {
    let ex: unknown;
    try {
      ex = cache[id]?.exports;
    } catch {
      continue;
    }
    if (!isObjOrFn(ex) || isCatchAll(ex)) continue;
    if (typeof window !== "undefined" && ((ex as unknown) === window || (ex as unknown) === document)) continue;
    yield ex;
    let keys: string[];
    try {
      keys = Object.keys(ex);
    } catch {
      continue;
    }
    if (keys.length > MAX_NAMED_EXPORTS) continue;
    for (const k of keys) {
      const v = get(ex, k);
      if (v !== ex && isObjOrFn(v) && !isCatchAll(v)) yield v;
    }
  }
}

function safeTest(filter: Filter, m: unknown): boolean {
  try {
    return filter(m);
  } catch {
    return false;
  }
}

export function findInCache(cache: ModuleCache | null | undefined, filter: Filter): unknown {
  for (const m of moduleCandidates(cache)) if (safeTest(filter, m)) return m;
  return null;
}

export function findAllInCache(cache: ModuleCache | null | undefined, filter: Filter): unknown[] {
  const out: unknown[] = [];
  const seen = new Set<unknown>();
  for (const m of moduleCandidates(cache)) {
    if (!seen.has(m) && safeTest(filter, m)) {
      seen.add(m);
      out.push(m);
    }
  }
  return out;
}

/** One pass over the cache: every Flux store by getName(). */
export function indexStores(cache: ModuleCache | null | undefined): Map<string, FluxStore> {
  const out = new Map<string, FluxStore>();
  for (const m of moduleCandidates(cache)) {
    if (!isStore(m)) continue;
    const n = storeName(m);
    if (n && !out.has(n)) out.set(n, m);
  }
  return out;
}

/** Where a Finder gets webpack from: one require, several (every runtime on the page), or none yet. */
export type RequireSource = () => WebpackRequire | readonly WebpackRequire[] | null;

export interface FinderOptions {
  setTimeout?: (cb: () => void, ms: number) => unknown;
  now?: () => number;
}

/**
 * Cached finders over late-bound webpack requires, with async waitFor. With
 * several runtimes, every module cache is searched, biggest first.
 */
export class Finder {
  private cache = new Map<string, unknown>();
  private stores: Map<string, FluxStore> | null = null;
  private readonly st: (cb: () => void, ms: number) => unknown;
  private readonly now: () => number;

  constructor(
    private readonly req: RequireSource,
    opts: FinderOptions = {},
  ) {
    this.st = opts.setTimeout ?? ((cb, ms) => setTimeout(cb, ms));
    this.now = opts.now ?? (() => Date.now());
  }

  /** Every distinct module cache, biggest first. */
  private moduleCaches(): ModuleCache[] {
    let source: ReturnType<RequireSource>;
    try {
      source = this.req();
    } catch {
      return [];
    }
    const reqs: readonly (WebpackRequire | null | undefined)[] = Array.isArray(source) ? source : [source as WebpackRequire | null];
    const caches: { c: ModuleCache; n: number }[] = [];
    for (const r of reqs) {
      let c: ModuleCache | undefined;
      try {
        c = r?.c;
      } catch {
        continue;
      }
      if (!c || typeof c !== "object" || caches.some((x) => x.c === c)) continue;
      let n = 0;
      try {
        n = Object.keys(c).length;
      } catch {
        // unreadable cache: search it last
      }
      caches.push({ c, n });
    }
    return caches.sort((a, b) => b.n - a.n).map((x) => x.c);
  }

  /** First match for `filter`, remembered under `key` once found. */
  find<T = unknown>(key: string, filter: Filter): T | null {
    if (this.cache.has(key)) return this.cache.get(key) as T;
    for (const c of this.moduleCaches()) {
      const found = findInCache(c, filter);
      if (found !== null) {
        this.cache.set(key, found);
        return found as T;
      }
    }
    return null;
  }

  store<T extends FluxStore = FluxStore>(name: string): T | null {
    const key = `store:${name}`;
    if (this.cache.has(key)) return this.cache.get(key) as T;
    if (!this.stores || !this.stores.has(name)) {
      const merged = new Map<string, FluxStore>();
      for (const c of this.moduleCaches()) {
        for (const [n, st] of indexStores(c)) if (!merged.has(n)) merged.set(n, st);
      }
      this.stores = merged;
    }
    const s = this.stores.get(name) ?? null;
    if (s) this.cache.set(key, s);
    return s as T | null;
  }

  /**
   * Retry `lookup` with backoff (100 ms .. 2 s) until it returns non-null or
   * the timeout passes. A catch-all never counts as found: resolving with one
   * would leave the promise pending forever.
   */
  waitFor<T>(lookup: () => T | null, timeoutMs: number): Promise<T | null> {
    const deadline = this.now() + timeoutMs;
    let delay = 100;
    return new Promise((resolve) => {
      const tick = () => {
        let v: T | null = null;
        try {
          v = lookup();
        } catch {
          v = null;
        }
        if (v !== null && v !== undefined && !isCatchAll(v)) return resolve(v);
        if (this.now() >= deadline) return resolve(null);
        this.st(tick, delay);
        delay = Math.min(2000, delay * 2);
      };
      tick();
    });
  }

  /** Forget cached results (e.g. after a module was found to be stale). */
  invalidate(key?: string): void {
    if (key) this.cache.delete(key);
    else {
      this.cache.clear();
      this.stores = null;
    }
  }
}
