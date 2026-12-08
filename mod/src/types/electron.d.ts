// Minimal typings for the parts of Electron the mod uses. Discord provides
// Electron at runtime (it's `external` in the build); we don't depend on the
// electron npm package just for types.

declare module "electron" {
  import type { EventEmitter } from "node:events";

  export interface Rectangle {
    x: number;
    y: number;
    width: number;
    height: number;
  }

  export interface Display {
    id: number;
    bounds: Rectangle;
    scaleFactor: number;
    label?: string;
  }

  export interface WebPreferences {
    preload?: string;
    sandbox?: boolean;
    nodeIntegration?: boolean;
    contextIsolation?: boolean;
    additionalArguments?: string[];
    [key: string]: unknown;
  }

  export interface BrowserWindowConstructorOptions {
    title?: string;
    webPreferences?: WebPreferences;
    [key: string]: unknown;
  }

  export interface WebContents extends EventEmitter {
    readonly id: number;
    send(channel: string, ...args: unknown[]): void;
    isDestroyed(): boolean;
    getURL(): string;
  }

  export class BrowserWindow extends EventEmitter {
    constructor(options?: BrowserWindowConstructorOptions);
    readonly webContents: WebContents;
    getNativeWindowHandle(): Buffer;
    isDestroyed(): boolean;
    getTitle(): string;
    static fromWebContents(wc: WebContents): BrowserWindow | null;
    static getAllWindows(): BrowserWindow[];
  }

  export interface IpcMainEvent {
    sender: WebContents;
    returnValue: unknown;
  }

  export interface IpcMainInvokeEvent {
    sender: WebContents;
  }

  export interface IpcMain extends EventEmitter {
    handle(channel: string, listener: (event: IpcMainInvokeEvent, ...args: unknown[]) => unknown): void;
    removeHandler(channel: string): void;
    on(channel: string, listener: (event: IpcMainEvent, ...args: unknown[]) => void): this;
  }

  export interface Screen {
    getAllDisplays(): Display[];
    getPrimaryDisplay(): Display;
    dipToScreenRect(window: BrowserWindow | null, rect: Rectangle): Rectangle;
  }

  export interface DesktopCapturerSource {
    id: string;
    name: string;
    display_id: string;
  }

  export interface DesktopCapturer {
    getSources(options: {
      types: ("screen" | "window")[];
      thumbnailSize?: { width: number; height: number };
      fetchWindowIcons?: boolean;
    }): Promise<DesktopCapturerSource[]>;
  }

  export interface App extends EventEmitter {
    getVersion(): string;
    getPath(name: "exe" | "userData" | "appData"): string;
    isReady(): boolean;
    whenReady(): Promise<void>;
  }

  export interface IpcRendererEvent {
    sender: unknown;
  }

  export interface IpcRenderer {
    invoke(channel: string, ...args: unknown[]): Promise<unknown>;
    send(channel: string, ...args: unknown[]): void;
    sendSync(channel: string, ...args: unknown[]): unknown;
    on(channel: string, listener: (event: IpcRendererEvent, ...args: unknown[]) => void): this;
    removeListener(channel: string, listener: (...args: unknown[]) => void): this;
  }

  export interface ContextBridge {
    exposeInMainWorld(key: string, api: unknown): void;
  }

  export interface WebFrame {
    executeJavaScript(code: string, userGesture?: boolean): Promise<unknown>;
    insertCSS(css: string, options?: { cssOrigin?: "user" | "author" }): string;
  }

  export const app: App;
  export const ipcMain: IpcMain;
  export const screen: Screen;
  export const desktopCapturer: DesktopCapturer;
  export const ipcRenderer: IpcRenderer;
  export const contextBridge: ContextBridge;
  export const webFrame: WebFrame;
}

declare module "original-fs" {
  import fs from "node:fs";
  export = fs;
}
