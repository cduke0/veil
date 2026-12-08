// Stream sound for protected Go Live.
//
// Discord picks a stream's sound by process, not by window. When the Go Live
// source is set, it asks its native utils which process the source belongs
// to (`getPidFromDesktopSource`: a window's owner, or 1 for a whole screen,
// which means "the PC's sound except Discord") and captures that process
// tree's audio (WASAPI process loopback; the id rides in the desktop
// description as `soundshareId`). After Veil swaps the source for its
// protected window, that process is veil-engine.exe, which plays nothing, so
// viewers heard silence.
//
// Veil points the sound, and only the sound, back at the source the user
// picked: `soundshareId` in a media-engine description whose source id is
// Veil's output window. The video source id, and the pid Discord keeps for its
// video hook and game detection, stay Veil's.
//
// The sound isn't held back like the picture. Discord only captures what a
// process really plays (process loopback is taken after the app's own volume
// and mute), so a held-back copy would have to play out loud and the user
// would hear it twice. Viewers hear the sound about one holdback ahead of the
// picture. See docs/discord-integration.md, "Stream sound".

import { sameSource } from "./actions";

/** Discord's native utils wrapper (found by shape). Only these two methods are used. */
export interface NativeUtils {
  getPidFromDesktopSource?(sourceId: string): unknown;
  getAudioPid?(pid: number): unknown;
}

/** Discord's soundshare id for a whole screen: the PC's sound except Discord itself. */
export const SCREEN_SOUNDSHARE_ID = 1;

/** Has Discord's `getPidFromDesktopSource`. */
export function isNativeUtils(m: unknown): m is NativeUtils {
  if ((typeof m !== "object" && typeof m !== "function") || m === null) return false;
  try {
    return typeof (m as Record<string, unknown>).getPidFromDesktopSource === "function";
  } catch {
    return false;
  }
}

function callPid(utils: NativeUtils, method: "getPidFromDesktopSource" | "getAudioPid", arg: string | number): number | null {
  try {
    const fn = (utils as Record<string, unknown>)[method];
    if (typeof fn !== "function") return null;
    const v: unknown = fn.call(utils, arg);
    return typeof v === "number" && Number.isInteger(v) && v > 0 ? v : null;
  } catch {
    return null;
  }
}

/**
 * The soundshare id Discord itself would have used for `realSourceId` (what
 * it does without Veil): the owner of a window, 1 for a screen. With Discord's
 * older hook capture (`useLoopback` false) it maps the pid with `getAudioPid`,
 * as Discord does. Null when Discord can't tell.
 */
export function soundshareIdFor(utils: NativeUtils | null, realSourceId: string, useLoopback: boolean): number | null {
  if (!utils) return null;
  const pid = callPid(utils, "getPidFromDesktopSource", realSourceId);
  if (pid === null) return null;
  if (pid === SCREEN_SOUNDSHARE_ID || useLoopback) return pid;
  return callPid(utils, "getAudioPid", pid) ?? pid;
}

/** A desktop description in a setter call: Veil's output id, with sound shared. */
export interface SoundshareRef {
  holder: Record<string, unknown>;
  /** Discord's process-loopback capture (its default since 2021) rather than its older hook. */
  useLoopback: boolean;
}

const MAX_DEPTH = 3;
const MAX_KEYS = 64;

/**
 * Objects in `args` (depth-limited, cycle-safe) that hold a numeric
 * `soundshareId` next to an `id` naming Veil's output window. A null or
 * missing `soundshareId` means the user turned the stream's sound off: those
 * are never touched.
 */
export function findSoundshareRefs(args: readonly unknown[], output: string): SoundshareRef[] {
  const out: SoundshareRef[] = [];
  const seen = new WeakSet<object>();
  const walk = (node: unknown, depth: number) => {
    if (typeof node !== "object" || node === null || depth > MAX_DEPTH || seen.has(node)) return;
    seen.add(node);
    if (Array.isArray(node)) {
      for (const v of node.slice(0, 16)) walk(v, depth + 1);
      return;
    }
    const rec = node as Record<string, unknown>;
    let keys: string[];
    try {
      keys = Object.keys(rec).slice(0, MAX_KEYS);
    } catch {
      return;
    }
    try {
      const share = rec.soundshareId;
      const id = rec.id;
      if (typeof share === "number" && share > 0 && typeof id === "string" && sameSource(id, output)) {
        out.push({ holder: rec, useLoopback: rec.useLoopback !== false });
      }
    } catch {
      // unreadable: skip this object, keep walking its siblings
    }
    for (const k of keys) {
      let v: unknown;
      try {
        v = rec[k];
      } catch {
        continue;
      }
      if (typeof v === "object" && v !== null) walk(v, depth + 1);
    }
  };
  for (const a of args.slice(0, 8)) walk(a, 0);
  return out;
}

