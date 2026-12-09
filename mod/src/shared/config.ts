// Mirror of crates/veil-core/src/config.rs and category.rs.
// Keep in sync by hand: change both in the same commit. Wire format is camelCase
// JSON; enum values are snake_case strings.

export const CATEGORIES = [
  "password",
  "password_manager",
  "api_key",
  "private_key",
  "seed_phrase",
  "two_factor_code",
  "email",
  "phone",
  "street_address",
  "personal_word",
  "ip_address",
  "payment_card",
  "bank_account",
  "banking_site",
  "system_notification",
  "discord_toast",
  "discord_dms",
  "discord_invite",
  "discord_account",
  "discord_private_channel",
  "discord_friend_request",
  "discord_note",
  "autofill_popup",
  "credential_file",
  "blocked_app",
  "blocked_site",
  "private_window",
  "manual",
  "unverified",
  // Second detector pass (kept together at the end; see category.rs).
  "recovery_code",
  "date_of_birth",
  "windows_username",
  "crypto_wallet",
  "connection_string",
  "ssh_public_key",
  "game_server",
  "lobby_code",
  // Apps and sites (one block at the end; see category.rs).
  "chat_messages",
  "email_inbox",
  "phone_mirror",
  "game_account",
  "checkout_page",
  "browser_account",
  "private_link",
  "file_paths",
  // QR codes: one block at the end of every category list.
  "login_qr",
  "qr_code",
  "spotlight",
  // Secrets vault (one block at the end).
  "vault_secret",
] as const;

export type Category = (typeof CATEGORIES)[number];

export type CategoryGroup =
  | "logins_and_secrets"
  | "personal_details"
  | "money"
  | "notifications"
  | "discord"
  | "browser"
  | "coding"
  | "whole_apps_and_sites"
  | "gaming";

/** Categories the user can't switch off (mirror of Category::always_on). `vault_secret` only finds what the user saved. */
export const ALWAYS_ON: ReadonlySet<Category> = new Set([
  "manual",
  "unverified",
  "blocked_app",
  "blocked_site",
  "private_window",
  "spotlight",
  "vault_secret",
]);

/** Mirror of Category::counts_as_hidden: "checking" covers and the Spotlight curtain aren't things. */
export function countsAsHidden(c: Category): boolean {
  return c !== "unverified" && c !== "spotlight";
}

/** Categories that start off until the user turns them on (mirror of Category::on_by_default). */
export const DEFAULT_OFF: ReadonlySet<Category> = new Set(["ssh_public_key"]);

/** Mirror of Category::label. */
export const CATEGORY_LABEL: Record<Category, string> = {
  password: "Password",
  password_manager: "Password manager",
  api_key: "Key / token",
  private_key: "Private key",
  seed_phrase: "Seed phrase",
  two_factor_code: "2FA code",
  email: "Email",
  phone: "Phone",
  street_address: "Address",
  personal_word: "Personal",
  ip_address: "IP address",
  payment_card: "Card",
  bank_account: "Bank account",
  banking_site: "Banking",
  system_notification: "Notification",
  discord_toast: "Notification",
  discord_dms: "Messages",
  discord_invite: "Invite",
  discord_account: "Account",
  discord_private_channel: "Private channel",
  discord_friend_request: "Friend request",
  discord_note: "Note",
  autofill_popup: "Autofill",
  credential_file: "Credentials",
  blocked_app: "Hidden app",
  blocked_site: "Hidden site",
  private_window: "Private window",
  manual: "Hidden",
  unverified: "Checking",
  recovery_code: "Backup codes",
  date_of_birth: "Date of birth",
  windows_username: "Username",
  crypto_wallet: "Wallet",
  connection_string: "Connection string",
  ssh_public_key: "Public key",
  game_server: "Server info",
  lobby_code: "Lobby code",
  chat_messages: "Messages",
  email_inbox: "Inbox",
  phone_mirror: "Phone app",
  game_account: "Account",
  checkout_page: "Checkout",
  browser_account: "Account",
  private_link: "Private link",
  file_paths: "Files",
  login_qr: "Login QR",
  qr_code: "QR code",
  spotlight: "Spotlight",
  vault_secret: "Secret",
};

