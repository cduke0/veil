// Turning Veil off completely (docs/app.md#turning-veil-off). The engine goes
// first: `engine.shutdown` marks Veil off, ends any stream and exits (the PIN
// prompt comes up when Veil is locked). Then the app quits. Veil stays off,
// even after a restart, until the user opens it again.

import { toEngineError, type HostApi } from "@/engine/types";
import { TURN_OFF_COPY } from "@/lib/copy";
import type { VeilStore } from "@/store/store";

export type TurnOffResult = "off" | "cancelled" | "failed";

export async function turnVeilOff(store: VeilStore, host: HostApi): Promise<TurnOffResult> {
  try {
    // Without an engine there's nothing to ask: the app marks Veil off itself.
    if (store.getState().connection.state === "connected") await store.call("engine.shutdown", {});
    await host.turnOff();
    return "off";
  } catch (e) {
    const err = toEngineError(e);
    // The PIN prompt was cancelled: Veil stays on, nothing to say.
    if (err.code === "locked") return "cancelled";
    store.toast({ level: "error", title: TURN_OFF_COPY.failed, message: err.message });
    return "failed";
  }
}

export async function turnVeilOn(store: VeilStore, host: HostApi): Promise<boolean> {
  try {
    await host.turnOn();
    return true;
  } catch (e) {
    store.toast({ level: "error", title: TURN_OFF_COPY.off.failed, message: toEngineError(e).message });
    return false;
  }
}

// General's and Home's buttons open the confirm dialog from anywhere (the tray
// asks through the host's onTurnOffRequest).
const openers = new Set<() => void>();

export function askTurnOff(): void {
  for (const open of openers) open();
}

export function onAskTurnOff(open: () => void): () => void {
  openers.add(open);
  return () => {
    openers.delete(open);
  };
}