export interface StreamSoundDeps {
  /** Discord's native utils, or null when this build doesn't have them. */
  utils(): NativeUtils | null;
  /** Veil's output source id (cached from session.prepare). */
  output(): string | null;
  /** Discord's own process (main), whose sound must never reach its own stream. */
  discordPid(): number | null;
  log?: { warn(m: string, e?: unknown): void };
}

export type AdjustResult =
  /** The sound now follows the picked source. */
  | "routed"
  /** Nothing to do: not Veil's output, sound off, or already right. */
  | "none"
  /** Veil's output with sound on, but the picked source is unknown or Discord couldn't resolve it. */
  | "unresolved"
  /** Discord's older hook capture on a window: left alone (see below). */
  | "hook_capture"
  /** The picked source is Discord itself: left alone so Discord's own sound never echoes. */
  | "discord_itself";

/**
 * Remembers which source the user picked for the current protected stream
 * (the interceptor and the media-engine guard report it the moment they swap
 * it) and points the stream's sound at it.
 */
export class StreamSound {
  private picked: string | null = null;
  private warned = false;

  constructor(private readonly deps: StreamSoundDeps) {}

  /** The source the user picked for this stream, or null (a new Go Live, the stream ended). */
  setPicked(realSourceId: string | null): void {
    this.picked = realSourceId;
  }

  get pickedSource(): string | null {
    return this.picked;
  }

  /** Discord's utils are there, so stream sound can follow the picked source. */
  available(): boolean {
    try {
      return isNativeUtils(this.deps.utils());
    } catch {
      return false;
    }
  }

  /**
   * A media-engine setter whose source ids were already Veil's output (so
   * Discord derived the sound from Veil's window): point the sound at the
   * picked source, in place. Never touches source ids. Never throws.
   */
  adjust(args: unknown[]): AdjustResult {
    try {
      const output = this.deps.output();
      if (!output) return "none";
      const refs = findSoundshareRefs(args, output);
      if (refs.length === 0) return "none";
      const picked = this.picked;
      if (!picked || sameSource(picked, output)) return this.unresolved("no picked source");
      // Every description is handled; the first one that couldn't be routed decides the result.
      let failed: AdjustResult | null = null;
      for (const ref of refs) {
        const r = this.route(ref, picked);
        if (r !== "routed") failed ??= r;
      }
      return failed ?? "routed";
    } catch (e) {
      this.deps.log?.warn("stream sound: adjust failed", e);
      return "unresolved";
    }
  }

  private route(ref: SoundshareRef, picked: string): AdjustResult {
    const id = soundshareIdFor(this.deps.utils(), picked, ref.useLoopback);
    if (id === null) return this.unresolved("Discord couldn't resolve the source's process");
    // Discord's older hook capture needs its hook in the target process, which
    // Discord injected into the process it resolved (Veil's). Pointing it
    // elsewhere only trades silence for a capture error. A screen (1) never
    // needs the hook.
    if (!ref.useLoopback && id !== SCREEN_SOUNDSHARE_ID) return "hook_capture";
    const discord = this.deps.discordPid();
    if (discord !== null && id === discord) return "discord_itself";
    if (ref.holder.soundshareId === id) return "routed";
    try {
      ref.holder.soundshareId = id;
    } catch {
      // frozen: checked below
    }
    return ref.holder.soundshareId === id ? "routed" : this.unresolved("the description is read-only");
  }

  private unresolved(why: string): AdjustResult {
    if (!this.warned) {
      this.warned = true;
      this.deps.log?.warn(`stream sound left on Veil's window: ${why}`);
    }
    return "unresolved";
  }
}