/** Mirror of Category::group. */
/** "Veil wasn't sure about <this>": the kinds text finds can be, as a phrase. Kind only, never the thing. */
const NOT_SURE_WHAT: Partial<Record<Category, string>> = {
  password: "a password",
  api_key: "a key or token",
  private_key: "a private key",
  seed_phrase: "a seed phrase",
  two_factor_code: "a 2FA code",
  email: "an email address",
  phone: "a phone number",
  street_address: "a street address",
  personal_word: "one of your words",
  ip_address: "an IP address",
  payment_card: "card details",
  bank_account: "bank details",
  recovery_code: "backup codes",
  date_of_birth: "a date of birth",
  windows_username: "a user name",
  crypto_wallet: "a wallet address",
  connection_string: "a connection string",
  ssh_public_key: "a public key",
  game_server: "server details",
  lobby_code: "a lobby code",
  private_link: "a private link",
  file_paths: "folder paths",
  login_qr: "a login QR code",
  qr_code: "a QR code",
};

/** What a "not sure" prompt is about, as a phrase ("an email address"). */
export function notSureWhat(c: Category): string {
  return NOT_SURE_WHAT[c] ?? "something that may be private";
}

export const CATEGORY_GROUP: Record<Category, CategoryGroup> = {
  password: "logins_and_secrets",
  password_manager: "logins_and_secrets",
  api_key: "logins_and_secrets",
  private_key: "logins_and_secrets",
  seed_phrase: "logins_and_secrets",
  two_factor_code: "logins_and_secrets",
  email: "personal_details",
  phone: "personal_details",
  street_address: "personal_details",
  personal_word: "personal_details",
  ip_address: "personal_details",
  payment_card: "money",
  bank_account: "money",
  banking_site: "money",
  system_notification: "notifications",
  discord_toast: "notifications",
  discord_dms: "discord",
  discord_invite: "discord",
  discord_account: "discord",
  discord_private_channel: "discord",
  discord_friend_request: "discord",
  discord_note: "discord",
  autofill_popup: "browser",
  credential_file: "coding",
  blocked_app: "whole_apps_and_sites",
  blocked_site: "whole_apps_and_sites",
  private_window: "whole_apps_and_sites",
  manual: "whole_apps_and_sites",
  unverified: "whole_apps_and_sites",
  recovery_code: "logins_and_secrets",
  date_of_birth: "personal_details",
  windows_username: "personal_details",
  crypto_wallet: "money",
  connection_string: "coding",
  ssh_public_key: "coding",
  game_server: "gaming",
  lobby_code: "gaming",
  chat_messages: "notifications",
  email_inbox: "notifications",
  phone_mirror: "notifications",
  game_account: "logins_and_secrets",
  checkout_page: "money",
  browser_account: "browser",
  private_link: "browser",
  file_paths: "personal_details",
  login_qr: "logins_and_secrets",
  qr_code: "logins_and_secrets",
  spotlight: "whole_apps_and_sites",
  vault_secret: "logins_and_secrets",
};

export type Strictness = "relaxed" | "balanced" | "paranoid";

/**
 * Mirror of NotSureMode: what happens to text Veil isn't sure about (a find just below the
 * strictness threshold). `ask`: covered, then the user is asked to keep it hidden or show it.
 * `hide`: covered, never asked. `off`: left visible, as before.
 */
export type NotSureMode = "ask" | "hide" | "off";
export const NOT_SURE_MODES: readonly NotSureMode[] = ["ask", "hide", "off"];

/**
 * Mirror of Strictness::not_sure_floor: text found with at least this confidence, but below the
 * strictness threshold, is "not sure". null: no band (Relaxed covers only what it's sure of).
 */
export const NOT_SURE_FLOOR: Record<Strictness, number | null> = { relaxed: null, balanced: 0.45, paranoid: 0.25 };
export type HideStyle = "blur" | "solid" | "pixelate";
export const HIDE_STYLES: readonly HideStyle[] = ["blur", "solid", "pixelate"];
export type AppAction = "always_hide" | "never_touch" | "notifications_only";
export type PanicMode = "freeze" | "black";

