// Settings files and the PIN lock, in words: the import preview's summary,
// export file names, PIN checks and waits. The engine does the real work
// (crates/veil-engine/src/settings_file.rs and lock.rs); this only shapes
// what the Security page shows.

import { PIN_MAX_LEN, PIN_MIN_LEN, type ImportPreview } from "@shared/protocol";

/** Plain names for config sections, as `config.importPreview` keys start. */
export const SETTING_SECTION_COPY: Record<string, string> = {
  enabled: "Veil on or off",
  strictness: "Strictness",
  categories: "What Veil hides",
  style: "How hidden things look",
  personalWords: "Your personal words",
  neverHide: "Words Veil never hides",
  appRules: "App rules",
  blockedSites: "Always-hidden sites",
  blockedLinks: "Always-hidden pages",
  hidePrivateWindows: "Private windows",
  hotkeys: "Hotkeys",
  stream: "Stream and pause screen",
  viewer: "Highlights and preview",
  scanning: "Scanning",
  performance: "Performance",
  game: "Games and videos",
  discord: "Discord",
  app: "App preferences",
  crashReports: "Crash reports",
};

export interface ImportLine {
  section: string;
  label: string;
  /** "3 → 5" for lists, "2 settings" for sections with several changes, else null. */
  detail: string | null;
}

/** One line per config section that would change, in the order the engine listed them. */
export function summarizeImport(preview: ImportPreview): ImportLine[] {
  const lines = new Map<string, { count: number; list: { before: number; after: number } | null }>();
  for (const c of preview.changes) {
    const section = c.key.split(".")[0] ?? c.key;
    const line = lines.get(section) ?? { count: 0, list: null };
    line.count += 1;
    if (c.key === section && typeof c.before === "number" && typeof c.after === "number") {
      line.list = { before: c.before, after: c.after };
    }
    lines.set(section, line);
  }
  return [...lines.entries()].map(([section, l]) => ({
    section,
    label: SETTING_SECTION_COPY[section] ?? section,
    detail: l.list ? `${l.list.before} → ${l.list.after}` : l.count > 1 ? `${l.count} settings` : null,
  }));
}

/** "veil-settings-2026-12-06.json" (local date). */
export function exportFileName(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `veil-settings-${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}.json`;
}

/** A PIN is 4 to 12 digits (the engine checks too). */
export function validPin(pin: string): boolean {
  return pin.length >= PIN_MIN_LEN && pin.length <= PIN_MAX_LEN && /^[0-9]+$/.test(pin);
}

/** Digits only, at most 12: what a PIN box keeps of what was typed or pasted. */
export function pinInput(raw: string): string {
  return raw.replace(/[^0-9]/g, "").slice(0, PIN_MAX_LEN);
}

/** "30 s", "2 min", "1 h" for a wait after wrong PINs (rounded up). */
export function formatWait(ms: number): string {
  const s = Math.max(1, Math.ceil(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.ceil(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.ceil(m / 60)} h`;
}

/** What a set PIN locks, for the Security page. */
export const LOCKED_ACTIONS = [
  "Changing settings, and importing a settings file",
  "Turning protection off",
  "Click to reveal, and removing your own hides",
  "Changing the pause picture",
  "Showing a hidden DM or private channel in Discord",
];

/** What always works, PIN or not. */
export const OPEN_ACTIONS = "Panic, pause, click to hide, spotlight, and starting or stopping protection always work, PIN or not.";

/** The way back in, for whoever forgot the PIN. */
export const FORGOT_PIN =
  "Delete the file lock.json in %LOCALAPPDATA%\\Veil (paste that into File Explorer's address bar). Veil notices within a few seconds and the PIN is gone; your settings stay as they are. Anyone signed in to this Windows account can do this: the PIN keeps Veil safe from people using it, not from the PC's owner.";
