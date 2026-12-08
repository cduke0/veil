// Preload chaining with other mods, simulated: a fake Electron BrowserWindow,
// "asar-shim" and "index.js line" mods that patch the way such mods do
// (subclass + env var), and Veil's patch in either order.

import { describe, expect, it } from "vitest";
import { decodePrevPreloadArg, encodePrevPreloadArg, PREV_PRELOAD_SWITCH, samePath } from "@shared/chain";
import type { PreloadInit } from "@shared/bridge";
import {
  createVeilBrowserWindow,
  currentBrowserWindow,
  prepareWindowOptions,
  replaceElectronExport,
  type WindowCtor,
  type WindowRecord,
} from "../src/main/patch";
import { resolvePreviousPreload, runPreviousPreload } from "../src/preload/chain";

type Opts = { title?: string; webPreferences?: { preload?: string; additionalArguments?: string[]; sandbox?: boolean } };

const DISCORD_PRELOAD = "C:\\Discord\\app-1.0.0\\modules\\core.asar\\app\\mainScreenPreload.js";
const VEIL_PRELOAD = "C:\\Veil\\app\\mod\\preload.js";
const SHIM_PRELOAD = "C:\\ShimMod\\dist\\preload.js";
const LINE_PRELOAD = "C:\\LineMod\\preload.js";

let nextId = 1;
/** Stand-in for Electron's BrowserWindow: records the options it was built with. */
class FakeElectronWindow {
  static instances: FakeElectronWindow[] = [];
  static getAllWindows() {
    return FakeElectronWindow.instances;
  }
  readonly options: Opts | undefined;
  readonly webContents: { id: number; once: (e: string, cb: () => void) => void; destroy: () => void };
  constructor(options?: Opts) {
    this.options = options;
    const handlers: (() => void)[] = [];
    this.webContents = {
      id: nextId++,
      once: (_e, cb) => handlers.push(cb),
      destroy: () => handlers.forEach((h) => h()),
    };
    FakeElectronWindow.instances.push(this);
  }
}

/** A mod that keeps "the previous preload" in a shared env var (as asar-shim mods and BD do). */
function envMod(Base: WindowCtor, ownPreload: string, env: Record<string, string | undefined>): WindowCtor {
  return class extends (Base as new (o?: Opts) => object) {
    constructor(o?: Opts) {
      if (!o?.webPreferences?.preload || !o.title) {
        super(o);
        return;
      }
      env.DISCORD_PRELOAD = o.webPreferences.preload;
      o.webPreferences.preload = ownPreload;
      super(o);
    }
  } as unknown as WindowCtor;
}

function veil(Base: WindowCtor, registry: Map<number, WindowRecord>) {
  return createVeilBrowserWindow(Base, { veilPreload: () => VEIL_PRELOAD, registry });
}

/**
 * Walk the preload chain the way the renderer would: start at the window's
 * preload; an env-var mod loads env.DISCORD_PRELOAD next; Veil loads what its
 * registry recorded for this webContents.
 */
function chain(win: FakeElectronWindow, registry: Map<number, WindowRecord>, env: Record<string, string | undefined>): string[] {
  const out: string[] = [];
  let cur: string | undefined = win.options?.webPreferences?.preload;
  for (let i = 0; cur && i < 6; i++) {
    out.push(cur);
    if (cur === DISCORD_PRELOAD) break;
    if (cur === VEIL_PRELOAD) {
      const init: PreloadInit = {
        previousPreload: registry.get(win.webContents.id)?.previousPreload ?? null,
        previousPreloadSource: null,
        connection: "connected",
        rendererJs: null,
        rendererCss: null,
      };
      cur = resolvePreviousPreload(init, win.options?.webPreferences?.additionalArguments ?? [], VEIL_PRELOAD) ?? undefined;
    } else {
      cur = env.DISCORD_PRELOAD;
    }
  }
  return out;
}

const mainWindowOptions = (): Opts => ({
  title: "Discord",
  webPreferences: { preload: DISCORD_PRELOAD, additionalArguments: ["--discord-arg"], sandbox: false },
});