export interface StyleConfig {
  kind: HideStyle;
  /** "#rrggbb" */
  color: string;
  label: boolean;
  labelShowsType: boolean;
  /** 1..5 (blur; pixelate's block width) */
  blurStrength: number;
  /** A different style for some types; types not listed use `kind`. */
  byType: Partial<Record<Category, HideStyle>>;
  /**
   * Labels and solid blocks follow a light or dark theme instead of `color`:
   * Discord's during a protected Go Live, otherwise the app's (`app.theme`).
   */
  matchTheme: boolean;
}

/** Mirror of ColorScheme: light or dark, as a theme resolves. */
export type ColorScheme = "dark" | "light";

/** Mirror of StyleConfig::kind_for. */
export function styleFor(style: StyleConfig, c: Category): HideStyle {
  return style.byType[c] ?? style.kind;
}

export interface AppRule {
  /** lowercase exe file name, e.g. "spotify.exe" */
  exe: string;
  action: AppAction;
}

/** "Ctrl+Shift+F12"; "" = unbound. */
export interface Hotkeys {
  panic: string;
  pause: string;
  pickHide: string;
  hideFrontApp: string;
  preview: string;
  highlights: string;
  /** Protection off for `stream.protectionOffMinutes`, or back on. Unbound by default. */
  protectionOff: string;
  /** Spotlight the window in front, or end it. Unbound by default. */
  spotlight: string;
  /** Click a covered thing to reveal it just this once. Unbound by default. */
  reveal: string;
}

/** Mirror of PROTECTION_OFF_MAX_MINUTES. */
export const PROTECTION_OFF_MAX_MINUTES = 120;

/** Mirror of MAX_DELAY_MS: the longest stream delay, fixed or adaptive. */
export const MAX_DELAY_MS = 1000;

export interface StreamConfig {
  autoStreamerMode: boolean;
  failClosed: boolean;
  panicMode: PanicMode;
  pauseText: string;
  /** How long frames are held back so checks finish first. With `adaptiveDelay`, the shortest delay. */
  holdbackMs: number;
  /** Move the delay up and down with how long checks take, between `holdbackMs` and `maxDelayMs`. */
  adaptiveDelay: boolean;
  /** The longest the adaptive delay may grow to: `holdbackMs..=MAX_DELAY_MS` ms. */
  maxDelayMs: number;
  /** How long "Protection off" lasts from the hotkey, tray and Discord: 1..=120 minutes. */
  protectionOffMinutes: number;
  /** A smaller second line under `pauseText` on the pause screen. */
  pauseDetail: string;
  /** The pause screen shows the user's own image (stored by the engine as pause-image.png). */
  pauseImage: boolean;
  /**
   * Safe-start check: just before going live, look for private things already open and ask whether to
   * hide them first. Only a warning: they're covered either way.
   */
  safeStart: boolean;
  /** Hold until clean: with `safeStart`, wait to go live until nothing private is open. */
  holdUntilClean: boolean;
}

export interface ViewerConfig {
  preview: boolean;
  /** Highlights start on for protected sessions (see OverlayConfig.show). */
  highlights: boolean;
  overlay: OverlayConfig;
  /**
   * Heads-up notes: a small note on your own screen (never on the stream,
   * never takes focus) when Veil starts hiding something notable, like a
   * password manager or a banking page. Protecting and practice.
   */
  headsUp: boolean;
}

/** Mirror of OverlayShow: where the highlight overlay can start on. */
export type OverlayShow = "always" | "practice_only" | "never";
export type OverlayStyle = "outline" | "corners" | "underline" | "tint" | "glow" | "stripes" | "blocks" | "dots";
export type OverlayColorMode = "single" | "by_group";
export type OverlayUnverified = "dashed" | "dimmer" | "same" | "hidden";
export type OverlayLabels = "off" | "tag" | "icon";
export type OverlayAnimation = "none" | "fade" | "pulse";
export type OverlayPreset = "classic" | "minimal" | "soft" | "bold" | "underline" | "redacted" | "mirror" | "pins";

/** Mirror of OverlayConfig. Sizes are px at 100% display scale. */
export interface OverlayConfig {
  show: OverlayShow;
  style: OverlayStyle;
  colorMode: OverlayColorMode;
  /** "#rrggbb", used when colorMode is "single" */
  color: string;
  /** 20..100 (%) */
  opacity: number;
  /** 1..8 */
  thickness: number;
  /** 0..20 */
  roundness: number;
  /** 0..16 */
  padding: number;
  unverified: OverlayUnverified;
  labels: OverlayLabels;
  animation: OverlayAnimation;
  /**
   * Colour-blind friendly: "by_group" uses a palette that stays apart under
   * the common colour-vision deficiencies, and every highlight gets a small
   * mark whose shape says what kind of thing it is. Not part of any preset.
   */
  colorBlindSafe: boolean;
}

