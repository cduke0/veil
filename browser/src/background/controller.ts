// The service worker's state: Veil's active flag (from the host), browser
// windows and their active tabs (from chrome.windows / chrome.tabs), and
// what each tab's content script last reported. Out of that it sends one
// `browser.page` per window on change and as a heartbeat. It also keeps the
// toolbar button and any open popup up to date. Memory only.

import type { BackgroundChrome, ChromeWindow, Port, Tab } from "../shared/chrome";
import { PORT_NAME, RECONNECT, isObject, type TabReport, type ToContent } from "../shared/messages";
import { HOST_NAME, type BrowserBlock, type BrowserKind, type BrowserWindow } from "../shared/protocol";
import {
  POPUP_PORT,
  actionTitle,
  linkAfterDrop,
  pageState,
  type LinkState,
  type PopupStatus,
  type ToPopup,
} from "../shared/popup";
import { HostLink, type Timers } from "./hostLink";
import { NO_TAB, WINDOW_TYPES, composePage, readReport, sameWindow, windowInfo } from "./page";

/** At most one page per window per this many ms. */
export const COALESCE_MS = 16;
export const HEARTBEAT_MS = 1_000;

const ICONS = { "16": "icon-16.png", "32": "icon-32.png" };
/** Grey: Veil isn't reachable. */
const DIM_ICONS = { "16": "icon-16-off.png", "32": "icon-32-off.png" };

export interface BackgroundDeps extends Timers {
  chrome: BackgroundChrome;
  browser: BrowserKind;
  now(): number;
  setInterval(cb: () => void, ms: number): unknown;
  clearInterval(handle: unknown): void;
}

interface WindowState {
  info: BrowserWindow;
  /** Pending coalesced send. */
  timer: unknown;
  lastSent: number;
  addedAt: number;
}

/** An open popup: the tab it shows (null until it says), and what it was last sent. */
interface PopupWatch {
  tabId: number | null;
  url?: string;
  last: string;
}

interface TabState {
  windowId: number;
  url?: string;
  port?: Port;
  report: TabReport | null;
  /** What its content script was last told. */
  work: boolean;
}

export class Background {
  private readonly c: BackgroundChrome;
  private readonly host: HostLink;
  private active = false;
  private windows = new Map<number, WindowState>();
  private activeTabs = new Map<number, number>();
  private tabs = new Map<number, TabState>();
  private seq = 0;
  private heartbeat: unknown = null;
  private attachGen = 0;
  private link: LinkState = "starting";
  /** Open popups and the tab each shows. */
  private popups = new Map<Port, PopupWatch>();
  private shownTitle = "";
  private shownDim = false;

  constructor(private readonly deps: BackgroundDeps) {
    this.c = deps.chrome;
    this.host = new HostLink({
      setTimeout: deps.setTimeout,
      clearTimeout: deps.clearTimeout,
      connectNative: () => this.c.runtime.connectNative(HOST_NAME),
      consumeLastError: () => this.c.runtime.lastError?.message,
      onReady: () => this.attach(),
      onActive: (on) => {
        this.setActive(on);
        // Inactive could mean Veil quit: attaching again tells.
        if (!on && this.host.connected) this.attach();
      },
      onDown: (reason) => this.setLink(linkAfterDrop(reason)),
    });
  }

  /** Registers every listener synchronously (MV3 wakes the worker for them), then connects. */
  start(): void {
    const { runtime, tabs, windows } = this.c;
    runtime.onConnect.addListener((port) => this.onPort(port));
    runtime.onInstalled.addListener(() => void this.injectIntoOpenTabs());
    runtime.onStartup.addListener(() => void this.injectIntoOpenTabs());
    tabs.onActivated.addListener(({ tabId, windowId }) => this.onActivated(tabId, windowId));
    tabs.onUpdated.addListener((tabId, change, tab) => this.onTabUpdated(tabId, change, tab));
    tabs.onRemoved.addListener((tabId) => this.onTabRemoved(tabId));
    tabs.onAttached.addListener((tabId, info) => this.onTabMoved(tabId, info.newWindowId));
    tabs.onReplaced.addListener((added, removed) => this.onTabReplaced(added, removed));
    windows.onCreated.addListener((w) => this.onWindow(w));
    windows.onBoundsChanged.addListener((w) => this.onWindow(w));
    windows.onRemoved.addListener((id) => this.removeWindow(id));
    windows.onFocusChanged.addListener((id) => this.onFocus(id));
    this.updateAction();
    this.host.start();
    void this.loadState();
  }

