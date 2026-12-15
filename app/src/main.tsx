import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import "./styles/index.css";
import { App } from "./App";
import { CrashGuard } from "./components/shell/CrashGuard";
import { MockEngine } from "./engine/mock";
import { createMockHost } from "./engine/mockHost";
import { createTauriHost, createTauriTransport } from "./engine/tauri";
import type { EngineTransport, HostApi } from "./engine/types";
import { AppearanceProvider } from "./lib/appearance";
import { TooltipProvider } from "./components/ui/overlay";
import { VeilStore } from "./store/store";
import { VeilProvider } from "./store/react";

// Outside Tauri (plain `vite` in a browser) or with ?mock, the UI runs on the
// in-memory mock engine. ?mock=onboarded skips setup, ?mock=nodiscord hides
// the fake Discord installs, ?page=<name> opens a page.
const params = new URLSearchParams(location.search);
const mock = params.has("mock") || !isTauri();
const scenario = params.get("mock") || null;

let transport: EngineTransport;
let host: HostApi;
if (mock) {
  const engine = new MockEngine({ onboarded: scenario === "onboarded", storage: sessionStorage });
  transport = engine.transport();
  host = createMockHost(scenario, params, {
    engineState: () => engine.status.state,
    turnOff: () => engine.debug.turnOff(),
    turnOn: () => engine.debug.reconnect(),
  });
  document.documentElement.dataset.mock = "";
} else {
  transport = createTauriTransport();
  host = createTauriHost();
}

const store = new VeilStore(transport);
store.start();

const info = await host.appInfo().catch(() => null);

const root = document.getElementById("root");
if (!root) throw new Error("#root missing");

createRoot(root).render(
  <StrictMode>
    <CrashGuard onClose={host.window?.close}>
      <VeilProvider store={store} host={host}>
        <AppearanceProvider mica={info?.mica ?? false}>
          <TooltipProvider>
            <App version={info?.version ?? __APP_VERSION__} />
          </TooltipProvider>
        </AppearanceProvider>
      </VeilProvider>
    </CrashGuard>
  </StrictMode>,
);