/** Mirror of the OVERLAY_*_RANGE constants: [min, max]. */
export const OVERLAY_RANGES = {
  opacity: [20, 100],
  thickness: [1, 8],
  roundness: [0, 20],
  padding: [0, 16],
} as const satisfies Record<string, readonly [number, number]>;

export const OVERLAY_STYLES: readonly OverlayStyle[] = ["outline", "corners", "underline", "tint", "glow", "stripes", "blocks", "dots"];
export const OVERLAY_PRESETS: readonly OverlayPreset[] = ["classic", "minimal", "soft", "bold", "underline", "redacted", "mirror", "pins"];

type OverlayLook = Pick<OverlayConfig, "style" | "opacity" | "thickness" | "roundness" | "padding" | "unverified" | "labels" | "animation">;

/** Mirror of OverlayPreset::look. Presets never touch colour, colour mode, show or colorBlindSafe. */
export const OVERLAY_PRESET_LOOK: Record<OverlayPreset, OverlayLook> = {
  classic: { style: "outline", opacity: 90, thickness: 2, roundness: 6, padding: 2, unverified: "dashed", labels: "off", animation: "fade" },
  minimal: { style: "corners", opacity: 85, thickness: 2, roundness: 4, padding: 3, unverified: "dimmer", labels: "off", animation: "fade" },
  soft: { style: "tint", opacity: 80, thickness: 2, roundness: 8, padding: 3, unverified: "dimmer", labels: "off", animation: "fade" },
  bold: { style: "glow", opacity: 100, thickness: 3, roundness: 8, padding: 3, unverified: "dashed", labels: "tag", animation: "pulse" },
  underline: { style: "underline", opacity: 95, thickness: 2, roundness: 0, padding: 1, unverified: "dashed", labels: "off", animation: "fade" },
  redacted: { style: "stripes", opacity: 85, thickness: 2, roundness: 4, padding: 1, unverified: "dashed", labels: "tag", animation: "fade" },
  mirror: { style: "blocks", opacity: 92, thickness: 2, roundness: 4, padding: 0, unverified: "dimmer", labels: "tag", animation: "fade" },
  pins: { style: "dots", opacity: 90, thickness: 2, roundness: 6, padding: 2, unverified: "dashed", labels: "icon", animation: "pulse" },
};

export const OVERLAY_DEFAULT_COLOR = "#56b4e9";

export function defaultOverlay(): OverlayConfig {
  return { show: "always", colorMode: "by_group", color: OVERLAY_DEFAULT_COLOR, ...OVERLAY_PRESET_LOOK.pins, colorBlindSafe: false };
}

/** Mirror of OverlayPreset::apply. */
export function applyOverlayPreset(o: OverlayConfig, preset: OverlayPreset): OverlayConfig {
  return { ...o, ...OVERLAY_PRESET_LOOK[preset] };
}

/** Mirror of OverlayConfig::matching_preset. */
export function matchingOverlayPreset(o: OverlayConfig): OverlayPreset | null {
  const keys = Object.keys(OVERLAY_PRESET_LOOK.classic) as (keyof OverlayLook)[];
  return OVERLAY_PRESETS.find((p) => keys.every((k) => OVERLAY_PRESET_LOOK[p][k] === o[k])) ?? null;
}

/** Mirror of ViewerConfig::highlights_start_on. */
export function highlightsStartOn(viewer: ViewerConfig, practice: boolean): boolean {
  switch (viewer.overlay.show) {
    case "never":
      return false;
    case "practice_only":
      return practice;
    default:
      return practice || viewer.highlights;
  }
}

export interface ScanningConfig {
  ocr: boolean;
  uia: boolean;
  terminals: boolean;
  /** Read on-screen text straight from apps through UI Automation (browser pages, Electron apps, text boxes), next to OCR. Needs `uia`. */
  readAppText: boolean;
}

