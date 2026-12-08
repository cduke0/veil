import { describe, expect, it } from "vitest";
import type { HealthReport, SourceList } from "@shared/protocol";
import { monitorShowingSheet, sendTestNotification } from "@/engine/practice";
import type { DiscordIntegration, HostApi } from "@/engine/types";
import { needsRestart, veilLoadedIn } from "@/lib/useIntegrations";
import type { VeilStore } from "@/store/store";

const monitors: SourceList["monitors"] = [
  { sourceId: "screen:0:0", name: "Display 1", rect: { x: 0, y: 0, w: 1920, h: 1080 }, primary: true },
  { sourceId: "screen:1:0", name: "Display 2", rect: { x: 1920, y: 0, w: 2560, h: 1440 }, primary: false },
];

describe("monitorShowingSheet", () => {
  it("picks the monitor under the centre of the sheet's browser window", () => {
    const list: SourceList = {
      monitors,
      windows: [
        { sourceId: "window:1:0", title: "notes.txt - Notepad", exe: "notepad.exe", rect: { x: 10, y: 10, w: 400, h: 300 } },
        { sourceId: "window:2:0", title: "Veil practice sheet - Google Chrome", exe: "chrome.exe", rect: { x: 2000, y: 100, w: 1200, h: 900 } },
      ],
    };
    expect(monitorShowingSheet(list)).toBe("screen:1:0");
  });

  it("is undefined until the sheet's window shows up", () => {
    expect(monitorShowingSheet({ monitors, windows: [] })).toBeUndefined();
  });
});

describe("sendTestNotification", () => {
  const fakeStore = () => {
    const toasts: { level: string; title: string; message?: string }[] = [];
    return { toasts, store: { toast: (t: (typeof toasts)[number]) => (toasts.push(t), toasts.length) } as unknown as VeilStore };
  };

  it("tells the user where to look once Windows accepts it", async () => {
    const { toasts, store } = fakeStore();
    const host = { sendTestNotification: async () => {} } as unknown as HostApi;
    await expect(sendTestNotification(store, host)).resolves.toBe(true);
    expect(toasts[0]).toMatchObject({ level: "info", title: "Test notification sent" });
  });

  it("shows the backend's reason when it fails", async () => {
    const { toasts, store } = fakeStore();
    const host = {
      sendTestNotification: async () => {
        throw { code: "internal", message: "Windows didn't show the test notification." };
      },
    } as unknown as HostApi;
    await expect(sendTestNotification(store, host)).resolves.toBe(false);
    expect(toasts[0]).toMatchObject({ level: "error", message: "Windows didn't show the test notification." });
  });
});

describe("restart prompts", () => {
  const install = (over: Partial<DiscordIntegration> = {}): DiscordIntegration =>
    ({ channel: "stable", name: "Discord", version: "1.0.9271", coreFound: true, injected: true, loaderValid: true, enabled: true, running: true, otherMods: [], ...over }) as DiscordIntegration;
  const health = (ids: string[]): HealthReport => ({ ok: true, checks: ids.map((id) => ({ id, ok: true, critical: false, message: "" })) });

  it("only asks for a restart when Discord runs without Veil loaded", () => {
    expect(needsRestart(install(), health(["discord.selftest.stable"]))).toBe(false);
    expect(veilLoadedIn(install(), health(["discord.selftest.stable"]))).toBe(true);
    expect(needsRestart(install(), health(["integration.discord.stable"]))).toBe(true);
    expect(needsRestart(install({ running: false }), health([]))).toBe(false);
    expect(needsRestart(install({ enabled: false }), health([]))).toBe(false);
    expect(needsRestart(install(), null)).toBe(false); // engine unknown: don't guess
    expect(needsRestart(install({ channel: "canary" }), health(["discord.selftest.stable"]))).toBe(true);
  });
});
