// All the user-facing words that aren't specific to one screen. Plain,
// friendly, short. Category names are friendlier than the on-stream labels
// (CATEGORY_LABEL), which have to fit on a small tag.

import { GAME_CHECK_MS, notSureWhat } from "@shared/config";
import type {
  AppAction,
  Category,
  CategoryGroup,
  GameConfig,
  HideStyle,
  NotSureMode,
  OverlayAnimation,
  OverlayLabels,
  OverlayPreset,
  OverlayShow,
  OverlayStyle,
  OverlayUnverified,
  PanicMode,
  Strictness,
  Theme,
} from "@shared/config";
import type { GateKind } from "@shared/protocol";
import type { UpdateErrorKind } from "@/engine/types";
import type { HotkeyField } from "./hotkeys";

export const CATEGORY_COPY: Record<Category, { name: string; description: string }> = {
  password: { name: "Passwords", description: "Password boxes, even after you click the eye to show them." },
  password_manager: { name: "Password managers", description: "Bitwarden, 1Password and your browser's saved-passwords page." },
  api_key: { name: "API keys and tokens", description: "Discord, GitHub, OpenAI, Stripe, AWS and other keys." },
  private_key: { name: "Private keys", description: "SSH and other private key files." },
  seed_phrase: { name: "Seed phrases", description: "12 or 24-word crypto recovery phrases." },
  two_factor_code: { name: "2FA codes", description: "Authenticator apps, code popups and Steam Guard." },
  email: { name: "Email addresses", description: "Any email address on screen." },
  phone: { name: "Phone numbers", description: "Mobile and landline numbers." },
  street_address: { name: "Home addresses", description: "Street addresses and postcodes." },
  personal_word: { name: "Your personal words", description: "Your name, school, suburb: whatever you add in Rules." },
  ip_address: { name: "IP addresses", description: "Your IP in a terminal, router page or game." },
  payment_card: { name: "Cards", description: "Card numbers, expiry dates and CVVs." },
  bank_account: { name: "Bank details", description: "Account numbers, BSBs, IBANs and routing numbers." },
  banking_site: { name: "Banking sites", description: "Your bank and payment sites, hidden as a whole page." },
  system_notification: { name: "Windows notifications", description: "Popups from any app: messages, emails, reminders." },
  discord_toast: { name: "Discord popups", description: "Discord's own message popups and ping toasts." },
  discord_dms: { name: "DMs", description: "Your DM list and open direct messages." },
  discord_invite: { name: "Invite links", description: "Server invite links and the invite popup." },
  discord_account: { name: "Account details", description: "Your Discord email, phone and connections." },
  discord_private_channel: { name: "Private channels", description: "Server channels you pick, hidden whole while you stream." },
  discord_friend_request: { name: "Friend requests", description: "Incoming and sent friend requests on Discord's Friends page." },
  discord_note: { name: "Your notes on people", description: "The notes you've written on someone's Discord profile." },
  autofill_popup: { name: "Autofill dropdowns", description: "Saved addresses, emails and cards your browser offers." },
  credential_file: { name: "Secret files", description: ".env and credential files in editors, and secrets printed in terminals." },
  blocked_app: { name: "Apps you block", description: "Covered whole, wherever they appear." },
  blocked_site: { name: "Sites and pages you block", description: "Covered whole, in any browser." },
  private_window: { name: "Private windows", description: "Incognito and InPrivate windows, covered whole when you turn it on in Rules." },
  manual: { name: "Things you hide by hand", description: "Click to hide and drag a box." },
  unverified: { name: "Not checked yet", description: "New things stay covered until Veil has checked them." },
  recovery_code: { name: "Backup codes", description: "Backup and recovery code sheets, BitLocker recovery keys and 1Password Secret Keys." },
  date_of_birth: { name: "Dates of birth", description: "A date next to “Date of birth”, “DOB”, “Born” or “Birthday”. Other dates stay visible." },
  windows_username: { name: "Your username in file paths", description: "The name in C:\\Users\\YourName and /Users/YourName. Public and Default stay visible." },
  crypto_wallet: { name: "Crypto wallets", description: "Wallet addresses (Bitcoin, Ethereum, Solana, Monero and more) and balances next to a wallet." },
  connection_string: { name: "Database connection strings", description: "postgres://, mongodb+srv://, JDBC and Server=...;Password=... strings." },
  ssh_public_key: { name: "SSH public keys", description: "ssh-ed25519 and ssh-rsa public keys. Off unless you turn it on: they're meant to be shared." },
  game_server: { name: "Game server info", description: "FiveM connect and cfx.re/join links, Steam connect strings, Minecraft server addresses and server passwords." },
  lobby_code: { name: "Lobby codes", description: "Lobby, party and private match codes, Roblox private servers and Steam lobby links." },
  chat_messages: { name: "Chat apps", description: "WhatsApp, Messenger, Telegram, Signal and Instagram DMs, in their apps and on the web." },
  email_inbox: { name: "Email inboxes", description: "Gmail, Outlook, Windows Mail and Thunderbird: subject lines, previews and open emails." },
  phone_mirror: { name: "Phone Link", description: "Phone Link and other phone mirroring apps: your phone's notifications and messages." },
  game_account: { name: "Game launcher logins", description: "Steam, Epic, Riot, Battle.net, EA and Ubisoft sign-in windows and account pages. The rest of the launcher stays visible." },
  checkout_page: { name: "Checkout pages", description: "Checkouts and saved payment pages: Stripe, PayPal, Shopify, Amazon and any shop's checkout." },
  browser_account: { name: "Browser accounts", description: "Profile menus and account pages that show who you're signed in as." },
  private_link: { name: "Private links", description: "Sign-in links, one-time codes and reset links in your address bar. Only the address bar is hidden." },
  file_paths: { name: "Folders and recent files", description: "File Explorer's address bar, tabs and search box, and the recent files on Home." },
  login_qr: { name: "Login QR codes", description: "Codes that sign in or link a device: Discord's QR login, WhatsApp, Telegram, Steam and more. Also any code Veil can't read, in case it's one." },
  qr_code: { name: "All other QR codes", description: "Codes Veil can read that aren't logins: links, Wi-Fi and the like. On under Paranoid unless you switch it yourself." },
  spotlight: { name: "Spotlight curtain", description: "While you spotlight one window or area, everything else is covered." },
  vault_secret: { name: "Your saved secrets", description: "The passwords and keys you saved in the Secrets vault, wherever they appear." },
};

