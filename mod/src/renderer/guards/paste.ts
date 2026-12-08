// The paste guard: before text pasted into a Discord message box goes in,
// the engine says whether it holds a password, a key or token, a private key,
// a seed phrase or a value saved in the Veil app's secrets vault. If it does, the user is asked first ("Paste a key or
// token into this channel?"). The detection is the engine's (Rust); this file
// only holds the paste, asks, and lets it through.
//
// Rules:
// - Never blocks typing: only paste events into a message box are held, and
//   only while the engine answers (a few ms; at most CHECK_TIMEOUT_MS).
//   Keys typed into a message box meanwhile wait too and go in after the
//   paste, in order, so Ctrl+V then Enter still sends the paste. Only pastes
//   still being checked hold keys: an open question never does.
// - Fails open: no engine (or one without `paste_check`), no answer, an
//   error or a broken prompt, and the paste goes in as if Veil weren't there.
// - The pasted text is never logged, kept or shown. It goes to the engine on
//   this PC only, and only categories come back.
// - Leaves Discord's own paste handling alone: the held paste is replayed as
//   a paste event with the same clipboard data, at the caret it was pasted
//   at, so Discord (and other mods) handle it exactly as before.

import { PASTE_CATEGORIES, VAULT_MIN_CHARS, type PasteCategory } from "@shared/protocol";
import type { PasteWarning } from "../client";
import { cls } from "../regions/selectors";

/** Pastes shorter than this (trimmed) aren't checked: the shortest value the vault takes. */
export const MIN_CHECK_CHARS = VAULT_MIN_CHARS;
/** How long a paste is held for the engine's answer before it goes in unchecked. */
export const CHECK_TIMEOUT_MS = 1_000;
/** Longer pastes are checked in overlapping pieces (keeps each pipe message well under 1 MiB). */
export const CHUNK_CHARS = 131_072;
export const CHUNK_OVERLAP = 8_192;
export const MAX_CHUNKS = 8;

export interface Logger {
  info(msg: string): void;
  warn(msg: string, e?: unknown): void;
}

export interface PasteGuardDeps {
  /** Veil and the paste guard are switched on. */
  enabled(): boolean;
  /** The engine pipe is up and the engine checks pastes (`paste_check`); otherwise nothing is held. */
  connected(): boolean;
  /** `paste.check` for one piece of text: its categories. */
  check(text: string): Promise<readonly string[]>;
  /** What kind of chat the message box belongs to ("this channel", "this DM"), never its name. */
  destination(box: Element): string | null;
  /** Ask the user. Resolves true for "Paste anyway". */
  confirm(warning: PasteWarning): Promise<boolean>;
  log: Logger;
  timeoutMs?: number;
}

/** A message box: Discord's rich text editor (or a plain text area) inside a chat's text area. */
const EDITOR = '[data-slate-editor="true"], [role="textbox"][contenteditable="true"], textarea';
const TEXT_AREA = cls("channelTextArea").join(", ");

/** The message box a paste targets, or null when it isn't one (search, settings fields...). */
export function messageBoxOf(target: EventTarget | null): Element | null {
  let el: Element | null = null;
  if (target && typeof (target as Element).closest === "function") el = target as Element;
  else if (target && (target as Node).parentElement) el = (target as Node).parentElement;
  if (!el) return null;
  try {
    const editor = el.closest(EDITOR);
    if (!editor) return null;
    if (editor.closest(TEXT_AREA)) return editor;
    // Older layouts without the text area class: Discord's editor inside a form.
    if (editor.matches('[data-slate-editor="true"]') && editor.closest("form")) return editor;
  } catch {
    // an unparsable selector in some engine: not a message box
  }
  return null;
}

/** Split long text into overlapping pieces, never between the halves of a surrogate pair. */
export function chunks(text: string, size = CHUNK_CHARS, overlap = CHUNK_OVERLAP, max = MAX_CHUNKS): string[] {
  if (text.length <= size) return [text];
  const out: string[] = [];
  let start = 0;
  while (start < text.length && out.length < max) {
    let end = Math.min(text.length, start + size);
    if (end < text.length && isHighSurrogate(text.charCodeAt(end - 1))) end -= 1;
    out.push(text.slice(start, end));
    if (end >= text.length) break;
    let next = end - overlap;
    if (isLowSurrogate(text.charCodeAt(next))) next += 1;
    start = Math.max(next, start + 1);
  }
  return out;
}

