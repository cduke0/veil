// Mirror of crates/veil-protocol/src/lib.rs. Spec: docs/ipc-protocol.md.
// Keep in sync by hand: change both in the same commit.

import type { Category, ColorScheme, Config, Strictness } from "./config";

export const PROTOCOL_VERSION = 1;

/** Largest picture file `pause.setImage` takes, in bytes (before base64). */
export const PAUSE_IMAGE_MAX_BYTES = 768_000;

/** Secrets vault limits (mirror of veil-core `detect::vault`). Characters, after trimming. */
export const VAULT_MIN_CHARS = 6;
/** Values shorter than this only match as a whole word. */
export const VAULT_WHOLE_WORD_BELOW = 8;
export const VAULT_MAX_CHARS = 4096;
export const VAULT_MAX_ENTRIES = 64;
export const VAULT_MAX_LABEL_CHARS = 64;
/** A PIN is 4 to 12 digits (`lock.set`). */
export const PIN_MIN_LEN = 4;
export const PIN_MAX_LEN = 12;

/** Largest settings file `config.importPreview` / `config.import` take, in bytes. */
export const SETTINGS_FILE_MAX_BYTES = 384 * 1024;

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** %LOCALAPPDATA%\Veil\engine.json */
export interface EngineInfo {
  pipe: string;
  token: string;
  pid: number;
  engineVersion: string;
  protocolVersion: number;
}

/** %LOCALAPPDATA%\Veil\install.json */
export interface InstallManifest {
  version: string;
  appPath?: string | null;
  enginePath: string;
  cliPath: string;
  modDir: string;
  dev: boolean;
}

// ---------------------------------------------------------------------------
// Envelopes

export interface RequestMsg<M extends Method = Method> {
  id?: number;
  method: M;
  params: Params[M];
}

export type ErrorCode =
  | "unauthorized"
  | "bad_request"
  | "unknown_method"
  | "not_ready"
  | "no_session"
  | "unsupported"
  | "internal"
  /** A PIN is set and this connection isn't unlocked (`lock.unlock`). */
  | "locked";

export interface ResponseMsg {
  id: number;
  ok: boolean;
  result?: unknown;
  error?: { code: ErrorCode; message: string };
}

export type EventMsg =
  | { event: "status"; data: Status }
  | { event: "health"; data: HealthReport }
  | { event: "notice"; data: Notice }
  | { event: "hotkey"; data: { action: HotkeyAction } }
  | { event: "pickResult"; data: PickResult }
  | { event: "config"; data: Config }
  /** `discord.hideShown` was called: Discord mods hide what's shown again. */
  | { event: "discordHideShown"; data: Record<string, never> }
  /** A spotlight pick finished: what's spotlit now, or null (cancelled or nothing there; unchanged). */
  | { event: "spotlightResult"; data: { spotlight: SpotlightKind | null } }
  /** A click to reveal finished. */
  | { event: "revealResult"; data: RevealResult }
  /** A protected stream ended and its report was saved on this PC (kinds, counts and times only). */
  | { event: "reportReady"; data: ReportSummary }
  /** The lifetime counter changed (a stream ended, or it was reset). */
  | { event: "lifetime"; data: LifetimeStats }
  /** The PIN lock changed (set, removed, locked, Discord unlocked): ask `lock.status` again. */
  | { event: "lock"; data: { set: boolean } }
  /** Protecting or practising started or stopped. The only event a `browser` client gets. */
  | { event: "browserActive"; data: { active: boolean } };

export type EventName = EventMsg["event"];
export type EventData<E extends EventName> = Extract<EventMsg, { event: E }>["data"];

// ---------------------------------------------------------------------------
// Methods

/** `browser`: the browser extension's native host; it may only call `browser.*` (docs/browser-extension.md). */
export type ClientKind = "app" | "discord_mod" | "cli" | "setup" | "test" | "browser";
export type DiscordChannel = "stable" | "ptb" | "canary" | "development" | "unknown";
export type StreamKind = "standalone" | "dm" | "group_dm" | "guild_voice" | "stage" | "call" | "unknown";
export type PickMode = "click" | "box";
export type HotkeyAction =
  | "panic"
  | "pause"
  | "pick_hide"
  | "hide_front_app"
  | "preview"
  | "highlights"
  | "protection_off"
  | "spotlight"
  | "reveal";
