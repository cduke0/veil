// Hotkey strings as stored in Config.hotkeys: "Ctrl+Shift+F12" ("" = unbound).
// Canonical form: modifiers in the order Ctrl, Alt, Shift, Win, then one key.
// Key names follow the engine's grammar (docs/engine.md, "Hotkeys").
// The recorder turns keyboard events into that form; the checker flags
// duplicates and combos Windows or common apps already own.

import type { HealthReport } from "@shared/protocol";
import type { Hotkeys } from "@shared/config";

export type Modifier = "Ctrl" | "Alt" | "Shift" | "Win";
export const MODIFIERS: readonly Modifier[] = ["Ctrl", "Alt", "Shift", "Win"];

export interface Hotkey {
  mods: Modifier[];
  key: string;
}

export type HotkeyField = keyof Hotkeys;

export const HOTKEY_FIELDS: readonly HotkeyField[] = [
  "panic",
  "pause",
  "pickHide",
  "hideFrontApp",
  "preview",
  "highlights",
  "spotlight",
  "reveal",
  "protectionOff",
];

/** Engine HotkeyAction (snake_case) for a config field. */
export const FIELD_ACTION: Record<HotkeyField, string> = {
  panic: "panic",
  pause: "pause",
  pickHide: "pick_hide",
  hideFrontApp: "hide_front_app",
  preview: "preview",
  highlights: "highlights",
  protectionOff: "protection_off",
  spotlight: "spotlight",
  reveal: "reveal",
};

const MOD_ALIASES: Record<string, Modifier> = {
  ctrl: "Ctrl",
  control: "Ctrl",
  alt: "Alt",
  option: "Alt",
  shift: "Shift",
  win: "Win",
  windows: "Win",
  meta: "Win",
  super: "Win",
  cmd: "Win",
};

const NAMED_KEYS = [
  "Space",
  "Enter",
  "Tab",
  "Insert",
  "Delete",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "Up",
  "Down",
  "Left",
  "Right",
  "Pause",
  "PrintScreen",
  "ScrollLock",
  "Escape",
  "Backspace",
] as const;

const KEY_ALIASES: Record<string, string> = {
  esc: "Escape",
  return: "Enter",
  del: "Delete",
  ins: "Insert",
  pgup: "PageUp",
  pgdn: "PageDown",
  arrowup: "Up",
  arrowdown: "Down",
  arrowleft: "Left",
  arrowright: "Right",
  prtsc: "PrintScreen",
  printscreen: "PrintScreen",
};

const PUNCTUATION = ["`", "-", "=", "[", "]", "\\", ";", "'", ",", ".", "/"];

/** Canonical spelling of a single (non-modifier) key, or null. */
export function canonicalKey(raw: string): string | null {
  const k = raw.trim();
  if (!k) return null;
  const lower = k.toLowerCase();
  if (/^[a-z]$/.test(lower)) return lower.toUpperCase();
  if (/^[0-9]$/.test(k)) return k;
  const f = /^f([1-9]|1[0-9]|2[0-4])$/.exec(lower);
  if (f) return `F${f[1]}`;
  const num = /^num(?:pad)?([0-9])$/.exec(lower);
  if (num) return `Numpad${num[1]}`;
  if (PUNCTUATION.includes(k)) return k;
  if (KEY_ALIASES[lower]) return KEY_ALIASES[lower];
  const named = NAMED_KEYS.find((n) => n.toLowerCase() === lower);
  return named ?? null;
}

/** "ctrl + shift + f12" -> {mods: [Ctrl, Shift], key: "F12"}. Null if invalid. */
export function parseHotkey(input: string): Hotkey | null {
  const s = input.trim();
  if (!s) return null;
  // Split on "+" but allow the key itself to be "+"? Not supported: keep it simple.
  const parts = s.split("+").map((p) => p.trim());
  if (parts.some((p) => p === "")) return null;
  const mods = new Set<Modifier>();
  let key: string | null = null;
  for (const part of parts) {
    const mod = MOD_ALIASES[part.toLowerCase()];
    if (mod) {
      mods.add(mod);
      continue;
    }
    if (key !== null) return null; // two non-modifier keys
    key = canonicalKey(part);
    if (key === null) return null;
  }
  if (key === null) return null;
  return { mods: MODIFIERS.filter((m) => mods.has(m)), key };
}

