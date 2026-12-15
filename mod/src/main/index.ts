// Electron main-process loader. Required (inside a try/catch) from the first
// line of Discord's discord_desktop_core/index.js, before Discord creates its
// main window. See docs/discord-integration.md.
//
// 1. Patch BrowserWindow so windows with a preload load Veil's preload first,
//    which then chains the preload it replaced (Discord's or another mod's).
// 2. Start or find veil-engine and keep a pipe connection to it.
// 3. Serve the bridge (shared/bridge.ts) over ipcMain and relay engine events.
//
// Every step is guarded: a failure here must leave Discord exactly as it was.

import type * as Electron from "electron";
import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import type { AppPage, HostInfo } from "@shared/bridge";
import { findDisplayForSource, parseScreenSourceId, toPhysicalRect } from "./displays";
import { EngineClient, type PipeSocket } from "./engineClient";
import { createEngineLauncher, isPidAlive } from "./engineLauncher";
import { channelFromExeName, detectMods, hwndFromBuffer, parseBuildInfo, type BuildInfo } from "./host";
import { registerIpc, type WebContentsLike } from "./ipc";
import { log } from "./log";
import { createVeilBrowserWindow, replaceElectronExport, type WindowCtor, type WindowRecord } from "./patch";
import { offMarkerPath, readEngineInfo, readInstallManifest } from "./paths";

const LOADED = Symbol.for("veil.main.loaded");

type ElectronModule = typeof Electron;

function readText(path: string): string | null {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return null;
  }
}

function spawnDetached(exe: string, args: string[], hidden: boolean): boolean {
  try {
    const child = spawn(exe, args, { detached: true, stdio: "ignore", windowsHide: hidden });
    // Without an 'error' listener a failed spawn would crash Discord's main process.
    child.on("error", (e) => log.warn("could not start a Veil process", e));
    child.unref();
    return true;
  } catch (e) {
    log.warn("could not start a Veil process", e);
    return false;
  }
}

function resourcesPath(): string | null {
  const p = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath;
  return typeof p === "string" ? p : null;
}

/** First 4 KiB of resources/app.asar, read raw (Electron's fs treats .asar as a folder). */
function readAppAsarHead(): string | null {
  const res = resourcesPath();
  if (!res) return null;
  try {
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const ofs = require("original-fs") as typeof import("node:fs");
    const fd = ofs.openSync(join(res, "app.asar"), "r");
    try {
      const buf = Buffer.alloc(4096);
      const n = ofs.readSync(fd, buf, 0, buf.length, 0);
      return buf.subarray(0, n).toString("latin1");
    } finally {
      ofs.closeSync(fd);
    }
  } catch {
    return null;
  }
}

function coreIndexText(): string | null {
  const key = Object.keys(require.cache).find((k) => /discord_desktop_core[\\/]index\.js$/i.test(k));
  return key ? readText(key) : null;
}