  // --- host -------------------------------------------------------------------

  private attach(): void {
    const gen = ++this.attachGen;
    this.host
      .request("browser.attach", {
        browser: this.deps.browser,
        browserPid: 0,
        extensionVersion: this.c.runtime.getManifest().version,
      })
      .then(
        (r) => {
          if (gen !== this.attachGen) return;
          this.setLink("connected");
          this.setActive(r.active === true);
        },
        () => {
          if (gen !== this.attachGen) return;
          // The host answered for Veil: it isn't running. (A closed host says why itself.)
          if (this.host.connected) this.setLink("offline");
          this.setActive(false);
        },
      );
  }

  private setLink(link: LinkState): void {
    if (this.link === link) return;
    this.link = link;
    this.updateAction();
    this.refreshPopups();
  }

  /** The toolbar button's tooltip, and its icon grey while Veil can't be reached. */
  private updateAction(): void {
    const action = this.c.action;
    if (!action) return;
    const title = actionTitle(this.link, this.active);
    if (title !== this.shownTitle) {
      this.shownTitle = title;
      action.setTitle({ title }).catch(() => undefined);
    }
    const dim = this.link === "offline" || this.link === "setup";
    if (dim !== this.shownDim) {
      this.shownDim = dim;
      action.setIcon({ path: dim ? DIM_ICONS : ICONS }).catch(() => undefined);
    }
  }

  private setActive(active: boolean): void {
    if (this.active === active) return;
    this.active = active;
    if (active) {
      this.heartbeat = this.deps.setInterval(() => void this.beat(), HEARTBEAT_MS);
      void this.refreshWindows();
      for (const id of this.windows.keys()) this.markDirty(id);
    } else {
      this.deps.clearInterval(this.heartbeat);
      this.heartbeat = null;
      for (const w of this.windows.values()) this.cancelSend(w);
    }
    for (const id of this.tabs.keys()) this.pushWork(id);
    this.updateAction();
    this.refreshPopups();
  }

  private async beat(): Promise<void> {
    await this.refreshWindows();
    for (const id of this.windows.keys()) this.send(id);
  }

  // --- content scripts --------------------------------------------------------

  private onPort(port: Port): void {
    if (port.name === POPUP_PORT) {
      this.onPopup(port);
      return;
    }
    if (port.name !== PORT_NAME) return;
    const sender = port.sender?.tab;
    if (sender?.id === undefined || (port.sender?.frameId ?? 0) !== 0) {
      port.disconnect();
      return;
    }
    const tabId = sender.id;
    const tab = this.tabState(tabId, sender.windowId);
    tab.port = port;
    tab.report = null;
    if (sender.url) tab.url = sender.url;
    port.onMessage.addListener((msg) => this.onContentMessage(tabId, port, msg));
    port.onDisconnect.addListener(() => {
      void this.c.runtime.lastError;
      const t = this.tabs.get(tabId);
      if (t?.port !== port) return;
      t.port = undefined;
      t.report = null;
      this.markTabDirty(tabId);
      this.refreshPopups();
    });
    this.pushWork(tabId, true);
    this.markTabDirty(tabId);
  }

  private onContentMessage(tabId: number, port: Port, msg: unknown): void {
    const tab = this.tabs.get(tabId);
    if (tab?.port !== port || !isObject(msg)) return;
    if (msg.type === "report") {
      if (!tab.work) return;
      const report = readReport(msg.report);
      if (!report) return;
      tab.report = report;
      this.markTabDirty(tabId);
    } else if (msg.type === "scan" && typeof msg.req === "number" && Array.isArray(msg.blocks)) {
      const req = msg.req;
      if (!this.active || !tab.work) {
        post(port, { type: "scanFailed", req });
        return;
      }
      this.host.request("browser.scan", { blocks: msg.blocks as BrowserBlock[] }).then(
        (r) => post(port, { type: "scanned", req, hits: Array.isArray(r.hits) ? r.hits : [] }),
        () => post(port, { type: "scanFailed", req }),
      );
    }
  }