/** What a spotlight shows; `window_gone`: its window isn't on screen, so everything is curtained. */
export type SpotlightKind = "window" | "area" | "window_gone";

/**
 * `revealed`: that one thing shows until it changes. `not_allowed`: password fields, password managers,
 * always-hidden apps, sites and links, private windows. `unsupported`: a cover reveal can't lift (whole
 * windows, "checking", Discord's own areas, your own hides, the Spotlight curtain, app-text-only finds).
 */
export type RevealOutcome = "revealed" | "nothing" | "not_allowed" | "unsupported" | "cancelled";

/**
 * An open "not sure" prompt: Veil covered something it isn't sure is private. By kind only:
 * never the text, where it is or which app.
 */
export interface NotSurePrompt {
  /** Opaque, per engine run; `notSure.answer` names it. */
  id: string;
  category: Category;
  /** How many more things Veil isn't sure about are waiting (covered, not asked about yet). */
  more: number;
}

/** `keep`: keep it covered. `show`: show it like click to reveal (until it changes). `keep_all`: it and everything waiting. */
export type NotSureChoice = "keep" | "show" | "keep_all";
/** `gone`: that prompt isn't open any more (answered elsewhere, timed out, or it went away); it stays covered. */
export type NotSureOutcome = "kept" | "shown" | "gone";

export interface RevealResult {
  outcome: RevealOutcome;
  /** The kind of thing clicked (kind only). */
  category?: Category | null;
}
export type EngineState = "idle" | "practice" | "starting" | "live" | "stopping";

export interface Check {
  id: string;
  ok: boolean;
  critical: boolean;
  message: string;
}

export interface SelfTestReport {
  checks: Check[];
}

export interface CssRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Mirror of GateKind: the kinds of channel the DM / private channel gate hides. */
export type GateKind = "dm" | "group_dm" | "private_channel";

/** Mirror of DiscordGate: by kind only, never ids or names. */
export interface DiscordGate {
  /** The open channel is one the gate hides; null for any other view. */
  kind: GateKind | null;
  /** Shown for this visit: it reaches the stream. */
  shown: boolean;
}

export interface DomRegion {
  key: string;
  rect: CssRect;
  category: Category;
}

export interface StreamContext {
  kind: StreamKind;
  guildId?: string | null;
  channelId?: string | null;
}

export interface Toggle {
  on?: boolean | null;
}

