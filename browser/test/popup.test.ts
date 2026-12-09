import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Background } from "../src/background/controller";
import { renderPopup, versionLabel } from "../src/popup/render";
import type { Tab } from "../src/shared/chrome";
import { actionTitle, linkAfterDrop, pageState, popupView, type PopupStatus } from "../src/shared/popup";
import { FakeChrome, FakePort } from "./fakes";

const TAB: Tab = { id: 10, windowId: 1, active: true, url: "https://example.test/inbox" };

describe("popup status", () => {
  it("tells a browser that can't start Veil's host from Veil not running", () => {
    expect(linkAfterDrop("Specified native messaging host not found.")).toBe("setup");
    expect(linkAfterDrop("Access to the specified native messaging host is forbidden.")).toBe("setup");
    expect(linkAfterDrop("Native host has exited.")).toBe("offline");
    expect(linkAfterDrop(undefined)).toBe("offline");
  });

  it("knows which pages the extension can read", () => {
    expect(pageState("https://example.test/", true, true)).toBe("reading");
    expect(pageState("https://example.test/", true, false)).toBe("ready");
    expect(pageState("https://example.test/", false, false)).toBe("reload");
    expect(pageState("chrome://settings/", false, false)).toBe("blocked");
    expect(pageState("https://chromewebstore.google.com/detail/x", false, false)).toBe("blocked");
    expect(pageState("https://microsoftedge.microsoft.com/addons/detail/x", false, false)).toBe("blocked");
    expect(pageState(undefined, false, false)).toBe("blocked");
  });

  it("says what's going on in a word or two", () => {
    const at = (s: Partial<PopupStatus>) => popupView({ link: "connected", live: false, page: "ready", ...s });
    expect(at({ link: "starting" })).toMatchObject({ title: "Connecting to Veil", tone: "muted" });
    expect(at({ link: "setup" })).toMatchObject({ title: "Finish setting up", tone: "warn", app: { value: "Not set up" } });
    expect(at({ link: "offline" })).toMatchObject({ title: "Veil isn't running", stream: { value: "—" }, page: { value: "—" } });
    expect(at({})).toMatchObject({ title: "Ready", tone: "ok", stream: { value: "Not live" }, page: { value: "Ready" } });
    expect(at({ live: true, page: "reading" })).toMatchObject({
      title: "Protecting your stream",
      tone: "live",
      stream: { value: "Live", tone: "live" },
      page: { value: "Reading" },
      reload: false,
    });
    expect(at({ live: true, page: "reload" })).toMatchObject({ reload: true, page: { value: "Needs a reload" } });
    // Nothing to reload for while Veil isn't there.
    expect(at({ link: "offline", page: "reload" }).reload).toBe(false);
    expect(actionTitle("connected", true)).toBe("Veil: protecting your stream");
    expect(actionTitle("offline", false)).toBe("Veil isn't running");
  });

  it("renders into the popup page", () => {
    const html = readFileSync(join(__dirname, "../static/popup.html"), "utf8");
    const doc = new DOMParser().parseFromString(html, "text/html");
    renderPopup(doc, { link: "connected", live: true, page: "reload" });
    expect(doc.getElementById("hero")?.dataset.tone).toBe("live");
    expect(doc.getElementById("title")?.textContent).toBe("Protecting your stream");
    expect(doc.getElementById("stream")?.textContent).toBe("Live");
    expect(doc.getElementById("page")?.dataset.tone).toBe("warn");
    expect(doc.getElementById("reload")?.hidden).toBe(false);
    renderPopup(doc, { link: "offline", live: false, page: "reload" });
    expect(doc.getElementById("reload")?.hidden).toBe(true);
    expect(versionLabel({ version: "0.2.1" })).toBe("v0.2.1");
    expect(versionLabel({ version: "0.3.0", version_name: "0.3.0-beta.1" })).toBe("v0.3.0-beta.1");
  });
});