describe("preload chain arguments", () => {
  it("round-trips paths with spaces, unicode and quotes", () => {
    for (const p of [DISCORD_PRELOAD, "C:\\Users\\Zoë O'Brien\\a b\\pre load.js", "/tmp/x.js"]) {
      const arg = encodePrevPreloadArg(p);
      expect(arg.startsWith(PREV_PRELOAD_SWITCH)).toBe(true);
      expect(arg).toMatch(/^--veil-prev-preload=[A-Za-z0-9_-]+$/);
      expect(decodePrevPreloadArg(["electron", "--type=renderer", arg])).toBe(p);
    }
  });

  it("ignores garbage and uses the last switch", () => {
    expect(decodePrevPreloadArg(["--veil-prev-preload=%%%"])).toBeNull();
    expect(decodePrevPreloadArg([])).toBeNull();
    expect(decodePrevPreloadArg([encodePrevPreloadArg("a.js"), encodePrevPreloadArg("b.js")])).toBe("b.js");
  });

  it("compares Windows paths case- and slash-insensitively", () => {
    expect(samePath("C:\\Veil\\mod\\preload.js", "c:/veil/MOD/preload.js")).toBe(true);
    expect(samePath("C:\\Veil\\a.js", "C:\\Veil\\b.js")).toBe(false);
  });
});

describe("prepareWindowOptions", () => {
  it("installs Veil's preload without mutating Discord's options", () => {
    const o = mainWindowOptions();
    const snapshot = JSON.parse(JSON.stringify(o)) as Opts;
    const p = prepareWindowOptions(o, VEIL_PRELOAD)!;
    expect(o).toEqual(snapshot);
    expect(p.previousPreload).toBe(DISCORD_PRELOAD);
    expect(p.options.webPreferences?.preload).toBe(VEIL_PRELOAD);
    expect(p.options.webPreferences?.sandbox).toBe(false);
    const args = p.options.webPreferences?.additionalArguments as string[];
    expect(args[0]).toBe("--discord-arg");
    expect(decodePrevPreloadArg(args)).toBe(DISCORD_PRELOAD);
  });

  it("leaves windows without a preload, or already on Veil's, alone", () => {
    expect(prepareWindowOptions({ title: "x" }, VEIL_PRELOAD)).toBeNull();
    expect(prepareWindowOptions(undefined, VEIL_PRELOAD)).toBeNull();
    expect(prepareWindowOptions({ webPreferences: { preload: VEIL_PRELOAD.toLowerCase() } }, VEIL_PRELOAD)).toBeNull();
  });
});