export interface Params {
  hello: { token: string; client: ClientKind; clientVersion: string; protocolVersion: number };
  "config.get": Record<string, never>;
  "config.set": { config: Config };
  "status.get": Record<string, never>;
  "health.check": Record<string, never>;
  "sources.list": Record<string, never>;
  "discord.attach": {
    hwnd: string;
    pid: number;
    discordVersion: string;
    channel: DiscordChannel;
    modVersion: string;
    coexistingMods: string[];
    selfTest: SelfTestReport;
  };
  /**
   * `gate` omitted or null: not measuring, the engine keeps this Discord window covered.
   * `theme`: Discord's light or dark theme; omitted or null when the mod can't tell.
   * The engine reads a value it doesn't know (from a newer mod) as null and keeps the rest.
   */
  "discord.regions": { seq: number; dpr: number; regions: DomRegion[]; gate?: DiscordGate | null; theme?: ColorScheme | null };
  "session.prepare": Record<string, never>;
  "session.start": {
    realSourceId: string;
    sourceName?: string | null;
    displayBounds?: Rect | null;
    /** Discord passes the swapped-in id; the Veil app omits it. */
    outputSourceId?: string | null;
    context: StreamContext;
  };
  "session.stop": { sessionId?: string | null };
  "practice.set": { enabled: boolean; sourceId?: string | null };
  "control.panic": Toggle;
  "control.pause": Toggle;
  "control.pickHide": { mode: PickMode };
  /** `page`: hide only the page the browser in front shows (a blocked link). */
  "control.hideFrontApp": { page?: boolean };
  "control.clearManual": Record<string, never>;
  "control.preview": Toggle;
  "control.highlights": Toggle;
  "discord.hideShown": Record<string, never>;
  /**
   * Text the user is pasting into a chat (the paste guard). The engine only classifies it: never
   * logged, kept or echoed.
   */
  "paste.check": { text: string };
  /**
   * Protection off for `minutes` (1–120, clamped; default `stream.protectionOffMinutes`). It turns
   * itself back on and ends with the session. Under Paranoid only with `confirmed: true` (else `bad_request`).
   */
  "control.protectionOff": { minutes?: number | null; confirmed?: boolean };
  "control.protectionOn": Record<string, never>;
  /**
   * Show only one window or area; curtain off the rest. `{}` toggles (on: the window in front).
   * `pick` lets the user click a window or drag an area; the outcome comes as `spotlightResult`.
   */
  "control.spotlight": { on?: boolean | null; pick?: PickMode | null };
  /** Click one covered thing to show it, just this once; the outcome comes as `revealResult`. */
  "control.reveal": Record<string, never>;
  /** Cover everything revealed again. */
  "control.clearReveals": Record<string, never>;
  /**
   * The pause screen's picture: a PNG, JPEG, GIF or BMP file as base64 (at most
   * `PAUSE_IMAGE_MAX_BYTES` before encoding). Shrunk to fit 1920x1080, stored next to
   * config.json and switched on (`stream.pauseImage`).
   */
  "pause.setImage": { data: string };
  /** Forget the pause picture and switch it off. */
  "pause.clearImage": Record<string, never>;
  /** A small PNG of the pause picture (base64, at most 480x270) for a preview. */
  "pause.getImage": Record<string, never>;
  /** Answer the open "not sure" prompt (`Status.notSure`). A stale id answers nothing (`gone`). */
  "notSure.answer": { id: string; choice: NotSureChoice };
  /**
   * Safe-start check: what private things are open right before going live, for what is about to be
   * shared (as for `session.start`; omitted or unknown: every screen). Kinds and counts only. Takes up
   * to about 1.5 s while idle.
   */
  "safeStart.check": { sourceId?: string | null; displayBounds?: Rect | null };
  /** "Hide it": minimize windows the latest check offered (`ids` omitted: all of them). */
  "safeStart.hide": { checkId: string; ids?: string[] | null };
  /**
   * Save a value in the secrets vault (the Veil app only; other clients get `unsupported`). The
   * value only travels app to engine: nothing ever sends it back. `label` is trimmed and cut to
   * `VAULT_MAX_LABEL_CHARS`; `value` must be `VAULT_MIN_CHARS`..`VAULT_MAX_CHARS` once trimmed.
   */
  "vault.add": { label?: string; value: string };
  /** What the vault holds, never a value or any part of one (the Veil app only). */
  "vault.list": Record<string, never>;
  /** Forget one saved value (the Veil app only). */
  "vault.remove": { id: string };
  /** Forget every saved value and delete the vault file, whatever state it was in (the Veil app only). */
  "vault.clear": Record<string, never>;
  /** The stream reports kept on this PC, newest first. */
  "reports.list": Record<string, never>;
  /** One stream report (`bad_request` when it isn't there). */
  "reports.get": { id: string };
  /** Delete one stream report. */
  "reports.delete": { id: string };
  /** Delete every stream report. */
  "reports.clear": Record<string, never>;
  /** The lifetime counter. */
  "lifetime.get": Record<string, never>;
  /** Start the lifetime counter over from zero. */
  "lifetime.reset": Record<string, never>;
  /** How much of the PC Veil is using (sampled at most once a second). */
  "perf.get": Record<string, never>;
  /** Is a PIN set, and is this connection unlocked? */
  "lock.status": Record<string, never>;
  /**
   * Unlock this connection with the PIN (a few minutes after its last guarded call). `discord`: also
   * unlock the Discord mods connected now. Never log or echo the PIN.
   */
  "lock.unlock": { pin: string; discord?: boolean };
  /** Lock every connection again now (and hide a DM shown in Discord). */
  "lock.lock": Record<string, never>;
  /** Set the PIN, or change it (`oldPin` needed when one is set). */
  "lock.set": { pin: string; oldPin?: string | null };
  /** Remove the PIN (needs it). */
  "lock.clear": { pin: string };
  /** The settings as a file's text (no PIN, pause picture or this-PC-only settings). */
  "config.export": Record<string, never>;
  /** What importing this settings file would change, without changing it. */
  "config.importPreview": { text: string };
  /** Import a settings file (sanitized like config.set; needs the PIN when locked). */
  "config.import": { text: string };
  /** Browser extension only (`browser` clients), first on its connection. */
  "browser.attach": BrowserAttach;
  /** Browser extension only: run the detectors over page text. Stateless; nothing is kept. */
  "browser.scan": { blocks: BrowserBlock[] };
  /** Browser extension only (notification): what one window's active tab shows. */
  "browser.page": BrowserPage;
  /** Browser extension only (notification): the window closed. */
  "browser.gone": { window: number };
  /**
   * Turn Veil off: end any session, write `off.json` (nothing starts the engine again until the user
   * opens Veil), reply, then exit. App, CLI and tests only (`unsupported` for others); needs the PIN.
   */
  "engine.shutdown": Record<string, never>;
}

