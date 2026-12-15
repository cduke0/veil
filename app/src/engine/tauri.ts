// The real transport: Tauri commands and events from app/src-tauri.
// Command and event names are the backend contract (see docs/app.md).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Theme } from "@shared/config";
import type { DiscordChannel, EventMsg, Method, Params, Results } from "@shared/protocol";
import {
  toEngineError,
  type AppInfo,
  type BrowserIntegration,
  type ConnectionInfo,
  type DiscordIntegration,
  type EngineTransport,
  type ExternalTarget,
  type HostApi,
  type LaunchIntent,
  type NavigateRequest,
  type PickedFile,
  type SourceThumbnail,
  type Unsubscribe,
  type UpdateStatus,
  type WindowControls,
} from "./types";

/** Subscribe to a Tauri event and get a synchronous unsubscribe back. */
function subscribe<T>(event: string, cb: (payload: T) => void): Unsubscribe {
  let unlisten: UnlistenFn | null = null;
  let cancelled = false;
  listen<T>(event, (e) => cb(e.payload))
    .then((fn) => {
      if (cancelled) fn();
      else unlisten = fn;
    })
    .catch((e) => console.warn(`[veil] couldn't listen for ${event}`, e));
  return () => {
    cancelled = true;
    unlisten?.();
  };
}

async function command<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(name, args);
  } catch (e) {
    throw toEngineError(e);
  }
}

export function createTauriTransport(): EngineTransport {
  return {
    kind: "tauri",
    call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]> {
      return command<Results[M]>("engine_call", { method, params });
    },
    connection: () => command<ConnectionInfo>("engine_connection"),
    onEvent: (cb) => subscribe<EventMsg>("engine-event", cb),
    onConnection: (cb) => subscribe<ConnectionInfo>("engine-connection", cb),
  };
}

function windowControls(): WindowControls {
  const win = getCurrentWindow();
  return {
    minimize: () => void win.minimize(),
    toggleMaximize: () => void win.toggleMaximize(),
    close: () => void win.close(),
    isMaximized: () => win.isMaximized(),
    onResized: (cb) => {
      let unlisten: UnlistenFn | null = null;
      let cancelled = false;
      void win.onResized(() => cb()).then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
      return () => {
        cancelled = true;
        unlisten?.();
      };
    },
  };
}

export function createTauriHost(): HostApi {
  return {
    kind: "tauri",
    appInfo: () => command<AppInfo>("app_info"),
    launchIntent: () => command<LaunchIntent>("launch_intent"),
    ready: () => void command("app_ready").catch(() => {}),
    onNavigate: (cb) => subscribe<NavigateRequest>("navigate", cb),
    setTheme: (theme: Theme) => void command("set_theme", { theme }).catch(() => {}),
    integrations: {
      list: () => command<DiscordIntegration[]>("integrations_list"),
      setEnabled: (channel: DiscordChannel, enabled: boolean) =>
        command<DiscordIntegration>("integrations_set_enabled", { channel, enabled }),
      repair: (channel: DiscordChannel) => command<DiscordIntegration>("integrations_repair", { channel }),
      restartDiscord: (channel: DiscordChannel) => command<void>("integrations_restart_discord", { channel }),
      browser: () => command<BrowserIntegration>("integrations_browser"),
      browserConnect: () => command<BrowserIntegration>("integrations_browser_connect"),
      browserStore: (id: string) => command<void>("integrations_browser_store", { id }),
    },
    updates: {
      status: () => command<UpdateStatus>("update_status"),
      check: () => command<UpdateStatus>("update_check"),
      restart: () => command<void>("update_restart"),
      onStatus: (cb) => subscribe<UpdateStatus>("update-status", cb),
    },
    openTestSheet: () => command<void>("open_test_sheet"),
    closeTestSheet: () => command<void>("close_test_sheet"),
    sendTestNotification: () => command<void>("send_test_notification"),
    openExternal: (target: ExternalTarget) => command<void>("open_external", { target }),
    sourceThumbnails: (ids: string[], maxWidth: number) => command<SourceThumbnail[]>("source_thumbnails", { ids, maxWidth }),
    settingsFile: {
      save: (text: string, suggestedName: string) => command<string | null>("settings_file_save", { text, suggestedName }),
      open: () => command<PickedFile | null>("settings_file_open"),
    },
    quit: () => void command("quit_app").catch(() => {}),
    turnOff: () => command<void>("turn_off"),
    turnOn: () => command<void>("turn_on"),
    onTurnOffRequest: (cb) => subscribe<null>("turn-off-request", () => cb()),
    window: windowControls(),
  };
}
