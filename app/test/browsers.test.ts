import { describe, expect, it } from "vitest";
import type { HealthReport } from "@shared/protocol";
import type { BrowserIntegration, BrowserStatus } from "@/engine/types";
import { createMockHost } from "@/engine/mockHost";
import { browserRowState, browsersSummary, connectedKinds, devModeHint, joinNames } from "@/lib/browsers";

const browser = (id: string, name: string, extension: BrowserStatus["extension"], kind = id): BrowserStatus => ({
  id,
  kind,
  name,
  extension,
  extensionsPage: `${id}://extensions`,
  storeUrl: null,
});

const health = (...kinds: string[]) =>
  ({
    ok: true,
    checks: [
      { id: "capture", ok: true, critical: true, message: "Capture is ready" },
      ...kinds.map((k) => ({ id: `browser.${k}`, ok: true, critical: false, message: `${k}: Veil reads pages through its extension` })),
    ],
  }) as HealthReport;

describe("browser extension", () => {
  it("knows which browsers the engine says are connected", () => {
    expect([...connectedKinds(null)]).toEqual([]);
    expect([...connectedKinds(health("chrome", "edge"))]).toEqual(["chrome", "edge"]);
  });

  it("shows each browser as connected, added, turned off or not added", () => {
    const all = [
      browser("chrome", "Chrome", "on"),
      browser("edge", "Edge", "missing"),
      browser("brave", "Brave", "off"),
      browser("opera", "Opera", "missing"),
      browser("opera_gx", "Opera GX", "on", "opera"),
    ];
    const on = connectedKinds(health("opera"));
    expect(all.map((b) => browserRowState(b, all, on))).toEqual(["added", "missing", "off", "missing", "connected"]);
    // Connected even where its profiles didn't show it.
    const edge = browser("edge", "Edge", "missing");
    expect(browserRowState(edge, [edge], connectedKinds(health("edge")))).toBe("connected");
    expect(devModeHint("edge")).toMatch(/left/);
    expect(devModeHint("chrome")).toMatch(/top right/);
  });

  it("sums it up for Home and the top of the page", () => {
    const info = (browsers: BrowserStatus[], more: Partial<BrowserIntegration> = {}): BrowserIntegration => ({
      available: true,
      registered: true,
      browsers,
      folder: null,
      ...more,
    });
    const none = new Set<string>();
    expect(joinNames(["Chrome", "Edge", "Brave"])).toBe("Chrome, Edge and Brave");
    expect(browsersSummary(info([browser("chrome", "Chrome", "on"), browser("edge", "Edge", "on")]), connectedKinds(health("chrome", "edge"))).title).toBe(
      "Connected in Chrome and Edge",
    );
    expect(browsersSummary(info([browser("chrome", "Chrome", "on")]), none)).toEqual({ tone: "accent", title: "Added to Chrome" });
    expect(browsersSummary(info([browser("chrome", "Chrome", "off")]), none).tone).toBe("warn");
    expect(browsersSummary(info([browser("chrome", "Chrome", "missing")]), none).title).toBe("Not added yet");
    expect(browsersSummary(info([]), none).title).toBe("No Chromium browser found");
    expect(browsersSummary(info([], { available: false }), none).tone).toBe("warn");
  });

  it("works in the mock like the desktop app", async () => {
    const host = createMockHost(null, new URLSearchParams());
    const first = await host.integrations.browser();
    expect(first).toMatchObject({ available: true, registered: false });
    expect(first.browsers.map((b) => [b.name, b.extension])).toEqual([
      ["Chrome", "on"],
      ["Edge", "missing"],
    ]);
    expect((await host.integrations.browserConnect()).registered).toBe(true);
    await expect(host.integrations.browserStore("edge")).rejects.toMatchObject({ code: "not_found" });

    // Showing the folder: Edge gets it a few looks later.
    await host.openExternal("browser_extension_folder");
    const looks = [];
    for (let i = 0; i < 3; i++) looks.push((await host.integrations.browser()).browsers.find((b) => b.id === "edge")?.extension);
    expect(looks).toEqual(["missing", "missing", "on"]);
  });
});
