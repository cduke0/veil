// Stream sound: Discord takes a stream's sound from the process that owns the
// shared source. After the swap that's Veil's engine (silent), so the sound
// is pointed back at the source the user picked, and only the sound.

import { describe, expect, it } from "vitest";
import { wrapSourceSetters } from "../src/renderer/stream/mediaEngine";
import {
  findSoundshareRefs,
  isNativeUtils,
  SCREEN_SOUNDSHARE_ID,
  soundshareIdFor,
  StreamSound,
  type NativeUtils,
} from "../src/renderer/stream/soundshare";

const OUT = "window:9001";
const ENGINE_PID = 9999;
const APP_PID = 4242;
const APP_AUDIO_PID = 4243;
const DISCORD_PID = 4321;

/** Discord's native utils in miniature: what getPidFromDesktopSource answers per source. */
function fakeUtils(over: Partial<NativeUtils> = {}): NativeUtils & { asked: string[] } {
  const asked: string[] = [];
  return {
    asked,
    getPidFromDesktopSource(id: string) {
      asked.push(id);
      const [kind, handle] = id.split(":");
      if (kind?.startsWith("screen")) return 1;
      if (handle === "9001") return ENGINE_PID;
      if (handle === "198540") return APP_PID;
      if (handle === "65793") return DISCORD_PID;
      return null;
    },
    getAudioPid: (pid: number) => (pid === APP_PID ? APP_AUDIO_PID : pid),
    ...over,
  };
}

/** What Discord's media engine store hands its media engine for a Go Live of Veil's window. */
const description = (soundshareId: number | null, useLoopback = true) => ({
  desktopDescription: { id: OUT, soundshareId, useLoopback, useVideoHook: true, useGraphicsCapture: true },
  quality: { resolution: 1080, frameRate: 60 },
});

function setup(utils: NativeUtils | null = fakeUtils(), output: string | null = OUT) {
  const warnings: string[] = [];
  const sound = new StreamSound({
    utils: () => utils,
    output: () => output,
    discordPid: () => DISCORD_PID,
    log: { warn: (m) => void warnings.push(m) },
  });
  return { sound, warnings };
}

describe("stream sound: Discord's soundshare id for a source", () => {
  it("is the window's owner, or 1 for a whole screen (as Discord itself does)", () => {
    const u = fakeUtils();
    expect(soundshareIdFor(u, "window:198540", true)).toBe(APP_PID);
    expect(soundshareIdFor(u, "window:198540:0", true)).toBe(APP_PID);
    expect(soundshareIdFor(u, "screen-handle:65673", true)).toBe(SCREEN_SOUNDSHARE_ID);
    expect(soundshareIdFor(u, "screen:0:0", false)).toBe(SCREEN_SOUNDSHARE_ID);
  });

  it("maps the pid with getAudioPid for Discord's older hook capture, like Discord", () => {
    expect(soundshareIdFor(fakeUtils(), "window:198540", false)).toBe(APP_AUDIO_PID);
    expect(soundshareIdFor(fakeUtils({ getAudioPid: undefined }), "window:198540", false)).toBe(APP_PID);
  });

  it("is null when Discord can't tell, or its utils misbehave", () => {
    expect(soundshareIdFor(null, "window:198540", true)).toBeNull();
    expect(soundshareIdFor(fakeUtils(), "window:5", true)).toBeNull();
    for (const bad of [0, -3, 1.5, "4242", Number.NaN, undefined]) {
      expect(soundshareIdFor({ getPidFromDesktopSource: () => bad }, "window:198540", true)).toBeNull();
    }
    const throwing = {
      getPidFromDesktopSource: () => {
        throw new Error("native call failed");
      },
    };
    expect(soundshareIdFor(throwing, "window:198540", true)).toBeNull();
  });

  it("recognises Discord's native utils by shape", () => {
    expect(isNativeUtils(fakeUtils())).toBe(true);
    expect(isNativeUtils({ getPidFromDesktopSource: 1 })).toBe(false);
    expect(isNativeUtils(null)).toBe(false);
    expect(isNativeUtils("getPidFromDesktopSource")).toBe(false);
  });
});