export const GROUP_COPY: Record<CategoryGroup, { name: string; description: string }> = {
  logins_and_secrets: { name: "Logins and secrets", description: "Passwords, keys, seed phrases, 2FA codes and game launcher logins." },
  personal_details: { name: "Personal details", description: "Emails, phone numbers, addresses, folder paths and your own words." },
  money: { name: "Money", description: "Cards, bank details, banking sites and checkouts." },
  notifications: { name: "Messages and notifications", description: "Chat apps, email inboxes, Phone Link and popups that could show a private message." },
  discord: { name: "Discord", description: "Your DMs, invite links, account details, friend requests and notes." },
  browser: { name: "Browser", description: "Autofill dropdowns, profile menus and private links." },
  coding: { name: "Coding", description: "Secret files, secrets in terminals and connection strings." },
  gaming: { name: "Gaming", description: "Server connect info and lobby codes." },
  whole_apps_and_sites: { name: "Always on", description: "These can't be turned off." },
};

export const STRICTNESS_COPY: Record<Strictness, { name: string; summary: string; detail: string }> = {
  relaxed: {
    name: "Relaxed",
    summary: "Fewer blurs",
    detail: "Only hides things Veil is very sure about. New windows show straight away, so a brand-new popup could slip through for a moment.",
  },
  balanced: {
    name: "Balanced",
    summary: "Recommended",
    detail: "New windows, popups, terminals and code editors stay covered until Veil has checked them. Safe, with only brief blurs.",
  },
  paranoid: {
    name: "Paranoid",
    summary: "Safest",
    detail: "Anything that changes stays covered until it's checked, and Veil hides things it's only half sure about. Expect more brief blurs.",
  },
};