export interface Results {
  hello: { engineVersion: string; protocolVersion: number; capabilities: string[] };
  "config.get": Config;
  "config.set": Config;
  "status.get": Status;
  "health.check": HealthReport;
  "sources.list": SourceList;
  "discord.attach": Record<string, never>;
  "discord.regions": never;
  "session.prepare": { outputSourceId: string; outputHwnd: string };
  "session.start": { sessionId: string; outputSourceId: string; outputHwnd: string };
  "session.stop": Record<string, never>;
  "practice.set": Record<string, never>;
  "control.panic": { on: boolean };
  "control.pause": { on: boolean };
  "control.pickHide": Record<string, never>;
  "control.hideFrontApp": { added: { kind: "app" | "site" | "link"; value: string } | null };
  "control.clearManual": Record<string, never>;
  "control.preview": { on: boolean };
  "control.highlights": { on: boolean };
  "discord.hideShown": Record<string, never>;
  /** The kinds of secret found, each once (empty: none). */
  "paste.check": { categories: PasteCategory[] };
  "control.protectionOff": { remainingMs: number };
  "control.protectionOn": Record<string, never>;
  "control.spotlight": { on: boolean; picking: boolean };
  "control.reveal": Record<string, never>;
  "control.clearReveals": Record<string, never>;
  "pause.setImage": { width: number; height: number };
  "pause.clearImage": Record<string, never>;
  /** `image` is null without a picture; `width`/`height`: the picture as used. */
  "pause.getImage": { image: string | null; width: number; height: number };
  "notSure.answer": { outcome: NotSureOutcome };
  "safeStart.check": SafeStartReport;
  /** How many windows were minimized. */
  "safeStart.hide": { hidden: number };
  "vault.add": VaultEntryInfo;
  "vault.list": VaultListing;
  "vault.remove": Record<string, never>;
  "vault.clear": Record<string, never>;
  "reports.list": { reports: ReportSummary[] };
  "reports.get": StreamReport;
  "reports.delete": { deleted: boolean };
  "reports.clear": { deleted: number };
  "lifetime.get": LifetimeStats;
  "lifetime.reset": LifetimeStats;
  "perf.get": PerfStats;
  "lock.status": LockInfo;
  "lock.unlock": LockAttempt;
  "lock.lock": Record<string, never>;
  "lock.set": LockAttempt;
  "lock.clear": LockAttempt;
  "config.export": { text: string };
  "config.importPreview": ImportPreview;
  "config.import": Config;
  "browser.attach": { active: boolean };
  "browser.scan": { hits: BrowserHit[] };
  "browser.page": Record<string, never>;
  "browser.gone": Record<string, never>;
  "engine.shutdown": Record<string, never>;
}

// ---------------------------------------------------------------------------
// Browser extension (docs/browser-extension.md; mirrored in browser/src/shared/protocol.ts)

export type BrowserKind = "chrome" | "edge" | "brave" | "opera" | "vivaldi" | "chromium" | "other";

export interface BrowserAttach {
  browser: BrowserKind;
  /** Filled in by the native host (the browser process that started it); the extension sends 0. */
  browserPid: number;
  extensionVersion: string;
}