describe("stream sound: finding the description to change", () => {
  it("finds Veil's output with sound shared, in any id format", () => {
    const args = [description(ENGINE_PID), "stream"];
    expect(findSoundshareRefs(args, OUT)).toHaveLength(1);
    expect(findSoundshareRefs(args, "window:9001:0")).toHaveLength(1);
  });

  it("skips sound turned off, other sources, and odd shapes", () => {
    expect(findSoundshareRefs([description(null)], OUT)).toEqual([]);
    expect(findSoundshareRefs([{ desktopDescription: { id: OUT } }], OUT)).toEqual([]);
    expect(findSoundshareRefs([{ desktopDescription: { id: "window:198540", soundshareId: APP_PID } }], OUT)).toEqual([]);
    expect(findSoundshareRefs([{ desktopDescription: { id: OUT, soundshareId: "9999" } }], OUT)).toEqual([]);
    expect(findSoundshareRefs([null, undefined, 3, "window:9001"], OUT)).toEqual([]);
    const cyclic: Record<string, unknown> = { desktopDescription: { id: OUT, soundshareId: ENGINE_PID } };
    cyclic.self = cyclic;
    expect(findSoundshareRefs([cyclic], OUT)).toHaveLength(1);
    // Deeper than any description Discord builds: not walked.
    expect(findSoundshareRefs([{ a: { b: { c: { d: { id: OUT, soundshareId: ENGINE_PID } } } } }], OUT)).toEqual([]);
  });

  it("reads Discord's capture mode (process loopback unless it says otherwise)", () => {
    expect(findSoundshareRefs([description(ENGINE_PID)], OUT)[0]?.useLoopback).toBe(true);
    expect(findSoundshareRefs([description(ENGINE_PID, false)], OUT)[0]?.useLoopback).toBe(false);
    expect(findSoundshareRefs([{ desktopDescription: { id: OUT, soundshareId: ENGINE_PID } }], OUT)[0]?.useLoopback).toBe(true);
  });
});

describe("stream sound: pointing it at the picked source", () => {
  it("a window share: the app's sound, and nothing but the sound changes", () => {
    const { sound } = setup();
    sound.setPicked("window:198540");
    const args = [description(ENGINE_PID), "stream"];
    expect(sound.adjust(args)).toBe("routed");
    expect(args[0]).toEqual({
      desktopDescription: { id: OUT, soundshareId: APP_PID, useLoopback: true, useVideoHook: true, useGraphicsCapture: true },
      quality: { resolution: 1080, frameRate: 60 },
    });
    expect(args[1]).toBe("stream");
    // Already right: nothing to do, still routed.
    expect(sound.adjust(args)).toBe("routed");
  });

  it("a screen share: the PC's sound (Discord's 1), in either capture mode", () => {
    const { sound } = setup();
    sound.setPicked("screen-handle:65673");
    const loopback = [description(ENGINE_PID)];
    const hook = [description(ENGINE_PID, false)];
    expect(sound.adjust(loopback)).toBe("routed");
    expect(sound.adjust(hook)).toBe("routed");
    expect(loopback[0]!.desktopDescription.soundshareId).toBe(SCREEN_SOUNDSHARE_ID);
    expect(hook[0]!.desktopDescription.soundshareId).toBe(SCREEN_SOUNDSHARE_ID);
  });

  it("leaves the stream silent rather than guessing", () => {
    // No source picked (the user shared Veil's own window), or Discord can't resolve it.
    const a = setup();
    const args = [description(ENGINE_PID)];
    expect(a.sound.adjust(args)).toBe("unresolved");
    a.sound.setPicked("window:5");
    expect(a.sound.adjust(args)).toBe("unresolved");
    expect(args[0]!.desktopDescription.soundshareId).toBe(ENGINE_PID);
    expect(a.warnings).toHaveLength(1); // warned once, and never with an id in it
    expect(a.warnings[0]).not.toMatch(/\d/);
    // No utils on this Discord build.
    const b = setup(null);
    b.sound.setPicked("window:198540");
    expect(b.sound.adjust(args)).toBe("unresolved");
    expect(b.sound.available()).toBe(false);
  });

  it("Discord's older hook capture on a window: left alone (the hook sits in the process Discord picked)", () => {
    const { sound } = setup();
    sound.setPicked("window:198540");
    const args = [description(ENGINE_PID, false)];
    expect(sound.adjust(args)).toBe("hook_capture");
    expect(args[0]!.desktopDescription.soundshareId).toBe(ENGINE_PID);
  });

  it("never routes Discord's own sound into its stream", () => {
    const { sound } = setup();
    sound.setPicked("window:65793"); // a Discord window
    const args = [description(ENGINE_PID)];
    expect(sound.adjust(args)).toBe("discord_itself");
    expect(args[0]!.desktopDescription.soundshareId).toBe(ENGINE_PID);
  });

  it("does nothing for sound turned off, other sources, or before Veil's window is known", () => {
    const { sound } = setup();
    sound.setPicked("window:198540");
    const off = [description(null)];
    expect(sound.adjust(off)).toBe("none");
    expect(off[0]!.desktopDescription.soundshareId).toBeNull();
    const raw = [{ desktopDescription: { id: "window:198540", soundshareId: APP_PID } }];
    expect(sound.adjust(raw)).toBe("none");
    expect(setup(fakeUtils(), null).sound.adjust([description(ENGINE_PID)])).toBe("none");
  });

  it("a read-only description, or utils that throw, never break the call", () => {
    const { sound } = setup(
      fakeUtils({
        getPidFromDesktopSource: () => {
          throw new Error("boom");
        },
      }),
    );
    sound.setPicked("window:198540");
    expect(sound.adjust([description(ENGINE_PID)])).toBe("unresolved");
    const frozen = setup();
    frozen.sound.setPicked("window:198540");
    const args = [{ desktopDescription: Object.freeze({ id: OUT, soundshareId: ENGINE_PID, useLoopback: true }) }];
    expect(frozen.sound.adjust(args)).toBe("unresolved");
    expect(args[0]!.desktopDescription.soundshareId).toBe(ENGINE_PID);
  });

  it("forgets the picked source when told", () => {
    const { sound } = setup();
    sound.setPicked("window:198540");
    expect(sound.pickedSource).toBe("window:198540");
    sound.setPicked(null);
    expect(sound.adjust([description(ENGINE_PID)])).toBe("unresolved");
  });
});

