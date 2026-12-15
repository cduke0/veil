// App-side types. Engine/IPC and config types come from the Discord mod's
// shared mirrors (one source of truth, see aliases.ts); this file only adds
// what is specific to Veil.exe's Rust backend (app/src-tauri).

export type {
  AppAction,
  AppPrefs,
  AppRule,
  Category,
  CategoryGroup,
  Config,
  HideStyle,
  Hotkeys,
  PanicMode,
  PrivateChannel,
  Strictness,
  Theme,
} from "@shared/config";
export {
  ALWAYS_ON,
  CATEGORIES,
  CATEGORY_GROUP,
  CATEGORY_LABEL,
  categoryEnabled,
  defaultConfig,
} from "@shared/config";
export type {
  DiscordChannel,
  ErrorCode,
  EventData,
  GateKind,
  EventMsg,
  EventName,
  HealthReport,
  HotkeyAction,
  LifetimeStats,
  ImportPreview,
  LockAttempt,
  LockInfo,
  Method,
  NearMisses,
  Notice,
  Params,
  PerfStats,
  PickMode,
  ReportSummary,
  Results,
  SourceList,
  Status,
  StreamKind,
  VaultEntryInfo,
  VaultLength,
  VaultListing,
  VaultMatching,
  VaultStatus,
  StreamReport,
} from "@shared/protocol";
export { idleStatus, PROTOCOL_VERSION } from "@shared/protocol";

import type { DiscordChannel, EventMsg, Method, Params, Results } from "@shared/protocol";
import type { Theme } from "@shared/config";

export type Unsubscribe = () => void;

/**
 * Engine pipe connection, as reported by the backend (`engine-connection`). `off`: Veil is turned
 * off, so its engine isn't started (docs/app.md#turning-veil-off).
 */
export type ConnectionState = "connecting" | "connected" | "disconnected" | "engine_missing" | "off";

export interface ConnectionInfo {
  state: ConnectionState;
  engineVersion: string | null;
  protocolVersion: number | null;
  /** Plain-English reason, safe to show. */
  message: string | null;
}

/** Rejection value of every engine call and backend command. */
export interface EngineError {
  code: string;
  message: string;
}

export function isEngineError(e: unknown): e is EngineError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e;
}

export function toEngineError(e: unknown): EngineError {
  if (isEngineError(e)) return { code: String(e.code), message: String(e.message) };
  if (e instanceof Error) return { code: "internal", message: e.message };
  return { code: "internal", message: typeof e === "string" ? e : "Something went wrong." };
}

/** How the UI reaches the engine: the Tauri backend, or the in-memory mock. */
export interface EngineTransport {
  readonly kind: "tauri" | "mock";
  call<M extends Method>(method: M, params: Params[M]): Promise<Results[M]>;
  connection(): Promise<ConnectionInfo>;
  onEvent(cb: (msg: EventMsg) => void): Unsubscribe;
  onConnection(cb: (info: ConnectionInfo) => void): Unsubscribe;
}

// ---------------------------------------------------------------------------
// Backend (non-engine) commands

export type PageId =
  | "home"
  | "reports"
  | "protection"
  | "rules"
  | "vault"
  | "appearance"
  | "highlights"
  | "hotkeys"
  | "integrations"
  | "browsers"
  | "privacy"
  | "general"
  | "security"
  | "safety"
  | "performance";

export const PAGE_IDS: readonly PageId[] = [
  "home",
  "reports",
  "protection",
  "rules",
  "vault",
  "appearance",
  "highlights",
  "hotkeys",
  "integrations",
  "browsers",
  "privacy",
  "general",
  "security",
  "safety",
  "performance",
];

/**
 * Who asked the app for the PIN: `discord` (`--page unlock`, from Discord's locked buttons: unlocking
 * there too) or `tray` (a tray action Veil refused while locked).
 */
export type UnlockFrom = "discord" | "tray";

export interface LaunchIntent {
  page: PageId | null;
  welcome: boolean;
  tray: boolean;
  /** Show the PIN prompt. Missing from older backends. */
  unlock?: UnlockFrom | null;
}

export interface NavigateRequest {
  page: PageId | null;
  welcome: boolean;
  /** See LaunchIntent.unlock. */
  unlock?: UnlockFrom | null;
}

/** A settings file the user picked (`settings_file_open`). The text is user data: never log it. */
export interface PickedFile {
  /** File name only (no folder), for the preview. */
  name: string;
  text: string;
}

export interface AppInfo {
  version: string;
  /** Windows 11 Mica is applied: the window background is transparent. */
  mica: boolean;
  debug: boolean;
}

export type OtherMod = "vencord" | "equicord" | "betterdiscord" | "replugged" | "unknown";

export interface DiscordIntegration {
  channel: DiscordChannel;
  name: string;
  version: string;
  /** The user wants Veil in this install. */
  enabled: boolean;
  injected: boolean;
  loaderValid: boolean;
  running: boolean;
  coreFound: boolean;
  otherMods: OtherMod[];
}

/** Veil's extension in one browser: in no profile, added but turned off, or added and on. */
export type ExtensionState = "missing" | "off" | "on";