function boot(): void {
  const electron = require("electron") as ElectronModule;
  const install = readInstallManifest();
  const modDirs = [__dirname, install?.modDir].filter((d): d is string => typeof d === "string" && d.length > 0);
  const findModFile = (name: string): string | null => {
    for (const dir of modDirs) {
      const p = join(dir, name);
      if (existsSync(p)) return p;
    }
    return null;
  };

  const registry = new Map<number, WindowRecord>();
  let mainWindow: Electron.BrowserWindow | null = null;

  // -- 1. Engine connection --------------------------------------------------
  const launcher = createEngineLauncher({
    readInstall: readInstallManifest,
    exists: existsSync,
    isOff: () => existsSync(offMarkerPath()),
    spawnDetached: (exe, args) => spawnDetached(exe, args, true),
    now: Date.now,
  });
  const engine = new EngineClient({
    connect: (pipe) => connect(pipe) as unknown as PipeSocket,
    readEngineInfo: () => readEngineInfo(),
    isAlive: (pid) => isPidAlive(pid),
    ensureEngine: () => launcher.ensure(),
    clientVersion: __VEIL_VERSION__,
    setTimeout: (cb, ms) => setTimeout(cb, ms),
    clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
    log,
  });
  engine.onState((s) => log.info(`engine ${s}`));

  // -- 2. Host facts ---------------------------------------------------------
  const res = resourcesPath();
  const buildInfo: BuildInfo = parseBuildInfo(res ? readText(join(res, "build_info.json")) : null);
  if (buildInfo.channel === "unknown") {
    try {
      buildInfo.channel = channelFromExeName(electron.app.getPath("exe"));
    } catch {
      // keep unknown
    }
  }
  const asarHead = readAppAsarHead();
  const indexText = coreIndexText();
  const mods = () => detectMods({ cacheKeys: Object.keys(require.cache), coreIndexText: indexText, appAsarHead: asarHead });
  log.info(`main loader ${__VEIL_VERSION__}; other mods: ${mods().join(", ") || "none"}`);

  const hostInfo = (sender: WebContentsLike, outputSourceId: string | null): HostInfo => {
    let win: Electron.BrowserWindow | null = null;
    try {
      win = electron.BrowserWindow.fromWebContents(sender as Electron.WebContents);
    } catch {
      win = null;
    }
    if (!win || win.isDestroyed()) win = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null;
    let hwnd = "0";
    try {
      if (win) hwnd = hwndFromBuffer(win.getNativeWindowHandle());
    } catch {
      hwnd = "0";
    }
    let version = buildInfo.version;
    if (!version) {
      try {
        version = electron.app.getVersion();
      } catch {
        version = "unknown";
      }
    }
    return {
      hwnd,
      pid: process.pid,
      discordVersion: version,
      channel: buildInfo.channel,
      modVersion: __VEIL_VERSION__,
      coexistingMods: mods(),
      outputSourceId,
    };
  };

  // -- 3. Bridge ---------------------------------------------------------------
  let assetCache: { js: string | null; css: string | null } | null = null;
  registerIpc({
    ipcMain: electron.ipcMain as never,
    engine: engine as never,
    registry,
    hostInfo,
    async displayBounds(sourceId) {
      if (parseScreenSourceId(sourceId) === null) return null;
      let sources: Electron.DesktopCapturerSource[] = [];
      try {
        sources = await electron.desktopCapturer.getSources({
          types: ["screen"],
          thumbnailSize: { width: 0, height: 0 },
          fetchWindowIcons: false,
        });
      } catch {
        sources = [];
      }
      const display = findDisplayForSource(sourceId, sources, electron.screen.getAllDisplays());
      if (!display) return null;
      return toPhysicalRect(display, (r) => electron.screen.dipToScreenRect(null, r));
    },
    openApp(page: AppPage) {
      const appPath = readInstallManifest()?.appPath;
      if (!appPath || !existsSync(appPath)) return false;
      return spawnDetached(appPath, ["--page", page], false);
    },
    readAssets() {
      // Dev installs re-read so a rebuilt bundle shows up on Ctrl+R.
      if (assetCache && !install?.dev) return assetCache;
      const js = findModFile("renderer.js");
      const css = findModFile("renderer.css");
      assetCache = { js: js ? readText(js) : null, css: css ? readText(css) : null };
      return assetCache;
    },
    readPreloadSource: (path) => readText(path),
    log,
  });

  // -- 4. BrowserWindow patch, last: the bridge must exist before any window
  //    loads Veil's preload, and nothing above may fail after windows are patched.
  const electronKey = require.resolve("electron");
  const Base = (require.cache[electronKey]?.exports as ElectronModule | undefined)?.BrowserWindow ?? electron.BrowserWindow;
  const Patched = createVeilBrowserWindow(Base as unknown as WindowCtor, {
    // Checked per window: if Veil's files vanish, windows keep their own preload.
    veilPreload: () => findModFile("preload.js"),
    registry,
    onWindow(win) {
      const w = win as Electron.BrowserWindow;
      if (!mainWindow || mainWindow.isDestroyed()) mainWindow = w;
    },
    onError: (where, e) => log.warn(`window patch (${where}) failed`, e),
  });
  if (!replaceElectronExport(require.cache as never, electronKey, Patched)) {
    const desc = Object.getOwnPropertyDescriptor(electron, "BrowserWindow");
    if (desc?.configurable) {
      Object.defineProperty(electron, "BrowserWindow", {
        configurable: true,
        enumerable: desc.enumerable ?? true,
        writable: true,
        value: Patched,
      });
    } else {
      log.warn("could not patch BrowserWindow; Veil won't load into Discord's window");
    }
  }

  // -- 5. Connect (spawns the engine if needed) --------------------------------
  engine.start();
}

const g = globalThis as typeof globalThis & { [LOADED]?: boolean };
if (!g[LOADED]) {
  g[LOADED] = true;
  try {
    boot();
  } catch (e) {
    log.error("main loader failed; Discord continues without Veil", e);
  }
}