function isHighSurrogate(c: number): boolean {
  return c >= 0xd800 && c <= 0xdbff;
}

function isLowSurrogate(c: number): boolean {
  return c >= 0xdc00 && c <= 0xdfff;
}

/** Keep only the kinds the guard asks about, in a fixed order, once each. */
export function secretKinds(categories: Iterable<string>): PasteCategory[] {
  const found = new Set(categories);
  return PASTE_CATEGORIES.filter((c) => found.has(c));
}

type Snapshot = [type: string, value: string][];

/** A minimal DataTransfer for engines without one (tests). */
class SimpleTransfer {
  private readonly data = new Map<string, string>();
  readonly files: readonly File[] = [];
  get types(): string[] {
    return [...this.data.keys()];
  }
  getData(type: string): string {
    return this.data.get(type) ?? "";
  }
  setData(type: string, value: string): void {
    this.data.set(type, value);
  }
}

function makeTransfer(snapshot: Snapshot): DataTransfer {
  let dt: DataTransfer | SimpleTransfer;
  try {
    dt = typeof DataTransfer === "function" ? new DataTransfer() : new SimpleTransfer();
  } catch {
    dt = new SimpleTransfer();
  }
  for (const [type, value] of snapshot) {
    try {
      dt.setData(type, value);
    } catch {
      // a type this engine refuses: the rest still go
    }
  }
  return dt as DataTransfer;
}

function makePasteEvent(dt: DataTransfer): Event {
  const init = { bubbles: true, cancelable: true, composed: true };
  let ev: Event;
  try {
    ev = typeof ClipboardEvent === "function" ? new ClipboardEvent("paste", { ...init, clipboardData: dt }) : new Event("paste", init);
  } catch {
    ev = new Event("paste", init);
  }
  if ((ev as ClipboardEvent).clipboardData !== dt) {
    try {
      Object.defineProperty(ev, "clipboardData", { value: dt, configurable: true });
    } catch {
      // the replay goes without data; the text fallback below still inserts it
    }
  }
  return ev;
}

/**
 * The input event a real paste is followed by. Rich text editors (Discord's
 * included) take rich pastes, and pastes copied from Discord itself with their
 * mentions and emoji, from this rather than from the paste event.
 */
function makePasteInputEvent(dt: DataTransfer): Event {
  const init = { bubbles: true, cancelable: true, composed: true, inputType: "insertFromPaste" };
  let ev: Event;
  try {
    ev = typeof InputEvent === "function" ? new InputEvent("beforeinput", { ...init, dataTransfer: dt }) : new Event("beforeinput", init);
  } catch {
    ev = new Event("beforeinput", init);
  }
  for (const [key, value] of [
    ["dataTransfer", dt],
    ["inputType", "insertFromPaste"],
  ] as const) {
    if ((ev as unknown as Record<string, unknown>)[key] !== value) {
      try {
        Object.defineProperty(ev, key, { value, configurable: true });
      } catch {
        // the text fallback still inserts it
      }
    }
  }
  return ev;
}

function hasFiles(data: DataTransfer): boolean {
  try {
    if (data.files && data.files.length > 0) return true;
    return [...(data.types ?? [])].includes("Files");
  } catch {
    return false;
  }
}

function snapshotOf(data: DataTransfer): Snapshot {
  const out: Snapshot = [];
  for (const type of data.types ?? []) {
    if (type === "Files") continue;
    try {
      out.push([type, data.getData(type)]);
    } catch {
      // skip it
    }
  }
  return out;
}

function withTimeout<T>(p: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("timeout")), ms);
    p.then(
      (v) => {
        clearTimeout(timer);
        resolve(v);
      },
      (e: unknown) => {
        clearTimeout(timer);
        reject(e);
      },
    );
  });
}

