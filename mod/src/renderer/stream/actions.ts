// Pure helpers for Go Live Flux actions: classify them, find the capture
// source ids inside them (whatever shape this Discord build uses), rewrite
// those ids in place, and parse stream keys. No Discord or DOM access here.

/**
 * Capture source ids. Electron's desktop capturer (and Discord's "Entire
 * Screen" tab once) use "screen:<n>:0" / "window:<hwnd>:0". Discord 2026 uses
 * "window:<hwnd>" (application picker) and "screen-handle:<hmonitor>" (Entire
 * Screen tab). "window:1:0" and "window:1" name the same window.
 */
export const SOURCE_ID_RE = /^(?:screen|window|screen-handle):-?[\w.]{1,40}(?::-?\d{1,6})?$/;

export function isSourceId(v: unknown): v is string {
  return typeof v === "string" && v.length <= 64 && SOURCE_ID_RE.test(v);
}

/** "window:123:0" and "window:123" -> "window:123" (kind and handle only). */
export function sourceKey(id: string): string {
  const parts = id.split(":");
  return parts.length >= 2 ? `${parts[0]}:${parts[1]}` : id;
}

/** Same screen or window, whichever id format each side uses. */
export function sameSource(a: string | null | undefined, b: string | null | undefined): boolean {
  return typeof a === "string" && typeof b === "string" && sourceKey(a) === sourceKey(b);
}

/**
 * `outputId` written in the same format as `like` (the id Discord used), so
 * whichever capturer reads it parses it the way it parsed the original.
 */
export function sameFormatAs(outputId: string, like: string): string {
  const out = outputId.split(":");
  const ref = like.split(":");
  if (out.length < 2) return outputId;
  if (ref.length === 2) return `${out[0]}:${out[1]}`;
  if (ref.length >= 3 && out.length === 2) return `${out[0]}:${out[1]}:0`;
  return outputId;
}

/**
 * Prefixes of capture sources that are not a screen or window: a camera,
 * a browser tab (web builds) or an activity. Anything else under a source key
 * that isn't a recognised id (e.g. "prepicked:screen" from the OS picker)
 * is a screen Veil can't identify.
 */
const NON_SCREEN_PREFIXES = ["camera", "web-contents-media-stream:", "activity:"];

function isNonScreenSource(v: string): boolean {
  return NON_SCREEN_PREFIXES.some((p) => v.startsWith(p));
}

/** Keys that hold a source id wherever they appear. */
const SOURCE_KEYS: ReadonlySet<string> = new Set([
  "sourceId",
  "desktopSourceId",
  "goLiveSourceId",
  "streamSourceId",
  "captureSourceId",
  "videoSourceId",
]);

/** Generic keys that hold a source id only inside a desktop/source-ish object. */
const CONTEXT_KEYS: ReadonlySet<string> = new Set(["id", "source", "desktopSource", "value"]);
const CONTEXT_CONTAINER_RE = /desktop|source|descript|golive|go_live|stream|capture|screen|window/i;

export type Path = (string | number)[];

export interface SourceRef {
  path: Path;
  value: string;
}

export const MAX_DEPTH = 6;
const MAX_KEYS = 64;
const MAX_ARRAY = 16;

/**
 * Walk `payload` (depth-limited, cycle-safe) for source-id strings under
 * known keys. `contextAtRoot` treats the root as a desktop/source container
 * (used for media-engine setter arguments).
 */
export function findSourceIds(payload: unknown, opts: { maxDepth?: number; contextAtRoot?: boolean } = {}): SourceRef[] {
  const out: SourceRef[] = [];
  const maxDepth = opts.maxDepth ?? MAX_DEPTH;
  const seen = new WeakSet<object>();

  const walk = (node: unknown, path: Path, inContext: boolean, depth: number) => {
    if (typeof node !== "object" || node === null || depth > maxDepth) return;
    if (seen.has(node)) return;
    seen.add(node);
    let keys: (string | number)[];
    if (Array.isArray(node)) {
      keys = Array.from({ length: Math.min(node.length, MAX_ARRAY) }, (_, i) => i);
    } else {
      try {
        keys = Object.keys(node).slice(0, MAX_KEYS);
      } catch {
        return;
      }
    }
    for (const key of keys) {
      let val: unknown;
      try {
        val = (node as Record<string | number, unknown>)[key];
      } catch {
        continue;
      }
      if (typeof val === "string") {
        const k = String(key);
        const accept = SOURCE_KEYS.has(k) || (inContext && (CONTEXT_KEYS.has(k) || typeof key === "number"));
        if (accept && isSourceId(val)) out.push({ path: [...path, key], value: val });
      } else if (typeof val === "object" && val !== null) {
        const ctx = inContext || (typeof key === "string" && CONTEXT_CONTAINER_RE.test(key));
        walk(val, [...path, key], ctx, depth + 1);
      }
    }
  };

  walk(payload, [], opts.contextAtRoot === true, 0);
  return out;
}

/**
 * Strings under source keys that look like a capture source Veil can't
 * identify (not a recognised screen/window id, and not a camera or tab).
 * A Go Live carrying one must fail closed.
 */