export const NOT_SURE_MODE_COPY: Record<NotSureMode, { name: string; description: string }> = {
  ask: {
    name: "Hide and ask me",
    description: "Veil hides it first, then asks you here (and in Discord while you stream) whether to keep it hidden or show it.",
  },
  hide: { name: "Hide quietly", description: "Veil hides it and never asks. Click to reveal still shows one thing if you need it." },
  off: { name: "Leave it", description: "Only what Veil is sure about is hidden, as before." },
};

/** Strictness levels with no "not sure" band: nothing to ask about. */
export const NOT_SURE_RELAXED_NOTE = "Relaxed only hides what Veil is sure about, so there's nothing to ask about.";

/** The prompt's words. Kind only: Veil never says what the thing was. */
export function notSureTitle(c: Category): string {
  return `Veil wasn't sure about ${notSureWhat(c)}. It's hidden.`;
}

export function notSureDetail(more: number): string {
  const base = "Viewers see a cover. Show it only if it's fine for them to see.";
  if (more <= 0) return base;
  return `${base} ${more === 1 ? "1 more thing is" : `${more} more things are`} waiting, also hidden.`;
}

export const STYLE_COPY: Record<HideStyle, { name: string; description: string }> = {
  blur: { name: "Blur", description: "Soft and easy on the eyes. It can't be undone: Veil scrambles before it blurs." },
  solid: { name: "Solid", description: "A clean block in the colour you pick." },
  pixelate: { name: "Pixelate", description: "Chunky pixels, scrambled so the text can't be pieced back together." },
};

export const APP_ACTION_COPY: Record<AppAction, { name: string; description: string }> = {
  always_hide: { name: "Always hide", description: "Cover the whole app wherever it appears." },
  never_touch: { name: "Never touch", description: "Leave it alone (things you hide by hand still apply)." },
  notifications_only: { name: "Popups only", description: "Only hide this app's notifications." },
};

export const PANIC_COPY: Record<PanicMode, { name: string; description: string }> = {
  black: { name: "Black", description: "Viewers see a black screen. The safest choice." },
  freeze: { name: "Freeze", description: "Viewers keep seeing the last frame they saw, which might already show what you panicked about." },
};

/** What `performance.motionCheckMs` does, in plain words (Performance page). */
export function motionCheckCopy(ms: number, strictness: Strictness): string {
  if (strictness === "paranoid") return "Paranoid shows nothing before it's checked, so moving pictures are read on every change.";
  if (ms <= 0) return "Text inside moving pictures is read on every change. Heaviest on your CPU with video or a game on screen.";
  const often = ms === 1000 ? "once a second" : ms === 500 ? "twice a second" : 1000 % ms === 0 ? `${1000 / ms} times a second` : `every ${ms} ms`;
  const worst = Math.ceil((ms + 150) / 100) / 10;
  return `While a picture keeps moving, Veil reads it ${often}, so text that moves with it can take up to about ${worst} s to be covered. Text that comes to rest on it, like subtitles or chat, typing, scrolling, new windows and anything that holds still are read right away.`;
}

/** What `game.mode` does, in plain words (Performance page, Games and videos). */
export function gameModeCopy(game: GameConfig, motionCheckMs: number, strictness: Strictness): string {
  const slower = `every ${GAME_CHECK_MS / 1000} seconds`;
  if (strictness === "paranoid") return "Paranoid checks everything before viewers see it, so game mode doesn't read your game any less.";
  if (motionCheckMs <= 0 || motionCheckMs >= GAME_CHECK_MS) {
    return "You read moving pictures as often as you chose above, so game mode doesn't read your game any less.";
  }
  if (!game.mode) {
    return `Off: Veil reads your game's moving picture like any other. Turn on to read it ${slower} and leave more of your PC to the game.`;
  }
  return `While a game is in front, Veil reads its moving picture ${slower} instead of ${motionCheckMs === 500 ? "twice a second" : `every ${motionCheckMs} ms`}. Text that moves with the picture, like a name over another player, can take up to about ${(GAME_CHECK_MS + 150) / 1000} s to be covered. Chat, a killfeed, menus, popups, notifications, other windows and anything else that comes to rest on the picture are still checked right away.`;
}