/** Limits of `performance` (veil-core MAX_FPS_RANGE, MOTION_CHECK_MAX_MS, OCR_THREADS_MAX). */
export const PERFORMANCE_LIMITS = {
  /** `maxFps` is 0 (follow the display) or inside this range. */
  maxFps: [10, 240],
  motionCheckMs: [0, 2000],
  ocrThreads: [0, 4],
} as const;

/** How much work Veil does while it protects. None of these turn a check off: they bound how often work is repeated. */
export interface PerformanceConfig {
  /** Most frames per second Veil captures, checks and shows. 0 follows the display. */
  maxFps: number;
  /**
   * How often text inside constantly moving pictures (video, games, animations) is read again
   * while they keep moving, in milliseconds. 0 reads on every change. Everything else on
   * screen is always read at once.
   */
  motionCheckMs: number;
  /** Text recognition threads. 0 picks automatically. */
  ocrThreads: number;
}

/** How often game mode reads the moving game picture, ms (veil-core `games::GAME_CHECK_MS`). */
export const GAME_CHECK_MS = 2000;

/**
 * Games and moving pictures. Reading less only ever touches tiles whose pixels prove a moving
 * picture (nearly all of the tile keeps changing, no scroll behind it), never inside an area
 * covered until checked or under a cover, and nothing under Paranoid. Windows, popups and
 * notifications over a game or video, and anything that holds still, are read as before.
 * Both ways of reading less are off by default; pausing highlights (never on the stream) is on.
 */
export interface GameConfig {
  /**
   * Game mode: while a game is the focused window, its moving picture is read every
   * GAME_CHECK_MS instead of every `performance.motionCheckMs` (never more often than that,
   * and on every change when moving pictures are read always).
   */
  mode: boolean;
  /** While a game is in front, the private highlights pause (with or without game mode). Your screen only. */
  hideHighlights: boolean;
  /**
   * Skip videos and gameplay: a playing video (a block of moving picture the pixels prove) and
   * the focused game's moving picture aren't read while they keep moving, only once they hold
   * still. Text that appears inside them can reach viewers unchecked.
   */
  skipMovingPictures: boolean;
}

export interface DiscordConfig {
  autoProtect: boolean;
  streamControls: boolean;
  /** A hidden DM or private channel gets a Show button in Discord, for that visit only. Off: always hidden. */
  allowShow: boolean;
  /** Server channels hidden whole while streaming (unless shown for that visit). */
  privateChannels: PrivateChannel[];
  /** Ask before pasting a password, key or token, private key or seed phrase into a message box. */
  pasteGuard: boolean;
  /** Silence Discord's own sounds while live (Streamer Mode's "Disable Sounds"). */
  muteSoundsLive: boolean;
  /** Warn when Discord's QR login or a login link is opened while live. */
  qrLoginWarning: boolean;
}

/** Mirror of PrivateChannel. Private: never log either field. */
export interface PrivateChannel {
  /** Discord's channel id (digits only). */
  id: string;
  /** What Veil's list shows, e.g. "#mod-chat (My Server)". May be empty. */
  name: string;
}

/** Mirror of is_channel_id: a Discord snowflake, digits only. */
export function isChannelId(s: string): boolean {
  return /^\d{1,25}$/.test(s);
}

/** Mirror of REPORTS_KEEP_RANGE: how many stream reports `reports.keep` allows. */
export const REPORTS_KEEP_RANGE = [1, 200] as const;

/**
 * Stream reports and the lifetime counter: counts, kinds and times only, in files on this PC,
 * never sent anywhere.
 */
export interface ReportsConfig {
  /** After each protected stream, save a report of what was hidden, when, and the near misses. */
  enabled: boolean;
  /** How many reports to keep; the oldest go first (REPORTS_KEEP_RANGE). */
  keep: number;
  /** Keep a running total of what Veil hid across streams (the lifetime counter). */
  lifetime: boolean;
  /** When a Discord Go Live ends, a short summary in Discord (needs `enabled`). */
  discordSummary: boolean;
}

export type Theme = "system" | "dark" | "light";