export function findUnknownSources(payload: unknown, opts: { contextAtRoot?: boolean } = {}): string[] {
  const out: string[] = [];
  const seen = new WeakSet<object>();
  const walk = (node: unknown, inContext: boolean, depth: number) => {
    if (typeof node !== "object" || node === null || depth > MAX_DEPTH || seen.has(node)) return;
    seen.add(node);
    let keys: string[];
    try {
      keys = Array.isArray(node) ? [] : Object.keys(node).slice(0, MAX_KEYS);
    } catch {
      return;
    }
    for (const k of keys) {
      let val: unknown;
      try {
        val = (node as Record<string, unknown>)[k];
      } catch {
        continue;
      }
      if (typeof val === "string") {
        const sourceish = SOURCE_KEYS.has(k) || (inContext && k === "id");
        if (sourceish && val.includes(":") && !(val.length <= 64 && SOURCE_ID_RE.test(val)) && !isNonScreenSource(val)) out.push(val.slice(0, 64));
      } else if (typeof val === "object" && val !== null) {
        walk(val, inContext || CONTEXT_CONTAINER_RE.test(k), depth + 1);
      }
    }
  };
  walk(payload, opts.contextAtRoot === true, 0);
  return out;
}

/** Source ids passed as plain string arguments, plus any inside object arguments. */
export function findSourceIdsInArgs(args: readonly unknown[]): SourceRef[] {
  const out: SourceRef[] = [];
  args.forEach((a, i) => {
    if (isSourceId(a)) out.push({ path: [i], value: a });
    else if (typeof a === "object" && a !== null) {
      for (const r of findSourceIds(a, { contextAtRoot: true })) out.push({ path: [i, ...r.path], value: r.value });
    }
  });
  return out;
}

export function getAt(root: unknown, path: Path): unknown {
  let cur: unknown = root;
  for (const k of path) {
    if (typeof cur !== "object" || cur === null) return undefined;
    cur = (cur as Record<string | number, unknown>)[k];
  }
  return cur;
}

function setAt(root: unknown, path: Path, value: unknown): boolean {
  if (path.length === 0) return false;
  const parent = getAt(root, path.slice(0, -1));
  if (typeof parent !== "object" || parent === null) return false;
  const last = path[path.length - 1] as string | number;
  try {
    (parent as Record<string | number, unknown>)[last] = value;
  } catch {
    return false;
  }
  return (parent as Record<string | number, unknown>)[last] === value;
}

export interface RewriteResult {
  ok: boolean;
  /** The first source id that wasn't Veil's (what the user picked). */
  realSourceId: string | null;
  rewritten: number;
}

/**
 * Point every found source id at `outputId`, in place (Flux interceptors
 * rewrite the action object Discord is about to dispatch). `ok` is false if
 * any write didn't stick (frozen objects): the caller must then fail closed.
 */
export function rewriteSourceIdsInPlace(root: unknown, refs: readonly SourceRef[], outputId: string): RewriteResult {
  let realSourceId: string | null = null;
  let rewritten = 0;
  let ok = true;
  for (const ref of refs) {
    if (sameSource(ref.value, outputId)) continue;
    realSourceId ??= ref.value;
    if (setAt(root, ref.path, sameFormatAs(outputId, ref.value))) rewritten++;
    else ok = false;
  }
  return { ok, realSourceId, rewritten };
}

export type ActionClass = "start" | "stop" | "created" | "maybe_source" | "ignore";

/** Cheap first look at every dispatched action (this runs for all of them). */
export function classifyAction(type: string): ActionClass {
  const c = type.charCodeAt(0);
  if (c !== 83 /* S */ && c !== 77 /* M */) return "ignore";
  if (type === "STREAM_START") return "start";
  if (type === "STREAM_STOP" || type === "STREAM_DELETE") return "stop";
  if (type === "STREAM_CREATE") return "created";
  // Any other stream / media-engine action might carry a new capture source
  // (e.g. MEDIA_ENGINE_SET_GO_LIVE_SOURCE, MEDIA_ENGINE_SET_DESKTOP_SOURCE, or
  // whatever a future build calls it). The caller walks it for source ids.
  if (type.startsWith("STREAM_") || type.startsWith("MEDIA_ENGINE_")) return "maybe_source";
  return "ignore";
}

export interface StreamKey {
  streamType: "guild" | "call";
  guildId: string | null;
  channelId: string;
  ownerId: string;
}

/** "guild:<guildId>:<channelId>:<userId>" or "call:<channelId>:<userId>". */
export function parseStreamKey(key: unknown): StreamKey | null {
  if (typeof key !== "string") return null;
  const parts = key.split(":");
  if (parts[0] === "guild" && parts.length === 4 && parts.every((p) => p.length > 0)) {
    return { streamType: "guild", guildId: parts[1]!, channelId: parts[2]!, ownerId: parts[3]! };
  }
  if (parts[0] === "call" && parts.length === 3 && parts.every((p) => p.length > 0)) {
    return { streamType: "call", guildId: null, channelId: parts[1]!, ownerId: parts[2]! };
  }
  return null;
}

export function encodeStreamKey(k: StreamKey): string {
  return k.streamType === "guild" && k.guildId
    ? `guild:${k.guildId}:${k.channelId}:${k.ownerId}`
    : `call:${k.channelId}:${k.ownerId}`;
}

/** Is this STREAM_STOP/DELETE/CREATE about the current user's own stream? null = can't tell. */
export function isOwnStreamAction(action: object, myUserId: string | null): boolean | null {
  const key = parseStreamKey((action as { streamKey?: unknown }).streamKey);
  if (!key || !myUserId) return null;
  return key.ownerId === myUserId;
}

export function str(v: unknown): string | null {
  return typeof v === "string" && v.length > 0 ? v : null;
}

export function num(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}