/** What `game.skipMovingPictures` does, in plain words. */
export function skipMovingPicturesCopy(on: boolean, strictness: Strictness): string {
  if (strictness === "paranoid") return "Paranoid never skips anything: everything is checked before viewers see it.";
  return on
    ? "Playing videos and your game's picture aren't read while they keep moving, only once they pause. Something private that moves with them, like a page scrolling in a clip or a note held up in a video call, can reach viewers. Subtitles, chat, popups and anything else that comes to rest on them are still checked."
    : "Veil keeps reading playing videos and your game's picture on the schedule above. Turn this on to save the most CPU, at some risk.";
}

/** The confirmation before turning `game.skipMovingPictures` on. */
export const SKIP_MOVING_PICTURES_CONFIRM = {
  title: "Skip videos and gameplay?",
  description:
    "Veil will stop reading a playing video or your game's picture while it keeps moving. If something private moves with the picture, like a note held up in a video call or a page scrolling in a clip, viewers could see it until the picture pauses. Subtitles, chat, popups, notifications, other windows and anything that comes to rest on the picture are still checked.",
};

export const THEME_COPY: Record<Theme, string> = { system: "System", dark: "Dark", light: "Light" };

/**
 * Veil's own updates (General, and the prompt when one is ready). A failed
 * check names the kind of problem only (docs/app.md#updates).
 */
export const UPDATE_COPY = {
  section: "Updates",
  auto: {
    title: "Install updates automatically",
    on: "Every few hours Veil asks GitHub whether there's a new version. A new one is downloaded, its signature checked, and it installs when you restart Veil.",
    off: "Off. Veil only looks for a new version when you press Check now.",
  },
  check: {
    title: "Check for updates",
    button: "Check now",
    version: (v: string) => `You have Veil ${v}.`,
  },
  ready: {
    title: "Update ready",
    body: "A new update has been installed. It will take effect when you restart Veil.",
    restart: "Restart now",
    later: "Later",
    busy: "Finish your stream first",
  },
  line: {
    unsupported: "This copy of Veil doesn't update itself. Installed copies from GitHub Releases do.",
    idle: "Not checked yet.",
    checking: "Checking…",
    downloading: (v: string) => `Downloading Veil ${v}…`,
    upToDate: "Veil is up to date.",
    ready: (v: string) => `Veil ${v} is ready. It installs when you restart Veil.`,
    failed: (why: string) => `Couldn't check for updates: ${why}.`,
  },
  errors: {
    network: "no connection to GitHub",
    server: "GitHub didn't answer as expected",
    invalid: "the update details weren't valid",
    untrusted: "the download wasn't signed by Veil",
    too_large: "the download was too big",
    disk: "Veil couldn't save the download",
  } satisfies Record<UpdateErrorKind, string>,
};

/**
 * Turning Veil off completely (General, the tray, Home): nothing of Veil runs
 * until the user opens it again (docs/app.md#turning-veil-off).
 */
export const TURN_OFF_COPY = {
  row: {
    title: "Turn Veil off",
    description: "Closes Veil completely, engine included, so none of it runs while you play. It stays off until you open Veil again.",
    button: "Turn off…",
  },
  dialog: {
    title: "Turn Veil off?",
    body: "Veil closes completely: its engine, protected window and tray icon. Nothing of Veil runs in the background, and it stays off, even after a restart, until you open Veil again.",
    discord: "While Veil is off, Go Live in Discord shares your screen as it is, without protection.",
    live: "You're streaming through Veil right now. Turning it off closes the protected window, so viewers stop seeing your screen.",
    cancel: "Cancel",
    confirm: "Turn off",
  },
  failed: "Couldn't turn Veil off",
  quit: {
    title: "Quit Veil",
    description: "Closes the app and tray icon only. The engine keeps running, so Discord streams stay protected. To stop everything, turn Veil off.",
    button: "Quit",
  },
  off: {
    title: "Veil is off",
    detail: "Nothing of Veil is running, so your streams aren't protected. Turn it on to protect them again.",
    short: "Off",
    settings: "Your settings live in Veil's engine, which doesn't run while Veil is off.",
    button: "Turn Veil on",
    failed: "Couldn't turn Veil on",
  },
};