export interface AppPrefs {
  theme: Theme;
  /** null = follow Windows */
  reduceMotion: boolean | null;
  launchAtLogin: boolean;
  closeToTray: boolean;
  /** The app checks for, downloads and installs signed updates (on restart, never mid-stream). Off: no update check. Missing from older engines (treat as true). */
  autoUpdate: boolean;
}

export interface Config {
  version: number;
  enabled: boolean;
  strictness: Strictness;
  /** Text Veil isn't sure about: ask (default), hide quietly, or leave visible. Missing from older engines. */
  notSure: NotSureMode;
  /** Missing keys mean the category's default (categoryOnByDefault): on, except DEFAULT_OFF ones, and qr_code outside Paranoid. */
  categories: Partial<Record<Category, boolean>>;
  style: StyleConfig;
  personalWords: string[];
  neverHide: string[];
  appRules: AppRule[];
  /** Domains; subdomains match. */
  blockedSites: string[];
  /** One page or part of a site ("mail.example.com/mail/u/1"); see veil-core links.rs. */
  blockedLinks: string[];
  /** Cover private browser windows (Incognito, InPrivate...) whole. */
  hidePrivateWindows: boolean;
  hotkeys: Hotkeys;
  stream: StreamConfig;
  viewer: ViewerConfig;
  scanning: ScanningConfig;
  game: GameConfig;
  performance: PerformanceConfig;
  discord: DiscordConfig;
  app: AppPrefs;
  onboarded: boolean;
  crashReports: boolean;
  /** Stream reports and the lifetime counter, kept on this PC only. */
  reports: ReportsConfig;
}

export const CONFIG_VERSION = 1;

export function defaultConfig(): Config {
  return {
    version: CONFIG_VERSION,
    enabled: true,
    strictness: "balanced",
    notSure: "ask",
    categories: {},
    style: { kind: "blur", color: "#1e1f22", label: true, labelShowsType: true, blurStrength: 3, byType: {}, matchTheme: false },
    personalWords: [],
    neverHide: [],
    appRules: [],
    blockedSites: [],
    blockedLinks: [],
    hidePrivateWindows: false,
    hotkeys: {
      panic: "Ctrl+Shift+F12",
      pause: "Ctrl+Shift+F11",
      pickHide: "Ctrl+Shift+F10",
      hideFrontApp: "",
      preview: "",
      highlights: "",
      protectionOff: "",
      spotlight: "",
      reveal: "",
    },
    stream: {
      autoStreamerMode: false,
      failClosed: true,
      panicMode: "black",
      pauseText: "Be right back",
      holdbackMs: 100,
      adaptiveDelay: true,
      maxDelayMs: 400,
      protectionOffMinutes: 5,
      pauseDetail: "",
      pauseImage: false,
      safeStart: true,
      holdUntilClean: false,
    },
    viewer: { preview: true, highlights: true, overlay: defaultOverlay(), headsUp: true },
    scanning: { ocr: true, uia: true, terminals: true, readAppText: true },
    game: { mode: false, hideHighlights: true, skipMovingPictures: false },
    performance: { maxFps: 60, motionCheckMs: 500, ocrThreads: 0 },
    discord: {
      autoProtect: true,
      streamControls: true,
      allowShow: true,
      privateChannels: [],
      pasteGuard: true,
      muteSoundsLive: false,
      qrLoginWarning: true,
    },
    app: {
      theme: "system",
      reduceMotion: null,
      launchAtLogin: true,
      closeToTray: true,
      autoUpdate: true,
    },
    onboarded: false,
    crashReports: false,
    reports: { enabled: true, keep: 20, lifetime: true, discordSummary: true },
  };
}

/** Mirror of Category::on_by_default: every category is on until switched, except DEFAULT_OFF ones, and "any QR code", which is on only under Paranoid. */
export function categoryOnByDefault(c: Category, strictness: Strictness): boolean {
  if (DEFAULT_OFF.has(c)) return false;
  return c === "qr_code" ? strictness === "paranoid" : true;
}

/** Mirror of Category::fallback: where a find goes when its own category is off. */
export const CATEGORY_FALLBACK: Partial<Record<Category, Category>> = { login_qr: "qr_code" };

export function categoryEnabled(config: Config, c: Category): boolean {
  if (ALWAYS_ON.has(c)) return true;
  const set = config.categories[c];
  return set === undefined ? categoryOnByDefault(c, config.strictness) : set;
}
