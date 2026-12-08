// BrowserWindow patch with preload chaining.
//
// Every client mod that needs a preload does the same thing: subclass whatever
// `BrowserWindow` is currently exported from the "electron" module, swap the
// preload in the constructor, and put the subclass back into the require cache.
// Whoever patched last runs first in the constructor, so the preloads chain:
//
//   Vencord/Equicord first (app.asar shim), then Veil (desktop_core index.js):
//     new VeilBW(o)    o.preload = Discord's  -> records Discord's, sets Veil's
//       VencordBW(o)   o.preload = Veil's     -> env DISCORD_PRELOAD = Veil's, sets Vencord's
//     renderer: Vencord preload -> Veil preload -> Discord preload
//
//   Veil first, then BetterDiscord (its line comes after Veil's in index.js):
//     new BDBW(o)      o.preload = Discord's  -> env DISCORD_PRELOAD = Discord's, sets BD's
//       VeilBW(o)      o.preload = BD's       -> records BD's, sets Veil's
//     renderer: Veil preload -> BD preload -> Discord preload
//
// Veil records what it replaced in its own storage only: the registry below
// (keyed by webContents id) and an additionalArguments switch (shared/chain.ts).

import type { BrowserWindowConstructorOptions } from "electron";
import { encodePrevPreloadArg, samePath } from "@shared/chain";

export interface WindowRecord {
  previousPreload: string;
}

export interface PreparedWindow {
  options: BrowserWindowConstructorOptions;
  previousPreload: string;
}

/**
 * Returns new options with Veil's preload installed, or null when Veil should
 * leave the window alone (no preload, or it's already Veil's). Never mutates
 * the caller's object: Discord keeps its own options untouched.
 */
export function prepareWindowOptions(
  options: BrowserWindowConstructorOptions | undefined,
  veilPreload: string,
): PreparedWindow | null {
  const wp = options?.webPreferences;
  const previous = wp?.preload;
  if (!options || !wp || typeof previous !== "string" || previous.length === 0) return null;
  if (samePath(previous, veilPreload)) return null;
  const extra = Array.isArray(wp.additionalArguments) ? wp.additionalArguments.filter((a) => typeof a === "string") : [];
  return {
    previousPreload: previous,
    options: {
      ...options,
      webPreferences: {
        ...wp,
        preload: veilPreload,
        additionalArguments: [...extra, encodePrevPreloadArg(previous)],
      },
    },
  };
}

/** Constructor shape we subclass (Electron's BrowserWindow, or another mod's subclass of it). */
export type WindowCtor = new (options?: BrowserWindowConstructorOptions) => {
  webContents: { id: number; once(event: "destroyed", cb: () => void): unknown };
};

export interface PatchHooks {
  /** Path of Veil's preload.js; checked just before use so a removed install never breaks Discord. */
  veilPreload: () => string | null;
  registry: Map<number, WindowRecord>;
  onWindow?(win: unknown, record: WindowRecord): void;
  onError?(where: string, e: unknown): void;
}

export const VEIL_PATCHED = Symbol.for("veil.browserWindow");

export function createVeilBrowserWindow<T extends WindowCtor>(Base: T, hooks: PatchHooks): T {
  class BrowserWindow extends (Base as WindowCtor) {
    constructor(options?: BrowserWindowConstructorOptions) {
      let prepared: PreparedWindow | null = null;
      try {
        const preload = hooks.veilPreload();
        if (preload) prepared = prepareWindowOptions(options, preload);
      } catch (e) {
        hooks.onError?.("prepare", e);
        prepared = null;
      }
      super(prepared ? prepared.options : options);
      if (!prepared) return;
      try {
        const record: WindowRecord = { previousPreload: prepared.previousPreload };
        const id = this.webContents.id;
        hooks.registry.set(id, record);
        this.webContents.once("destroyed", () => {
          if (hooks.registry.get(id) === record) hooks.registry.delete(id);
        });
        hooks.onWindow?.(this, record);
      } catch (e) {
        hooks.onError?.("record", e);
      }
    }
  }
  // Statics (getAllWindows, fromWebContents...) come through the prototype
  // chain; copy own enumerable ones too, as other mods do, and keep the name.
  Object.assign(BrowserWindow, Base);
  Object.defineProperty(BrowserWindow, "name", { value: "BrowserWindow", configurable: true });
  Object.defineProperty(BrowserWindow, VEIL_PATCHED, { value: true });
  return BrowserWindow as unknown as T;
}

export interface ModuleCacheEntry {
  exports: unknown;
}

/**
 * Replace the "electron" module's export in the require cache with a copy
 * whose BrowserWindow is `Patched`. Other exports keep their (lazy) property
 * descriptors, so nothing is evaluated early. Returns false if the cache
 * entry isn't there (nothing is changed then).
 */
export function replaceElectronExport(
  cache: Record<string, ModuleCacheEntry | undefined>,
  key: string,
  Patched: unknown,
): boolean {
  const entry = cache[key];
  if (!entry || typeof entry.exports !== "object" || entry.exports === null) return false;
  const current = entry.exports as object;
  const descriptors = Object.getOwnPropertyDescriptors(current) as Record<string, PropertyDescriptor>;
  descriptors.BrowserWindow = { value: Patched, enumerable: true, configurable: true, writable: true };
  const replacement = Object.create(Object.getPrototypeOf(current) as object | null, descriptors) as object;
  try {
    delete (entry as { exports?: unknown }).exports;
  } catch {
    // non-configurable: plain assignment below still works for normal cache entries
  }
  entry.exports = replacement;
  return entry.exports === replacement;
}

/** The BrowserWindow currently exported from the cache entry, if any. */
export function currentBrowserWindow(cache: Record<string, ModuleCacheEntry | undefined>, key: string): unknown {
  const ex = cache[key]?.exports as { BrowserWindow?: unknown } | undefined;
  try {
    return ex?.BrowserWindow;
  } catch {
    return undefined;
  }
}