/** What's new: the changelog's highlights after an update (app/src/changelog.json). */
export const WHATS_NEW_COPY = {
  title: (v: string) => `What's new in Veil ${v}`,
  afterUpdate: "Veil updated itself. Here's what changed.",
  manual: "The highlights of this version.",
  version: (v: string) => `Veil ${v}`,
  showMe: "Show me",
  done: "Got it",
  row: {
    title: "What's new",
    description: "What changed in this version of Veil, and where to find it.",
    button: "See what's new",
  },
};

// The private highlight overlay (On your screen page).

export const OVERLAY_PRESET_COPY: Record<OverlayPreset, { name: string; description: string }> = {
  classic: { name: "Classic", description: "A clean outline, dashed while Veil checks." },
  minimal: { name: "Minimal", description: "Just the corners. Stays out of the way." },
  soft: { name: "Soft", description: "A light wash of colour, no lines." },
  bold: { name: "Bold", description: "A bright glow with name tags." },
  underline: { name: "Underline", description: "A marker line under each thing." },
  redacted: { name: "Redacted", description: "Stripes, like tape over a page." },
  mirror: { name: "Mirror", description: "Solid blocks, close to what viewers get." },
  pins: { name: "Pins", description: "A small icon on each hidden thing." },
};

export const OVERLAY_STYLE_COPY: Record<OverlayStyle, string> = {
  outline: "Outline",
  corners: "Corners",
  underline: "Underline",
  tint: "Tint",
  glow: "Glow",
  stripes: "Stripes",
  blocks: "Blocks",
  dots: "Pins",
};

export const OVERLAY_SHOW_COPY: Record<OverlayShow, { name: string; description: string }> = {
  always: { name: "Protecting and practice", description: "On whenever Veil is protecting a stream or you're practising." },
  practice_only: { name: "Practice only", description: "Only in practice mode, while you get a feel for Veil." },
  never: { name: "Never", description: "Off everywhere, practice included." },
};

export const OVERLAY_UNVERIFIED_COPY: Record<OverlayUnverified, string> = {
  dashed: "Dashed",
  dimmer: "Fainter",
  same: "Same",
  hidden: "Don't show",
};

export const OVERLAY_LABELS_COPY: Record<OverlayLabels, string> = { off: "None", tag: "Name tag", icon: "Icon" };

export const OVERLAY_ANIMATION_COPY: Record<OverlayAnimation, string> = { none: "None", fade: "Fade in", pulse: "Pulse" };

/**
 * Heads-up notes (`viewer.headsUp`). The example mirrors the engine's copy
 * (crates/veil-engine/src/heads_up.rs); notes only ever say what kind of
 * thing was hidden, never what it says.
 */
export const HEADS_UP_COPY = {
  title: "Heads-up notes",
  on: "A small note on your screen when Veil starts hiding something important. Viewers never see it, and it never takes focus or clicks.",
  off: "Off. Veil still hides everything; it just doesn't tell you.",
  triggers: [
    "Your password manager or an authenticator app",
    "A banking or payment page",
    "An app or site you always hide",
    "A notification popping up",
    "A login QR code on your screen (with a reminder never to scan one someone sent you)",
  ],
  pace: "One note at a time, a few seconds apart, and each kind at most every couple of minutes. Held back while a game is in front and highlights pause for games, while a game runs in exclusive full screen, and while Windows is in presentation mode.",
  example: { title: "Your password manager is open. It's hidden.", detail: "Viewers see a cover. Only you can see this." },
} as const;

/**
 * The safe-start check (`stream.safeStart`, `stream.holdUntilClean`). What
 * the prompt itself says lives in @shared/safeStart, shared with Discord.
 */