  /** Tell a tab's content script whether to work: Veil active and the active tab of a known window. */
  private pushWork(tabId: number, force = false): void {
    const t = this.tabs.get(tabId);
    if (!t) return;
    const work = this.active && this.windows.has(t.windowId) && this.activeTabs.get(t.windowId) === tabId;
    if (!work) t.report = null;
    if (t.port && (force || t.work !== work)) post(t.port, { type: "state", work });
    t.work = work;
    this.refreshPopups();
  }

  // --- popup ------------------------------------------------------------------

  private onPopup(port: Port): void {
    // Only the extension's own pages: a content script's port comes from a tab.
    if (port.sender?.tab !== undefined || port.sender?.id !== this.c.runtime.id) {
      port.disconnect();
      return;
    }
    const watch: PopupWatch = { tabId: null, last: "" };
    this.popups.set(port, watch);
    port.onMessage.addListener((msg) => {
      if (!isObject(msg) || msg.type !== "watch" || typeof msg.tabId !== "number") return;
      watch.tabId = msg.tabId;
      watch.url = typeof msg.url === "string" ? msg.url : undefined;
      this.pushPopup(port);
    });
    port.onDisconnect.addListener(() => {
      void this.c.runtime.lastError;
      this.popups.delete(port);
    });
  }

  private popupStatus(tabId: number, url: string | undefined): PopupStatus {
    const t = this.tabs.get(tabId);
    return {
      link: this.link,
      live: this.link === "connected" && this.active,
      page: pageState(url ?? t?.url, t?.port !== undefined, t?.work === true),
    };
  }

  private refreshPopups(): void {
    for (const port of this.popups.keys()) this.pushPopup(port);
  }

  /** Send a popup its status when it changed. */
  private pushPopup(port: Port): void {
    const w = this.popups.get(port);
    if (!w || w.tabId === null) return;
    const status = this.popupStatus(w.tabId, w.url);
    const key = JSON.stringify(status);
    if (key === w.last) return;
    w.last = key;
    const msg: ToPopup = { type: "status", status };
    try {
      port.postMessage(msg);
    } catch {
      // Closed; its onDisconnect cleans up.
    }
  }

  private async injectIntoOpenTabs(): Promise<void> {
    const open = await this.c.tabs.query({}).catch((): Tab[] => []);
    await Promise.all(
      open.map((t) =>
        t.id === undefined
          ? undefined
          : this.c.scripting.executeScript({ target: { tabId: t.id }, files: ["content.js"] }).catch(() => undefined),
      ),
    );
  }

  // --- tabs and windows -------------------------------------------------------

  private async loadState(): Promise<void> {
    await this.refreshWindows();
    const active = await this.c.tabs.query({ active: true }).catch((): Tab[] => []);
    for (const t of active) {
      if (t.id === undefined) continue;
      this.tabState(t.id, t.windowId).url = t.url;
      this.setActiveTab(t.windowId, t.id);
    }
    // Content scripts lose their port when the worker stops; wake those that matter.
    for (const t of active) {
      if (t.id !== undefined && !this.tabs.get(t.id)?.port) {
        this.c.tabs.sendMessage(t.id, { type: RECONNECT }).catch(() => undefined);
      }
    }
  }

  private tabState(tabId: number, windowId: number): TabState {
    let t = this.tabs.get(tabId);
    if (!t) {
      t = { windowId, report: null, work: false };
      this.tabs.set(tabId, t);
    }
    return t;
  }

  private setActiveTab(windowId: number, tabId: number): void {
    const prev = this.activeTabs.get(windowId);
    this.activeTabs.set(windowId, tabId);
    this.tabState(tabId, windowId).windowId = windowId;
    if (prev !== undefined && prev !== tabId) this.pushWork(prev);
    this.pushWork(tabId);
    this.markDirty(windowId);
  }

  private onActivated(tabId: number, windowId: number): void {
    this.setActiveTab(windowId, tabId);
    const t = this.tabs.get(tabId);
    if (t && !t.port) this.c.tabs.sendMessage(tabId, { type: RECONNECT }).catch(() => undefined);
    this.c.tabs.get(tabId).then(
      (tab) => {
        const t = this.tabs.get(tabId);
        if (!t || t.url === tab.url) return;
        t.url = tab.url;
        this.markTabDirty(tabId);
      },
      () => undefined,
    );
  }

