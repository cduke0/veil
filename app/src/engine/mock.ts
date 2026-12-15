// In-memory stand-in for veil-engine. Used when the UI runs in a plain
// browser (`pnpm --filter @veil/app dev:web`) or with `?mock`, so every screen
// can be built, tested and screenshotted without the real engine.
//
// It simulates the session state machine, live counts at ~4 Hz, panic/pause,
// pick results, hide-front-app, sources and health. It never touches the
// real screen and has no detection logic (rule 6): counts are random.

import {
  CATEGORIES,
  categoryEnabled,
  defaultConfig,
  defaultOverlay,
  HIDE_STYLES,
  highlightsStartOn,
  isChannelId,
  MAX_DELAY_MS,
  OVERLAY_RANGES,
  PERFORMANCE_LIMITS,
  PROTECTION_OFF_MAX_MINUTES,
  REPORTS_KEEP_RANGE,
  type Category,
  type Config,
  type HideStyle,
} from "@shared/config";
import {
  GUARDED_METHODS,
  idleStatus,
  PAUSE_IMAGE_MAX_BYTES,
  VAULT_MAX_CHARS,
  VAULT_MAX_ENTRIES,
  VAULT_MAX_LABEL_CHARS,
  VAULT_MIN_CHARS,
  VAULT_WHOLE_WORD_BELOW,
  REPORT_VERSION,
  type EventMsg,
  type HealthReport,
  type LifetimeStats,
  PIN_MAX_LEN,
  PIN_MIN_LEN,
  SETTINGS_FILE_MAX_BYTES,
  type ImportPreview,
  type LockAttempt,
  type LockInfo,
  type Method,
  type Params,
  type PerfStats,
  type ReportSpan,
  type ReportSummary,
  type Results,
  type SafeStartText,
  type SafeStartWindows,
  type SourceList,
  type Status,
  type VaultEntryInfo,
  type VaultListing,
  type VaultStatus,
  type StreamKind,
  type StreamReport,
  type TimelineBucket,
} from "@shared/protocol";
import { normalizeDomain, normalizeExe, normalizeLink } from "@/store/configEdit";
import type { ConnectionInfo, EngineError, EngineTransport, Unsubscribe } from "./types";

export interface MockOptions {
  /** 0..1 random source; inject a seeded one for tests. */
  random?: () => number;
  /** Status tick while active. The real engine pushes at about 4 Hz. */
  tickMs?: number;
  connectDelayMs?: number;
  startDelayMs?: number;
  /** Simulated round-trip per call. */
  latencyMs?: number;
  /** Start with the one-minute setup already done. */
  onboarded?: boolean;
  /** Persist the mock config across reloads (sessionStorage in the browser). */
  storage?: Pick<Storage, "getItem" | "setItem"> | null;
}

const STORAGE_KEY = "veil-mock-config";
export const MOCK_OUTPUT_SOURCE = "window:4242:0";

/** Like the engine's PIN lock (crates/veil-engine/src/lock.rs). */
export const MOCK_UNLOCK_MS = 5 * 60_000;
const FREE_TRIES = 3;
const FIRST_WAIT_MS = 30_000;
const MAX_WAIT_MS = 60 * 60_000;

/** How long to wait after `failures` wrong PINs in a row (engine: lock::wait_after). */
export function pinWaitAfter(failures: number): number {
  if (failures < FREE_TRIES) return 0;
  return Math.min(MAX_WAIT_MS, FIRST_WAIT_MS * 2 ** Math.min(20, failures - FREE_TRIES));
}

export function validPin(pin: string): boolean {
  return pin.length >= PIN_MIN_LEN && pin.length <= PIN_MAX_LEN && /^[0-9]+$/.test(pin);
}

const SETTINGS_FORMAT = "veil-settings";
/** Config fields a settings file never carries or changes (engine: settings_file.rs). */
const LOCAL_ONLY = ["version", "onboarded"];

const LIVE_WEIGHTS: [Category, number][] = [
  ["email", 3],
  ["unverified", 3],
  ["personal_word", 2],
  ["system_notification", 2],
  ["discord_toast", 1],
  ["api_key", 1],
  ["phone", 1],
  ["password", 1],
  ["ip_address", 1],
  ["street_address", 0.5],
  ["payment_card", 0.5],
  ["credential_file", 0.5],
  ["autofill_popup", 0.5],
  ["two_factor_code", 0.5],
  ["blocked_app", 0.5],
  ["chat_messages", 0.5],
  ["email_inbox", 0.5],
  ["file_paths", 0.5],
  ["private_link", 0.25],
];

const DISCORD_WEIGHTS: [Category, number][] = [
  ["discord_dms", 2],
  ["discord_invite", 1],
  ["discord_toast", 2],
];

/** What the practice sheet contains, so practice counts look plausible. */
const PRACTICE_WEIGHTS: [Category, number][] = [
  ["email", 2],
  ["phone", 1],
  ["street_address", 1],
  ["payment_card", 2],
  ["bank_account", 2],
  ["api_key", 3],
  ["private_key", 1],
  ["seed_phrase", 1],
  ["two_factor_code", 1],
  ["ip_address", 1],
  ["personal_word", 1],
  ["system_notification", 1],
];

const FRONT_APPS = ["spotify.exe", "notepad.exe", "slack.exe", "obsidian.exe"];
/** Pages "Just this page" adds in the mock, in order (synthetic). */
const FRONT_PAGES = ["mail.example.com/mail/u/1", "docs.example.com/spreadsheets/d/1AbCdEf"];

export const MOCK_SOURCES: SourceList = {
  monitors: [
    { sourceId: "screen:0:0", name: "Display 1", rect: { x: 0, y: 0, w: 2560, h: 1440 }, primary: true },
    { sourceId: "screen:1:0", name: "Display 2", rect: { x: 2560, y: 180, w: 1920, h: 1080 }, primary: false },
  ],
  windows: [
    { sourceId: "window:1001:0", title: "veil – Visual Studio Code", exe: "code.exe", rect: { x: 0, y: 0, w: 1600, h: 1000 } },
    { sourceId: "window:1002:0", title: "Pull requests · Google Chrome", exe: "chrome.exe", rect: { x: 0, y: 0, w: 1400, h: 900 } },
    { sourceId: "window:1003:0", title: "Discord", exe: "discord.exe", rect: { x: 0, y: 0, w: 1280, h: 800 } },
    { sourceId: "window:1004:0", title: "Spotify Premium", exe: "spotify.exe", rect: { x: 0, y: 0, w: 1100, h: 760 } },
    { sourceId: "window:1005:0", title: "Windows Terminal", exe: "windowsterminal.exe", rect: { x: 0, y: 0, w: 1200, h: 700 } },
    { sourceId: "window:1006:0", title: "notes.txt - Notepad", exe: "notepad.exe", rect: { x: 0, y: 0, w: 900, h: 600 } },
    { sourceId: "window:1007:0", title: "OBS 31.0.2 - Profile: Untitled", exe: "obs64.exe", rect: { x: 0, y: 0, w: 1500, h: 900 } },
  ],
};

/** Width and height from a PNG's header (base64), or null for anything else. */
export function pngSize(b64: string): { width: number; height: number } | null {
  try {
    const head = atob(b64.slice(0, 32));
    if (!head.startsWith("\x89PNG") || head.length < 24) return null;
    const u32 = (at: number) => ((head.charCodeAt(at) << 24) | (head.charCodeAt(at + 1) << 16) | (head.charCodeAt(at + 2) << 8) | head.charCodeAt(at + 3)) >>> 0;
    const width = u32(16);
    const height = u32(20);
    if (!width || !height) return null;
    const scale = Math.min(1, 1920 / width, 1080 / height);
    return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
  } catch {
    return null;
  }
}

function clone<T>(v: T): T {
  return structuredClone(v);
}