export const SAFE_START_COPY = {
  section: "Before you go live",
  sectionDescription: "A last look at your screen when you start protecting here or Go Live in Discord.",
  check: {
    title: "Check before going live",
    on: "If something private is open, like your password manager or a banking page, Veil tells you first and can minimize it. It's covered on stream either way.",
    off: "Off. Veil starts protecting straight away and still covers everything it finds.",
  },
  hold: {
    title: "Hold until clean",
    description: "Wait to go live until nothing private is open, for up to a minute. You can always go live anyway.",
    needsCheck: "Needs Check before going live.",
  },
} as const;

/** The colour-blind friendly highlights switch (viewer.overlay.colorBlindSafe). */
export const COLOR_BLIND_COPY = {
  title: "Colour-blind friendly",
  on: "Each highlight gets a small mark whose shape shows its kind, and “By kind” uses colours that stay apart with colour blindness.",
  off: "Adds a small mark to each highlight whose shape shows its kind, so you never need colour to tell them apart.",
} as const;

/** Highlight colour swatches. The first is the default. */
export const OVERLAY_SWATCHES: [string, string][] = [
  ["#56b4e9", "Sky"],
  ["#8e7cff", "Violet"],
  ["#34d399", "Mint"],
  ["#a3e635", "Lime"],
  ["#f5b83d", "Amber"],
  ["#ff6b6b", "Coral"],
  ["#f472b6", "Pink"],
  ["#f5f7fa", "White"],
];

export const HOTKEY_COPY: Record<HotkeyField, { name: string; description: string }> = {
  panic: { name: "Panic", description: "Freeze or black out the stream instantly." },
  pause: { name: "Pause screen", description: "Show your “Be right back” screen." },
  pickHide: { name: "Click to hide", description: "Click anything on screen to hide it for this stream." },
  hideFrontApp: { name: "Hide the front app", description: "Always hide the app or site you're using." },
  preview: { name: "Viewer preview", description: "Show or hide the small “what viewers see” window." },
  highlights: { name: "Highlights", description: "Outline hidden things on your own screen." },
  protectionOff: {
    name: "Protection off",
    description: "Turn protection off for your usual time, or back on. Paranoid asks in the app instead.",
  },
  spotlight: { name: "Spotlight", description: "Show only the window in front and curtain off the rest, or end it." },
  reveal: { name: "Click to reveal", description: "Click something Veil hid by mistake to show it just this once." },
};

/** Name of the engine's protected output window. Share this one. */
export const OUTPUT_WINDOW_NAME = "Veil — Protected Stream";

export interface ShareGuide {
  id: string;
  name: string;
  steps: string[];
}

export const SHARE_GUIDES: ShareGuide[] = [
  {
    id: "discord",
    name: "Discord",
    steps: [
      "With Veil's Discord integration on, just press Go Live. Veil swaps in the protected window for you.",
      `Without it: Share Your Screen → Applications → “${OUTPUT_WINDOW_NAME}”.`,
    ],
  },
  {
    id: "zoom",
    name: "Zoom",
    steps: ["Click Share Screen.", `Under Basic, pick “${OUTPUT_WINDOW_NAME}”.`, "Click Share."],
  },
  {
    id: "teams",
    name: "Teams",
    steps: ["Click Share in the meeting bar.", `Choose Window, then “${OUTPUT_WINDOW_NAME}”.`],
  },
  {
    id: "meet",
    name: "Google Meet",
    steps: ["Click Present now (or Share screen).", `Choose Window, then “${OUTPUT_WINDOW_NAME}”.`, "Click Share."],
  },
  {
    id: "obs",
    name: "OBS",
    steps: [
      "Add a Window Capture source.",
      `Window: “${OUTPUT_WINDOW_NAME}”.`,
      "Capture method: Windows 10 (1903 and up). The older BitBlt method shows black.",
    ],
  },
];

export const OTHER_MOD_NAMES: Record<string, string> = {
  vencord: "Vencord",
  equicord: "Equicord",
  betterdiscord: "BetterDiscord",
  replugged: "Replugged",
  unknown: "Another mod",
};

/** What's shown on stream, for "hide again" (status.discordShown). */
export const GATE_SHOWN_COPY: Record<GateKind, string> = {
  dm: "A DM is on your stream",
  group_dm: "A group DM is on your stream",
  private_channel: "A private channel is on your stream",
};
