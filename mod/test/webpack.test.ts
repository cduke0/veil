// Webpack access and shape-based finders against a fake Discord-like module
// cache and a simulated webpack JSONP runtime.

import { describe, expect, it } from "vitest";
import { findDispatcher, resolveModules, STORE_NAMES } from "../src/renderer/discord/modules";
import {
  byCode,
  byProps,
  byStoreName,
  findAllInCache,
  findInCache,
  Finder,
  indexStores,
  isCatchAll,
  moduleCandidates,
  type ModuleCache,
} from "../src/renderer/webpack/finders";
import { collectWebpackRequires, tryGetWebpackRequire, waitForWebpackRequire, type WebpackRequire } from "../src/renderer/webpack/webpack";

class FakeStore {
  constructor(private readonly name: string) {}
  getName() {
    return this.name;
  }
  addChangeListener() {}
  removeChangeListener() {}
}

function fakeCache(): ModuleCache {
  const dispatcher = { dispatch() {}, subscribe() {}, unsubscribe() {}, addInterceptor() {}, _interceptors: [] };
  const streaming = Object.assign(new FakeStore("ApplicationStreamingStore"), { getCurrentUserActiveStream: () => null });
  return {
    "1": { exports: { Z: dispatcher } }, // ESM module with a minified export name
    "2": { exports: { default: streaming } },
    "3": { exports: new FakeStore("MediaEngineStore") }, // CJS-style
    "4": { exports: { a: 1, b: "x" } },
    "5": { exports: null },
    "6": { exports: { ZP: new FakeStore("StreamerModeStore"), ZZ: new FakeStore("ChannelStore") } },
    "7": { exports: { stopStream: function stopStream(k: string) { return `STREAM_STOP:${k}`; } } },
    "8": {
      get exports(): unknown {
        throw new Error("throwing getter");
      },
    },
  };
}

/** Like Discord's intl message tables: every property is a function, `then` included. */
function catchAll(): unknown {
  return new Proxy({}, { get: (_t, p) => () => String(p) });
}

/** A webpack runtime in miniature: replaces push with a JSONP callback. */
function bootRuntime(arr: unknown[], cache: ModuleCache): WebpackRequire {
  const req = ((id: string | number) => cache[id]?.exports) as WebpackRequire;
  req.c = cache;
  const installed = new Map<unknown, 0>();
  // Like webpack: wrap whatever push is there (another runtime's, or Array's).
  const parentPush = (arr.push as (c: unknown) => number).bind(arr);
  type Chunk = [unknown[], Record<string, unknown>, ((r: WebpackRequire) => void)?];
  const callback = (push: ((c: Chunk) => number) | null, data: Chunk) => {
    const [ids, , runtime] = data;
    if (ids.some((id) => installed.get(id) !== 0)) runtime?.(req);
    for (const id of ids) installed.set(id, 0);
    return push ? push(data) : arr.length;
  };
  for (const chunk of arr) callback(null, chunk as Chunk);
  Object.defineProperty(arr, "push", { value: callback.bind(null, parentPush), configurable: true, writable: true });
  return req;
}

describe("webpack require", () => {
  it("waits until the runtime has replaced push, then gets require and cleans up", () => {
    const host: Record<string, unknown> = {};
    expect(tryGetWebpackRequire(host)).toBeNull();
    const arr: unknown[] = [[["early"], {}]];
    host.webpackChunkdiscord_app = arr;
    expect(tryGetWebpackRequire(host)).toBeNull(); // plain Array push: not booted
    expect(arr).toHaveLength(1);
    const req = bootRuntime(arr, fakeCache());
    const got = tryGetWebpackRequire(host);
    expect(got).toBe(req);
    expect(arr).toHaveLength(1); // our chunk was popped again
    // Never redefines the global.
    expect(Object.getOwnPropertyDescriptor(host, "webpackChunkdiscord_app")?.value).toBe(arr);
  });

  it("with several runtimes on one array (as on Discord's page), returns the app's", () => {
    const host: Record<string, unknown> = {};
    const arr: unknown[] = [];
    host.webpackChunkdiscord_app = arr;
    // A small bundle boots first; the app's runtime wraps its push.
    const small: ModuleCache = { "1": { exports: { init() {} } } };
    const smallReq = bootRuntime(arr, small);
    const appReq = bootRuntime(arr, fakeCache());
    const all = collectWebpackRequires(host);
    expect(all).toHaveLength(2);
    expect(all).toContain(smallReq);
    expect(all).toContain(appReq);
    expect(tryGetWebpackRequire(host)).toBe(appReq);
    expect(arr).toHaveLength(0);
    // A finder over every runtime finds the app's modules even when the small one comes first.
    const finder = new Finder(() => [smallReq, appReq]);
    expect(findDispatcher(finder)).toBeTruthy();
    expect(finder.store(STORE_NAMES.streaming)?.getName()).toBe(STORE_NAMES.streaming);
  });

  it("polls until available or times out", async () => {
    const host: Record<string, unknown> = {};
    let t = 0;
    const queue: (() => void)[] = [];
    const p = waitForWebpackRequire(host, { timeoutMs: 1000, intervalMs: 100, now: () => t, setTimeout: (cb) => queue.push(cb) });
    for (let i = 0; i < 3; i++) {
      t += 100;
      queue.shift()!();
    }
    const arr: unknown[] = [];
    host.webpackChunkdiscord_app = arr;
    const req = bootRuntime(arr, fakeCache());
    queue.shift()!();
    await expect(p).resolves.toBe(req);

    const never = waitForWebpackRequire({}, { timeoutMs: 200, intervalMs: 100, now: () => t, setTimeout: (cb) => queue.push(cb) });
    t += 300;
    queue.shift()!();
    await expect(never).resolves.toBeNull();
  });
});