/** One block of page text. `text` ≤ 20 000 UTF-16 units, `before`/`after` ≤ 256 (neighbouring text, for labels). */
export interface BrowserBlock {
  id: number;
  text: string;
  before: string;
  after: string;
  /** An input's value. */
  field: boolean;
}

/** UTF-16 offsets into the block's `text`. */
export interface BrowserHit {
  block: number;
  start: number;
  end: number;
  category: Category;
  confidence: number;
}

/** A browser window as `chrome.windows` gives it (DIPs). */
export interface BrowserWindow {
  id: number;
  left: number;
  top: number;
  width: number;
  height: number;
  focused: boolean;
  state: string;
  incognito: boolean;
}

/** What one window's active tab shows. Rects are CSS px relative to the top frame's viewport. */
export interface BrowserPage {
  seq: number;
  window: BrowserWindow;
  tab: number;
  url?: string;
  /** The content script measured this tab's page. */
  ready: boolean;
  /** Everything visible outside `media` is text the extension reported. */
  complete: boolean;
  /** Wall clock (Unix ms) when the content script measured the page; 0 when not ready. */
  measuredAt: number;
  dpr: number;
  viewport: { w: number; h: number };
  hits: { rect: CssRect; category: Category; confidence: number }[];
  passwords: { rect: CssRect; revealed: boolean }[];
  media: CssRect[];
}

/** Whole windows of one private kind. `ids` are opaque, for `safeStart.hide`, and may be fewer than `count`. */
export interface SafeStartWindows {
  category: Category;
  count: number;
  ids: string[];
}

/** Things of one kind found on screen (in how many windows). */
export interface SafeStartText {
  category: Category;
  count: number;
}

/** Mirror of SafeStartReport: kinds and counts only, never titles, URLs, text or exe names. */
export interface SafeStartReport {
  /** This check's id (random, per check). */
  checkId: string;
  /** Nothing worth a warning was found. */
  clean: boolean;
  /** Screen checks answered in time; false means the check may have missed things. */
  complete: boolean;
  /** Most important first. */
  windows: SafeStartWindows[];
  /** Most important first. */
  text: SafeStartText[];
}


/**
 * Mirror of VaultStatus. `ready`: open (maybe empty). `locked`: Windows won't unlock it (another
 * account or PC). `damaged`: not a Veil vault, or broken. `unavailable`: couldn't be read.
 */
export type VaultStatus = "ready" | "locked" | "damaged" | "unavailable";
/** Mirror of VaultLength: 6–11, 12–31, 32+ characters. */
export type VaultLength = "short" | "medium" | "long";
/** Mirror of VaultMatching: how a saved value is found. */
export type VaultMatching = "full" | "whole_word" | "exact_only";

/** One saved value as the app sees it: never the value or any part of it. */
export interface VaultEntryInfo {
  id: string;
  label: string;
  length: VaultLength;
  matching: VaultMatching;
  /** Unix milliseconds. */
  addedMs: number;
}

export interface VaultListing {
  status: VaultStatus;
  /** Oldest first; empty unless `status` is `ready`. */
  entries: VaultEntryInfo[];
  maxEntries: number;
}

/** `lock.status`: the PIN lock as this connection sees it. */
export interface LockInfo {
  /** A PIN is set. */
  set: boolean;
  /** This connection may change settings and turn protection down (always true without a PIN). */
  unlocked: boolean;
  /** How long this connection stays unlocked without using it; null without a PIN and while locked. */
  unlockMs?: number | null;
  /** After wrong PINs: how long until the next try is allowed. */
  retryMs?: number | null;
  /** The lock file can't be read: locked until it's reset by hand. */
  damaged?: boolean;
}

/** `lock.unlock`, `lock.set`, `lock.clear`: whether the PIN was right. */
export interface LockAttempt {
  ok: boolean;
  /** Wrong PIN or too soon: ms until the next try (null: try again now). */
  retryMs?: number | null;
}

/** `config.importPreview`: what would change, by setting name (never values). */
export interface ImportPreview {
  /** The file's format version (0: a bare config.json). */
  formatVersion: number;
  /** Made by a newer Veil: settings this one doesn't know are skipped. */
  newer: boolean;
  /** `key`: a config field ("strictness") or a section's field ("style.kind"); lists carry counts. */
  changes: { key: string; before?: number | null; after?: number | null }[];
  /** Settings in the file this Veil couldn't use, by name (at most 20). */
  skipped: string[];
}