  private onTabUpdated(tabId: number, change: { url?: string; status?: string }, tab: Tab): void {
    if (change.url === undefined && change.status === undefined) return;
    const t = this.tabs.get(tabId) ?? (tab.active ? this.tabState(tabId, tab.windowId) : undefined);
    if (!t) return;
    t.url = tab.url;
    this.markTabDirty(tabId);
  }

  private onTabRemoved(tabId: number): void {
    const t = this.tabs.get(tabId);
    if (!t) return;
    this.tabs.delete(tabId);
    if (this.activeTabs.get(t.windowId) === tabId) this.markDirty(t.windowId);
  }

  private onTabMoved(tabId: number, windowId: number): void {
    const t = this.tabs.get(tabId);
    if (!t) return;
    t.windowId = windowId;
    this.pushWork(tabId);
  }

  private onTabReplaced(added: number, removed: number): void {
    const old = this.tabs.get(removed);
    this.tabs.delete(removed);
    if (!old) return;
    const t = this.tabState(added, old.windowId);
    t.url = old.url;
    if (this.activeTabs.get(old.windowId) === removed) this.setActiveTab(old.windowId, added);
  }

  private onWindow(w: ChromeWindow): void {
    if (w.type !== undefined && !WINDOW_TYPES.includes(w.type)) return;
    const info = windowInfo(w);
    if (info) this.upsertWindow(info);
  }

  private onFocus(focusedId: number): void {
    for (const [id, w] of this.windows) {
      const focused = id === focusedId;
      if (w.info.focused === focused) continue;
      w.info = { ...w.info, focused };
      this.markDirty(id);
    }
  }

  private async refreshWindows(): Promise<void> {
    const startedAt = this.deps.now();
    let list: ChromeWindow[];
    try {
      list = await this.c.windows.getAll({ windowTypes: WINDOW_TYPES });
    } catch {
      return;
    }
    const seen = new Set<number>();
    for (const w of list) {
      const info = windowInfo(w);
      if (!info) continue;
      seen.add(info.id);
      this.upsertWindow(info);
    }
    for (const [id, w] of this.windows) {
      // One created while getAll ran isn't in its answer.
      if (!seen.has(id) && w.addedAt < startedAt) this.removeWindow(id);
    }
  }

  private upsertWindow(info: BrowserWindow): void {
    const known = this.windows.get(info.id);
    if (known) {
      if (sameWindow(known.info, info)) return;
      known.info = info;
    } else {
      this.windows.set(info.id, { info, timer: null, lastSent: 0, addedAt: this.deps.now() });
      for (const [tabId, t] of this.tabs) if (t.windowId === info.id) this.pushWork(tabId);
    }
    this.markDirty(info.id);
  }

  private removeWindow(id: number): void {
    const w = this.windows.get(id);
    this.activeTabs.delete(id);
    if (!w) return;
    this.cancelSend(w);
    this.windows.delete(id);
    if (this.active) this.host.notify("browser.gone", { window: id });
  }

  // --- sending pages ----------------------------------------------------------

  private markTabDirty(tabId: number): void {
    const t = this.tabs.get(tabId);
    if (t && this.activeTabs.get(t.windowId) === tabId) this.markDirty(t.windowId);
  }

  private markDirty(windowId: number): void {
    if (!this.active) return;
    const w = this.windows.get(windowId);
    if (!w || w.timer !== null) return;
    const wait = Math.max(0, w.lastSent + COALESCE_MS - this.deps.now());
    w.timer = this.deps.setTimeout(() => {
      w.timer = null;
      this.send(windowId);
    }, wait);
  }

  private cancelSend(w: WindowState): void {
    if (w.timer !== null) this.deps.clearTimeout(w.timer);
    w.timer = null;
  }

  private send(windowId: number): void {
    const w = this.windows.get(windowId);
    if (!this.active || !w) return;
    const tabId = this.activeTabs.get(windowId) ?? NO_TAB;
    const tab = this.tabs.get(tabId);
    const page = composePage(++this.seq, w.info, tabId, tab?.url, tab?.work ? tab.report : null);
    this.host.notify("browser.page", page);
    w.lastSent = this.deps.now();
  }
}

function post(port: Port, msg: ToContent): void {
  try {
    port.postMessage(msg);
  } catch {
    // The tab went away; its onDisconnect cleans up.
  }
}
