// The contract between the preload script and the renderer runtime.
//
// The preload exposes `window.VeilNative` (contextBridge) in Discord's page.
// The renderer runtime and UI only ever talk to the engine through this. The
// preload forwards to the main process (ipcRenderer), which owns the engine
// pipe connection.

import type { ErrorCode, EventMsg, Method, Params, Results } from "./protocol";

/** Electron IPC channel names (main <-> preload). */
export const IPC = {
  /**
   * invoke: (method, params) -> CallReply. Electron only keeps `message` from
   * errors thrown in ipcMain handlers, so failures travel as `{ok:false,error}`
   * and the preload turns them into rejections with {code,message}.
   */
  call: "veil:call",
  /** send (renderer -> main): fire-and-forget notification, e.g. discord.regions. */
  notify: "veil:notify",
  /** main -> renderer: EventMsg from the engine. */
  event: "veil:event",
  /** main -> renderer: engine connection state changed. */
  connection: "veil:connection",
  /** invoke: () -> HostInfo */
  hostInfo: "veil:host-info",
  /** invoke: (sourceId) -> Rect | null; physical-pixel bounds of a "screen:<n>:0" source. */
  displayBounds: "veil:display-bounds",
  /** sendSync (preload -> main): () -> PreloadInit. One blocking call at preload start. */
  preloadInit: "veil:preload-init",
  /**
   * invoke: (page?) -> boolean; launches or focuses Veil.exe with `--page <page>`. `unlock` opens the
   * app's PIN prompt (Discord never asks for the PIN itself).
   */
  openApp: "veil:open-app",
} as const;

/**
 * `off`: the user turned Veil off in the Veil app (`off.json`), so the engine isn't running and
 * isn't started; Go Live is left as Discord made it.
 */
export type ConnectionState = "connecting" | "connected" | "disconnected" | "engine_missing" | "off";

/** Reply envelope of IPC.call (main -> preload). */
export type CallReply =
  | { ok: true; result: unknown }
  | { ok: false; error: { code: ErrorCode; message: string } };

/**
 * Pages of the Veil app that "Open Veil" can land on (`Veil.exe --page <name>`). `unlock`: the app asks
 * for the PIN and can unlock Veil's buttons in Discord too; `security`: the PIN and settings files page.
 * Older apps open their home page for names they don't know.
 */
export type AppPage = "dashboard" | "live" | "rules" | "integrations" | "settings" | "reports" | "security" | "unlock";

/**
 * What the preload needs synchronously before the page runs. Served by the
 * main process over a sync IPC so it also works in sandboxed preloads (which
 * can't read files).
 */
export interface PreloadInit {
  /** The preload Veil replaced (Discord's or another mod's), or null. */
  previousPreload: string | null;
  /**
   * Source text of `previousPreload`, only sent when the window is sandboxed
   * (a sandboxed preload can't `require` a file path).
   */
  previousPreloadSource: string | null;
  connection: ConnectionState;
  /** renderer.js text, or null if the bundle is missing. */
  rendererJs: string | null;
  /** renderer.css text, or null if the bundle is missing. */
  rendererCss: string | null;
}

/** Facts the main process knows that the page can't. */
export interface HostInfo {
  /** Discord main window HWND (decimal string). */
  hwnd: string;
  pid: number;
  discordVersion: string;
  channel: "stable" | "ptb" | "canary" | "development" | "unknown";
  modVersion: string;
  /** Other client mods detected at load ("vencord", "betterdiscord", ...). */
  coexistingMods: string[];
  /** Synchronously known output source id from the last session.prepare, if any. */
  outputSourceId: string | null;
  /**
   * What the connected engine said it can do (its hello's `capabilities`,
   * e.g. `paste_check`); empty while not connected. Absent from an older
   * main process: treat as empty.
   */
  engineCapabilities?: string[];
}

export interface VeilNativeApi {
  call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]>;
  notify<M extends Method>(method: M, params: Params[M]): void;
  onEvent(cb: (msg: EventMsg) => void): () => void;
  onConnection(cb: (state: ConnectionState) => void): () => void;
  connectionState(): ConnectionState;
  hostInfo(): Promise<HostInfo>;
  displayBounds(sourceId: string): Promise<{ x: number; y: number; w: number; h: number } | null>;
  /** Launch or focus the Veil app on a page. Resolves false if the app isn't installed. */
  openApp(page?: AppPage): Promise<boolean>;
}

declare global {
  interface Window {
    VeilNative?: VeilNativeApi;
  }
}