/** What `paste.check` reports: the secret kinds of veil-core's PASTE_CATEGORIES. */
export type PasteCategory = Extract<Category, "password" | "api_key" | "private_key" | "seed_phrase" | "vault_secret">;

/** Mirror of PASTE_CATEGORIES, in the order the engine reports them. */
export const PASTE_CATEGORIES: readonly PasteCategory[] = ["password", "api_key", "private_key", "seed_phrase", "vault_secret"];

export type Method = keyof Params;

/**
 * Mirror of GUARDED in crates/veil-engine/src/ipc/conn.rs: while a PIN is set, these need the calling
 * connection unlocked (`lock.unlock`), else they fail with `locked`. Everything else stays open.
 */
export const GUARDED_METHODS: readonly Method[] = [
  "config.set",
  "config.import",
  "control.protectionOff",
  "control.reveal",
  "control.clearManual",
  "pause.setImage",
  "pause.clearImage",
  "vault.remove",
  "vault.clear",
  "engine.shutdown",
];

// ---------------------------------------------------------------------------
// Status / health

export interface Status {
  state: EngineState;
  panic: boolean;
  paused: boolean;
  failsafe: boolean;
  /**
   * A game is the focused window while protecting: with `game.mode` its moving picture is read
   * less often, and with `game.hideHighlights` highlights pause (`highlights` keeps the session's
   * toggle). Missing from older engines.
   */
  gameInFront?: boolean;
  hiddenCount: number;
  sessionHiddenTotal: number;
  byCategory: Partial<Record<Category, number>>;
  fps: number;
  latencyMs: number;
  sessionId?: string | null;
  sessionKind?: StreamKind | null;
  outputSourceId?: string | null;
  preview: boolean;
  highlights: boolean;
  /** A DM or private channel the user showed is on stream now (kind only). */
  discordShown?: GateKind | null;
  /** Protection is off: ms until it turns itself back on. Null/missing while protection is on. */
  protectionOffMs?: number | null;
  /** A spotlight is on: what it shows. */
  spotlight?: SpotlightKind | null;
  /** How many things the user revealed are shown now. */
  revealedCount?: number;
  /** The open "not sure" prompt (one at a time), if any. Missing from older engines. */
  notSure?: NotSurePrompt | null;
}

// ---------------------------------------------------------------------------
// Stream reports, the lifetime counter, the performance meter (kinds, counts and times only)

/** Mirror of REPORT_VERSION. */
export const REPORT_VERSION = 1;

/** One report in `reports.list`, and the `reportReady` event. */
export interface ReportSummary {
  /** `<startedAt>-<sessionId>`. */
  id: string;
  /** The session the report is about (`Status.sessionId` while it ran). */
  sessionId: string;
  sessionKind: StreamKind;
  /** Wall-clock start and end, Unix ms. */
  startedAt: number;
  endedAt: number;
  durationMs: number;
  /** Distinct things hidden. */
  hiddenTotal: number;
  byCategory: Partial<Record<Category, number>>;
  /** Near misses caught within the hold-back. */
  heldBack: number;
  /** Things covered after the hold-back ran out. */
  late: number;
}

export interface StreamReport {
  version: number;
  id: string;
  sessionId: string;
  sessionKind: StreamKind;
  startedAt: number;
  endedAt: number;
  durationMs: number;
  /** Settings when the stream started. `holdbackMs` is the shortest stream delay. */
  strictness: Strictness;
  holdbackMs: number;
  /** With the adaptive delay on: the longest it may grow to. */
  maxDelayMs?: number;
  /** With the adaptive delay on: the longest it reached. */
  peakDelayMs?: number;
  hiddenTotal: number;
  /** Sums to `hiddenTotal`. */
  byCategory: Partial<Record<Category, number>>;
  /** The most things hidden at once. */
  peakHidden: number;
  timeline: Timeline;
  nearMisses: NearMisses;
  /** Panic, pause, protection off and fail-safe periods, in order. */
  spans: ReportSpan[];
  /** Periods past the cap, only counted in `nearMisses`. */
  spansDropped: number;
}