describe("BrowserWindow chaining", () => {
  it("no other mod: Veil -> Discord", () => {
    const registry = new Map<number, WindowRecord>();
    const env: Record<string, string | undefined> = {};
    const W = veil(FakeElectronWindow as unknown as WindowCtor, registry);
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(chain(win, registry, env)).toEqual([VEIL_PRELOAD, DISCORD_PRELOAD]);
    expect(win).toBeInstanceOf(FakeElectronWindow);
    expect(W.name).toBe("BrowserWindow");
  });

  it("asar-shim mod patched first (Vencord/Equicord style): Mod -> Veil -> Discord", () => {
    const registry = new Map<number, WindowRecord>();
    const env: Record<string, string | undefined> = {};
    const Shim = envMod(FakeElectronWindow as unknown as WindowCtor, SHIM_PRELOAD, env);
    const W = veil(Shim, registry);
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(chain(win, registry, env)).toEqual([SHIM_PRELOAD, VEIL_PRELOAD, DISCORD_PRELOAD]);
    // Veil never relies on the shared env var (the shim overwrote it with Veil's path).
    expect(env.DISCORD_PRELOAD).toBe(VEIL_PRELOAD);
  });

  it("index.js-line mod patched after Veil (BetterDiscord style): Veil -> Mod -> Discord", () => {
    const registry = new Map<number, WindowRecord>();
    const env: Record<string, string | undefined> = {};
    const W = veil(FakeElectronWindow as unknown as WindowCtor, registry);
    const Line = envMod(W, LINE_PRELOAD, env);
    const win = new Line(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(chain(win, registry, env)).toEqual([VEIL_PRELOAD, LINE_PRELOAD, DISCORD_PRELOAD]);
  });

  it("both kinds of mod at once: Shim -> Veil -> Line -> Discord", () => {
    const registry = new Map<number, WindowRecord>();
    const env: Record<string, string | undefined> = {};
    // A single env var can't hold two links; Veil's own record keeps the chain intact.
    const Shim = envMod(FakeElectronWindow as unknown as WindowCtor, SHIM_PRELOAD, env);
    const W = veil(Shim, registry);
    const lineEnv: Record<string, string | undefined> = {};
    const Line = envMod(W, LINE_PRELOAD, lineEnv);
    const win = new Line(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(win.options?.webPreferences?.preload).toBe(SHIM_PRELOAD);
    expect(env.DISCORD_PRELOAD).toBe(VEIL_PRELOAD);
    expect(registry.get(win.webContents.id)?.previousPreload).toBe(LINE_PRELOAD);
    expect(lineEnv.DISCORD_PRELOAD).toBe(DISCORD_PRELOAD);
  });

  it("falls back to the argv switch when the registry has no record", () => {
    const registry = new Map<number, WindowRecord>();
    const W = veil(FakeElectronWindow as unknown as WindowCtor, registry);
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    registry.clear();
    expect(chain(win, registry, {})).toEqual([VEIL_PRELOAD, DISCORD_PRELOAD]);
  });

  it("forgets a window when its webContents is destroyed", () => {
    const registry = new Map<number, WindowRecord>();
    const W = veil(FakeElectronWindow as unknown as WindowCtor, registry);
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(registry.size).toBe(1);
    win.webContents.destroy();
    expect(registry.size).toBe(0);
  });

  it("keeps the original preload when Veil's files are gone", () => {
    const registry = new Map<number, WindowRecord>();
    const W = createVeilBrowserWindow(FakeElectronWindow as unknown as WindowCtor, { veilPreload: () => null, registry });
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(win.options?.webPreferences?.preload).toBe(DISCORD_PRELOAD);
    expect(registry.size).toBe(0);
  });

  it("never lets a patch error stop the window from being created", () => {
    const registry = new Map<number, WindowRecord>();
    const W = createVeilBrowserWindow(FakeElectronWindow as unknown as WindowCtor, {
      veilPreload: () => {
        throw new Error("boom");
      },
      registry,
    });
    const win = new W(mainWindowOptions()) as unknown as FakeElectronWindow;
    expect(win.options?.webPreferences?.preload).toBe(DISCORD_PRELOAD);
  });
});

describe("require-cache export replacement", () => {
  it("swaps BrowserWindow and keeps every other export lazy", () => {
    let screenReads = 0;
    const electron = {};
    Object.defineProperty(electron, "BrowserWindow", { enumerable: true, get: () => FakeElectronWindow });
    Object.defineProperty(electron, "screen", {
      enumerable: true,
      configurable: true,
      get: () => {
        screenReads++;
        return { id: "screen" };
      },
    });
    const cache: Record<string, { exports: unknown }> = { electron: { exports: electron } };
    class Patched {}
    expect(replaceElectronExport(cache, "electron", Patched)).toBe(true);
    expect(screenReads).toBe(0);
    expect(currentBrowserWindow(cache, "electron")).toBe(Patched);
    expect((cache.electron!.exports as { screen: unknown }).screen).toEqual({ id: "screen" });
    expect(screenReads).toBe(1);
  });

  it("does nothing without a cache entry", () => {
    expect(replaceElectronExport({}, "electron", class {})).toBe(false);
  });
});

describe("running the previous preload", () => {
  it("requires it when unsandboxed", () => {
    const required: string[] = [];
    expect(runPreviousPreload(DISCORD_PRELOAD, { sandboxed: false, require: (id) => required.push(id), source: null })).toBe("required");
    expect(required).toEqual([DISCORD_PRELOAD]);
  });

  it("evaluates the source with the sandbox's require when sandboxed", () => {
    const seen: string[] = [];
    const out = runPreviousPreload("C:\\x\\sandboxed.js", {
      sandboxed: true,
      require: (id) => {
        seen.push(id);
        return { ok: true };
      },
      source: 'require("electron"); module.exports.loaded = __filename;',
    });
    expect(out).toBe("evaluated");
    expect(seen).toEqual(["electron"]);
  });

  it("reports when a sandboxed source isn't available", () => {
    expect(runPreviousPreload("x.js", { sandboxed: true, require: () => null, source: null })).toBe("unavailable");
  });

  it("never chains to itself", () => {
    const init = { previousPreload: VEIL_PRELOAD } as PreloadInit;
    expect(resolvePreviousPreload(init, [], VEIL_PRELOAD)).toBeNull();
  });
});
