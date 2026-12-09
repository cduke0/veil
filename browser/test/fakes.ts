// Test doubles: chrome extension events, ports and the background's chrome
// API, and a scheduler the test runs by hand.

import type { BackgroundChrome, ChromeWindow, MessageSender, Port, Tab } from "../src/shared/chrome";
import type { Scheduler } from "../src/content/schedule";

export class FakeEvent<F extends (...args: never[]) => unknown> {
  listeners: F[] = [];
  addListener(cb: F): void {
    this.listeners.push(cb);
  }
  removeListener(cb: F): void {
    this.listeners = this.listeners.filter((l) => l !== cb);
  }
  emit(...args: Parameters<F>): void {
    for (const l of [...this.listeners]) l(...args);
  }
}

export class FakePort implements Port {
  posted: unknown[] = [];
  disconnected = false;
  onMessage = new FakeEvent<(msg: unknown, port: Port) => void>();
  onDisconnect = new FakeEvent<(port: Port) => void>();
  constructor(
    public name: string,
    public sender?: MessageSender,
  ) {}
  postMessage(msg: unknown): void {
    if (this.disconnected) throw new Error("Attempting to use a disconnected port object");
    this.posted.push(structuredClone(msg));
  }
  disconnect(): void {
    this.disconnected = true;
  }
  /** The other side says something. */
  receive(msg: unknown): void {
    this.onMessage.emit(msg, this);
  }
  /** The other side went away. */
  drop(): void {
    this.disconnected = true;
    this.onDisconnect.emit(this);
  }
  take(): unknown[] {
    const out = this.posted;
    this.posted = [];
    return out;
  }
}

export class FakeChrome implements BackgroundChrome {
  nativePorts: FakePort[] = [];
  windowList: ChromeWindow[] = [];
  tabList: Tab[] = [];
  sentToTabs: [number, unknown][] = [];
  injected: number[] = [];

  runtime = {
    connectNative: (name: string): Port => {
      const p = new FakePort(name);
      this.nativePorts.push(p);
      return p;
    },
    onConnect: new FakeEvent<(port: Port) => void>(),
    onInstalled: new FakeEvent<() => void>(),
    onStartup: new FakeEvent<() => void>(),
    getManifest: () => ({ version: "0.1.0" }),
    lastError: undefined as { message?: string } | undefined,
    id: "jgfbonmlcggkojkjolonafjchgmbhpae",
  };

  tabs = {
    query: async (q: { active?: boolean; windowId?: number }): Promise<Tab[]> =>
      this.tabList.filter(
        (t) => (q.active === undefined || t.active === q.active) && (q.windowId === undefined || t.windowId === q.windowId),
      ),
    get: async (tabId: number): Promise<Tab> => {
      const t = this.tabList.find((x) => x.id === tabId);
      if (!t) throw new Error("No tab with id");
      return t;
    },
    sendMessage: async (tabId: number, msg: unknown): Promise<unknown> => {
      this.sentToTabs.push([tabId, msg]);
      return undefined;
    },
    onActivated: new FakeEvent<(info: { tabId: number; windowId: number }) => void>(),
    onUpdated: new FakeEvent<(tabId: number, change: { url?: string; status?: string }, tab: Tab) => void>(),
    onRemoved: new FakeEvent<(tabId: number, info: { windowId: number; isWindowClosing: boolean }) => void>(),
    onAttached: new FakeEvent<(tabId: number, info: { newWindowId: number }) => void>(),
    onReplaced: new FakeEvent<(addedTabId: number, removedTabId: number) => void>(),
  };

  windows = {
    WINDOW_ID_NONE: -1,
    getAll: async (_q: { windowTypes: string[] }): Promise<ChromeWindow[]> => this.windowList.map((w) => ({ ...w })),
    onCreated: new FakeEvent<(w: ChromeWindow) => void>(),
    onRemoved: new FakeEvent<(windowId: number) => void>(),
    onFocusChanged: new FakeEvent<(windowId: number) => void>(),
    onBoundsChanged: new FakeEvent<(w: ChromeWindow) => void>(),
  };

  scripting = {
    executeScript: async (inj: { target: { tabId: number }; files: string[] }): Promise<unknown> => {
      this.injected.push(inj.target.tabId);
      return [];
    },
  };

  titles: string[] = [];
  icons: Record<string, string>[] = [];
  action = {
    setTitle: async (d: { title: string }): Promise<void> => {
      this.titles.push(d.title);
    },
    setIcon: async (d: { path: Record<string, string> }): Promise<void> => {
      this.icons.push(d.path);
    },
  };

  /** The toolbar popup opens its port. */
  connectPopup(): FakePort {
    const p = new FakePort("veil-popup", { id: this.runtime.id, url: `chrome-extension://${this.runtime.id}/popup.html` });
    this.runtime.onConnect.emit(p);
    return p;
  }

  /** A content script in `tab` opens its port. */
  connectContent(tab: Tab, url = tab.url): FakePort {
    const p = new FakePort("veil", { id: this.runtime.id, frameId: 0, tab: { id: tab.id, windowId: tab.windowId, url } });
    this.runtime.onConnect.emit(p);
    return p;
  }

  get native(): FakePort {
    const p = this.nativePorts[this.nativePorts.length - 1];
    if (!p) throw new Error("no native port");
    return p;
  }
}

/** Runs idle and frame callbacks when the test says so; time stands still unless moved. */
export class ManualScheduler implements Scheduler {
  private idles: (() => void)[] = [];
  private frames: (() => void)[] = [];
  private timers: { at: number; cb: () => void }[] = [];
  time = 0;

  idle(cb: () => void): void {
    this.idles.push(cb);
  }
  frame(cb: () => void): void {
    this.frames.push(cb);
  }
  later(cb: () => void, ms: number): void {
    this.timers.push({ at: this.time + ms, cb });
  }
  now(): number {
    return this.time;
  }

  /** Run everything queued, and what that queues, until quiet. */
  flush(): void {
    for (let i = 0; i < 100; i++) {
      const due = this.timers.filter((t) => t.at <= this.time);
      this.timers = this.timers.filter((t) => t.at > this.time);
      const run = [...this.idles, ...due.map((t) => t.cb), ...this.frames];
      this.idles = [];
      this.frames = [];
      if (run.length === 0) return;
      for (const cb of run) cb();
    }
    throw new Error("scheduler never went quiet");
  }

  advance(ms: number): void {
    this.time += ms;
    this.flush();
  }
}