export interface Timeline {
  bucketMs: number;
  buckets: TimelineBucket[];
}

export interface TimelineBucket {
  /** Things that started being hidden in this slice, by kind. */
  hidden: Partial<Record<Category, number>>;
  heldBack: number;
  late: number;
  /** How long the stream showed a "checking" cover in this slice. */
  checkingMs: number;
}

/** Definitions: docs/engine.md, "Stream reports". */
export interface NearMisses {
  /** Read from changed content and covered before the hold-back of the frame Veil read it in ran out. */
  heldBack: number;
  heldBackByCategory: Partial<Record<Category, number>>;
  /** Covered after the hold-back, but its spot was already covered as "checking". */
  whileChecking: number;
  /** Covered after the hold-back, outside a "checking" cover: viewers may have seen it for up to `lateMaxMs`. */
  late: number;
  lateByCategory: Partial<Record<Category, number>>;
  lateMaxMs: number;
  /** How long the stream showed at least one "checking" cover. */
  checkingMs: number;
  panic: Episodes;
  paused: Episodes;
  protectionOff: Episodes;
  /** Veil fell behind or part of it stopped: covered, frozen or black until it recovered. */
  failSafe: Episodes;
  reveals: number;
  revealsByCategory: Partial<Record<Category, number>>;
}

export interface Episodes {
  count: number;
  totalMs: number;
}

export type SpanKind = "panic" | "paused" | "protection_off" | "fail_safe";

/** A period, in ms from the start of the stream. */
export interface ReportSpan {
  kind: SpanKind;
  startMs: number;
  durationMs: number;
}

/** Totals over every protected stream since `since`. */
export interface LifetimeStats {
  /** Things Veil hid ("Veil has stopped 214 leaks"). */
  hiddenTotal: number;
  byCategory: Partial<Record<Category, number>>;
  heldBack: number;
  streams: number;
  protectedMs: number;
  /** When counting started (Unix ms); null before the first stream. */
  since: number | null;
}

export type ProcessKind = "engine" | "app";

export interface ProcessPerf {
  kind: ProcessKind;
  /** Processes in the group (the app's includes its WebView2 helpers). */
  count: number;
  cpuPercent: number;
  memoryBytes: number;
}

export interface FrameTimes {
  p50: number;
  p95: number;
}

/** `perf.get`: how much of the PC Veil is using. CPU is averaged over `intervalMs`. */
export interface PerfStats {
  /** 0 for the very first sample (no rate yet). */
  intervalMs: number;
  logicalCpus: number;
  /** Share of the whole PC's CPU, 0–100. */
  cpuPercent: number;
  /** Working set of Veil's processes, bytes. */
  memoryBytes: number;
  processes: ProcessPerf[];
  /** Protecting or practising: the frame figures are live. */
  capturing: boolean;
  captureFps: number;
  outputFps: number;
  /** Time to take a captured frame in, and to compose and present one (ms). */
  captureMs: FrameTimes;
  composeMs: FrameTimes;
  latencyMs: number;
  /** Frames dropped since the stream or practice started. */
  droppedFrames: number;
  ocrRoundMs: number;
  ocrRoundsPerSec: number;
}

/** Local-only: titles are shown to the user in the source picker; never log them. */
export interface SourceList {
  monitors: { sourceId: string; name: string; rect: Rect; primary: boolean }[];
  windows: { sourceId: string; title: string; exe: string; rect: Rect }[];
}

export interface HealthReport {
  ok: boolean;
  checks: Check[];
}

export interface Notice {
  level: "info" | "warn" | "error";
  code: string;
  message: string;
}

export interface PickResult {
  added: string | null;
}

export function idleStatus(): Status {
  return {
    state: "idle",
    panic: false,
    paused: false,
    failsafe: false,
    gameInFront: false,
    hiddenCount: 0,
    sessionHiddenTotal: 0,
    byCategory: {},
    fps: 0,
    latencyMs: 0,
    sessionId: null,
    sessionKind: null,
    outputSourceId: null,
    preview: false,
    highlights: false,
    discordShown: null,
    protectionOffMs: null,
    spotlight: null,
    revealedCount: 0,
    notSure: null,
  };
}
