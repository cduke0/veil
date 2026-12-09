import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Background, HEARTBEAT_MS } from "../src/background/controller";
import { BACKOFF_MAX_MS, backoffDelay } from "../src/background/hostLink";
import type { ChromeWindow, Tab } from "../src/shared/chrome";
import type { TabReport } from "../src/shared/messages";
import { FakeChrome, FakePort } from "./fakes";

const WINDOW: ChromeWindow = {
  id: 1,
  left: 10,
  top: 20,
  width: 1200,
  height: 800,
  focused: true,
  state: "normal",
  incognito: false,
  type: "normal",
};
const ACTIVE_TAB: Tab = { id: 10, windowId: 1, active: true, url: "https://example.test/inbox" };
const OTHER_TAB: Tab = { id: 11, windowId: 1, active: false, url: "https://example.test/other" };

const REPORT: TabReport = {
  ready: true,
  complete: true,
  measuredAt: 1_765_000_000_000,
  dpr: 1.5,
  viewport: { w: 1200, h: 700 },
  hits: [{ rect: { x: 5, y: 6, w: 70, h: 18 }, category: "email", confidence: 0.95 }],
  passwords: [{ rect: { x: 0, y: 40, w: 200, h: 24 }, revealed: false }],
  media: [{ x: 0, y: 100, w: 300, h: 200 }],
};

interface Sent {
  id?: number;
  method?: string;
  params?: Record<string, unknown>;
}

let chrome: FakeChrome;

function start(): Background {
  const bg = new Background({
    chrome,
    browser: "edge",
    now: () => Date.now(),
    setTimeout: (cb, ms) => setTimeout(cb, ms),
    clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
    setInterval: (cb, ms) => setInterval(cb, ms),
    clearInterval: (h) => clearInterval(h as ReturnType<typeof setInterval>),
  });
  bg.start();
  return bg;
}

const sent = (port: FakePort) => port.take() as Sent[];
const pages = (msgs: Sent[]) => msgs.filter((m) => m.method === "browser.page").map((m) => m.params ?? {});

/** Start, connect the host and have the engine say Veil is active. */
async function activate(): Promise<FakePort> {
  start();
  await vi.advanceTimersByTimeAsync(0);
  const native = chrome.native;
  const attach = sent(native).find((m) => m.method === "browser.attach");
  native.receive({ id: attach?.id, ok: true, result: { active: true } });
  await vi.advanceTimersByTimeAsync(20);
  return native;
}

beforeEach(() => {
  vi.useFakeTimers();
  chrome = new FakeChrome();
  chrome.windowList = [{ ...WINDOW }];
  chrome.tabList = [{ ...ACTIVE_TAB }, { ...OTHER_TAB }];
});

afterEach(() => {
  vi.useRealTimers();
});

describe("host connection", () => {
  it("attaches on connect and again when the host reaches the engine", async () => {
    start();
    expect(chrome.nativePorts.map((p) => p.name)).toEqual(["com.veil.bridge"]);
    const first = sent(chrome.native);
    expect(first).toEqual([
      { id: 1, method: "browser.attach", params: { browser: "edge", browserPid: 0, extensionVersion: "0.1.0" } },
    ]);
    chrome.native.receive({ event: "hostConnected", data: {} });
    expect(sent(chrome.native)).toEqual([{ ...first[0], id: 2 }]);
  });

  it("reconnects with backoff from 1 s up to 30 s", async () => {
    expect([0, 1, 2, 3, 4, 5, 6, 10].map(backoffDelay)).toEqual([
      1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000,
    ]);
    expect(BACKOFF_MAX_MS).toBe(30_000);
    start();
    chrome.native.drop();
    await vi.advanceTimersByTimeAsync(999);
    expect(chrome.nativePorts).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(chrome.nativePorts).toHaveLength(2);
    chrome.native.drop();
    await vi.advanceTimersByTimeAsync(1999);
    expect(chrome.nativePorts).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(chrome.nativePorts).toHaveLength(3);
    // A word from the host resets the backoff.
    chrome.native.receive({ event: "browserActive", data: { active: false } });
    chrome.native.drop();
    await vi.advanceTimersByTimeAsync(1000);
    expect(chrome.nativePorts).toHaveLength(4);
  });

  it("injects the content script into open tabs on install", async () => {
    start();
    chrome.runtime.onInstalled.emit();
    await vi.advanceTimersByTimeAsync(0);
    expect(chrome.injected.sort()).toEqual([10, 11]);
  });
});

