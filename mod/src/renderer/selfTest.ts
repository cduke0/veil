// The mod's self-test: which Discord hooks resolved. Critical checks gate Go
// Live protection (a failure shows "Veil can't protect this stream"); the rest
// are warnings. Runs at startup and before every Go Live; the report goes to
// the engine in discord.attach. Messages are fixed strings, never content.

import type { ConnectionState } from "@shared/bridge";
import type { Check, SelfTestReport } from "@shared/protocol";

export interface Probe {
  webpack: boolean;
  dispatcher: boolean;
  interceptor: boolean;
  streamingStore: boolean;
  /** Store source getters or wrapped media-engine setters exist (post-start verification). */
  verify: boolean;
  engine: ConnectionState;
  outputSourceId: string | null;
  streamerModeStore: boolean;
  channelStores: boolean;
  mediaEngineSetters: number;
  /** The stream's sound can follow the picked source (Discord's native utils and the guarded setters). */
  streamSound: boolean;
  /** Streamer Mode's "Disable Sounds" can be read and set (muting Discord's sounds while live). */
  muteSounds: boolean;
  /** Selector group id -> resolved at least once this run. */
  domGroups: ReadonlyMap<string, boolean>;
  /** Checks reported by the UI (mount points). */
  uiChecks: readonly Check[];
}

const ENGINE_MESSAGE: Record<ConnectionState, string> = {
  connected: "Connected to the Veil engine.",
  connecting: "Still connecting to the Veil engine.",
  disconnected: "The Veil engine isn't running.",
  engine_missing: "Veil isn't installed properly (the engine wasn't found).",
  off: "Veil is turned off. Open Veil to turn it back on.",
};

function check(id: string, ok: boolean, critical: boolean, okMsg: string, failMsg: string): Check {
  return { id, ok, critical, message: ok ? okMsg : failMsg };
}

export function buildSelfTest(p: Probe): SelfTestReport {
  const checks: Check[] = [
    check("webpack", p.webpack, true, "Found Discord's modules.", "Veil couldn't hook into this Discord version."),
    check("flux_dispatcher", p.dispatcher, true, "Found Discord's dispatcher.", "Veil couldn't find Discord's dispatcher."),
    check("flux_interceptor", p.interceptor, true, "Go Live hook installed.", "Veil couldn't install its Go Live hook."),
    check("stream_store", p.streamingStore, true, "Found Discord's streaming state.", "Veil couldn't find Discord's streaming state."),
    check("stream_verify", p.verify, true, "Veil can confirm what a stream captures.", "Veil can't confirm what Discord's stream captures on this version."),
    { id: "engine_connected", ok: p.engine === "connected", critical: true, message: ENGINE_MESSAGE[p.engine] },
    check("output_source", p.outputSourceId !== null, true, "Protected window ready.", "Veil's protected window isn't ready yet."),
    check("streamer_mode_store", p.streamerModeStore, false, "Streamer Mode available.", "Auto Streamer Mode isn't available on this version."),
    check("channel_stores", p.channelStores, false, "Channel info available.", "Stream context and DM detection fall back to the URL."),
    check(
      "media_engine_setters",
      p.mediaEngineSetters > 0,
      false,
      `Guarding ${p.mediaEngineSetters} capture source setter(s).`,
      "The extra capture-source guard isn't available on this version.",
    ),
    check(
      "stream_sound",
      p.streamSound,
      false,
      "Stream sound follows the screen or window you share.",
      "Viewers may hear no stream sound on this Discord version.",
    ),
    check(
      "mute_sounds",
      p.muteSounds,
      false,
      "Discord's sounds can be muted while live.",
      "Veil can't mute Discord's sounds while live on this version.",
    ),
  ];
  for (const [id, ok] of p.domGroups) {
    checks.push(check(`dom:${id}`, ok, false, "Found on screen.", "Not found yet (only shows up in some views)."));
  }
  for (const c of p.uiChecks) checks.push({ ...c, critical: false });
  return { checks };
}

/** Human-readable reasons protection is unavailable ([] = available). */
export function criticalProblems(report: SelfTestReport): string[] {
  const out: string[] = [];
  for (const c of report.checks) if (c.critical && !c.ok && !out.includes(c.message)) out.push(c.message);
  return out;
}

export function sameReport(a: SelfTestReport | null, b: SelfTestReport): boolean {
  if (!a || a.checks.length !== b.checks.length) return false;
  return a.checks.every((c, i) => {
    const d = b.checks[i]!;
    return c.id === d.id && c.ok === d.ok && c.critical === d.critical && c.message === d.message;
  });
}