/** A Chromium browser used on this PC (Browsers page). */
export interface BrowserStatus {
  id: string;
  /** The engine's name for it: connected while health has `browser.<kind>`. */
  kind: string;
  name: string;
  extension: ExtensionState;
  /** For the address bar: browsers don't open it for other programs. */
  extensionsPage: string;
  /** Veil's page in this browser's store, once it's listed there. */
  storeUrl: string | null;
}

/** The Veil browser extension on this PC (Browsers page). */
export interface BrowserIntegration {
  /** This copy of Veil has the extension and its host. */
  available: boolean;
  /** Chrome, Edge, Brave and Chromium can reach Veil. */
  registered: boolean;
  browsers: BrowserStatus[];
  /** The built extension's folder, for "Load unpacked". */
  folder: string | null;
}

export type ExternalTarget = "github" | "logs_folder" | "config_folder" | "browser_extension_folder";

/** Where the updater is (`update-status`, docs/app.md#updates). */
export type UpdateState = "idle" | "checking" | "downloading" | "up_to_date" | "ready" | "failed";

/** Why a check didn't finish. Kinds only. */
export type UpdateErrorKind = "network" | "server" | "invalid" | "untrusted" | "too_large" | "disk";

export interface UpdateStatus {
  /** This build's version. */
  current: string;
  /** This copy updates itself (an installed release build). Dev builds don't. */
  supported: boolean;
  state: UpdateState;
  /** The version downloading or ready. */
  version: string | null;
  /** Download progress, when known. */
  percent: number | null;
  error: UpdateErrorKind | null;
  /** When the last check finished (ms since 1970). */
  checkedAt: number | null;
}

/**
 * A live picture of one screen or window for the source picker (`source_thumbnails`).
 * Memory only: never stored, logged or sent anywhere.
 */
export interface SourceThumbnail {
  id: string;
  /** An image URL (`data:`), or null when the source has no picture: minimized, hidden, protected or it failed. */
  image: string | null;
}

export interface WindowControls {
  minimize(): void;
  toggleMaximize(): void;
  close(): void;
  isMaximized(): Promise<boolean>;
  onResized(cb: () => void): Unsubscribe;
}

/** Everything the UI needs from Veil.exe besides the engine. */
export interface HostApi {
  readonly kind: "tauri" | "mock";
  appInfo(): Promise<AppInfo>;
  launchIntent(): Promise<LaunchIntent>;
  /** The UI is mounted; the backend shows the window. */
  ready(): void;
  onNavigate(cb: (req: NavigateRequest) => void): Unsubscribe;
  setTheme(theme: Theme): void;
  integrations: {
    list(): Promise<DiscordIntegration[]>;
    setEnabled(channel: DiscordChannel, enabled: boolean): Promise<DiscordIntegration>;
    repair(channel: DiscordChannel): Promise<DiscordIntegration>;
    restartDiscord(channel: DiscordChannel): Promise<void>;
    browser(): Promise<BrowserIntegration>;
    /** Point every Chromium browser at Veil again. Rejects with `sandboxed` in a VEIL_HOME dev run. */
    browserConnect(): Promise<BrowserIntegration>;
    /** Veil's store page for browser `id`, opened in that browser. Rejects with `not_found` until Veil is listed there. */
    browserStore(id: string): Promise<void>;
  };
  /** Veil's own updates from GitHub Releases (docs/app.md#updates). */
  updates: {
    status(): Promise<UpdateStatus>;
    /** Check now; progress comes through onStatus. */
    check(): Promise<UpdateStatus>;
    /** Install the ready update and restart. Rejects with `busy` while a session is open. */
    restart(): Promise<void>;
    onStatus(cb: (status: UpdateStatus) => void): Unsubscribe;
  };
  openTestSheet(): Promise<void>;
  closeTestSheet(): Promise<void>;
  /** A real Windows notification with fake text (practice mode). */
  sendTestNotification(): Promise<void>;
  openExternal(target: ExternalTarget): Promise<void>;
  /**
   * Pictures of these sources (`sources.list` ids), at most `maxWidth` pixels wide. Ids missing
   * from the answer weren't reached in time: keep their last picture. Rejects with `busy` while
   * the previous call still runs.
   */
  sourceThumbnails(ids: string[], maxWidth: number): Promise<SourceThumbnail[]>;
  /**
   * Settings files, through Windows' own save and open dialogs (kept out of captures). `save`
   * resolves the file name written, or null when the user cancelled; `open` the file picked, or null.
   */
  settingsFile: {
    save(text: string, suggestedName: string): Promise<string | null>;
    open(): Promise<PickedFile | null>;
  };
  quit(): void;
  /**
   * Turn Veil off completely: marks it off if the engine didn't (ask the engine first with
   * `engine.shutdown`), then the app quits. Rejects with `busy` while the engine still runs.
   */
  turnOff(): Promise<void>;
  /** Turn Veil back on while the app is open: the engine starts again. */
  turnOn(): Promise<void>;
  /** The tray's "Turn Veil off…": the app asks first. */
  onTurnOffRequest(cb: () => void): Unsubscribe;
  /** Custom title bar controls; null in a browser. */
  window: WindowControls | null;
}