describe("media-engine guard: the adjust hook", () => {
  class FakeEngine {
    calls: unknown[][] = [];
    setGoLiveSource(desc: unknown, context: unknown) {
      this.calls.push([structuredClone(desc), context]);
    }
  }

  it("runs only for calls let through unchanged, before Discord's method, with the source ids", () => {
    const e = new FakeEngine();
    let decision: "pass" | "swap" | "drop" = "pass";
    const seen: { ids: string[]; method: string }[] = [];
    wrapSourceSetters(e, {
      decide: () => (decision === "swap" ? { kind: "swap", to: OUT } : { kind: decision }),
      adjust: (args, ids, method) => {
        seen.push({ ids, method });
        (args[0] as { desktopDescription: { soundshareId: number } }).desktopDescription.soundshareId = APP_PID;
      },
    });
    e.setGoLiveSource(description(ENGINE_PID), "stream");
    expect(seen).toEqual([{ ids: [OUT], method: "setGoLiveSource" }]);
    expect(e.calls[0]![0]).toMatchObject({ desktopDescription: { id: OUT, soundshareId: APP_PID } });

    // A swap means Discord derived this call's sound from the real source: not touched.
    decision = "swap";
    e.setGoLiveSource({ desktopDescription: { id: "window:198540", soundshareId: APP_PID } }, "stream");
    expect(seen).toHaveLength(1);
    decision = "drop";
    e.setGoLiveSource(description(ENGINE_PID), "stream");
    expect(seen).toHaveLength(1);
    // Stopping the stream (no ids) isn't adjusted either.
    decision = "pass";
    e.setGoLiveSource(null, "stream");
    expect(seen).toHaveLength(1);
  });

  it("a throwing adjust hook never breaks Discord's call", () => {
    const e = new FakeEngine();
    wrapSourceSetters(e, {
      decide: () => ({ kind: "pass" }),
      adjust: () => {
        throw new Error("boom");
      },
    });
    e.setGoLiveSource(description(ENGINE_PID), "stream");
    expect(e.calls).toHaveLength(1);
  });
});
