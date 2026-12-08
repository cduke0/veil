import { describe, expect, it } from "vitest";
import { classifyAction, encodeStreamKey, findSourceIds, findSourceIdsInArgs, isOwnStreamAction, isSourceId, parseStreamKey, rewriteSourceIdsInPlace, sameSource, sameFormatAs, findUnknownSources } from "../src/renderer/stream/actions";
import { streamContextFor, streamKindFor } from "../src/renderer/stream/context";

const OUT = "window:9001:0";

describe("source ids", () => {
  it("recognises desktop-capturer ids only", () => {
    // Electron's and the "Entire Screen" tab's 3-part ids, and the 2-part ids
    // Discord's application picker uses since 2026 ("window:<hwnd>").
    for (const ok of ["screen:0:0", "screen:1:0", "screen:-1:0", "window:132456:0", "window:0x1a2b:0", "screen:2779098405:0", "window:198540", "screen:0", "screen-handle:65673"]) {
      expect(isSourceId(ok), ok).toBe(true);
    }
    for (const bad of ["camera:abc", "prepicked:screen", "window::0", "window:", "https://x", "", "screen:0:0 ", 42, null]) {
      expect(isSourceId(bad), String(bad)).toBe(false);
    }
  });

  it("compares ids by screen or window, whatever the format", () => {
    expect(sameSource("window:198540", "window:198540:0")).toBe(true);
    expect(sameSource("window:198540:1", "window:198540")).toBe(true);
    expect(sameSource("window:198540", "window:198541")).toBe(false);
    expect(sameSource("screen:0:0", "window:0:0")).toBe(false);
    expect(sameSource(null, "window:1")).toBe(false);
  });

  it("writes Veil's output id in the format Discord used", () => {
    expect(sameFormatAs("window:9001:0", "window:198540")).toBe("window:9001");
    expect(sameFormatAs("window:9001:0", "screen:0:0")).toBe("window:9001:0");
    expect(sameFormatAs("window:9001", "window:1:0")).toBe("window:9001:0");
    expect(sameFormatAs("window:9001:0", "screen-handle:65673")).toBe("window:9001");
  });

  it("flags capture sources it can't identify, but not cameras or ids it knows", () => {
    expect(findUnknownSources({ type: "STREAM_START", sourceId: "prepicked:screen" })).toEqual(["prepicked:screen"]);
    expect(findUnknownSources([{ desktopDescription: { id: "prepicked:window" } }][0]!)).toEqual(["prepicked:window"]);
    expect(findUnknownSources({ sourceId: "window:198540", audioSourceId: "x:y" })).toEqual([]);
    expect(findUnknownSources({ sourceId: "camera:abc" })).toEqual([]);
    expect(findUnknownSources({ settings: { cameraSettings: { videoDeviceGuid: "a:b" } } })).toEqual([]);
  });
});

describe("finding and rewriting Go Live source ids", () => {
  it("STREAM_START (flat sourceId): rewrites it and keeps pid and sourceName", () => {
    const action = {
      type: "STREAM_START",
      streamType: "guild",
      guildId: "1",
      channelId: "2",
      appContext: "APP",
      pid: 4321,
      sourceId: "screen:0:0",
      sourceName: "Screen 1",
      sound: true,
    };
    const refs = findSourceIds(action);
    expect(refs).toEqual([{ path: ["sourceId"], value: "screen:0:0" }]);
    const res = rewriteSourceIdsInPlace(action, refs, OUT);
    expect(res).toEqual({ ok: true, realSourceId: "screen:0:0", rewritten: 1 });
    expect(action.sourceId).toBe(OUT);
    expect(action.pid).toBe(4321);
    expect(action.sourceName).toBe("Screen 1");
  });

  it("media engine settings shape (desktopSettings.sourceId)", () => {
    const action = {
      type: "MEDIA_ENGINE_SET_GO_LIVE_SOURCE",
      settings: { desktopSettings: { sourceId: "window:555:0", sound: true }, qualityOptions: { resolution: 1080, frameRate: 60 }, context: "stream" },
    };
    const refs = findSourceIds(action);
    expect(refs.map((r) => r.path)).toEqual([["settings", "desktopSettings", "sourceId"]]);
    rewriteSourceIdsInPlace(action, refs, OUT);
    expect(action.settings.desktopSettings.sourceId).toBe(OUT);
    expect(action.settings.qualityOptions.frameRate).toBe(60);
  });

  it("description shape (desktopDescription.id) and arrays of sources", () => {
    const action = {
      type: "MEDIA_ENGINE_SET_DESKTOP_SOURCE",
      desktopDescription: { id: "screen:1:0", soundshareId: 77, useLoopback: true },
      sources: [{ id: "window:1:0" }],
      unrelated: { id: "screen:5:0" }, // generic "id" outside a source-ish object: not ours to touch
    };
    const refs = findSourceIds(action);
    expect(refs.map((r) => r.value).sort()).toEqual(["screen:1:0", "window:1:0"]);
    rewriteSourceIdsInPlace(action, refs, OUT);
    expect(action.desktopDescription.id).toBe(OUT);
    expect(action.desktopDescription.soundshareId).toBe(77);
    expect(action.sources[0]!.id).toBe(OUT);
    expect(action.unrelated.id).toBe("screen:5:0");
  });

  it("is depth-limited and cycle-safe", () => {
    const deep: Record<string, unknown> = {};
    let cur = deep;
    for (let i = 0; i < 10; i++) {
      const next: Record<string, unknown> = {};
      cur.desktop = next;
      cur = next;
    }
    cur.sourceId = "screen:0:0";
    expect(findSourceIds(deep)).toEqual([]);
    const loop: Record<string, unknown> = { sourceId: "screen:0:0" };
    loop.self = loop;
    expect(findSourceIds(loop)).toHaveLength(1);
  });

  it("leaves Veil's own id alone and reports frozen objects", () => {
    const already = { type: "STREAM_START", sourceId: OUT };
    expect(rewriteSourceIdsInPlace(already, findSourceIds(already), OUT)).toEqual({ ok: true, realSourceId: null, rewritten: 0 });
    const frozen = { type: "X", settings: Object.freeze({ sourceId: "screen:0:0" }) };
    const res = rewriteSourceIdsInPlace(frozen, findSourceIds(frozen), OUT);
    expect(res.ok).toBe(false);
    expect(frozen.settings.sourceId).toBe("screen:0:0");
  });

  it("finds ids in setter arguments (plain strings or objects)", () => {
    expect(findSourceIdsInArgs(["screen:0:0", true, "stream"]).map((r) => r.path)).toEqual([[0]]);
    expect(findSourceIdsInArgs([{ id: "window:4:0", soundshareId: 1 }, { resolution: 720 }]).map((r) => r.path)).toEqual([[0, "id"]]);
  });
});