/** A key held while a paste is checked: what it does is done after the paste. */
export interface HeldKey {
  key: string;
  code: string;
  keyCode: number;
  location: number;
  shift: boolean;
  ctrl: boolean;
  alt: boolean;
  meta: boolean;
}

/** The text a key types, or null for one that doesn't (AltGr, Ctrl+Alt, types). */
export function typedText(k: HeldKey): string | null {
  if ([...k.key].length !== 1 || k.meta || k.ctrl !== k.alt) return null;
  return k.key;
}

/** Keys that change the message: they wait behind a paste being checked. Everything else goes straight through. */
function heldKey(e: KeyboardEvent): HeldKey | null {
  const k: HeldKey = {
    key: typeof e.key === "string" ? e.key : "",
    code: typeof e.code === "string" ? e.code : "",
    keyCode: typeof e.keyCode === "number" ? e.keyCode : 0,
    location: typeof e.location === "number" ? e.location : 0,
    shift: e.shiftKey === true,
    ctrl: e.ctrlKey === true,
    alt: e.altKey === true,
    meta: e.metaKey === true,
  };
  if (typedText(k) !== null) return k;
  if ((k.key === "Enter" || k.key === "Backspace" || k.key === "Delete") && !k.meta && !k.alt) return k;
  return null;
}

function makeKeyEvent(k: HeldKey): KeyboardEvent {
  const init = {
    key: k.key,
    code: k.code,
    keyCode: k.keyCode,
    which: k.keyCode,
    location: k.location,
    shiftKey: k.shift,
    ctrlKey: k.ctrl,
    altKey: k.alt,
    metaKey: k.meta,
    bubbles: true,
    cancelable: true,
    composed: true,
  };
  const ev = new KeyboardEvent("keydown", init);
  for (const key of ["keyCode", "which"] as const) {
    if (ev[key] !== k.keyCode) {
      try {
        Object.defineProperty(ev, key, { value: k.keyCode, configurable: true });
      } catch {
        // handlers that read `key` still see it
      }
    }
  }
  return ev;
}

/** Where the caret was when the user pasted. */
type SavedSelection = { range: Range } | { field: HTMLTextAreaElement | HTMLInputElement; start: number; end: number };

function saveSelection(box: Element, target: Element): SavedSelection | null {
  try {
    const field = [target, box].find((el) => el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) as
      | HTMLTextAreaElement
      | HTMLInputElement
      | undefined;
    if (field) {
      const start = field.selectionStart;
      const end = field.selectionEnd;
      return start === null || end === null ? null : { field, start, end };
    }
    const sel = document.getSelection();
    if (!sel || sel.rangeCount === 0) return null;
    const range = sel.getRangeAt(0);
    return box.contains(range.startContainer) && box.contains(range.endContainer) ? { range: range.cloneRange() } : null;
  } catch {
    return null;
  }
}

/** Put the caret back where the paste was made (focusing a box after a question puts it at the start). */
function restoreSelection(saved: SavedSelection | null, editor: Element): void {
  if (!saved) return;
  try {
    if ("field" in saved) {
      if (saved.field.isConnected && saved.end <= saved.field.value.length) saved.field.setSelectionRange(saved.start, saved.end);
      return;
    }
    const { range } = saved;
    if (!range.startContainer.isConnected || !editor.contains(range.startContainer) || !editor.contains(range.endContainer)) return;
    const sel = document.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
  } catch {
    // the caret stays where focus put it
  }
}

interface HeldPaste {
  kind: "paste";
  box: Element;
  target: Element;
  text: string;
  snapshot: Snapshot;
  selection: SavedSelection | null;
  /** The engine's answer (never rejects; empty when unchecked). */
  kinds: Promise<PasteCategory[]>;
  /** Still waiting for that answer: keys typed meanwhile wait behind it. */
  checking: boolean;
}

interface HeldKeyItem {
  kind: "key";
  box: Element;
  key: HeldKey;
}

