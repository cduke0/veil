import { useCallback, useEffect, useState } from "react";
import type { DiscordChannel, HealthReport } from "@shared/protocol";
import { toEngineError, type DiscordIntegration } from "@/engine/types";
import { useHost, useStore } from "@/store/react";

export type IntegrationsLoad =
  | { state: "loading" }
  | { state: "error"; message: string }
  | { state: "ready"; installs: DiscordIntegration[] };

const FRIENDLY: Record<string, string> = {
  discord_running: "Close Discord first, then try again.",
  mod_missing: "Veil's Discord files are missing. Reinstall Veil to fix this.",
  not_found: "That Discord install has moved or been removed.",
};

/** Discord installs from the backend (veil-inject) plus enable/repair/restart. */
export function useIntegrations() {
  const host = useHost();
  const store = useStore();
  const [load, setLoad] = useState<IntegrationsLoad>({ state: "loading" });
  const [busy, setBusy] = useState<Partial<Record<DiscordChannel, "toggle" | "repair" | "restart">>>({});

  const refresh = useCallback(() => {
    setLoad((l) => (l.state === "ready" ? l : { state: "loading" }));
    host.integrations
      .list()
      .then((installs) => setLoad({ state: "ready", installs }))
      .catch((e) => setLoad({ state: "error", message: toEngineError(e).message }));
  }, [host]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const replace = (next: DiscordIntegration) =>
    setLoad((l) => (l.state === "ready" ? { state: "ready", installs: l.installs.map((i) => (i.channel === next.channel ? next : i)) } : l));

  const withBusy = async (channel: DiscordChannel, kind: "toggle" | "repair" | "restart", fn: () => Promise<void>) => {
    setBusy((b) => ({ ...b, [channel]: kind }));
    try {
      await fn();
    } catch (e) {
      const err = toEngineError(e);
      store.toast({ level: "error", title: "Discord integration", message: FRIENDLY[err.code] ?? err.message });
    } finally {
      setBusy((b) => ({ ...b, [channel]: undefined }));
    }
  };

  /** `quiet`: the caller shows its own "restart Discord" hint. */
  const setEnabled = (install: DiscordIntegration, enabled: boolean, quiet = false) =>
    withBusy(install.channel, "toggle", async () => {
      const next = await host.integrations.setEnabled(install.channel, enabled);
      replace(next);
      if (enabled && next.running && !quiet) {
        store.toast({ level: "info", title: `Restart ${next.name} to finish`, message: "Veil loads the next time Discord starts." });
      }
    });

  const repair = (install: DiscordIntegration) =>
    withBusy(install.channel, "repair", async () => {
      replace(await host.integrations.repair(install.channel));
      store.toast({ level: "success", title: `${install.name} repaired` });
    });

  const restart = (install: DiscordIntegration) =>
    withBusy(install.channel, "restart", async () => {
      await host.integrations.restartDiscord(install.channel);
      store.toast({ level: "success", title: `${install.name} is restarting` });
      refresh();
    });

  return { load, busy, refresh, setEnabled, repair, restart };
}

/**
 * Veil is loaded in this running Discord: its mod reported to the engine
 * (the engine lists a `discord.selftest.<channel>` check while it's attached).
 */
export function veilLoadedIn(i: DiscordIntegration, health: HealthReport | null): boolean {
  return !!health?.checks.some((c) => c.id === `discord.selftest.${i.channel}`);
}

/**
 * Discord is running with Veil turned on but not loaded: only then does a
 * restart help. Unknown (engine not connected) counts as "no".
 */
export function needsRestart(i: DiscordIntegration, health: HealthReport | null): boolean {
  return i.enabled && i.coreFound && i.injected && i.loaderValid && i.running && health !== null && !veilLoadedIn(i, health);
}

/** Plain status for one install. */
export function installStatus(i: DiscordIntegration): { label: string; tone: "ok" | "neutral" | "warn" } {
  if (!i.coreFound) return { label: "Not fully installed", tone: "warn" };
  if (!i.enabled) return { label: "Off", tone: "neutral" };
  if (!i.injected || !i.loaderValid) return { label: "Needs repair", tone: "warn" };
  return { label: "On", tone: "ok" };
}
