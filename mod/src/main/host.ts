// Facts about the Discord we're running in: window handle, version, channel
// and which other client mods are loaded. Pure helpers here; the Electron and
// file-system glue lives in index.ts.

import type { DiscordChannel } from "@shared/protocol";

/** HWND from BrowserWindow.getNativeWindowHandle() as a decimal string. */
export function hwndFromBuffer(buf: Uint8Array | null | undefined): string {
  if (!buf || buf.length < 4) return "0";
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  if (buf.length >= 8) return view.getBigUint64(0, true).toString();
  return view.getUint32(0, true).toString();
}

export function channelFromReleaseChannel(value: unknown): DiscordChannel {
  const v = typeof value === "string" ? value.toLowerCase() : "";
  switch (v) {
    case "stable":
    case "ptb":
    case "canary":
    case "development":
      return v;
    default:
      return "unknown";
  }
}

/** Fallback when build_info.json is unreadable: Discord.exe, DiscordPTB.exe, DiscordCanary.exe, DiscordDevelopment.exe. */
export function channelFromExeName(exePath: string): DiscordChannel {
  const name = exePath.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  if (name.startsWith("discordptb")) return "ptb";
  if (name.startsWith("discordcanary")) return "canary";
  if (name.startsWith("discorddevelopment")) return "development";
  if (name === "discord.exe" || name === "discord") return "stable";
  return "unknown";
}

export interface BuildInfo {
  version: string | null;
  channel: DiscordChannel;
}

/** Parse `resources/build_info.json` ({"releaseChannel":"stable","version":"1.0.9271",...}). */
export function parseBuildInfo(text: string | null): BuildInfo {
  if (!text) return { version: null, channel: "unknown" };
  try {
    const v = JSON.parse(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text) as Record<string, unknown>;
    return {
      version: typeof v.version === "string" && /^[\w.+-]{1,32}$/.test(v.version) ? v.version : null,
      channel: channelFromReleaseChannel(v.releaseChannel),
    };
  } catch {
    return { version: null, channel: "unknown" };
  }
}

export const KNOWN_MODS = ["vencord", "equicord", "betterdiscord", "replugged"] as const;

export interface ModEvidence {
  /** Keys of require.cache (module file paths). */
  cacheKeys?: readonly string[];
  /** Text of discord_desktop_core/index.js. */
  coreIndexText?: string | null;
  /** First bytes of resources/app.asar (a mod shim is tiny and names its loader). */
  appAsarHead?: string | null;
}

const PATTERNS: [string, RegExp][] = [
  ["equicord", /equicord|equibop/i],
  ["vencord", /vencord/i],
  ["betterdiscord", /betterdiscord/i],
  ["replugged", /replugged/i],
];

function namesIn(text: string): string[] {
  const out: string[] = [];
  for (const [name, re] of PATTERNS) if (re.test(text)) out.push(name);
  // Equicord's files also say "vencord" (it's a fork); don't report both.
  if (out.includes("equicord")) return out.filter((n) => n !== "vencord");
  return out;
}

/**
 * Which other client mods are present. Only names are returned, never paths
 * (paths contain the Windows user name).
 */
export function detectMods(ev: ModEvidence): string[] {
  const found = new Set<string>();
  for (const key of ev.cacheKeys ?? []) {
    for (const n of namesIn(key)) found.add(n);
  }
  if (ev.appAsarHead) {
    const names = namesIn(ev.appAsarHead);
    for (const n of names) found.add(n);
    // A tiny app.asar that requires something we don't recognise is another loader.
    if (names.length === 0 && /require\(/.test(ev.appAsarHead) && ev.appAsarHead.length < 4096) found.add("unknown");
  }
  if (ev.coreIndexText) {
    for (const line of ev.coreIndexText.split(/\r?\n/)) {
      const t = line.trim();
      if (!t || t.includes("veil-loader") || /^module\.exports\s*=\s*require\(['"]\.\/core\.asar['"]\)/.test(t)) continue;
      if (!/require\(/.test(t)) continue;
      const names = namesIn(t);
      if (names.length) for (const n of names) found.add(n);
      else found.add("unknown");
    }
  }
  if (found.has("equicord")) found.delete("vencord");
  return [...found].sort();
}