describe("pages", () => {
  it("sends nothing until Veil is active", async () => {
    start();
    await vi.advanceTimersByTimeAsync(5000);
    expect(pages(sent(chrome.native))).toEqual([]);
  });

  it("sends a not-ready page for a window whose tab hasn't reported", async () => {
    const native = await activate();
    expect(pages(sent(native))).toEqual([
      {
        seq: 1,
        window: { id: 1, left: 10, top: 20, width: 1200, height: 800, focused: true, state: "normal", incognito: false },
        tab: 10,
        url: "https://example.test/inbox",
        ready: false,
        complete: false,
        measuredAt: 0,
        dpr: 0,
        viewport: { w: 0, h: 0 },
        hits: [],
        passwords: [],
        media: [],
      },
    ]);
  });

  it("only lets the active tab of each window work, and forwards its reports", async () => {
    const native = await activate();
    sent(native);
    const active = chrome.connectContent(ACTIVE_TAB);
    const other = chrome.connectContent(OTHER_TAB);
    expect(active.take()).toEqual([{ type: "state", work: true }]);
    expect(other.take()).toEqual([{ type: "state", work: false }]);

    other.receive({ type: "report", report: { ...REPORT, hits: [] } });
    active.receive({ type: "report", report: REPORT });
    await vi.advanceTimersByTimeAsync(20);
    const [page] = pages(sent(native));
    expect(page).toMatchObject({
      tab: 10,
      ready: true,
      complete: true,
      measuredAt: REPORT.measuredAt,
      dpr: 1.5,
      hits: REPORT.hits,
    });
    expect(page?.passwords).toEqual(REPORT.passwords);
    expect(page?.media).toEqual(REPORT.media);

    chrome.tabs.onActivated.emit({ tabId: 11, windowId: 1 });
    expect(active.take()).toEqual([{ type: "state", work: false }]);
    expect(other.take()).toEqual([{ type: "state", work: true }]);
    await vi.advanceTimersByTimeAsync(20);
    expect(pages(sent(native))).toMatchObject([{ tab: 11, ready: false }]);
  });

  it("coalesces changes to about one page per 16 ms per window", async () => {
    const native = await activate();
    const port = chrome.connectContent(ACTIVE_TAB);
    await vi.advanceTimersByTimeAsync(20);
    sent(native);
    for (let i = 0; i < 8; i++) {
      port.receive({ type: "report", report: { ...REPORT, dpr: 1 + i / 10 } });
      await vi.advanceTimersByTimeAsync(2);
    }
    await vi.advanceTimersByTimeAsync(20);
    const got = pages(sent(native));
    expect(got.length).toBeLessThanOrEqual(2);
    expect(got[got.length - 1]?.dpr).toBeCloseTo(1.7);
  });

  it("sends a heartbeat every second while active, with seq always rising", async () => {
    const native = await activate();
    await vi.advanceTimersByTimeAsync(HEARTBEAT_MS * 3);
    const seqs = pages(sent(native)).map((p) => p.seq as number);
    expect(seqs.length).toBeGreaterThanOrEqual(4);
    expect(seqs).toEqual([...seqs].sort((a, b) => a - b));
    expect(new Set(seqs).size).toBe(seqs.length);
  });

  it("drops reports that don't validate", async () => {
    const native = await activate();
    const port = chrome.connectContent(ACTIVE_TAB);
    await vi.advanceTimersByTimeAsync(20);
    sent(native);
    port.receive({ type: "report", report: { ...REPORT, dpr: "big" } });
    port.receive({ type: "report", report: { ...REPORT, hits: [{ rect: { x: 1 }, category: "email" }] } });
    await vi.advanceTimersByTimeAsync(20);
    expect(pages(sent(native))).toEqual([]);
  });

  it("says browser.gone when a window closes", async () => {
    const native = await activate();
    sent(native);
    chrome.windowList = [];
    chrome.windows.onRemoved.emit(1);
    expect(sent(native)).toEqual([{ method: "browser.gone", params: { window: 1 } }]);
  });

  it("stops and tells tabs when Veil goes inactive or the host goes away", async () => {
    const native = await activate();
    const port = chrome.connectContent(ACTIVE_TAB);
    port.take();
    native.receive({ event: "browserActive", data: { active: false } });
    expect(port.take()).toEqual([{ type: "state", work: false }]);
    sent(native);
    await vi.advanceTimersByTimeAsync(HEARTBEAT_MS * 2);
    expect(pages(sent(native))).toEqual([]);

    native.receive({ event: "browserActive", data: { active: true } });
    expect(port.take()).toEqual([{ type: "state", work: true }]);
    native.drop();
    expect(port.take()).toEqual([{ type: "state", work: false }]);
  });
});

describe("scans", () => {
  const blocks = [{ id: 0, text: "a@example.test", before: "Email", after: "", field: false }];

  it("routes a scan to the host and the reply back to the tab", async () => {
    const native = await activate();
    const port = chrome.connectContent(ACTIVE_TAB);
    port.take();
    sent(native);
    port.receive({ type: "scan", req: 7, blocks });
    const call = sent(native).find((m) => m.method === "browser.scan");
    expect(call).toMatchObject({ method: "browser.scan", params: { blocks } });
    const hits = [{ block: 0, start: 0, end: 14, category: "email", confidence: 0.99 }];
    native.receive({ id: call?.id, ok: true, result: { hits } });
    await vi.advanceTimersByTimeAsync(0);
    expect(port.take()).toEqual([{ type: "scanned", req: 7, hits }]);

    port.receive({ type: "scan", req: 8, blocks });
    const second = sent(native).find((m) => m.method === "browser.scan");
    native.receive({ id: second?.id, ok: false, error: { code: "not_ready", message: "engine busy" } });
    await vi.advanceTimersByTimeAsync(0);
    expect(port.take()).toEqual([{ type: "scanFailed", req: 8 }]);
  });

  it("refuses scans from tabs that shouldn't work", async () => {
    const native = await activate();
    const port = chrome.connectContent(OTHER_TAB);
    port.take();
    sent(native);
    port.receive({ type: "scan", req: 1, blocks });
    expect(port.take()).toEqual([{ type: "scanFailed", req: 1 }]);
    expect(sent(native)).toEqual([]);
  });

  it("fails scans that are in flight when the host goes away", async () => {
    const native = await activate();
    const port = chrome.connectContent(ACTIVE_TAB);
    port.take();
    port.receive({ type: "scan", req: 3, blocks });
    native.drop();
    await vi.advanceTimersByTimeAsync(0);
    expect(port.take()).toEqual([{ type: "state", work: false }, { type: "scanFailed", req: 3 }]);
  });

  it("turns away ports from subframes", async () => {
    await activate();
    const frame = new FakePort("veil", { frameId: 3, tab: { id: 10, windowId: 1 } });
    chrome.runtime.onConnect.emit(frame);
    expect(frame.disconnected).toBe(true);
    expect(frame.take()).toEqual([]);
  });
});