export function formatHotkey(h: Hotkey): string {
  return [...MODIFIERS.filter((m) => h.mods.includes(m)), h.key].join("+");
}

/** Canonical string, "" for unbound or unparseable input. */
export function normalizeHotkey(input: string): string {
  const h = parseHotkey(input);
  return h ? formatHotkey(h) : "";
}

/** Keycaps for display. */
export function hotkeyParts(value: string): string[] {
  const h = parseHotkey(value);
  return h ? [...h.mods, h.key] : [];
}

// ---------------------------------------------------------------------------
// Recorder

/** The parts of a KeyboardEvent the recorder needs (easy to fake in tests). */
export interface KeyLike {
  key: string;
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
}

export type RecordResult =
  | { kind: "pending"; mods: Modifier[] }
  | { kind: "done"; value: string }
  | { kind: "cancel" }
  | { kind: "clear" }
  | { kind: "invalid"; mods: Modifier[]; reason: string };

function codeToKey(code: string): string | null {
  let m = /^Key([A-Z])$/.exec(code);
  if (m) return m[1] ?? null;
  m = /^Digit([0-9])$/.exec(code);
  if (m) return m[1] ?? null;
  m = /^(F(?:[1-9]|1[0-9]|2[0-4]))$/.exec(code);
  if (m) return m[1] ?? null;
  m = /^Numpad([0-9])$/.exec(code);
  if (m) return `Numpad${m[1]}`;
  const map: Record<string, string> = {
    Space: "Space",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Tab: "Tab",
    Insert: "Insert",
    Delete: "Delete",
    Home: "Home",
    End: "End",
    PageUp: "PageUp",
    PageDown: "PageDown",
    ArrowUp: "Up",
    ArrowDown: "Down",
    ArrowLeft: "Left",
    ArrowRight: "Right",
    Pause: "Pause",
    PrintScreen: "PrintScreen",
    ScrollLock: "ScrollLock",
    Backquote: "`",
    Minus: "-",
    Equal: "=",
    BracketLeft: "[",
    BracketRight: "]",
    Backslash: "\\",
    Semicolon: ";",
    Quote: "'",
    Comma: ",",
    Period: ".",
    Slash: "/",
    Escape: "Escape",
    Backspace: "Backspace",
  };
  return map[code] ?? null;
}

const MODIFIER_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "OS", "AltGraph"]);

function modsOf(e: KeyLike): Modifier[] {
  const out: Modifier[] = [];
  if (e.ctrlKey) out.push("Ctrl");
  if (e.altKey) out.push("Alt");
  if (e.shiftKey) out.push("Shift");
  if (e.metaKey) out.push("Win");
  return out;
}

/** Keys that are fine on their own: they don't type anything. */
function standsAlone(key: string): boolean {
  return /^F([1-9]|1[0-9]|2[0-4])$/.test(key) || key === "Pause" || key === "ScrollLock" || key === "PrintScreen";
}

/** Turn one keydown into a recorder step. */
export function recordKey(e: KeyLike): RecordResult {
  const mods = modsOf(e);
  if (MODIFIER_KEYS.has(e.key)) return { kind: "pending", mods };
  if (mods.length === 0 && (e.key === "Escape" || e.code === "Escape")) return { kind: "cancel" };
  if (mods.length === 0 && (e.code === "Backspace" || e.code === "Delete")) return { kind: "clear" };
  const key = codeToKey(e.code);
  if (!key || key === "Escape" || key === "Backspace") {
    return { kind: "invalid", mods, reason: "That key can't be a hotkey. Try a letter, number or F-key." };
  }
  const strong = mods.some((m) => m !== "Shift");
  if (!strong && !standsAlone(key)) {
    return { kind: "invalid", mods, reason: "Add Ctrl, Alt or Win so it doesn't fire while you type." };
  }
  return { kind: "done", value: formatHotkey({ mods, key }) };
}

// ---------------------------------------------------------------------------
// Conflicts and health

export interface HotkeyIssue {
  level: "error" | "warn";
  message: string;
}

const LABELS: Record<HotkeyField, string> = {
  panic: "Panic",
  pause: "Pause screen",
  pickHide: "Click to hide",
  hideFrontApp: "Hide the front app",
  preview: "Viewer preview",
  highlights: "Highlights",
  protectionOff: "Protection off",
  spotlight: "Spotlight",
  reveal: "Click to reveal",
};