function fail(code: string, message: string): EngineError {
  return { code, message };
}

/** The engine's sanitize step (veil-core Config::sanitize), for the mock only. */
export function sanitizeConfig(input: Config): Config {
  const c = clone(input);
  const cleanList = (list: string[]) =>
    list
      .map((s) => s.trim().slice(0, 200))
      .filter((s) => s.length > 0)
      .slice(0, 500);
  c.version = 1;
  c.personalWords = cleanList(c.personalWords);
  c.neverHide = cleanList(c.neverHide);
  c.blockedSites = [...new Set(cleanList(c.blockedSites).map(normalizeDomain).filter(Boolean))];
  const seenLinks = new Set<string>();
  c.blockedLinks = (c.blockedLinks ?? [])
    .map(normalizeLink)
    .filter((l) => l.length > 0 && !seenLinks.has(l.toLowerCase()) && seenLinks.add(l.toLowerCase()))
    .slice(0, 500);
  c.hidePrivateWindows = c.hidePrivateWindows === true;
  c.appRules = c.appRules
    .map((r) => ({ ...r, exe: normalizeExe(r.exe) }))
    .filter((r) => r.exe.length > 0)
    .slice(0, 500);
  c.stream.holdbackMs = Math.min(MAX_DELAY_MS, Math.max(0, Math.round(c.stream.holdbackMs)));
  c.stream.adaptiveDelay = c.stream.adaptiveDelay !== false;
  c.stream.maxDelayMs = Math.min(MAX_DELAY_MS, Math.max(c.stream.holdbackMs, Math.round(c.stream.maxDelayMs ?? 400)));
  const perf = c.performance;
  const [fpsLo, fpsHi] = PERFORMANCE_LIMITS.maxFps;
  perf.maxFps = Math.max(0, Math.round(perf.maxFps));
  if (perf.maxFps !== 0) perf.maxFps = Math.min(fpsHi, Math.max(fpsLo, perf.maxFps));
  perf.motionCheckMs = Math.min(PERFORMANCE_LIMITS.motionCheckMs[1], Math.max(0, Math.round(perf.motionCheckMs)));
  perf.ocrThreads = Math.min(PERFORMANCE_LIMITS.ocrThreads[1], Math.max(0, Math.round(perf.ocrThreads)));
  c.style.blurStrength = Math.min(5, Math.max(1, Math.round(c.style.blurStrength)));
  if (!/^#[0-9a-fA-F]{6}$/.test(c.style.color)) c.style.color = defaultConfig().style.color;
  c.style.byType = Object.fromEntries(
    Object.entries(c.style.byType ?? {}).filter(([cat, k]) => (CATEGORIES as readonly string[]).includes(cat) && HIDE_STYLES.includes(k as HideStyle)),
  );
  c.style.matchTheme = c.style.matchTheme === true;
  c.reports = { ...defaultConfig().reports, ...c.reports };
  c.reports.keep = Math.min(REPORTS_KEEP_RANGE[1], Math.max(REPORTS_KEEP_RANGE[0], Math.round(Number.isFinite(c.reports.keep) ? c.reports.keep : 20)));
  c.stream.pauseText = [...c.stream.pauseText].slice(0, 200).join("");
  c.stream.pauseDetail = [...(c.stream.pauseDetail ?? "")].slice(0, 200).join("");
  c.stream.protectionOffMinutes = Math.min(
    PROTECTION_OFF_MAX_MINUTES,
    Math.max(1, Math.round(Number.isFinite(c.stream.protectionOffMinutes) ? c.stream.protectionOffMinutes : 5)),
  );
  const o = c.viewer.overlay;
  for (const key of Object.keys(OVERLAY_RANGES) as (keyof typeof OVERLAY_RANGES)[]) {
    const [lo, hi] = OVERLAY_RANGES[key];
    o[key] = Math.min(hi, Math.max(lo, Math.round(o[key])));
  }
  o.color = /^#[0-9a-fA-F]{6}$/.test(o.color) ? o.color.toLowerCase() : defaultOverlay().color;
  const seen = new Set<string>();
  c.discord.privateChannels = (c.discord.privateChannels ?? [])
    .map((p) => ({ id: p.id.trim(), name: [...p.name.trim()].slice(0, 200).join("") }))
    .filter((p) => isChannelId(p.id) && !seen.has(p.id) && seen.add(p.id))
    .slice(0, 500);
  return c;
}

/** A saved mock config from before a field existed gets its defaults (serde does this for the engine). */
function withDefaults(saved: Partial<Config>, base: Config): Config {
  const viewer = { ...base.viewer, ...saved.viewer };
  return {
    ...base,
    ...saved,
    viewer: { ...viewer, overlay: { ...defaultOverlay(), ...saved.viewer?.overlay } },
    style: { ...base.style, ...saved.style },
    // Settings added later default like the engine's serde defaults do.
    scanning: { ...base.scanning, ...saved.scanning },
    game: { ...base.game, ...saved.game },
    hotkeys: { ...base.hotkeys, ...saved.hotkeys },
    stream: { ...base.stream, ...saved.stream },
    performance: { ...base.performance, ...saved.performance },
    discord: { ...base.discord, ...saved.discord },
    reports: { ...base.reports, ...saved.reports },
    app: { ...base.app, ...saved.app },
  };
}

/** Like the engine's ReportBuilder::finish, for the mock's made-up streams. */
export function mockReport(opts: {
  sessionId: string;
  kind: StreamKind;
  startedAt: number;
  durationMs: number;
  hidden: { atMs: number; category: Category }[];
  spans?: ReportSpan[];
  holdbackMs?: number;
  /** The adaptive delay's ceiling and the longest it reached; left out for a fixed delay. */
  maxDelayMs?: number;
  peakDelayMs?: number;
  strictness?: Config["strictness"];
  heldBack?: number;
  late?: number;
}): StreamReport {
  const durationMs = Math.max(0, opts.durationMs);
  const steps = [1, 3, 6, 12, 30, 60, 90, 180, 360];
  const base = Math.max(1, Math.ceil(durationMs / 10_000));
  const step = steps.find((k) => Math.ceil(base / k) <= 120) ?? Math.ceil(Math.ceil(base / 360) / 120) * 360;
  const bucketMs = step * 10_000;
  const buckets: TimelineBucket[] = Array.from({ length: Math.max(1, Math.ceil(durationMs / bucketMs)) }, () => ({
    hidden: {},
    heldBack: 0,
    late: 0,
    checkingMs: 0,
  }));
  const byCategory: Partial<Record<Category, number>> = {};
  for (const h of opts.hidden) {
    byCategory[h.category] = (byCategory[h.category] ?? 0) + 1;
    const b = buckets[Math.min(buckets.length - 1, Math.floor(h.atMs / bucketMs))]!;
    b.hidden[h.category] = (b.hidden[h.category] ?? 0) + 1;
  }
  const heldBack = Math.min(opts.heldBack ?? 0, opts.hidden.length);
  const late = Math.min(opts.late ?? 0, opts.hidden.length - heldBack);
  opts.hidden.slice(0, heldBack).forEach((h) => buckets[Math.min(buckets.length - 1, Math.floor(h.atMs / bucketMs))]!.heldBack++);
  opts.hidden.slice(heldBack, heldBack + late).forEach((h) => buckets[Math.min(buckets.length - 1, Math.floor(h.atMs / bucketMs))]!.late++);
  buckets.forEach((b, i) => (b.checkingMs = i % 3 === 0 ? Math.min(bucketMs, 1200) : 0));
  const spans = opts.spans ?? [];
  const episodes = (kind: ReportSpan["kind"]) => {
    const list = spans.filter((s) => s.kind === kind);
    return { count: list.length, totalMs: list.reduce((a, s) => a + s.durationMs, 0) };
  };
  const by = (list: { category: Category }[]) =>
    list.reduce<Partial<Record<Category, number>>>((m, h) => ((m[h.category] = (m[h.category] ?? 0) + 1), m), {});
  return {
    version: REPORT_VERSION,
    id: `${opts.startedAt}-${opts.sessionId.replace(/[^0-9a-f]/g, "") || "0"}`,
    sessionId: opts.sessionId,
    sessionKind: opts.kind,
    startedAt: opts.startedAt,
    endedAt: opts.startedAt + durationMs,
    durationMs,
    strictness: opts.strictness ?? "balanced",
    holdbackMs: opts.holdbackMs ?? 100,
    ...(opts.maxDelayMs !== undefined && {
      maxDelayMs: opts.maxDelayMs,
      peakDelayMs: Math.min(opts.maxDelayMs, Math.max(opts.holdbackMs ?? 100, opts.peakDelayMs ?? opts.holdbackMs ?? 100)),
    }),
    hiddenTotal: opts.hidden.length,
    byCategory,
    peakHidden: Math.min(opts.hidden.length, 6),
    timeline: { bucketMs, buckets },
    nearMisses: {
      heldBack,
      heldBackByCategory: by(opts.hidden.slice(0, heldBack)),
      whileChecking: 0,
      late,
      lateByCategory: by(opts.hidden.slice(heldBack, heldBack + late)),
      lateMaxMs: late ? 140 : 0,
      checkingMs: buckets.reduce((a, b) => a + b.checkingMs, 0),
      panic: episodes("panic"),
      paused: episodes("paused"),
      protectionOff: episodes("protection_off"),
      failSafe: episodes("fail_safe"),
      reveals: 0,
      revealsByCategory: {},
    },
    spans,
    spansDropped: 0,
  };
}

function summarize(r: StreamReport): ReportSummary {
  return {
    id: r.id,
    sessionId: r.sessionId,
    sessionKind: r.sessionKind,
    startedAt: r.startedAt,
    endedAt: r.endedAt,
    durationMs: r.durationMs,
    hiddenTotal: r.hiddenTotal,
    byCategory: r.byCategory,
    heldBack: r.nearMisses.heldBack,
    late: r.nearMisses.late,
  };
}

function emptyLifetime(): LifetimeStats {
  return { hiddenTotal: 0, byCategory: {}, heldBack: 0, streams: 0, protectedMs: 0, since: null };
}

/** Settings that would change, by name (engine: settings_file::preview). */
function settingsChanges(before: Config, after: Config): ImportPreview["changes"] {
  const changes: ImportPreview["changes"] = [];
  const b = before as unknown as Record<string, unknown>;
  const a = after as unknown as Record<string, unknown>;
  const count = (v: unknown) => (Array.isArray(v) ? v.length : null);
  const same = (x: unknown, y: unknown) => JSON.stringify(x) === JSON.stringify(y);
  for (const key of Object.keys(b).sort()) {
    if (LOCAL_ONLY.includes(key) || same(b[key], a[key])) continue;
    const bv = b[key];
    const av = a[key];
    if (key !== "categories" && bv && av && typeof bv === "object" && typeof av === "object" && !Array.isArray(bv)) {
      const bs = bv as Record<string, unknown>;
      const aSection = av as Record<string, unknown>;
      for (const field of Object.keys(bs).sort()) {
        if (key === "stream" && field === "pauseImage") continue;
        if (!same(bs[field], aSection[field])) changes.push({ key: `${key}.${field}`, before: count(bs[field]), after: count(aSection[field]) });
      }
    } else {
      changes.push({ key, before: count(bv), after: count(av) });
    }
  }
  return changes;
}

function healthyReport(): HealthReport {
  return {
    ok: true,
    checks: [
      { id: "capture", ok: true, critical: true, message: "Screen capture is working." },
      { id: "ocr", ok: true, critical: false, message: "Text recognition is ready." },
      { id: "uia", ok: true, critical: false, message: "UI Automation is ready." },
      { id: "uia_text", ok: true, critical: false, message: "Reading text from apps is ready." },
      { id: "output", ok: true, critical: true, message: "The protected window is ready." },
    ],
  };
}

type Listener<T> = (v: T) => void;

export class MockEngine {
  config: Config;
  status: Status = idleStatus();
  health: HealthReport = healthyReport();
  connectionInfo: ConnectionInfo = { state: "connecting", engineVersion: null, protocolVersion: null, message: null };

  private eventListeners = new Set<Listener<EventMsg>>();
  private connectionListeners = new Set<Listener<ConnectionInfo>>();
  private active = new Map<number, Category>();
  private nextItem = 1;
  private nextSession = 1;
  private ticker: ReturnType<typeof setInterval> | null = null;
  /** Protection off until this time (Date.now()), like the engine's session timer. */
  private protectionOffUntil: number | null = null;
  /** The pause picture as base64 (the mock can't decode: it keeps what it got). */
  private pausePicture: { data: string; width: number; height: number } | null = null;
  /**
   * What the mock's safe-start check finds (none by default). Window kinds carry made-up window ids;
   * "Hide it" takes them off the list, like minimizing would. No detection here (rule 6).
   */
  safeStartFinds: { windows: { category: Category; ids: string[]; count?: number }[]; text: SafeStartText[] } = { windows: [], text: [] };
  private safeStartCheckId: string | null = null;
  private nextSafeStart = 1;
  /**
   * The secrets vault, like the engine's. The mock keeps values only to refuse duplicates (in memory,
   * never stored); like the engine it never sends one back.
   */
  private vault: { status: VaultStatus; entries: { info: VaultEntryInfo; value: string }[] } = { status: "ready", entries: [] };
  private nextVaultId = 1;
  /** Stream reports, newest first, and the lifetime counter. */
  reports: StreamReport[] = [];
  lifetime: LifetimeStats = emptyLifetime();
  /** The running protected stream (not practice): when it started and what it hid. */
  private stream: { startedAt: number; hidden: { atMs: number; category: Category }[]; panicSince: number | null; spans: ReportSpan[] } | null = null;
  private perfAt: number | null = null;
  /**
   * The PIN lock. The mock keeps the PIN in memory only (the engine keeps a slow salted hash in its
   * own file) and has one connection: the app's.
   */
  private pin: string | null = null;
  private unlockedUntil = 0;
  private pinFailures = 0;
  private pinRetryAt = 0;
  private readonly random: () => number;
  private readonly opts: Required<Omit<MockOptions, "random" | "storage">>;
  private readonly storage: MockOptions["storage"];

  constructor(options: MockOptions = {}) {
    this.random = options.random ?? Math.random;
    this.storage = options.storage ?? null;
    this.opts = {
      tickMs: options.tickMs ?? 250,
      connectDelayMs: options.connectDelayMs ?? 650,
      startDelayMs: options.startDelayMs ?? 700,
      latencyMs: options.latencyMs ?? 30,
      onboarded: options.onboarded ?? false,
    };
    this.config = this.loadConfig();
    if (this.opts.onboarded) this.seedReports();
    setTimeout(() => this.setConnection({ state: "connected", engineVersion: "0.1.0-mock", protocolVersion: 1, message: null }), this.opts.connectDelayMs);
  }

  private loadConfig(): Config {
    const base = defaultConfig();
    base.onboarded = this.opts.onboarded;
    if (this.opts.onboarded) {
      base.personalWords = ["Jordan", "Riverside High"];
      base.blockedSites = ["mybank.example"];
      base.appRules = [{ exe: "bitwarden.exe", action: "always_hide" }];
    }
    try {
      const saved = this.storage?.getItem(STORAGE_KEY);
      if (saved) return withDefaults(JSON.parse(saved) as Partial<Config>, base);
    } catch {
      // ignore a broken saved mock config
    }
    return base;
  }

  // -- transport ------------------------------------------------------------

  transport(): EngineTransport & { engine: MockEngine } {
    return {
      kind: "mock",
      engine: this,
      call: (method, params) => this.call(method, params),
      connection: async () => this.connectionInfo,
      onEvent: (cb) => this.on(this.eventListeners, cb),
      onConnection: (cb) => this.on(this.connectionListeners, cb),
    };
  }

  private on<T>(set: Set<Listener<T>>, cb: Listener<T>): Unsubscribe {
    set.add(cb);
    return () => set.delete(cb);
  }

  private emit(msg: EventMsg): void {
    for (const cb of this.eventListeners) cb(msg);
  }

  private setConnection(info: ConnectionInfo): void {
    this.connectionInfo = info;
    for (const cb of this.connectionListeners) cb(info);
  }

  async call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]> {
    if (this.opts.latencyMs > 0) await new Promise((r) => setTimeout(r, this.opts.latencyMs));
    if (this.connectionInfo.state !== "connected") {
      throw fail("not_ready", "The Veil engine isn't connected yet.");
    }
    return this.handle(method, params) as Results[M];
  }

  private handle(method: Method, params: unknown): unknown {
    const shows = method === "notSure.answer" && (params as Params["notSure.answer"]).choice === "show";
    if (GUARDED_METHODS.includes(method) || shows) this.requireUnlocked();
    switch (method) {
      case "hello":
        throw fail("bad_request", "The app backend handles hello.");
      case "config.get":
        return clone(this.config);
      case "config.set": {
        const next = sanitizeConfig((params as Params["config.set"]).config);
        const before = this.config.viewer;
        this.config = next;
        // Like the engine: a lower "keep" deletes the oldest reports at once.
        this.reports = this.reports.slice(0, next.reports.keep);
        // Like the engine: a changed highlights setting applies at once.
        if (before.highlights !== next.viewer.highlights || before.overlay.show !== next.viewer.overlay.show) {
          this.status = { ...this.status, highlights: highlightsStartOn(next.viewer, this.status.state === "practice") };
          this.emit({ event: "status", data: clone(this.status) });
        }
        this.storage?.setItem(STORAGE_KEY, JSON.stringify(next));
        this.emit({ event: "config", data: clone(next) });
        return clone(next);
      }
      case "status.get":
        return clone(this.status);
      case "health.check":
        return clone(this.health);
      case "sources.list":
        return clone(MOCK_SOURCES);
      case "session.prepare":
        return { outputSourceId: MOCK_OUTPUT_SOURCE, outputHwnd: "4242" };
      case "session.start":
        return this.startSession(params as Params["session.start"]);
      case "session.stop":
        this.stopSession();
        return {};
      case "practice.set":
        return this.setPractice(params as Params["practice.set"]);
      case "control.panic":
        return { on: this.toggle("panic", (params as Params["control.panic"]).on) };
      case "control.pause":
        return { on: this.toggle("paused", (params as Params["control.pause"]).on) };
      case "control.preview":
        return { on: this.toggle("preview", (params as Params["control.preview"]).on, false) };
      case "control.highlights":
        return { on: this.toggle("highlights", (params as Params["control.highlights"]).on, false) };
      case "control.pickHide":
        return this.pickHide(params as Params["control.pickHide"]);
      case "control.hideFrontApp":
        return this.hideFrontApp(params as Params["control.hideFrontApp"]);
      case "control.clearManual":
        for (const [id, cat] of this.active) if (cat === "manual") this.active.delete(id);
        this.pushStatus();
        return {};
      case "discord.attach":
      case "discord.regions":
        return {};
      case "discord.hideShown":
        // Like the engine: whatever was shown is reported hidden, and Discord mods hear it.
        this.emit({ event: "discordHideShown", data: {} });
        if (this.status.discordShown) {
          this.status = { ...this.status, discordShown: null };
          this.emit({ event: "status", data: clone(this.status) });
        }
        return {};
      case "control.protectionOff":
        return this.protectionOff(params as Params["control.protectionOff"]);
      case "control.protectionOn":
        if (this.protectionOffUntil !== null) this.protectionBackOn();
        return {};
      case "control.spotlight":
        return this.spotlight(params as Params["control.spotlight"]);
      case "control.reveal":
        return this.reveal();
      case "control.clearReveals":
        if (this.status.revealedCount) {
          this.status = { ...this.status, revealedCount: 0 };
          this.pushStatus();
        }
        return {};
      case "notSure.answer":
        return this.answerNotSure(params as Params["notSure.answer"]);
      case "pause.setImage":
        return this.setPausePicture((params as Params["pause.setImage"]).data);
      case "pause.clearImage":
        this.pausePicture = null;
        this.setConfigField((c) => (c.stream.pauseImage = false));
        return {};
      case "pause.getImage":
        return this.pausePicture
          ? { image: this.pausePicture.data, width: this.pausePicture.width, height: this.pausePicture.height }
          : { image: null, width: 0, height: 0 };
      case "safeStart.check":
        return this.safeStartCheck();
      case "safeStart.hide":
        return this.safeStartHide(params as Params["safeStart.hide"]);
      case "vault.add":
        return this.vaultAdd(params as Params["vault.add"]);
      case "vault.list":
        return this.vaultListing();
      case "vault.remove": {
        const id = (params as Params["vault.remove"]).id;
        this.vaultReady();
        const at = this.vault.entries.findIndex((e) => e.info.id === id);
        if (at < 0) throw fail("bad_request", "that entry isn't in your vault");
        this.vault.entries.splice(at, 1);
        return {};
      }
      case "vault.clear":
        this.vault = { status: "ready", entries: [] };
        return {};
      case "reports.list":
        return { reports: this.reports.map(summarize) } satisfies Results["reports.list"];
      case "reports.get": {
        const r = this.reports.find((x) => x.id === (params as Params["reports.get"]).id);
        if (!r) throw fail("bad_request", "that report isn't there any more");
        return clone(r);
      }
      case "reports.delete": {
        const before = this.reports.length;
        this.reports = this.reports.filter((x) => x.id !== (params as Params["reports.delete"]).id);
        return { deleted: this.reports.length < before };
      }
      case "reports.clear": {
        const deleted = this.reports.length;
        this.reports = [];
        return { deleted };
      }
      case "lifetime.get":
        return clone(this.lifetime);
      case "lifetime.reset":
        this.lifetime = { ...emptyLifetime(), since: Date.now() };
        this.emit({ event: "lifetime", data: clone(this.lifetime) });
        return clone(this.lifetime);
      case "perf.get":
        return this.perf();
      case "engine.shutdown":
        this.turnOff();
        return {};
      case "lock.status":
        return this.lockInfo();
      case "lock.unlock":
        return this.unlock(params as Params["lock.unlock"]);
      case "lock.lock":
        if (this.pin) {
          this.unlockedUntil = 0;
          this.emit({ event: "lock", data: { set: true } });
        }
        return {};
      case "lock.set":
        return this.setPin(params as Params["lock.set"]);
      case "lock.clear":
        return this.clearPin(params as Params["lock.clear"]);
      case "config.export":
        return { text: this.exportSettings() };
      case "config.importPreview": {
        const got = this.readSettings((params as Params["config.importPreview"]).text);
        return { ...got.preview, changes: settingsChanges(this.config, got.config) };
      }
      case "config.import": {
        const got = this.readSettings((params as Params["config.import"]).text);
        this.config = got.config;
        this.storage?.setItem(STORAGE_KEY, JSON.stringify(got.config));
        this.emit({ event: "config", data: clone(got.config) });
        return clone(got.config);
      }
      default:
        throw fail("unknown_method", "Unknown method.");
    }
  }

  // -- the PIN lock ---------------------------------------------------------------

  private requireUnlocked(): void {
    if (!this.pin) return;
    const now = Date.now();
    if (now >= this.unlockedUntil) throw fail("locked", "Veil is locked. Enter your PIN to change this.");
    this.unlockedUntil = now + MOCK_UNLOCK_MS;
  }

  private lockInfo(): LockInfo {
    const now = Date.now();
    const set = this.pin !== null;
    const unlocked = !set || now < this.unlockedUntil;
    return {
      set,
      unlocked,
      unlockMs: set && unlocked ? this.unlockedUntil - now : null,
      retryMs: set && this.pinRetryAt > now ? this.pinRetryAt - now : null,
      damaged: false,
    };
  }

  /** Check a PIN, counting wrong ones like the engine. Null: no PIN is set. */
  private checkPin(pin: string): LockAttempt | null {
    if (!this.pin) return null;
    const now = Date.now();
    if (now < this.pinRetryAt) return { ok: false, retryMs: this.pinRetryAt - now };
    if (pin === this.pin) {
      this.pinFailures = 0;
      this.pinRetryAt = 0;
      return { ok: true, retryMs: null };
    }
    this.pinFailures += 1;
    const wait = pinWaitAfter(this.pinFailures);
    this.pinRetryAt = now + wait;
    return { ok: false, retryMs: wait > 0 ? wait : null };
  }

  private unlock(p: Params["lock.unlock"]): LockAttempt {
    if (!validPin(p.pin)) throw fail("bad_request", "A PIN is 4 to 12 digits.");
    const attempt = this.checkPin(p.pin);
    if (!attempt) throw fail("bad_request", "No PIN is set.");
    if (attempt.ok) {
      this.unlockedUntil = Date.now() + MOCK_UNLOCK_MS;
      if (p.discord) this.emit({ event: "lock", data: { set: true } });
    }
    return attempt;
  }

  private setPin(p: Params["lock.set"]): LockAttempt {
    if (!validPin(p.pin)) throw fail("bad_request", "A PIN is 4 to 12 digits.");
    if (this.pin) {
      if (!p.oldPin) throw fail("bad_request", "Enter your current PIN to change it.");
      const attempt = this.checkPin(validPin(p.oldPin) ? p.oldPin : "");
      if (!attempt?.ok) return attempt ?? { ok: false, retryMs: null };
    }
    this.pin = p.pin;
    this.unlockedUntil = Date.now() + MOCK_UNLOCK_MS;
    this.emit({ event: "lock", data: { set: true } });
    return { ok: true, retryMs: null };
  }

  private clearPin(p: Params["lock.clear"]): LockAttempt {
    if (!validPin(p.pin)) throw fail("bad_request", "A PIN is 4 to 12 digits.");
    const attempt = this.checkPin(p.pin);
    if (!attempt) throw fail("bad_request", "No PIN is set.");
    if (attempt.ok) {
      this.pin = null;
      this.unlockedUntil = 0;
      this.emit({ event: "lock", data: { set: false } });
    }
    return attempt;
  }

  // -- settings files ---------------------------------------------------------------

  private exportSettings(): string {
    const config = clone(this.config) as unknown as Record<string, unknown>;
    for (const key of LOCAL_ONLY) delete config[key];
    delete (config.stream as Record<string, unknown>).pauseImage;
    return `${JSON.stringify({ format: SETTINGS_FORMAT, formatVersion: 1, engineVersion: "0.1.0-mock", config }, null, 2)}\n`;
  }

  /** A simpler take on the engine's settings_file::import: same file format, same refusals. */
  private readSettings(text: string): { config: Config; preview: ImportPreview } {
    if (text.length > SETTINGS_FILE_MAX_BYTES) throw fail("bad_request", "That file is too large to be Veil settings (384 KB at most).");
    const notSettings = fail("bad_request", "That file isn't a Veil settings file.");
    let root: unknown;
    try {
      root = JSON.parse(text.replace(/^\uFEFF/, ""));
    } catch {
      throw notSettings;
    }
    if (!root || typeof root !== "object" || Array.isArray(root)) throw notSettings;
    const r = root as Record<string, unknown>;
    const known = Object.keys(defaultConfig()).filter((k) => !LOCAL_ONLY.includes(k));
    let formatVersion = 0;
    let file: Record<string, unknown>;
    if ("format" in r) {
      const v = r.formatVersion;
      if (r.format !== SETTINGS_FORMAT || typeof v !== "number" || !Number.isInteger(v) || v < 1) throw notSettings;
      if (!r.config || typeof r.config !== "object" || Array.isArray(r.config)) throw notSettings;
      formatVersion = v;
      file = r.config as Record<string, unknown>;
    } else {
      if (!Object.keys(r).some((k) => known.includes(k))) throw notSettings;
      file = r;
    }
    const skipped = Object.keys(file).filter((k) => !known.includes(k) && !LOCAL_ONLY.includes(k));
    const picked = Object.fromEntries(Object.entries(file).filter(([k]) => known.includes(k))) as Partial<Config>;
    const merged = withDefaults(picked, this.config);
    if (picked.categories) merged.categories = { ...picked.categories };
    merged.onboarded = this.config.onboarded;
    merged.version = this.config.version;
    merged.stream.pauseImage = this.config.stream.pauseImage;
    const config = sanitizeConfig(merged);
    return { config, preview: { formatVersion, newer: formatVersion > 1, changes: [], skipped: skipped.slice(0, 20) } };
  }

  // -- live controls ------------------------------------------------------------

  private protectionOff(p: Params["control.protectionOff"]): Results["control.protectionOff"] {
    if (!this.running) throw fail("no_session", "nothing is being protected right now");
    if (this.config.strictness === "paranoid" && !p.confirmed) {
      throw fail("bad_request", "Under Paranoid, turning protection off needs your confirmation in the Veil app");
    }
    const minutes = Math.min(PROTECTION_OFF_MAX_MINUTES, Math.max(1, Math.round(p.minutes ?? this.config.stream.protectionOffMinutes)));
    const remainingMs = minutes * 60_000;
    this.protectionOffUntil = Date.now() + remainingMs;
    this.status = { ...this.status, protectionOffMs: remainingMs };
    this.pushStatus();
    this.emit({
      event: "notice",
      data: {
        level: "warn",
        code: "protection_off",
        message: `Protection is off for ${minutes} min. Viewers see your screen as it is until it turns back on.`,
      },
    });
    return { remainingMs };
  }

  private protectionBackOn(): void {
    this.protectionOffUntil = null;
    this.status = { ...this.status, protectionOffMs: null };
    this.pushStatus();
    this.emit({ event: "notice", data: { level: "info", code: "protection_on", message: "Protection is back on." } });
  }

  private spotlight(p: Params["control.spotlight"]): Results["control.spotlight"] {
    if (!this.running) throw fail("no_session", "nothing is being protected right now");
    const current = !!this.status.spotlight;
    if (!(p.on ?? !current)) {
      this.status = { ...this.status, spotlight: null };
      this.pushStatus();
      return { on: false, picking: false };
    }
    if (p.pick) {
      const kind = p.pick === "box" ? "area" : "window";
      setTimeout(() => {
        if (!this.running) return;
        this.status = { ...this.status, spotlight: kind };
        this.emit({ event: "spotlightResult", data: { spotlight: kind } });
        this.pushStatus();
      }, 1200);
      return { on: current, picking: true };
    }
    this.status = { ...this.status, spotlight: "window" };
    this.pushStatus();
    return { on: true, picking: false };
  }

  private reveal(): Results["control.reveal"] {
    if (!this.running) throw fail("no_session", "nothing is being protected right now");
    setTimeout(() => {
      if (!this.running) return;
      const found = [...this.active.entries()].find(([, c]) => c !== "manual" && c !== "unverified");
      if (!found) {
        this.emit({ event: "revealResult", data: { outcome: "nothing", category: null } });
        return;
      }
      const [id, category] = found;
      if (category === "password" || category === "blocked_app") {
        this.emit({ event: "revealResult", data: { outcome: "not_allowed", category } });
        return;
      }
      this.active.delete(id);
      this.status = { ...this.status, revealedCount: (this.status.revealedCount ?? 0) + 1 };
      this.emit({ event: "revealResult", data: { outcome: "revealed", category } });
      this.pushStatus();
    }, 1200);
    return {};
  }

  /** Things the mock "isn't sure" about, waiting to be asked about (the first is asked). */
  private notSureQueue: Category[] = [];
  private notSurePrompts = 0;

  private showNextNotSure(): void {
    const next = this.running ? this.notSureQueue[0] : undefined;
    this.status = {
      ...this.status,
      notSure: next ? { id: `mock-ns-${++this.notSurePrompts}`, category: next, more: this.notSureQueue.length - 1 } : null,
    };
    this.pushStatus();
  }

  private answerNotSure(p: Params["notSure.answer"]): Results["notSure.answer"] {
    if (!this.running) throw fail("no_session", "nothing is being protected right now");
    const open = this.status.notSure;
    if (!open || open.id !== p.id) return { outcome: "gone" };
    if (p.choice === "keep_all") this.notSureQueue = [];
    else this.notSureQueue.shift();
    if (p.choice === "show") this.status = { ...this.status, revealedCount: (this.status.revealedCount ?? 0) + 1 };
    this.status = { ...this.status, notSure: null };
    this.pushStatus();
    if (this.notSureQueue.length > 0) setTimeout(() => this.showNextNotSure(), 1500);
    return { outcome: p.choice === "show" ? "shown" : "kept" };
  }

  private setPausePicture(data: string): Results["pause.setImage"] {
    const b64 = data.startsWith("data:") ? data.slice(data.indexOf(",") + 1) : data;
    if (!b64 || !/^[A-Za-z0-9+/]+={0,2}$/.test(b64)) throw fail("bad_request", "the picture isn't valid base64");
    if ((b64.length / 4) * 3 > PAUSE_IMAGE_MAX_BYTES) throw fail("bad_request", "the picture file is too large (750 KB at most)");
    const size = pngSize(b64) ?? { width: 1920, height: 1080 };
    this.pausePicture = { data: b64, ...size };
    this.setConfigField((c) => (c.stream.pauseImage = true));
    return size;
  }

  private safeStartCheck(): Results["safeStart.check"] {
    const checkId = `mock-check-${this.nextSafeStart++}`;
    this.safeStartCheckId = checkId;
    const windows: SafeStartWindows[] = this.safeStartFinds.windows
      .filter((w) => (w.count ?? w.ids.length) > 0)
      .map((w) => ({ category: w.category, count: w.count ?? w.ids.length, ids: [...w.ids] }));
    const text = this.safeStartFinds.text.map((t) => ({ ...t }));
    return { checkId, clean: windows.length === 0 && text.length === 0, complete: true, windows, text };
  }

  private safeStartHide(p: Params["safeStart.hide"]): Results["safeStart.hide"] {
    if (!this.safeStartCheckId || p.checkId !== this.safeStartCheckId) {
      throw fail("bad_request", "that check is over; check again before hiding");
    }
    const offered = this.safeStartFinds.windows.flatMap((w) => w.ids);
    const wanted = p.ids ?? offered;
    if (wanted.some((id) => !offered.includes(id))) throw fail("bad_request", "that check didn't find this window");
    let hidden = 0;
    this.safeStartFinds = {
      ...this.safeStartFinds,
      windows: this.safeStartFinds.windows.map((w) => {
        const left = w.ids.filter((id) => !wanted.includes(id));
        hidden += w.ids.length - left.length;
        return { ...w, ids: left, count: (w.count ?? w.ids.length) - (w.ids.length - left.length) };
      }),
    };
    return { hidden };
  }

  // -- the secrets vault ----------------------------------------------------------

  private vaultListing(): VaultListing {
    return {
      status: this.vault.status,
      entries: this.vault.status === "ready" ? this.vault.entries.map((e) => clone(e.info)) : [],
      maxEntries: VAULT_MAX_ENTRIES,
    };
  }

  private vaultReady(): void {
    if (this.vault.status !== "ready") throw fail("not_ready", "your vault couldn't be opened; clear it in the Veil app to start a new one");
  }

  private vaultAdd(p: Params["vault.add"]): VaultEntryInfo {
    this.vaultReady();
    const value = (p.value ?? "").trim();
    const n = [...value].length;
    if (n === 0) throw fail("bad_request", "that value can't be saved: there's nothing to save");
    if (n < VAULT_MIN_CHARS) {
      throw fail("bad_request", `that value can't be saved: it's too short: Veil needs at least ${VAULT_MIN_CHARS} characters to hide it safely`);
    }
    if (n > VAULT_MAX_CHARS) throw fail("bad_request", `that value can't be saved: it's too long (${VAULT_MAX_CHARS} characters at most)`);
    if (this.vault.entries.some((e) => e.value === value)) throw fail("bad_request", "that value is already in your vault");
    if (this.vault.entries.length >= VAULT_MAX_ENTRIES) {
      throw fail("bad_request", `your vault is full (${VAULT_MAX_ENTRIES} values at most); remove one first`);
    }
    // Display classes only (the engine's matcher decides what's hidden).
    const alnum = [...value].filter((c) => /[\p{L}\p{N}]/u.test(c)).length;
    const info: VaultEntryInfo = {
      id: (this.nextVaultId++).toString(16).padStart(16, "0"),
      label: [...(p.label ?? "").trim()]
        .filter((c) => !/\p{Cc}/u.test(c))
        .slice(0, VAULT_MAX_LABEL_CHARS)
        .join("")
        .trimEnd(),
      length: n < 12 ? "short" : n < 32 ? "medium" : "long",
      matching: alnum < 6 ? "exact_only" : n < VAULT_WHOLE_WORD_BELOW ? "whole_word" : "full",
      addedMs: Date.now(),
    };
    this.vault.entries.push({ info, value });
    return clone(info);
  }

  private setConfigField(mutate: (c: Config) => void): void {
    const next = clone(this.config);
    mutate(next);
    this.config = next;
    this.storage?.setItem(STORAGE_KEY, JSON.stringify(next));
    this.emit({ event: "config", data: clone(next) });
  }

  // -- sessions ---------------------------------------------------------------

  private get running(): boolean {
    return this.status.state === "live" || this.status.state === "practice" || this.status.state === "starting";
  }

  private startSession(p: Params["session.start"]): Results["session.start"] {
    if (this.status.state === "practice") this.resetCounts();
    this.protectionOffUntil = null;
    const sessionId = `mock-${this.nextSession++}`;
    this.status = {
      ...this.status,
      state: "starting",
      sessionId,
      sessionKind: p.context.kind,
      outputSourceId: MOCK_OUTPUT_SOURCE,
      panic: false,
      paused: false,
      protectionOffMs: null,
      spotlight: null,
      revealedCount: 0,
    };
    this.pushStatus();
    setTimeout(() => {
      if (this.status.sessionId !== sessionId) return;
      if (!this.stream) this.stream = { startedAt: Date.now(), hidden: [], panicSince: null, spans: [] };
      this.status = {
        ...this.status,
        state: "live",
        preview: this.config.viewer.preview,
        highlights: highlightsStartOn(this.config.viewer, false),
      };
      this.pushStatus();
      this.startTicker();
    }, this.opts.startDelayMs);
    return { sessionId, outputSourceId: MOCK_OUTPUT_SOURCE, outputHwnd: "4242" };
  }

  /** Like the engine turning Veil off: any stream ends and Veil shows as off until it's turned on. */
  private turnOff(): void {
    if (this.status.state !== "idle" && this.status.state !== "stopping") this.finishReport();
    this.stopTicker();
    this.protectionOffUntil = null;
    this.notSureQueue = [];
    this.status = idleStatus();
    this.setConnection({ state: "off", engineVersion: null, protocolVersion: null, message: "Veil is off." });
  }

  private stopSession(): void {
    if (this.status.state === "idle") return;
    this.finishReport();
    this.stopTicker();
    this.protectionOffUntil = null;
    this.notSureQueue = [];
    this.status = { ...this.status, state: "stopping" };
    this.pushStatus();
    setTimeout(() => {
      if (this.status.state !== "stopping") return;
      this.resetCounts();
      this.status = idleStatus();
      this.pushStatus();
    }, 250);
  }

  private setPractice(p: Params["practice.set"]): Results["practice.set"] {
    if (p.enabled) {
      if (this.status.state === "live" || this.status.state === "starting") {
        throw fail("bad_request", "Stop protecting before you practise.");
      }
      if (this.status.state === "practice") return {};
      this.resetCounts();
      this.status = {
        ...idleStatus(),
        state: "practice",
        preview: true,
        highlights: highlightsStartOn(this.config.viewer, true),
      };
      this.pushStatus();
      this.startTicker();
    } else if (this.status.state === "practice") {
      this.stopTicker();
      this.protectionOffUntil = null;
      this.notSureQueue = [];
      this.resetCounts();
      this.status = idleStatus();
      this.pushStatus();
    }
    return {};
  }

  private toggle(field: "panic" | "paused" | "preview" | "highlights", on: boolean | null | undefined, needsSession = true): boolean {
    if (needsSession && !this.running) throw fail("no_session", "Start protecting first.");
    const next = on ?? !this.status[field];
    if (field === "panic" && this.stream) {
      if (next && this.stream.panicSince === null) this.stream.panicSince = Date.now();
      if (!next && this.stream.panicSince !== null) {
        const start = this.stream.panicSince;
        this.stream.spans.push({ kind: "panic", startMs: start - this.stream.startedAt, durationMs: Date.now() - start });
        this.stream.panicSince = null;
      }
    }
    this.status = { ...this.status, [field]: next };
    this.pushStatus();
    return next;
  }

  private pickHide(p: Params["control.pickHide"]): Results["control.pickHide"] {
    if (!this.running) throw fail("no_session", "Start protecting first.");
    setTimeout(() => {
      this.active.set(this.nextItem++, "manual");
      this.noteHidden("manual");
      this.status = { ...this.status, sessionHiddenTotal: this.status.sessionHiddenTotal + 1 };
      this.emit({ event: "pickResult", data: { added: p.mode === "box" ? "area" : "element" } });
      this.pushStatus();
    }, 1200);
    return {};
  }

  private hideFrontApp(p: Params["control.hideFrontApp"]): Results["control.hideFrontApp"] {
    if (p?.page) {
      const link = FRONT_PAGES.find((l) => !this.config.blockedLinks.includes(l));
      if (!link) return { added: null };
      this.config = { ...this.config, blockedLinks: [...this.config.blockedLinks, link] };
      this.emit({ event: "config", data: clone(this.config) });
      if (this.running) this.active.set(this.nextItem++, "blocked_site");
      this.pushStatus();
      return { added: { kind: "link", value: link } };
    }
    const exe = FRONT_APPS.find((e) => !this.config.appRules.some((r) => r.exe === e));
    if (!exe) return { added: null };
    this.config = { ...this.config, appRules: [...this.config.appRules, { exe, action: "always_hide" }] };
    this.emit({ event: "config", data: clone(this.config) });
    if (this.running) this.active.set(this.nextItem++, "blocked_app");
    this.pushStatus();
    return { added: { kind: "app", value: exe } };
  }

  // -- reports, the lifetime counter, the performance meter ---------------------

  private noteHidden(category: Category): void {
    if (this.stream && this.status.state === "live") this.stream.hidden.push({ atMs: Date.now() - this.stream.startedAt, category });
  }

  /** Like the engine: a protected stream (never practice) leaves a report and adds to the counter. */
  private finishReport(): void {
    const stream = this.stream;
    this.stream = null;
    if (!stream || !this.status.sessionId) return;
    const now = Date.now();
    if (stream.panicSince !== null) stream.spans.push({ kind: "panic", startMs: stream.panicSince - stream.startedAt, durationMs: now - stream.panicSince });
    const r = mockReport({
      sessionId: this.status.sessionId,
      kind: this.status.sessionKind ?? "standalone",
      startedAt: stream.startedAt,
      durationMs: now - stream.startedAt,
      hidden: stream.hidden,
      spans: stream.spans,
      holdbackMs: this.config.stream.holdbackMs,
      ...(this.config.stream.adaptiveDelay && {
        maxDelayMs: this.config.stream.maxDelayMs,
        peakDelayMs: this.config.stream.holdbackMs + 40,
      }),
      strictness: this.config.strictness,
      heldBack: Math.round(stream.hidden.length * 0.3),
      late: stream.hidden.length >= 5 ? 1 : 0,
    });
    if (this.config.reports.lifetime) {
      const l = this.lifetime;
      for (const [c, n] of Object.entries(r.byCategory) as [Category, number][]) l.byCategory[c] = (l.byCategory[c] ?? 0) + n;
      this.lifetime = {
        ...l,
        hiddenTotal: l.hiddenTotal + r.hiddenTotal,
        heldBack: l.heldBack + r.nearMisses.heldBack,
        streams: l.streams + 1,
        protectedMs: l.protectedMs + r.durationMs,
        since: l.since ?? r.startedAt,
      };
      this.emit({ event: "lifetime", data: clone(this.lifetime) });
    }
    if (this.config.reports.enabled) {
      this.reports = [r, ...this.reports].slice(0, this.config.reports.keep);
      this.emit({ event: "reportReady", data: summarize(r) });
    }
  }

  /** Two made-up past streams, so the Reports page has something to show. */
  private seedReports(): void {
    const day = 86_400_000;
    const now = Date.now();
    const cats: Category[] = ["email", "discord_dms", "api_key", "system_notification", "email", "personal_word", "discord_toast", "phone"];
    const a = mockReport({
      sessionId: "5eed0001",
      kind: "guild_voice",
      startedAt: now - day - 3_600_000,
      durationMs: 41 * 60_000,
      hidden: cats.concat(cats).map((category, i) => ({ atMs: i * 140_000 + 20_000, category })),
      spans: [{ kind: "panic", startMs: 12 * 60_000, durationMs: 9_000 }],
      heldBack: 5,
      late: 1,
    });
    const b = mockReport({
      sessionId: "5eed0002",
      kind: "standalone",
      startedAt: now - 3 * day,
      durationMs: 18 * 60_000,
      hidden: cats.slice(0, 4).map((category, i) => ({ atMs: i * 200_000 + 5_000, category })),
      spans: [{ kind: "protection_off", startMs: 6 * 60_000, durationMs: 5 * 60_000 }],
      heldBack: 2,
    });
    this.reports = [a, b];
    this.lifetime = {
      hiddenTotal: 214,
      byCategory: { email: 61, discord_dms: 40, api_key: 12 },
      heldBack: 37,
      streams: 23,
      protectedMs: 31 * 3_600_000,
      since: now - 40 * day,
    };
  }

  private perf(): PerfStats {
    const now = Date.now();
    const first = this.perfAt === null;
    this.perfAt = now;
    const capturing = this.running;
    const jitter = () => this.random() * 0.6;
    const engine = capturing ? 3.2 + jitter() : 0.2 + jitter() / 6;
    const app = 0.4 + jitter() / 3;
    return {
      intervalMs: first ? 0 : 1000,
      logicalCpus: 12,
      cpuPercent: first ? 0 : engine + app,
      memoryBytes: (capturing ? 240 : 150) * 1024 * 1024 + 180 * 1024 * 1024,
      processes: [
        { kind: "engine", count: 1, cpuPercent: first ? 0 : engine, memoryBytes: (capturing ? 240 : 150) * 1024 * 1024 },
        { kind: "app", count: 5, cpuPercent: first ? 0 : app, memoryBytes: 180 * 1024 * 1024 },
      ],
      capturing,
      captureFps: capturing ? 59 + jitter() : 0,
      outputFps: capturing && !this.status.panic ? 58.5 + jitter() : 0,
      captureMs: capturing ? { p50: 0.6, p95: 1.4 } : { p50: 0, p95: 0 },
      composeMs: capturing ? { p50: 1.8, p95: 3.9 } : { p50: 0, p95: 0 },
      latencyMs: capturing ? this.config.stream.holdbackMs + 14 : 0,
      droppedFrames: 0,
      ocrRoundMs: capturing ? 62 + jitter() * 20 : 0,
      ocrRoundsPerSec: capturing ? 2.5 : 0,
    };
  }

  // -- simulation ---------------------------------------------------------------

  private resetCounts(): void {
    this.active.clear();
    this.status = { ...this.status, hiddenCount: 0, sessionHiddenTotal: 0, byCategory: {}, fps: 0, latencyMs: 0 };
  }

  private startTicker(): void {
    this.stopTicker();
    this.ticker = setInterval(() => this.tick(), this.opts.tickMs);
  }

  private stopTicker(): void {
    if (this.ticker) clearInterval(this.ticker);
    this.ticker = null;
  }

  private pick(weights: [Category, number][]): Category | null {
    const allowed = weights.filter(([c]) => categoryEnabled(this.config, c));
    const total = allowed.reduce((s, [, w]) => s + w, 0);
    let r = this.random() * total;
    for (const [c, w] of allowed) {
      r -= w;
      if (r <= 0) return c;
    }
    return allowed.at(-1)?.[0] ?? null;
  }

  /** One simulation step: things appear and disappear, numbers jitter. */
  tick(): void {
    if (this.protectionOffUntil !== null) {
      const left = this.protectionOffUntil - Date.now();
      if (left <= 0) this.protectionBackOn();
      else this.status = { ...this.status, protectionOffMs: left };
    }
    const s = this.status;
    if (s.state !== "live" && s.state !== "practice") return;
    if (!s.panic && !s.paused) {
      const practice = s.state === "practice";
      const target = practice ? 11 : 6;
      const roll = this.random();
      if (this.active.size < target && roll < 0.3) {
        const weights = practice
          ? PRACTICE_WEIGHTS
          : s.sessionKind && s.sessionKind !== "standalone"
            ? [...LIVE_WEIGHTS, ...DISCORD_WEIGHTS]
            : LIVE_WEIGHTS;
        const cat = this.pick(weights);
        if (cat) {
          this.active.set(this.nextItem++, cat);
          s.sessionHiddenTotal += 1;
          this.noteHidden(cat);
        }
      } else if (this.active.size > 2 && roll > 0.9) {
        const ids = [...this.active.keys()].filter((id) => this.active.get(id) !== "manual");
        const id = ids[Math.floor(this.random() * ids.length)];
        if (id !== undefined) this.active.delete(id);
      }
    }
    this.status = {
      ...s,
      fps: s.panic ? 0 : Math.round((59.2 + this.random() * 0.8) * 10) / 10,
      latencyMs: Math.round((this.config.stream.holdbackMs + 11 + this.random() * 6) * 10) / 10,
    };
    this.pushStatus();
  }

  private pushStatus(): void {
    const byCategory: Partial<Record<Category, number>> = {};
    // Like the engine: nothing is covered (or counted) while protection is off.
    const off = this.protectionOffUntil !== null;
    if (!off) for (const cat of this.active.values()) byCategory[cat] = (byCategory[cat] ?? 0) + 1;
    this.status = { ...this.status, byCategory, hiddenCount: off ? 0 : this.active.size };
    this.emit({ event: "status", data: clone(this.status) });
  }

  // -- dev controls (the floating "Mock engine" menu) ---------------------------

  readonly debug = {
    setFailsafe: (on: boolean) => {
      this.status = { ...this.status, failsafe: on };
      this.pushStatus();
      this.emit({
        event: "notice",
        data: on
          ? { level: "error", code: "failsafe_engaged", message: "Veil fell behind, so the stream is covered until it catches up." }
          : { level: "info", code: "failsafe_released", message: "Veil caught up. The stream is back to normal." },
      });
    },
    goLiveDiscord: () => {
      this.startSession({ realSourceId: "screen:0:0", outputSourceId: MOCK_OUTPUT_SOURCE, context: { kind: "guild_voice" } });
    },
    /** As if the stream ended (Discord stopped it, or the shared source went away). */
    endSession: () => {
      this.stopSession();
    },
    /** Veil isn't sure about a few things on screen: they're hidden and the first is asked about. */
    notSure: () => {
      if (!this.running) return;
      this.notSureQueue = ["email", "phone", "street_address"];
      this.showNextNotSure();
    },
    /** As if the user pressed Show on a DM in Discord (only while protecting or practising). */
    showDiscordDm: () => {
      if (!this.running) return;
      this.status = { ...this.status, discordShown: "dm" };
      this.emit({ event: "status", data: clone(this.status) });
    },
    disconnect: () => {
      this.stopTicker();
      this.protectionOffUntil = null;
      this.status = idleStatus();
      this.setConnection({ state: "disconnected", engineVersion: null, protocolVersion: null, message: "Lost connection to the Veil engine." });
    },
    engineMissing: () => {
      this.stopTicker();
      this.protectionOffUntil = null;
      this.status = idleStatus();
      this.setConnection({ state: "engine_missing", engineVersion: null, protocolVersion: null, message: "Veil couldn't find its engine. Reinstall Veil to fix this." });
    },
    /** Veil turned off (the app's Turn Veil off, or a browser preview of it). */
    turnOff: () => this.turnOff(),
    reconnect: () => {
      this.setConnection({ state: "connecting", engineVersion: null, protocolVersion: null, message: null });
      setTimeout(() => this.setConnection({ state: "connected", engineVersion: "0.1.0-mock", protocolVersion: 1, message: null }), this.opts.connectDelayMs);
    },
    setHealthProblem: (on: boolean) => {
      this.health = on
        ? {
            ok: false,
            checks: [
              ...healthyReport().checks.filter((c) => c.id !== "ocr"),
              { id: "ocr", ok: false, critical: false, message: "Text recognition isn't installed. Add an English language pack in Windows Settings." },
              { id: "hotkey.pick_hide", ok: false, critical: false, message: "Another app already uses this hotkey." },
            ],
          }
        : healthyReport();
      this.emit({ event: "health", data: clone(this.health) });
    },
    hotkey: () => {
      if (!this.running) return;
      this.toggle("panic", undefined);
      this.emit({ event: "hotkey", data: { action: "panic" } });
    },
    /** As if the vault file were locked to another account or PC (or damaged, or unreadable). */
    setVaultStatus: (status: VaultStatus) => {
      this.vault = { status, entries: status === "ready" ? this.vault.entries : [] };
    },

    /** As if the app's unlock ran out (five minutes without a guarded call). */
    expireUnlock: () => {
      this.unlockedUntil = 0;
    },
    resetSetup: () => {
      this.config = { ...this.config, onboarded: false };
      this.storage?.setItem(STORAGE_KEY, JSON.stringify(this.config));
      this.emit({ event: "config", data: clone(this.config) });
    },
  };

  dispose(): void {
    this.stopTicker();
    this.eventListeners.clear();
    this.connectionListeners.clear();
  }
}