export class PasteGuard {
  /** Events Veil dispatched itself: let through untouched. */
  private readonly replaying = new WeakSet<Event>();
  /** Held pastes and the keys typed behind them, in order. */
  private readonly queue: (HeldPaste | HeldKeyItem)[] = [];
  private draining = false;

  constructor(private readonly deps: PasteGuardDeps) {}

  /** Listen for pastes (and keys typed while one is checked) on the window, before Discord and other mods (capture phase). */
  install(win: Window): () => void {
    const onPaste = (e: Event) => this.onPaste(e);
    const onKeyDown = (e: Event) => this.onKeyDown(e);
    win.addEventListener("paste", onPaste, true);
    win.addEventListener("keydown", onKeyDown, true);
    return () => {
      win.removeEventListener("paste", onPaste, true);
      win.removeEventListener("keydown", onKeyDown, true);
    };
  }

  /** The capture-phase paste listener. Synchronous: decides to hold the paste or not. */
  onPaste(e: Event): void {
    try {
      if (this.replaying.has(e) || e.defaultPrevented) return;
      const box = messageBoxOf(e.target);
      if (!box) return;
      const data = (e as ClipboardEvent).clipboardData;
      if (!data || hasFiles(data)) return; // uploads go straight through
      const text = data.getData("text/plain");
      const check = !!text && text.trim().length >= MIN_CHECK_CHARS && this.deps.enabled() && this.deps.connected();
      // An unchecked paste still waits behind one being held, so pastes keep their order.
      if (!check && this.queue.length === 0) return;
      const snapshot = snapshotOf(data);
      const target = e.target as Element;
      const selection = saveSelection(box, target);
      // Hold it: nothing else sees this paste; it's replayed below.
      e.preventDefault();
      e.stopImmediatePropagation();
      const item: HeldPaste = { kind: "paste", box, target, text, snapshot, selection, kinds: Promise.resolve([]), checking: check };
      if (check) item.kinds = this.check(text).finally(() => (item.checking = false));
      this.queue.push(item);
      void this.drain();
    } catch (err) {
      // Not held (or held and replayed below): never lose a paste to a bug.
      this.deps.log.warn("paste guard skipped a paste", err);
    }
  }

  /** The capture-phase keydown listener: while a paste is checked, keys typed into a message box wait behind it. */
  onKeyDown(e: Event): void {
    try {
      if (this.replaying.has(e) || e.defaultPrevented) return;
      if (!this.queue.some((i) => i.kind === "paste" && i.checking)) return;
      const ke = e as KeyboardEvent;
      if (ke.isComposing || ke.keyCode === 229) return; // an input method is composing: leave it alone
      const key = heldKey(ke);
      if (!key) return;
      const box = messageBoxOf(e.target);
      if (!box) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      this.queue.push({ kind: "key", box, key });
    } catch (err) {
      this.deps.log.warn("paste guard skipped a key", err);
    }
  }

  /** The engine's answer for a paste: the secret kinds in it. Never rejects: unchecked is empty. */
  private async check(text: string): Promise<PasteCategory[]> {
    try {
      const results = await withTimeout(Promise.all(chunks(text).map((piece) => this.deps.check(piece))), this.deps.timeoutMs ?? CHECK_TIMEOUT_MS);
      return secretKinds(results.flat());
    } catch (err) {
      this.deps.log.warn("paste check unavailable; pasting unchecked", err);
      return [];
    }
  }

  /** Put held pastes and keys in, in order, each paste once it's decided. */
  private async drain(): Promise<void> {
    if (this.draining) return;
    this.draining = true;
    /** The last paste was cancelled: an Enter typed behind it doesn't send what's left. */
    let cancelled = false;
    try {
      while (this.queue.length > 0) {
        const item = this.queue[0]!;
        if (item.kind === "paste") {
          let paste = true;
          try {
            paste = await this.decide(item);
          } catch (err) {
            this.deps.log.warn("paste guard failed; pasting", err);
          }
          this.queue.shift();
          cancelled = !paste;
          if (paste) this.replay(item);
          else {
            focus(item.box);
            restoreSelection(item.selection, item.box);
          }
        } else {
          const keys: HeldKeyItem[] = [];
          while (this.queue[0]?.kind === "key") keys.push(this.queue.shift() as HeldKeyItem);
          this.replayKeys(keys, cancelled);
        }
      }
    } finally {
      this.draining = false;
    }
  }