/** Combos Windows itself owns (RegisterHotKey fails or Windows wins). */
const WINDOWS_RESERVED = new Set(
  [
    "Ctrl+Alt+Delete",
    "Ctrl+Shift+Escape",
    "Ctrl+Escape",
    "Alt+Tab",
    "Alt+Shift+Tab",
    "Alt+F4",
    "Alt+Escape",
    "Alt+Space",
    "Win+L",
    "Win+D",
    "Win+E",
    "Win+R",
    "Win+I",
    "Win+A",
    "Win+N",
    "Win+S",
    "Win+V",
    "Win+X",
    "Win+G",
    "Win+H",
    "Win+K",
    "Win+P",
    "Win+Tab",
    "Win+Up",
    "Win+Down",
    "Win+Left",
    "Win+Right",
    "Win+PrintScreen",
    "Win+Shift+S",
    "Alt+Win+R",
    "Alt+Win+G",
    "Alt+Win+PrintScreen",
    "Win+Space",
    "Win+.",
  ].map(normalizeHotkey),
);

/** Common app shortcuts people use while streaming. Warnings, not errors. */
const APP_CLASHES: Record<string, string> = {
  "Ctrl+Shift+M": "Discord uses this to mute.",
  "Ctrl+Shift+D": "Discord uses this to deafen.",
  "Ctrl+Shift+I": "Many apps open developer tools with this.",
  "Ctrl+Shift+T": "Browsers use this to reopen a tab.",
  "Ctrl+Shift+N": "Browsers use this for a private window.",
  "Ctrl+Shift+Escape": "Windows opens Task Manager with this.",
};

const EDITING = new Set(["A", "C", "V", "X", "Z", "Y", "S", "F", "P", "N", "O", "T", "W", "R", "Q"]);

/** Issues per field: duplicates, Windows-reserved combos, common clashes, engine-reported failures. */
export function hotkeyIssues(hotkeys: Hotkeys, health?: HealthReport | null): Record<HotkeyField, HotkeyIssue[]> {
  const out = Object.fromEntries(HOTKEY_FIELDS.map((f) => [f, [] as HotkeyIssue[]])) as Record<HotkeyField, HotkeyIssue[]>;
  const normalized = Object.fromEntries(HOTKEY_FIELDS.map((f) => [f, normalizeHotkey(hotkeys[f])])) as Record<HotkeyField, string>;

  for (const field of HOTKEY_FIELDS) {
    const value = normalized[field];
    const issues = out[field];
    if (!hotkeys[field].trim()) {
      if (field === "panic") issues.push({ level: "warn", message: "Set a panic key so you can react in a split second." });
      continue;
    }
    if (!value) {
      issues.push({ level: "error", message: "Veil can't read this combination. Record it again." });
      continue;
    }
    const twins = HOTKEY_FIELDS.filter((f) => f !== field && normalized[f] === value);
    if (twins.length > 0) {
      issues.push({ level: "error", message: `Also used for ${twins.map((t) => LABELS[t]).join(" and ")}.` });
    }
    if (WINDOWS_RESERVED.has(value)) {
      issues.push({ level: "error", message: "Windows already uses this one." });
    } else if (APP_CLASHES[value]) {
      issues.push({ level: "warn", message: APP_CLASHES[value] });
    } else {
      const h = parseHotkey(value);
      if (h && h.mods.length === 1 && h.mods[0] === "Ctrl" && EDITING.has(h.key)) {
        issues.push({ level: "warn", message: "Apps use this for editing (copy, paste, save…)." });
      } else if (h && h.mods.length === 0) {
        issues.push({ level: "warn", message: "A single key can clash with games. Add a modifier to be safe." });
      }
    }
  }

  // Engine-side registration failures: health checks with id "hotkey.<action>".
  for (const check of health?.checks ?? []) {
    if (check.ok || !check.id.startsWith("hotkey")) continue;
    const action = check.id.split(".")[1];
    const field = HOTKEY_FIELDS.find((f) => FIELD_ACTION[f] === action);
    if (field) out[field].push({ level: "error", message: check.message || "Another app already uses this hotkey." });
  }
  return out;
}
