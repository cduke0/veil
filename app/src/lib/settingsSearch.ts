import type { PageId } from "@/engine/types";
import { HEADS_UP_COPY, HOTKEY_COPY, SAFE_START_COPY, TURN_OFF_COPY, UPDATE_COPY, WHATS_NEW_COPY } from "@/lib/copy";
import { HOTKEY_FIELDS } from "@/lib/hotkeys";

/**
 * One searchable setting. `anchor` is the title of the row or section on the
 * page (its `data-setting`), when the result reads better with another label.
 */
export interface SettingEntry {
  page: PageId;
  label: string;
  anchor?: string;
  /** Other words people might type for it. */
  keywords?: string;
}

const e = (page: PageId, label: string, keywords?: string, anchor?: string): SettingEntry => ({ page, label, keywords, anchor });

/** Every setting, in sidebar order. A test checks each anchor is on its page. */
export const SETTINGS: readonly SettingEntry[] = [
  e("reports", "Save a report after each stream", "history log summary"),
  e("reports", "Reports to keep", "how many oldest", "Keep"),
  e("reports", "Summary in Discord", "after stream report"),
  e("reports", "Lifetime counter", "total count stats"),
  e("reports", "Delete all reports", "clear remove"),

  e("protection", "Strictness", "how careful relaxed balanced paranoid", "How careful"),
  e("protection", "When Veil isn't sure", "not sure ask cover unsure"),
  e("protection", "What to hide", "categories kinds passwords keys emails phone cards bank notifications dms qr codes", "Kinds of things"),
  e("protection", "Read text on screen", "ocr text recognition scanning"),
  e("protection", "Read app structure", "ui automation password boxes address bar"),
  e("protection", "Read text straight from apps", "uia web pages chat"),
  e("protection", "Watch terminals and editors closely", "terminal console env code secrets"),

  e("rules", "Your personal words", "name school address suburb word list"),
  e("rules", "Never hide", "allow list gamertag exceptions show"),
  e("rules", "App rules", "always hide never touch notifications only programs", "Apps"),
  e("rules", "Blocked sites", "domains websites bank always hide"),
  e("rules", "Blocked pages", "links urls always hide"),
  e("rules", "Hide private windows", "incognito inprivate private browsing"),

  e("vault", "Secrets vault", "saved secrets passwords keys tokens exact", "Add a secret"),

  e("safety", "Fail closed", "crash stall black screen"),
  e("safety", "Panic shows", "panic freeze black emergency"),
  e("safety", "Safety hold-back", "delay latency holdback buffer shortest"),
  e("safety", "Stretch the delay when checks are slow", "adaptive automatic delay latency slow pc busy cpu"),
  e("safety", "Longest delay", "adaptive maximum delay latency limit"),
  e("safety", SAFE_START_COPY.check.title, "safe start before going live check"),
  e("safety", SAFE_START_COPY.hold.title, "safe start wait hold"),
  e("safety", "Pause screen", "be right back brb text picture image"),
  e("safety", "Protection off", "how long minutes lasts turn off temporarily"),

  e("appearance", "Hide style", "blur solid pixelate look"),
  e("appearance", "Style per type", "different style passwords blocks"),
  e("appearance", "Strength", "blur strength pixel size"),
  e("appearance", "Match Discord's theme", "light dark theme labels blocks"),
  e("appearance", "Block colour", "solid colour color"),
  e("appearance", "“Hidden by Veil” label", "hidden by veil tag label"),
  e("appearance", "Say what it was", "label type email"),

  e("highlights", "Show highlights", "overlay outlines highlight on off"),
  e("highlights", "Pause highlights over games", "game overlay"),
  e("highlights", "Highlight looks", "presets pins classic minimal style overlay", "Looks"),
  e("highlights", "Highlight colour", "colour color by kind single overlay", "Colour"),
  e("highlights", "Highlight shape", "design opacity thickness roundness padding", "Shape"),
  e("highlights", "Not checked yet", "unverified checking dashed"),
  e("highlights", "Highlight labels", "tags icons labels overlay", "Labels"),
  e("highlights", "When something new is hidden", "animation fade pulse"),
  e("highlights", "Viewer preview", "what viewers see preview window"),
  e("highlights", HEADS_UP_COPY.title, "heads up note notification warning"),

  ...HOTKEY_FIELDS.map((f) => e("hotkeys", `${HOTKEY_COPY[f].name} hotkey`, "shortcut key keyboard", HOTKEY_COPY[f].name)),

  e("integrations", "Discord on this PC", "install uninstall repair mod vencord betterdiscord canary ptb"),
  e("integrations", "Protect when I Go Live", "auto protect discord go live"),
  e("integrations", "Veil buttons in Discord", "badge stream controls"),
  e("integrations", "Streamer Mode while live", "discord streamer mode"),
  e("integrations", "Hide DMs", "direct messages discord"),
  e("integrations", "Hide private channels", "server channels discord"),
  e("integrations", "Show button in Discord", "allow show reveal dm"),
  e("integrations", "Ask before pasting secrets", "paste guard discord"),
  e("integrations", "Hide friend requests", "discord friends"),
  e("integrations", "Hide your notes on people", "discord notes"),
  e("integrations", "Mute Discord's sounds while live", "pings sounds disable sounds"),
  e("integrations", "Warn about QR logins", "qr code login scam"),
  e("integrations", "Other apps", "zoom teams meet obs slack share window"),

  e("browsers", "Your browsers", "chrome edge brave opera gx vivaldi chromium extension add load unpacked web pages"),
  e("browsers", "Browsers can reach Veil", "repair connect native host extension"),

  e("general", "Veil is on", "enable disable master switch"),
  e("general", TURN_OFF_COPY.row.title, "shut down exit stop close engine process games anti-cheat performance"),
  e("general", "Start with Windows", "startup launch at login boot"),
  e("general", "Closing keeps Veil in the tray", "close tray minimize background"),
  e("general", "App theme", "dark light system", "Theme"),
  e("general", "Motion", "reduce motion animations"),
  e("general", UPDATE_COPY.auto.title, "auto update upgrade new version github releases"),
  e("general", UPDATE_COPY.check.title, "update upgrade version check now restart install"),
  e("general", WHATS_NEW_COPY.row.title, "changelog release notes changes new features"),
  e("general", "Run the one-minute setup again", "welcome onboarding setup"),
  e("general", "Quit Veil", "exit close"),

  e("performance", "Frame rate limit", "fps frames cpu gpu"),
  e("performance", "Video, games and animations", "moving pictures how often read"),
  e("performance", "Text reading threads", "ocr threads cpu"),
  e("performance", "Game mode", "games gaming lighter"),
  e("performance", "Skip videos and gameplay", "skip video game moving"),

  e("security", "PIN lock", "pin password lock protect settings"),
  e("security", "Export settings", "backup save file"),
  e("security", "Import settings", "restore load file"),

  e("privacy", "What's kept on this PC", "data files local storage"),
  e("privacy", "Crash reports", "crash dumps logs", "Save crash reports on this PC"),
  e("privacy", "About", "version license"),
];