describe("the service worker and the popup", () => {
  let chrome: FakeChrome;

  beforeEach(() => {
    vi.useFakeTimers();
    chrome = new FakeChrome();
    chrome.windowList = [{ id: 1, focused: true, incognito: false, type: "normal", left: 0, top: 0, width: 800, height: 600 }];
    chrome.tabList = [{ ...TAB }];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function start(): void {
    new Background({
      chrome,
      browser: "chrome",
      now: () => Date.now(),
      setTimeout: (cb, ms) => setTimeout(cb, ms),
      clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
      setInterval: (cb, ms) => setInterval(cb, ms),
      clearInterval: (h) => clearInterval(h as ReturnType<typeof setInterval>),
    }).start();
  }

  const statuses = (p: FakePort) =>
    (p.take() as { type: string; status: PopupStatus }[]).filter((m) => m.type === "status").map((m) => m.status);

  /** Answer the latest `browser.attach`. */
  function answerAttach(reply: object): void {
    const attach = (chrome.native.take() as { id?: number; method?: string }[]).filter((m) => m.method === "browser.attach").pop();
    chrome.native.receive({ id: attach?.id, ...reply });
  }

  it("follows Veil from not running to live and back", async () => {
    start();
    expect(chrome.titles).toEqual(["Veil"]);
    const popup = chrome.connectPopup();
    popup.receive({ type: "watch", tabId: 10, url: TAB.url });
    expect(statuses(popup)).toEqual([{ link: "starting", live: false, page: "reload" }]);

    // The host runs but Veil doesn't: grey icon.
    answerAttach({ ok: false, error: { code: "not_ready", message: "Veil isn't running" } });
    await vi.advanceTimersByTimeAsync(0);
    expect(statuses(popup)).toEqual([{ link: "offline", live: false, page: "reload" }]);
    expect(chrome.titles.at(-1)).toBe("Veil isn't running");
    expect(chrome.icons.at(-1)).toEqual({ "16": "icon-16-off.png", "32": "icon-32-off.png" });

    // Veil starts and goes live; the tab's content script connects.
    chrome.native.receive({ event: "hostConnected", data: {} });
    answerAttach({ ok: true, result: { active: true } });
    await vi.advanceTimersByTimeAsync(20);
    chrome.connectContent(TAB);
    expect(statuses(popup).at(-1)).toEqual({ link: "connected", live: true, page: "reading" });
    expect(chrome.titles.at(-1)).toBe("Veil: protecting your stream");
    expect(chrome.icons.at(-1)).toEqual({ "16": "icon-16.png", "32": "icon-32.png" });

    // The stream ends: attaching again finds Veil still there.
    chrome.native.receive({ event: "browserActive", data: { active: false } });
    answerAttach({ ok: true, result: { active: false } });
    await vi.advanceTimersByTimeAsync(0);
    expect(statuses(popup).at(-1)).toEqual({ link: "connected", live: false, page: "ready" });

    // Veil quits: the host says inactive, and attaching again fails.
    chrome.native.receive({ event: "browserActive", data: { active: false } });
    answerAttach({ ok: false, error: { code: "not_ready", message: "Veil isn't running" } });
    await vi.advanceTimersByTimeAsync(0);
    expect(statuses(popup).at(-1)).toMatchObject({ link: "offline", live: false });
  });

  it("asks to finish setup when the browser can't find Veil's host", async () => {
    start();
    const popup = chrome.connectPopup();
    popup.receive({ type: "watch", tabId: 10, url: TAB.url });
    popup.take();
    chrome.runtime.lastError = { message: "Specified native messaging host not found." };
    chrome.native.drop();
    await vi.advanceTimersByTimeAsync(0);
    expect(statuses(popup)).toEqual([{ link: "setup", live: false, page: "reload" }]);
    expect(chrome.titles.at(-1)).toBe("Veil: finish setting up in the Veil app");
  });

  it("sends only changes, and only to the extension's own pages", async () => {
    start();
    const popup = chrome.connectPopup();
    expect(popup.take()).toEqual([]);
    popup.receive({ type: "watch", tabId: 10, url: TAB.url });
    popup.receive({ type: "watch", tabId: 10, url: TAB.url });
    expect(statuses(popup)).toHaveLength(1);

    const fromTab = new FakePort("veil-popup", { id: chrome.runtime.id, tab: { id: 10, windowId: 1 } });
    chrome.runtime.onConnect.emit(fromTab);
    expect(fromTab.disconnected).toBe(true);
    const fromElsewhere = new FakePort("veil-popup", { id: "someoneelseentirelysomeoneelsex" });
    chrome.runtime.onConnect.emit(fromElsewhere);
    expect(fromElsewhere.disconnected).toBe(true);

    popup.drop();
    answerAttach({ ok: true, result: { active: false } });
    await vi.advanceTimersByTimeAsync(0);
    expect(popup.take()).toEqual([]);
  });
});
