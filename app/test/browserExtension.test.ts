import { describe, expect, it } from "vitest";
import type { HealthReport } from "@shared/protocol";
import { linkedBrowsers } from "@/components/BrowserExtension";
import { createMockHost } from "@/engine/mockHost";

describe("browser extension", () => {
  it("names the browsers the engine says are connected", () => {
    expect(linkedBrowsers(null)).toEqual([]);
    const health = {
      ok: true,
      checks: [
        { id: "capture", ok: true, critical: true, message: "Capture is ready" },
        { id: "browser.chrome", ok: true, critical: false, message: "Chrome: Veil reads pages through its extension" },
        { id: "browser.edge", ok: true, critical: false, message: "Edge: Veil reads pages through its extension" },
      ],
    } as HealthReport;
    expect(linkedBrowsers(health)).toEqual(["Chrome", "Edge"]);
  });

  it("connects in the mock like the desktop app", async () => {
    const host = createMockHost(null, new URLSearchParams());
    expect(await host.integrations.browser()).toEqual({ available: true, registered: false });
    expect(await host.integrations.browserConnect()).toEqual({ available: true, registered: true });
    expect((await host.integrations.browser()).registered).toBe(true);
  });
});
