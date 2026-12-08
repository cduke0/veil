// Pure helpers for editing the user's Config from the UI. They only shape
// input (trim, dedupe, normalise); the engine sanitises again on save.

import {
  ALWAYS_ON,
  applyOverlayPreset,
  CATEGORIES,
  CATEGORY_GROUP,
  categoryEnabled,
  categoryOnByDefault,
  type AppAction,
  type AppRule,
  type Category,
  type CategoryGroup,
  type Config,
  type OverlayPreset,
  type OverlayShow,
  type PrivateChannel,
  type Strictness,
  isChannelId,
} from "@shared/config";

/** Mirrors veil-core's limits (config.rs). */
export const MAX_LIST_ENTRIES = 500;
export const MAX_ENTRY_LEN = 200;
/** Mirrors veil-core's links.rs MAX_LINK_LEN. */
export const MAX_LINK_LEN = 1000;

export interface AddResult {
  list: string[];
  added: string[];
  /** Plain-English reason when nothing (or not everything) was added. */
  note: string | null;
}

/** Split pasted text ("a, b\nc") into entries. */
export function splitEntries(raw: string): string[] {
  return raw
    .split(/[\n,;]+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

/** Split pasted links on new lines and spaces only (links can hold commas). */
export function splitLinks(raw: string): string[] {
  return raw
    .split(/\s+/)
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
}

export interface AddOptions {
  /** Longest accepted entry (default MAX_ENTRY_LEN). */
  maxLen?: number;
  /** How pasted text splits into entries (default splitEntries). */
  split?: (raw: string) => string[];
}

/**
 * Add one or more entries to a word list. Case-insensitive dedupe, keeps the
 * user's casing, enforces the engine's limits.
 */
export function addEntries(
  list: readonly string[],
  raw: string,
  normalize: (s: string) => string = (s) => s,
  opts: AddOptions = {},
): AddResult {
  const maxLen = opts.maxLen ?? MAX_ENTRY_LEN;
  const next = [...list];
  const seen = new Set(list.map((s) => s.toLowerCase()));
  const added: string[] = [];
  let note: string | null = null;
  for (const part of (opts.split ?? splitEntries)(raw)) {
    const value = normalize(part.trim());
    if (!value) {
      note = "That doesn't look right.";
      continue;
    }
    if (value.length > maxLen) {
      note = `Keep each one under ${maxLen} characters.`;
      continue;
    }
    if (seen.has(value.toLowerCase())) {
      note = `“${value}” is already on the list.`;
      continue;
    }
    if (next.length >= MAX_LIST_ENTRIES) {
      note = `That's the limit of ${MAX_LIST_ENTRIES}.`;
      break;
    }
    seen.add(value.toLowerCase());
    next.push(value);
    added.push(value);
  }
  return { list: next, added, note };
}

export function removeEntry(list: readonly string[], value: string): string[] {
  return list.filter((s) => s !== value);
}

/** "https://www.MyBank.com/login" -> "mybank.com" (same as veil-core normalize_domain). */
export function normalizeDomain(input: string): string {
  let s = input.trim().toLowerCase();
  s = s.split("://").at(-1) ?? "";
  s = s.split(/[/?#]/)[0] ?? "";
  s = s.split("@").at(-1) ?? "";
  s = s.split(":")[0] ?? "";
  while (s.startsWith("www.")) s = s.slice(4);
  while (s.endsWith(".")) s = s.slice(0, -1);
  return s;
}

/**
 * "HTTPS://www.Example.com:443/Team/Doc/?x=1#top" -> "example.com/Team/Doc?x=1#top".
 * The stored form of a blocked link (veil-core links.rs normalize_link): no
 * scheme, user info, port or "www.", lowercase host, no trailing slash. The
 * engine cleans it again on save.
 */
export function normalizeLink(input: string): string {
  let s = input.trim().replace(/[\t\n\r]/g, "").replace(/\\/g, "/");
  const drive = s.replace(/^file:\/\/\//i, "");
  if (/^[a-z]:(\/|$)/i.test(drive)) return drive.replace(/\/+$/, "");
  const schemeEnd = s.indexOf("://");
  if (schemeEnd > 0 && /^[a-z0-9+.:-]+$/i.test(s.slice(0, schemeEnd))) s = s.slice(schemeEnd + 3);
  s = s.replace(/^\/+/, "");
  const end = s.search(/[/?#]/);
  const authority = end < 0 ? s : s.slice(0, end);
  const tail = end < 0 ? "" : s.slice(end);
  let host = authority.split("@").at(-1) ?? "";
  if (host.startsWith("[")) {
    const close = host.indexOf("]");
    if (close >= 0) host = host.slice(0, close + 1);
  } else {
    host = host.split(":")[0] ?? "";
  }
  host = host.toLowerCase();
  while (host.startsWith("www.")) host = host.slice(4);
  while (host.endsWith(".")) host = host.slice(0, -1);
  const hashAt = tail.indexOf("#");
  const beforeHash = hashAt < 0 ? tail : tail.slice(0, hashAt);
  const fragment = hashAt < 0 ? "" : tail.slice(hashAt + 1);
  const queryAt = beforeHash.indexOf("?");
  const path = (queryAt < 0 ? beforeHash : beforeHash.slice(0, queryAt)).replace(/\/+$/, "");
  const query = queryAt < 0 ? "" : beforeHash.slice(queryAt + 1);
  if (!host && !path) return "";
  return host + path + (query ? `?${query}` : "") + (fragment ? `#${fragment}` : "");
}

/** A stored link with something after the site (a page, query or fragment). */
export function linkHasPage(link: string): boolean {
  return /[/?#]/.test(link);
}

/** Loose check for the link field: a site with a dot (or a drive path), no spaces. */
export function looksLikeLink(link: string): boolean {
  if (!link || /\s/.test(link)) return false;
  if (/^[a-z]:(\/|$)/i.test(link)) return true;
  const host = link.split(/[/?#]/)[0] ?? "";
  return host.includes(".") || host.startsWith("[");
}

/** Loose check for the site field: something.tld, no spaces. */
export function looksLikeDomain(s: string): boolean {
  return /^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(s);
}

/** "C:\\Program Files\\Spotify\\Spotify.exe" or "Spotify" -> "spotify.exe". */
export function normalizeExe(input: string): string {
  let s = input.trim().replace(/^"+|"+$/g, "");
  s = s.split(/[\\/]/).at(-1) ?? "";
  s = s.trim().toLowerCase();
  if (!s) return "";
  if (!s.endsWith(".exe")) s = `${s}.exe`;
  return /^[a-z0-9 ._()+-]+\.exe$/.test(s) ? s : "";
}

export function upsertAppRule(rules: readonly AppRule[], exe: string, action: AppAction): AppRule[] {
  const name = normalizeExe(exe);
  if (!name) return [...rules];
  if (rules.some((r) => r.exe === name)) return rules.map((r) => (r.exe === name ? { ...r, action } : r));
  return [...rules, { exe: name, action }];
}

export function removeAppRule(rules: readonly AppRule[], exe: string): AppRule[] {
  return rules.filter((r) => r.exe !== exe);
}

// ---------------------------------------------------------------------------
// Categories

export const GROUP_ORDER: readonly CategoryGroup[] = [
  "logins_and_secrets",
  "personal_details",
  "money",
  "notifications",
  "discord",
  "browser",
  "coding",
  "gaming",
  "whole_apps_and_sites",
];

export function categoriesIn(group: CategoryGroup): Category[] {
  return CATEGORIES.filter((c) => CATEGORY_GROUP[c] === group);
}

/** Categories in a group the user can switch. */
export function togglableIn(group: CategoryGroup): Category[] {
  return categoriesIn(group).filter((c) => !ALWAYS_ON.has(c));
}

/** A category whose default depends on strictness (all other QR codes: on only under Paranoid). */
export function followsStrictness(c: Category): boolean {
  const relaxed = categoryOnByDefault(c, "relaxed");
  return categoryOnByDefault(c, "balanced") !== relaxed || categoryOnByDefault(c, "paranoid") !== relaxed;
}

export function setCategory(config: Config, category: Category, on: boolean): void {
  if (ALWAYS_ON.has(category)) return;
  // A switch flipped on a category that follows strictness is the user's
  // choice from then on, whatever strictness they pick later. Any other
  // category's key goes when it matches its one default.
  if (!followsStrictness(category) && on === categoryOnByDefault(category, config.strictness)) delete config.categories[category];
  else config.categories[category] = on;
}

/** Said on a category's row instead of its description, when something it needs is off. */
export function categoryNote(config: Config, c: Category): string | undefined {
  // QR codes are found in the same round as text (engine: veil-sense qr).
  if ((c === "login_qr" || c === "qr_code") && !config.scanning.ocr) return "Needs Read text on screen: QR codes are found while the screen is read.";
  return undefined;
}

export function setGroup(config: Config, group: CategoryGroup, on: boolean): void {
  for (const c of togglableIn(group)) setCategory(config, c, on);
}

export type GroupState = "on" | "off" | "mixed";

export function groupState(config: Config, group: CategoryGroup): GroupState {
  const cats = togglableIn(group);
  if (cats.length === 0) return "on";
  const on = cats.filter((c) => categoryEnabled(config, c)).length;
  return on === cats.length ? "on" : on === 0 ? "off" : "mixed";
}

export function enabledCount(config: Config): { on: number; total: number } {
  const togglable = CATEGORIES.filter((c) => !ALWAYS_ON.has(c));
  return { on: togglable.filter((c) => categoryEnabled(config, c)).length, total: togglable.length };
}

/** veil-core Strictness::default_holdback_ms. */
export function defaultHoldback(s: Strictness): number {
  return s === "relaxed" ? 50 : s === "paranoid" ? 200 : 100;
}

/**
 * Where the highlight overlay shows, as one choice. The engine combines two
 * settings (ViewerConfig::highlights_start_on): `viewer.overlay.show` and the
 * older `viewer.highlights` switch, so "always" needs both.
 */
export function overlayVisibility(config: Config): OverlayShow {
  const show = config.viewer.overlay.show;
  if (show === "never") return "never";
  if (show === "practice_only" || !config.viewer.highlights) return "practice_only";
  return "always";
}

/** Set both fields so older clients that only read `viewer.highlights` agree. */
export function setOverlayVisibility(config: Config, v: OverlayShow): void {
  config.viewer.overlay.show = v;
  config.viewer.highlights = v === "always";
}

/** Apply a preset's look; colour and visibility stay. */
export function setOverlayPreset(config: Config, preset: OverlayPreset): void {
  config.viewer.overlay = applyOverlayPreset(config.viewer.overlay, preset);
}

// ---------------------------------------------------------------------------
// Private Discord channels

/**
 * A channel id from what the user pasted: Discord's "Copy Link"
 * (https://discord.com/channels/<server>/<channel>, any client), or the id
 * itself ("Copy Channel ID"). Null for anything else, DMs included (DMs are
 * hidden anyway).
 */
export function parseChannelInput(raw: string): string | null {
  const s = raw.trim();
  if (isChannelId(s)) return s;
  const m = /^(?:https?:\/\/)?(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/channels\/(\d{1,25})\/(\d{1,25})(?:\/\d{1,25})?\/?$/i.exec(s);
  return m ? m[2]! : null;
}

export interface AddChannelResult {
  list: PrivateChannel[];
  /** Plain-English reason when nothing was added. */
  note: string | null;
}

export function addPrivateChannel(list: readonly PrivateChannel[], raw: string, name: string): AddChannelResult {
  const id = parseChannelInput(raw);
  if (!id) {
    const dm = /\/channels\/@me\//.test(raw);
    return {
      list: [...list],
      note: dm
        ? "That's a DM. DMs are hidden already, unless you press Show on one in Discord."
        : "Paste a channel link (right-click the channel in Discord, then Copy Link) or its ID.",
    };
  }
  if (list.some((c) => c.id === id)) return { list: [...list], note: "That channel is already on the list." };
  if (list.length >= MAX_LIST_ENTRIES) return { list: [...list], note: `The list is full (${MAX_LIST_ENTRIES}).` };
  return { list: [...list, { id, name: [...name.trim()].slice(0, MAX_ENTRY_LEN).join("") }], note: null };
}

export function removePrivateChannel(list: readonly PrivateChannel[], id: string): PrivateChannel[] {
  return list.filter((c) => c.id !== id);
}

/** What the list shows for a channel without a name. */
export function privateChannelTitle(c: PrivateChannel): string {
  return c.name || `Channel ending ${c.id.slice(-4)}`;
}
