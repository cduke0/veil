// Browser stand-in for the Tauri backend commands (integrations, windows,
// links, updates, source picker pictures). Pairs with MockEngine.

import type { DiscordChannel, EngineState } from "@shared/protocol";
import type { BrowserIntegration, BrowserStatus, DiscordIntegration, HostApi, LaunchIntent, PageId, PickedFile, UpdateStatus } from "./types";
import { PAGE_IDS } from "./types";
import { mockThumbnail } from "./mockThumbnails";

const REPO_URL = "https://github.com/cduke0/veil";

/** The version the mock's update check finds, once asked to. */
export const MOCK_NEXT_VERSION = "0.2.0";

function delay(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

/** The mock menu's levers for states that are hard to reach by hand. */
export interface MockHostDebug {
  /** A newer version turns up: checks, downloads and ends at "Update ready". */
  updateReady(): void;
  /** Checks now and fails with a network error. */
  updateCheckFails(): void;
}

export type MockHost = HostApi & { debug: MockHostDebug };

export interface MockHostOptions {
  /** The mock engine's session state: Restart now refuses unless it's idle, like the real backend. */
  engineState?: () => EngineState;
  /** Turn Veil off: a browser can't quit, so the mock engine shows Veil as off instead. */
  turnOff?: () => void;
  /** Turn Veil back on: the mock engine connects again. */
  turnOn?: () => void;
}

/**
 * Veil's updater, without GitHub: Check now finds nothing until the mock
 * menu offers a version, then downloads it in a few steps.
 */
function mockUpdates(engineState: () => EngineState) {
  let status: UpdateStatus = {
    current: "0.1.0",
    supported: true,
    state: "idle",
    version: null,
    percent: null,
    error: null,
    checkedAt: null,
  };
  const listeners = new Set<(s: UpdateStatus) => void>();
  const set = (patch: Partial<UpdateStatus>) => {
    status = { ...status, ...patch };
    for (const l of listeners) l(structuredClone(status));
  };
  let offer: string | null = null;
  let failNext = false;
  let running = false;

  const run = async () => {
    if (running) return;
    running = true;
    try {
      if (status.state === "ready") set({ error: null });
      else set({ state: "checking", version: null, percent: null, error: null });
      await delay(700);
      if (failNext) {
        failNext = false;
        if (status.state === "ready") set({ checkedAt: Date.now() });
        else set({ state: "failed", error: "network", checkedAt: Date.now() });
        return;
      }
      const version = offer;
      if (version && !(status.state === "ready" && status.version === version)) {
        for (const percent of [0, 30, 60, 90]) {
          set({ state: "downloading", version, percent });
          await delay(150);
        }
        set({ state: "ready", version, percent: null, checkedAt: Date.now() });
        return;
      }
      if (status.state === "ready") set({ checkedAt: Date.now() });
      else set({ state: "up_to_date", checkedAt: Date.now() });
    } finally {
      running = false;
    }
  };

  const api: HostApi["updates"] = {
    status: async () => structuredClone(status),
    check: async () => {
      void run();
      return structuredClone(status);
    },
    restart: async () => {
      if (status.state !== "ready" || !status.version) throw { code: "not_ready", message: "No update is ready." };
      if (engineState() !== "idle") throw { code: "busy", message: "Finish your stream first." };
      await delay(600);
      // A browser can't restart: carry on as the new version.
      offer = null;
      set({ current: status.version, state: "up_to_date", version: null, percent: null, error: null });
    },
    onStatus: (cb) => {
      listeners.add(cb);
      return () => {
        listeners.delete(cb);
      };
    },
  };
  const debug: MockHostDebug = {
    updateReady: () => {
      offer = MOCK_NEXT_VERSION;
      void run();
    },
    updateCheckFails: () => {
      failNext = true;
      void run();
    },
  };
  return { api, debug };
}

export function mockInstalls(scenario: string | null): DiscordIntegration[] {
  if (scenario === "nodiscord") return [];
  return [
    {
      channel: "stable",
      name: "Discord",
      version: "1.0.9218",
      enabled: scenario === "onboarded",
      injected: scenario === "onboarded",
      loaderValid: scenario === "onboarded",
      running: true,
      coreFound: true,
      otherMods: ["vencord"],
    },
    {
      channel: "ptb",
      name: "Discord PTB",
      version: "1.0.1162",
      enabled: false,
      injected: false,
      loaderValid: false,
      running: false,
      coreFound: true,
      otherMods: [],
    },
  ];
}

export function createMockHost(scenario: string | null, params: URLSearchParams, options: MockHostOptions = {}): MockHost {
  const updates = mockUpdates(options.engineState ?? (() => "idle"));
  let installs = mockInstalls(scenario);
  const find = (channel: DiscordChannel) => {
    const i = installs.find((x) => x.channel === channel);
    if (!i) throw { code: "not_found", message: "That Discord install is gone." };
    return i;
  };
  const update = (channel: DiscordChannel, patch: Partial<DiscordIntegration>) => {
    installs = installs.map((x) => (x.channel === channel ? { ...x, ...patch } : x));
    return find(channel);
  };

  const page = params.get("page");
  const intent: LaunchIntent = {
    page: page === "unlock" ? "home" : PAGE_IDS.includes(page as PageId) ? (page as PageId) : null,
    welcome: params.has("welcome"),
    tray: false,
    unlock: page === "unlock" ? "discord" : null,
  };
  // The last "saved" settings file, so import can read it back in the browser preview.
  let savedFile: PickedFile | null = null;
  // Source picker refreshes so far: the made-up pictures change a little each time.
  let thumbnailTicks = 0;
  // Installed, not connected yet (the Browsers page shows Repair). Chrome has
  // Veil; Edge doesn't, and gets it a few looks after its folder is shown.
  const edge: BrowserStatus = { id: "edge", kind: "edge", name: "Edge", extension: "missing", extensionsPage: "edge://extensions", storeUrl: null };
  const browser: BrowserIntegration = {
    available: true,
    registered: false,
    browsers: [{ id: "chrome", kind: "chrome", name: "Chrome", extension: "on", extensionsPage: "chrome://extensions", storeUrl: null }, edge],
    folder: "C:\Users\you\AppData\Local\Veil\app\browser",
  };
  let edgeAddedIn = -1;

  return {
    kind: "mock",
    appInfo: async () => ({ version: "0.1.0", mica: false, debug: true }),
    launchIntent: async () => intent,
    ready: () => {},
    onNavigate: () => () => {},
    setTheme: () => {},
    integrations: {
      list: async () => {
        await delay(450);
        return structuredClone(installs);
      },
      setEnabled: async (channel, enabled) => {
        await delay(700);
        find(channel);
        return update(channel, { enabled, injected: enabled, loaderValid: enabled });
      },
      repair: async (channel) => {
        await delay(700);
        return update(channel, { injected: true, loaderValid: true });
      },
      restartDiscord: async (channel) => {
        await delay(1400);
        update(channel, { running: true });
      },
      browser: async () => {
        await delay(300);
        if (edgeAddedIn > 0 && --edgeAddedIn === 0) edge.extension = "on";
        return structuredClone(browser);
      },
      browserConnect: async () => {
        await delay(500);
        browser.registered = true;
        return structuredClone(browser);
      },
      browserStore: async () => {
        await delay(200);
        throw { code: "not_found", message: "Veil isn't in this browser's store yet. Add it from its folder instead." };
      },
    },
    updates: updates.api,
    // Same page the desktop app opens in the user's browser (public/).
    openTestSheet: async () => {
      window.open("/practice-sheet.html", "_blank", "noopener");
    },
    closeTestSheet: async () => {},
    // Browsers can't raise a Windows notification; the desktop app does.
    sendTestNotification: async () => {
      await delay(200);
    },
    openExternal: async (target) => {
      if (target === "github") {
        window.open(REPO_URL, "_blank", "noopener,noreferrer");
        return;
      }
      if (target === "browser_extension_folder") {
        // As if the folder were dragged into Edge: it shows up a few looks later.
        if (edge.extension === "missing") edgeAddedIn = 3;
        return;
      }
      throw { code: "unsupported", message: "Folders open in the desktop app, not in the browser preview." };
    },
    // Made-up pictures (mockThumbnails.ts); slower the first time, so the skeletons show.
    sourceThumbnails: async (ids, maxWidth) => {
      await delay(thumbnailTicks === 0 ? 500 : 120);
      thumbnailTicks += 1;
      return ids.map((id) => ({ id, image: mockThumbnail(id, maxWidth, thumbnailTicks) }));
    },
    settingsFile: {
      save: async (text, suggestedName) => {
        await delay(200);
        savedFile = { name: suggestedName, text };
        return suggestedName;
      },
      open: async () => {
        await delay(200);
        return savedFile ? structuredClone(savedFile) : null;
      },
    },
    quit: () => {},
    turnOff: async () => {
      await delay(150);
      options.turnOff?.();
    },
    turnOn: async () => {
      await delay(150);
      options.turnOn?.();
    },
    onTurnOffRequest: () => () => {},
    // Inert controls so browser screenshots match the real title bar.
    window: {
      minimize: () => {},
      toggleMaximize: () => {},
      close: () => {},
      isMaximized: async () => false,
      onResized: () => () => {},
    },
    debug: updates.debug,
  };
}