  /** Paste it? True unless a secret was found and the user said Cancel. */
  private async decide(item: HeldPaste): Promise<boolean> {
    const kinds = await item.kinds;
    if (kinds.length === 0) return true;
    let paste = true;
    try {
      paste = await this.deps.confirm({ kinds, destination: this.deps.destination(item.box) });
    } catch (err) {
      this.deps.log.warn("paste prompt failed; pasting", err);
    }
    this.deps.log.info(`paste with ${kinds.join(", ")}: ${paste ? "pasted anyway" : "cancelled"}`);
    return paste;
  }

  /**
   * Put the held paste in, the way the browser would have: at the caret it
   * was pasted at, a paste event with the same data, then (if nobody took
   * that) the input event that follows a real paste, then (if nobody took
   * that either) the text, typed in.
   */
  private replay(item: HeldPaste): void {
    const { box, target, text, snapshot } = item;
    let to: Element | null = target.isConnected ? target : box.isConnected ? box : null;
    // The box went away while we asked (Discord re-rendered it): the one in focus now.
    to ??= messageBoxOf(document.activeElement);
    if (!to) return;
    const editor = messageBoxOf(to) ?? to;
    focus(editor);
    restoreSelection(item.selection, editor);
    for (const make of [makePasteEvent, makePasteInputEvent]) {
      try {
        const ev = make(makeTransfer(snapshot));
        this.replaying.add(ev);
        to.dispatchEvent(ev);
        if (ev.defaultPrevented) return;
      } catch (err) {
        this.deps.log.warn("paste replay step failed", err);
      }
    }
    insertText(editor, text);
  }

  /** Keys typed while a paste was checked: typed text is inserted, other keys are pressed again. */
  private replayKeys(keys: HeldKeyItem[], cancelled: boolean): void {
    let text = "";
    let editor: Element | null = null;
    const flush = () => {
      if (text && editor) insertText(editor, text);
      text = "";
    };
    for (const { box, key } of keys) {
      const next = box.isConnected ? box : messageBoxOf(document.activeElement);
      if (!next) continue;
      if (next !== editor) {
        flush();
        editor = next;
        focus(editor);
      }
      const typed = typedText(key);
      if (typed !== null) {
        text += typed;
        continue;
      }
      flush();
      // Cancelled: don't send the rest of the message as if the paste were in it.
      if (cancelled && key.key === "Enter" && !key.shift) continue;
      this.press(editor, key);
    }
    flush();
  }

  /** Press a held key again: Discord's handlers see it (Enter sends); if nobody takes it, what the browser would do. */
  private press(editor: Element, key: HeldKey): void {
    try {
      const ev = makeKeyEvent(key);
      this.replaying.add(ev);
      editor.dispatchEvent(ev);
      if (ev.defaultPrevented) return;
    } catch (err) {
      this.deps.log.warn("key replay failed", err);
    }
    const field = editor instanceof HTMLTextAreaElement || editor instanceof HTMLInputElement;
    const command = key.key === "Enter" ? (key.shift || field ? "insertLineBreak" : "insertParagraph") : key.key === "Backspace" ? "delete" : "forwardDelete";
    try {
      document.execCommand?.(command);
    } catch {
      // nothing more to try
    }
  }
}

function focus(el: Element): void {
  try {
    if (document.activeElement !== el && !el.contains(document.activeElement)) (el as HTMLElement).focus?.();
  } catch {
    // ignore
  }
}

/** Last resort: insert as typed text (the editor sees ordinary input events). */
function insertText(el: Element, text: string): void {
  try {
    if (typeof document.execCommand === "function" && document.execCommand("insertText", false, text)) return;
  } catch {
    // fall through
  }
  if (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) {
    try {
      el.setRangeText(text, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length, "end");
      el.dispatchEvent(new Event("input", { bubbles: true }));
    } catch {
      // nothing more to try
    }
  }
}