describe("finders", () => {
  it("finds by props, code and store name across export shapes", () => {
    const cache = fakeCache();
    expect(findInCache(cache, byProps("dispatch", "addInterceptor"))).toBe((cache["1"]!.exports as { Z: unknown }).Z);
    expect((findInCache(cache, byStoreName("ApplicationStreamingStore")) as FakeStore).getName()).toBe("ApplicationStreamingStore");
    expect(findInCache(cache, byStoreName("MediaEngineStore"))).toBe(cache["3"]!.exports);
    expect(findInCache(cache, byStoreName("ChannelStore"))).toBeTruthy();
    expect(typeof findInCache(cache, byCode("STREAM_STOP"))).toBe("function");
    expect(findInCache(cache, byProps("nope"))).toBeNull();
    expect(findAllInCache(cache, (m) => m instanceof FakeStore)).toHaveLength(4);
  });

  it("indexes stores in one pass", () => {
    const idx = indexStores(fakeCache());
    expect([...idx.keys()].sort()).toEqual(["ApplicationStreamingStore", "ChannelStore", "MediaEngineStore", "StreamerModeStore"]);
  });

  it("caches results and resolves Discord modules by shape", () => {
    const cache = fakeCache();
    const req = ((id: string) => cache[id]?.exports) as WebpackRequire;
    req.c = cache;
    const finder = new Finder(() => req);
    const d = findDispatcher(finder);
    expect(d).toBeTruthy();
    delete cache["1"];
    expect(findDispatcher(finder)).toBe(d); // cached
    const mods = resolveModules(finder);
    expect(mods.streaming?.getName()).toBe(STORE_NAMES.streaming);
    expect(mods.mediaEngine?.getName()).toBe(STORE_NAMES.mediaEngine);
    expect(mods.users).toBeNull();
  });

  it("tells catch-all Proxies from modules", () => {
    expect(isCatchAll(catchAll())).toBe(true);
    expect(isCatchAll(new Proxy({}, { get: () => { throw new Error("no"); } }))).toBe(true);
    expect(isCatchAll({ dispatch() {} })).toBe(false);
    expect(isCatchAll(function f() {})).toBe(false);
    expect(isCatchAll(new FakeStore("UserStore"))).toBe(false);
    // Another mod's forwarding Proxy is a real module.
    expect(isCatchAll(new Proxy({ a: 1 }, { get: (t, p) => Reflect.get(t, p) }))).toBe(false);
    expect(isCatchAll(null)).toBe(false);
    expect(isCatchAll("x")).toBe(false);
  });

  it("skips catch-all Proxies, which pass any shape test", () => {
    const cache: ModuleCache = { ...fakeCache(), "0": { exports: catchAll() }, "9": { exports: { t: catchAll() } } };
    expect([...moduleCandidates(cache)].some(isCatchAll)).toBe(false);
    expect(findInCache(cache, byProps("dispatch", "subscribe", "unsubscribe", "addInterceptor"))).toBe((cache["1"]!.exports as { Z: unknown }).Z);
    expect([...indexStores(cache).keys()].sort()).toEqual(["ApplicationStreamingStore", "ChannelStore", "MediaEngineStore", "StreamerModeStore"]);
  });

  it("waitFor settles with a catch-all ahead of the dispatcher, and never resolves with one", async () => {
    const cache: ModuleCache = { ...fakeCache(), "0": { exports: catchAll() } };
    const req = ((id: string) => cache[id]?.exports) as WebpackRequire;
    req.c = cache;
    await expect(new Finder(() => req).waitFor(() => findDispatcher(new Finder(() => req)), 1_000)).resolves.toBe(
      (cache["1"]!.exports as { Z: unknown }).Z,
    );
    const queue: (() => void)[] = [];
    let t = 0;
    const finder = new Finder(() => req, { setTimeout: (cb) => queue.push(cb), now: () => t });
    const p = finder.waitFor(() => catchAll(), 200);
    t += 300;
    queue.shift()!();
    await expect(p).resolves.toBeNull();
  });

  it("waitFor retries with backoff until found", async () => {
    const cache: ModuleCache = {};
    const req = ((id: string) => cache[id]?.exports) as WebpackRequire;
    req.c = cache;
    const queue: (() => void)[] = [];
    let t = 0;
    const finder = new Finder(() => req, { setTimeout: (cb) => queue.push(cb), now: () => t });
    const p = finder.waitFor(() => finder.store("UserStore"), 10_000);
    t += 100;
    queue.shift()!();
    cache["9"] = { exports: new FakeStore("UserStore") };
    t += 200;
    queue.shift()!();
    await expect(p).resolves.toBeInstanceOf(FakeStore);
  });
});