function norm(s: string): string {
  return s
    .toLowerCase()
    .replace(/[“”"'’]/g, "")
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "");
}

/**
 * Settings whose label or keywords contain every word typed, best first:
 * label starts with the query, then a label word starts with it, then the rest.
 */
export function searchSettings(query: string, pageLabel: (page: PageId) => string, limit = 8): SettingEntry[] {
  const q = norm(query).trim();
  if (!q) return [];
  const words = q.split(/\s+/);
  const scored: { entry: SettingEntry; score: number; i: number }[] = [];
  SETTINGS.forEach((entry, i) => {
    const label = norm(entry.label);
    const hay = `${label} ${norm(entry.keywords ?? "")} ${norm(pageLabel(entry.page))}`;
    if (!words.every((w) => hay.includes(w))) return;
    const score = label.startsWith(q) ? 0 : label.split(/\W+/).some((w) => w.startsWith(words[0] ?? "")) ? 1 : 2;
    scored.push({ entry, score, i });
  });
  return scored
    .sort((a, b) => a.score - b.score || a.i - b.i)
    .slice(0, limit)
    .map((s) => s.entry);
}

/** The row or section on the current page for `title`, if it's there. */
function findSetting(title: string): HTMLElement | null {
  const main = document.querySelector("main") ?? document;
  for (const el of main.querySelectorAll<HTMLElement>("[data-setting]")) {
    if (el.dataset.setting === title) return el;
  }
  return null;
}

/**
 * Once the page has drawn it, scroll a setting into view, flash it and move
 * focus to its control (or the row), so keyboard users land on it too.
 */
export function revealSetting(title: string, reduceMotion: boolean): void {
  let frames = 0;
  const tick = () => {
    const el = findSetting(title);
    if (!el) {
      if (++frames < 90) requestAnimationFrame(tick);
      return;
    }
    el.scrollIntoView?.({ block: "center", behavior: reduceMotion ? "auto" : "smooth" });
    el.classList.remove("setting-flash");
    void el.offsetWidth;
    el.classList.add("setting-flash");
    window.setTimeout(() => el.classList.remove("setting-flash"), 1800);
    const control = el.querySelector<HTMLElement>("button, input, [role='switch'], [role='radio'][tabindex='0'], select, textarea");
    if (control) control.focus({ preventScroll: true });
    else {
      el.tabIndex = -1;
      el.focus({ preventScroll: true });
    }
  };
  requestAnimationFrame(tick);
}