describe("action classification", () => {
  it("is cheap and specific", () => {
    expect(classifyAction("MESSAGE_CREATE")).toBe("ignore");
    expect(classifyAction("PRESENCE_UPDATES")).toBe("ignore");
    expect(classifyAction("STREAM_START")).toBe("start");
    expect(classifyAction("STREAM_STOP")).toBe("stop");
    expect(classifyAction("STREAM_DELETE")).toBe("stop");
    expect(classifyAction("STREAM_CREATE")).toBe("created");
    expect(classifyAction("MEDIA_ENGINE_SET_GO_LIVE_SOURCE")).toBe("maybe_source");
    expect(classifyAction("STREAM_UPDATE_SETTINGS")).toBe("maybe_source");
    expect(classifyAction("SPEAKING")).toBe("ignore");
  });
});

describe("stream keys", () => {
  it("parses and encodes guild and call keys", () => {
    expect(parseStreamKey("guild:1:2:3")).toEqual({ streamType: "guild", guildId: "1", channelId: "2", ownerId: "3" });
    expect(parseStreamKey("call:2:3")).toEqual({ streamType: "call", guildId: null, channelId: "2", ownerId: "3" });
    expect(parseStreamKey("guild:1:2")).toBeNull();
    expect(parseStreamKey(5)).toBeNull();
    expect(encodeStreamKey({ streamType: "guild", guildId: "1", channelId: "2", ownerId: "3" })).toBe("guild:1:2:3");
    expect(encodeStreamKey({ streamType: "call", guildId: null, channelId: "2", ownerId: "3" })).toBe("call:2:3");
  });

  it("tells own streams from others'", () => {
    expect(isOwnStreamAction({ streamKey: "guild:1:2:me" }, "me")).toBe(true);
    expect(isOwnStreamAction({ streamKey: "guild:1:2:other" }, "me")).toBe(false);
    expect(isOwnStreamAction({ streamKey: "guild:1:2:me" }, null)).toBeNull();
    expect(isOwnStreamAction({}, "me")).toBeNull();
  });
});

describe("stream context", () => {
  it("maps channel types to stream kinds", () => {
    expect(streamKindFor({ type: 1 })).toBe("dm");
    expect(streamKindFor({ type: 3 })).toBe("group_dm");
    expect(streamKindFor({ type: 2, guild_id: "g" })).toBe("guild_voice");
    expect(streamKindFor({ type: 13, guild_id: "g" })).toBe("stage");
    expect(streamKindFor(null, { streamType: "guild" })).toBe("guild_voice");
    expect(streamKindFor(null, { guildId: "g" })).toBe("guild_voice");
    expect(streamKindFor(null, { streamType: "call" })).toBe("call");
    expect(streamKindFor(null)).toBe("unknown");
  });

  it("builds the session.start context from the action and the channel store", () => {
    const channels: Record<string, { type: number; guild_id?: string }> = { c1: { type: 1 }, c2: { type: 13, guild_id: "g2" } };
    expect(streamContextFor({ channelId: "c1", streamType: "call" }, (id) => channels[id])).toEqual({ kind: "dm", guildId: null, channelId: "c1" });
    expect(streamContextFor({ channelId: "c2", guildId: "g2", streamType: "guild" }, (id) => channels[id])).toEqual({
      kind: "stage",
      guildId: "g2",
      channelId: "c2",
    });
    expect(
      streamContextFor({ channelId: "zz", streamType: "call" }, () => {
        throw new Error("store broke");
      }),
    ).toEqual({ kind: "call", guildId: null, channelId: "zz" });
  });
});

describe("Discord's 2026 application picker", () => {
  it("rewrites a 2-part window id to Veil's window in the same format", () => {
    const action = { type: "STREAM_START", streamType: "guild", guildId: "1", channelId: "2", sourceId: "window:198540", sourceName: "x", sourcePid: null, sound: true };
    const refs = findSourceIds(action);
    expect(refs.map((r) => r.value)).toEqual(["window:198540"]);
    const res = rewriteSourceIdsInPlace(action, refs, "window:9001:0");
    expect(res).toMatchObject({ ok: true, realSourceId: "window:198540", rewritten: 1 });
    expect(action.sourceId).toBe("window:9001");
  });
});
