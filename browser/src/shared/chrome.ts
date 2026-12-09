// The slice of the extension APIs Veil uses, typed here instead of pulling
// in @types/chrome. Tests pass fakes that implement the same shapes.

export interface ChromeEvent<F extends (...args: never[]) => unknown> {
  addListener(cb: F): void;
  removeListener(cb: F): void;
}

export interface MessageSender {
  id?: string;
  url?: string;
  frameId?: number;
  tab?: { id?: number; windowId: number; url?: string };
}

export interface Port {
  name: string;
  sender?: MessageSender;
  postMessage(msg: unknown): void;
  disconnect(): void;
  onMessage: ChromeEvent<(msg: unknown, port: Port) => void>;
  onDisconnect: ChromeEvent<(port: Port) => void>;
}

export interface Tab {
  id?: number;
  windowId: number;
  active: boolean;
  url?: string;
}

export interface ChromeWindow {
  id?: number;
  left?: number;
  top?: number;
  width?: number;
  height?: number;
  focused: boolean;
  state?: string;
  incognito: boolean;
  type?: string;
}

export interface BackgroundChrome {
  runtime: {
    connectNative(application: string): Port;
    onConnect: ChromeEvent<(port: Port) => void>;
    onInstalled: ChromeEvent<() => void>;
    onStartup: ChromeEvent<() => void>;
    getManifest(): { version: string };
    lastError?: { message?: string };
    id?: string;
  };
  tabs: {
    query(q: { active?: boolean; windowId?: number }): Promise<Tab[]>;
    get(tabId: number): Promise<Tab>;
    sendMessage(tabId: number, msg: unknown): Promise<unknown>;
    onActivated: ChromeEvent<(info: { tabId: number; windowId: number }) => void>;
    onUpdated: ChromeEvent<(tabId: number, change: { url?: string; status?: string }, tab: Tab) => void>;
    onRemoved: ChromeEvent<(tabId: number, info: { windowId: number; isWindowClosing: boolean }) => void>;
    onAttached: ChromeEvent<(tabId: number, info: { newWindowId: number }) => void>;
    onReplaced: ChromeEvent<(addedTabId: number, removedTabId: number) => void>;
  };
  windows: {
    WINDOW_ID_NONE: number;
    getAll(q: { windowTypes: string[] }): Promise<ChromeWindow[]>;
    onCreated: ChromeEvent<(w: ChromeWindow) => void>;
    onRemoved: ChromeEvent<(windowId: number) => void>;
    onFocusChanged: ChromeEvent<(windowId: number) => void>;
    onBoundsChanged: ChromeEvent<(w: ChromeWindow) => void>;
  };
  scripting: {
    executeScript(injection: { target: { tabId: number; allFrames?: boolean }; files: string[] }): Promise<unknown>;
  };
  /** The toolbar button (the manifest's `action`). */
  action?: {
    setTitle(details: { title: string }): Promise<void>;
    setIcon(details: { path: Record<string, string> }): Promise<void>;
  };
}

export interface PopupChrome {
  runtime: {
    connect(info: { name: string }): Port;
    getManifest(): { version: string; version_name?: string };
  };
  tabs: {
    query(q: { active: boolean; currentWindow: boolean }): Promise<Tab[]>;
    reload(tabId: number): Promise<void>;
  };
}

export interface ContentChrome {
  runtime: {
    id?: string;
    connect(info: { name: string }): Port;
    onMessage: ChromeEvent<(msg: unknown) => void>;
  };
  dom?: { openOrClosedShadowRoot(el: Element): ShadowRoot | null };
}
