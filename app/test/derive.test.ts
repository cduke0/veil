import { describe, expect, it } from "vitest";
import { defaultConfig } from "@shared/config";
import { idleStatus, type Status } from "@shared/protocol";
import type { ConnectionInfo } from "@/engine/types";
import { notSureDetail, notSureTitle } from "@/lib/copy";
import { categoryCounts, heroState, openNotSure, plural } from "@/store/derive";

const connected: ConnectionInfo = { state: "connected", engineVersion: "0.1.0", protocolVersion: 1, message: null };
const live = (patch: Partial<Status> = {}): Status => ({ ...idleStatus(), state: "live", sessionKind: "standalone", ...patch });

describe("heroState", () => {
  it("puts the connection first", () => {
    expect(heroState({ ...connected, state: "connecting" }, live(), null, null).kind).toBe("connecting");
    const off = heroState({ ...connected, state: "engine_missing", message: "Reinstall Veil." }, live(), null, null);
    expect(off.kind).toBe("offline");
    expect(off.detail).toBe("Reinstall Veil.");
  });

  it("says when Veil is turned off", () => {
    const off = heroState({ ...connected, state: "off", message: "Veil is off." }, live(), null, defaultConfig());
    expect(off).toMatchObject({ kind: "off", tone: "warn", title: "Veil is off", short: "Off" });
  });

  it("ranks panic over failsafe over pause over live", () => {
    expect(heroState(connected, live({ panic: true, failsafe: true, paused: true }), null, defaultConfig()).kind).toBe("panic");
    expect(heroState(connected, live({ failsafe: true, paused: true }), null, null).kind).toBe("attention");
    expect(heroState(connected, live({ paused: true }), null, null).kind).toBe("paused");
    expect(heroState(connected, live(), null, null).kind).toBe("protecting");
  });

  it("puts protection off above pause, with the time left", () => {
    const off = heroState(connected, live({ protectionOffMs: 272_000, paused: true }), null, defaultConfig());
    expect(off).toMatchObject({ kind: "protection_off", tone: "warn", short: "Protection off" });
    expect(off.detail).toMatch(/4:32/);
    // Panic still wins.
    expect(heroState(connected, live({ protectionOffMs: 1000, panic: true }), null, defaultConfig()).kind).toBe("panic");
    // Not while idle (a stale field from an older status).
    expect(heroState(connected, { ...idleStatus(), protectionOffMs: 5000 }, null, null).kind).toBe("idle");
  });

  it("describes a pause screen with a picture without quoting text", () => {
    const cfg = defaultConfig();
    cfg.stream.pauseImage = true;
    expect(heroState(connected, live({ paused: true }), null, cfg).detail).toBe("Viewers see your pause screen.");
    cfg.stream.pauseImage = false;
    cfg.stream.pauseText = "Back soon";
    expect(heroState(connected, live({ paused: true }), null, cfg).detail).toMatch(/Back soon/);
  });

  it("says what panic shows, per config, and black by default", () => {
    const cfg = defaultConfig();
    expect(heroState(connected, live({ panic: true }), null, cfg).detail).toMatch(/black/);
    expect(heroState(connected, live({ panic: true }), null, null).detail).toMatch(/black/);
    cfg.stream.panicMode = "freeze";
    expect(heroState(connected, live({ panic: true }), null, cfg).detail).toMatch(/frozen/);
  });

  it("tells Discord sessions apart from the app's own", () => {
    expect(heroState(connected, live({ sessionKind: "guild_voice" }), null, null).kind).toBe("live_discord");
    expect(heroState(connected, { ...idleStatus(), state: "practice" }, null, null).kind).toBe("practice");
  });

  it("flags critical health problems only when idle", () => {
    const health = { ok: false, checks: [{ id: "capture", ok: false, critical: true, message: "Capture is broken." }] };
    expect(heroState(connected, idleStatus(), health, null)).toMatchObject({ kind: "attention", detail: "Capture is broken." });
    const minor = { ok: false, checks: [{ id: "ocr", ok: false, critical: false, message: "No OCR." }] };
    expect(heroState(connected, idleStatus(), minor, null).kind).toBe("idle");
  });
});

describe("helpers", () => {
  it("sorts category counts and drops zeros", () => {
    expect(categoryCounts({ email: 1, api_key: 3, phone: 0 })).toEqual([
      { category: "api_key", count: 3 },
      { category: "email", count: 1 },
    ]);
  });

  it("pluralises", () => {
    expect(plural(1, "thing")).toBe("1 thing");
    expect(plural(3, "thing")).toBe("3 things");
  });
});

describe("not sure prompt", () => {
  const prompt = { id: "ab-1", category: "email" as const, more: 0 };
  it("is open only while protecting or practising", () => {
    expect(openNotSure({ ...idleStatus(), state: "live", notSure: prompt })).toEqual(prompt);
    expect(openNotSure({ ...idleStatus(), state: "practice", notSure: prompt })).toEqual(prompt);
    expect(openNotSure({ ...idleStatus(), notSure: prompt })).toBeNull();
    expect(openNotSure({ ...idleStatus(), state: "live" })).toBeNull();
  });

  it("says the kind, never the thing, and how many more wait", () => {
    expect(notSureTitle("email")).toBe("Veil wasn't sure about an email address. It's hidden.");
    expect(notSureTitle("street_address")).toBe("Veil wasn't sure about a street address. It's hidden.");
    expect(notSureDetail(0)).not.toContain("waiting");
    expect(notSureDetail(1)).toContain("1 more thing is waiting");
    expect(notSureDetail(4)).toContain("4 more things are waiting");
  });
});
