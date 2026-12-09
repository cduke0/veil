import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultConfig } from "@shared/config";
import type { EventMsg, Status } from "@shared/protocol";
import { MOCK_OUTPUT_SOURCE, MockEngine, pngSize, sanitizeConfig } from "@/engine/mock";

/** Deterministic random: cycles through a fixed sequence. */
function seq(values: number[]) {
  let i = 0;
  return () => values[i++ % values.length]!;
}

let engine: MockEngine;
let events: EventMsg[];

beforeEach(() => {
  vi.useFakeTimers();
  engine = new MockEngine({ random: seq([0.1, 0.5, 0.2, 0.95, 0.05]), latencyMs: 0, connectDelayMs: 10, startDelayMs: 100, tickMs: 250 });
  events = [];
  engine.transport().onEvent((e) => events.push(e));
});

afterEach(() => {
  engine.dispose();
  vi.useRealTimers();
});

const lastStatus = (): Status => engine.status;

describe("MockEngine", () => {
  it("connects after a short delay and refuses calls before that", async () => {
    const t = engine.transport();
    await expect(t.call("status.get", {})).rejects.toMatchObject({ code: "not_ready" });
    await vi.advanceTimersByTimeAsync(10);
    expect((await t.connection()).state).toBe("connected");
    await expect(t.call("status.get", {})).resolves.toMatchObject({ state: "idle" });
  });

  it("runs a standalone session: starting -> live -> counts -> stopping -> idle", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const r = await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    expect(r.outputSourceId).toBe(MOCK_OUTPUT_SOURCE);
    expect(lastStatus().state).toBe("starting");

    await vi.advanceTimersByTimeAsync(100);
    expect(lastStatus().state).toBe("live");
    expect(lastStatus().sessionKind).toBe("standalone");
    expect(lastStatus().outputSourceId).toBe(MOCK_OUTPUT_SOURCE);

    await vi.advanceTimersByTimeAsync(250 * 20);
    const s = lastStatus();
    expect(s.hiddenCount).toBeGreaterThan(0);
    expect(s.sessionHiddenTotal).toBeGreaterThanOrEqual(s.hiddenCount);
    const sum = Object.values(s.byCategory).reduce((a, b) => a + (b ?? 0), 0);
    expect(sum).toBe(s.hiddenCount);
    expect(s.fps).toBeGreaterThan(50);
    expect(s.latencyMs).toBeGreaterThanOrEqual(100);

    await t.call("session.stop", {});
    expect(lastStatus().state).toBe("stopping");
    await vi.advanceTimersByTimeAsync(300);
    expect(lastStatus().state).toBe("idle");
    expect(lastStatus().hiddenCount).toBe(0);
  });

  it("only counts categories the user has switched on", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const cfg = defaultConfig();
    for (const c of ["email", "personal_word", "system_notification", "api_key", "phone", "password", "ip_address"] as const) {
      cfg.categories[c] = false;
    }
    await t.call("config.set", { config: cfg });
    await t.call("practice.set", { enabled: false });
    await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await vi.advanceTimersByTimeAsync(100 + 250 * 40);
    for (const c of Object.keys(lastStatus().byCategory)) {
      expect(cfg.categories[c as keyof typeof cfg.categories]).not.toBe(false);
    }
  });

  it("needs a session for panic and pause, and toggles them", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await expect(t.call("control.panic", {})).rejects.toMatchObject({ code: "no_session" });
    await t.call("practice.set", { enabled: true });
    expect(lastStatus().state).toBe("practice");
    expect(await t.call("control.panic", {})).toEqual({ on: true });
    expect(await t.call("control.panic", { on: false })).toEqual({ on: false });
    expect(await t.call("control.pause", { on: true })).toEqual({ on: true });
    expect(lastStatus().paused).toBe(true);
    await t.call("practice.set", { enabled: false });
    expect(lastStatus().state).toBe("idle");
  });

  it("hides the front app by adding an always-hide rule and broadcasting config", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const r = await t.call("control.hideFrontApp", {});
    expect(r.added).toEqual({ kind: "app", value: "spotify.exe" });
    expect(engine.config.appRules).toContainEqual({ exe: "spotify.exe", action: "always_hide" });
    expect(events.some((e) => e.event === "config")).toBe(true);
  });

  it("hides just the page in front, as a blocked link", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const r = await t.call("control.hideFrontApp", { page: true });
    expect(r.added).toEqual({ kind: "link", value: "mail.example.com/mail/u/1" });
    expect(engine.config.blockedLinks).toEqual(["mail.example.com/mail/u/1"]);
    expect(engine.config.appRules).toEqual([]);
  });

  it("reports pick results as an event", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await t.call("practice.set", { enabled: true });
    await t.call("control.pickHide", { mode: "box" });
    await vi.advanceTimersByTimeAsync(1300);
    expect(events).toContainEqual({ event: "pickResult", data: { added: "area" } });
    expect(lastStatus().byCategory.manual).toBe(1);
    await t.call("control.clearManual", {});
    expect(lastStatus().byCategory.manual).toBeUndefined();
  });

  it("turns protection off for a while and back on by itself", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await expect(t.call("control.protectionOff", {})).rejects.toMatchObject({ code: "no_session" });
    await t.call("practice.set", { enabled: true });
    await vi.advanceTimersByTimeAsync(250 * 10);
    expect(await t.call("control.protectionOff", { minutes: 1 })).toEqual({ remainingMs: 60_000 });
    expect(lastStatus().protectionOffMs).toBe(60_000);
    expect(lastStatus().hiddenCount).toBe(0);
    expect(events.some((e) => e.event === "notice" && e.data.code === "protection_off")).toBe(true);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(lastStatus().protectionOffMs).toBeLessThanOrEqual(30_000);
    await vi.advanceTimersByTimeAsync(31_000);
    expect(lastStatus().protectionOffMs).toBeNull();
    expect(events.some((e) => e.event === "notice" && e.data.code === "protection_on")).toBe(true);
    // By hand, and clamped.
    expect(await t.call("control.protectionOff", { minutes: 500 })).toEqual({ remainingMs: 120 * 60_000 });
    await t.call("control.protectionOn", {});
    expect(lastStatus().protectionOffMs).toBeNull();
  });

  it("asks first under Paranoid", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const cfg = defaultConfig();
    cfg.strictness = "paranoid";
    await t.call("config.set", { config: cfg });
    await t.call("practice.set", { enabled: true });
    await expect(t.call("control.protectionOff", {})).rejects.toMatchObject({ code: "bad_request" });
    expect(lastStatus().protectionOffMs).toBeNull();
    await expect(t.call("control.protectionOff", { confirmed: true })).resolves.toEqual({ remainingMs: 5 * 60_000 });
  });

  it("spotlights the front window or a picked area, and ends with the session", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await t.call("practice.set", { enabled: true });
    expect(await t.call("control.spotlight", {})).toEqual({ on: true, picking: false });
    expect(lastStatus().spotlight).toBe("window");
    expect(await t.call("control.spotlight", {})).toEqual({ on: false, picking: false });
    expect(await t.call("control.spotlight", { on: true, pick: "box" })).toEqual({ on: false, picking: true });
    await vi.advanceTimersByTimeAsync(1300);
    expect(events).toContainEqual({ event: "spotlightResult", data: { spotlight: "area" } });
    expect(lastStatus().spotlight).toBe("area");
    await t.call("practice.set", { enabled: false });
    expect(lastStatus().spotlight).toBeNull();
  });

  it("reveals one thing and covers it again on request", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await expect(t.call("control.reveal", {})).rejects.toMatchObject({ code: "no_session" });
    await t.call("practice.set", { enabled: true });
    await vi.advanceTimersByTimeAsync(250 * 20);
    await t.call("control.reveal", {});
    await vi.advanceTimersByTimeAsync(1300);
    const result = events.find((e) => e.event === "revealResult");
    expect(result).toBeDefined();
    if (result?.event === "revealResult" && result.data.outcome === "revealed") {
      expect(lastStatus().revealedCount).toBe(1);
      await t.call("control.clearReveals", {});
      expect(lastStatus().revealedCount).toBe(0);
    }
  });

  it("asks about things it isn't sure of, one at a time, by kind only", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await expect(t.call("notSure.answer", { id: "x", choice: "keep" })).rejects.toMatchObject({ code: "no_session" });
    engine.debug.notSure();
    expect(lastStatus().notSure ?? null).toBeNull(); // only while protecting or practising
    await t.call("practice.set", { enabled: true });
    engine.debug.notSure();
    const first = lastStatus().notSure!;
    expect(first).toMatchObject({ category: "email", more: 2 });
    expect(Object.keys(first).sort()).toEqual(["category", "id", "more"]);
    await expect(t.call("notSure.answer", { id: "stale", choice: "show" })).resolves.toEqual({ outcome: "gone" });
    await expect(t.call("notSure.answer", { id: first.id, choice: "show" })).resolves.toEqual({ outcome: "shown" });
    expect(lastStatus().notSure).toBeNull();
    expect(lastStatus().revealedCount).toBe(1);
    await vi.advanceTimersByTimeAsync(1500);
    const second = lastStatus().notSure!;
    expect(second).toMatchObject({ category: "phone", more: 1 });
    await expect(t.call("notSure.answer", { id: second.id, choice: "keep_all" })).resolves.toEqual({ outcome: "kept" });
    await vi.advanceTimersByTimeAsync(5000);
    expect(lastStatus().notSure).toBeNull();
    // Ends with the session.
    engine.debug.notSure();
    await t.call("practice.set", { enabled: false });
    await vi.advanceTimersByTimeAsync(2000);
    expect(lastStatus().notSure ?? null).toBeNull();
  });

  it("keeps a pause picture and switches it on and off", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await expect(t.call("pause.getImage", {})).resolves.toEqual({ image: null, width: 0, height: 0 });
    await expect(t.call("pause.setImage", { data: "not base64!" })).rejects.toMatchObject({ code: "bad_request" });
    // A synthetic PNG header: 3840 x 2160.
    const header = String.fromCharCode(0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0x0f, 0, 0, 0, 0x08, 0x70);
    const data = btoa(header);
    expect(pngSize(data)).toEqual({ width: 1920, height: 1080 });
    expect(await t.call("pause.setImage", { data })).toEqual({ width: 1920, height: 1080 });
    expect(engine.config.stream.pauseImage).toBe(true);
    expect((await t.call("pause.getImage", {})).image).toBe(data);
    await t.call("pause.clearImage", {});
    expect(engine.config.stream.pauseImage).toBe(false);
    expect((await t.call("pause.getImage", {})).image).toBeNull();
  });

  it("sanitises config like the engine", () => {
    const cfg = defaultConfig();
    cfg.personalWords = ["  Jordan  ", "", "x".repeat(300)];
    cfg.blockedSites = ["https://www.MyBank.com/x", "mybank.com"];
    cfg.blockedLinks = ["https://www.Mail.example.com/mail/u/1/", "mail.example.com/mail/u/1", ""];
    cfg.appRules = [{ exe: "C:\\Apps\\Spotify.EXE", action: "always_hide" }];
    cfg.stream.holdbackMs = 5000;
    cfg.stream.maxDelayMs = 200;
    cfg.style.blurStrength = 9;
    cfg.style.color = "red";
    const s = sanitizeConfig(cfg);
    expect(s.personalWords).toEqual(["Jordan", "x".repeat(200)]);
    expect(s.blockedSites).toEqual(["mybank.com"]);
    expect(s.blockedLinks).toEqual(["mail.example.com/mail/u/1"]);
    expect(s.hidePrivateWindows).toBe(false);
    expect(s.appRules).toEqual([{ exe: "spotify.exe", action: "always_hide" }]);
    expect(s.stream.holdbackMs).toBe(1000);
    expect(s.stream.maxDelayMs).toBe(1000);
    expect(s.style.blurStrength).toBe(5);
    expect(s.style.color).toBe(defaultConfig().style.color);
  });

  it("keeps per-type styles it knows and defaults the style settings for old saved configs", () => {
    const cfg = defaultConfig();
    (cfg.style.byType as Record<string, string>) = { password: "solid", email: "pixelate", nope: "blur", phone: "glitter" };
    expect(sanitizeConfig(cfg).style.byType).toEqual({ password: "solid", email: "pixelate" });
    const saved = defaultConfig() as unknown as { style: Record<string, unknown> };
    delete saved.style.byType;
    delete saved.style.matchTheme;
    saved.style.kind = "solid";
    const storage = { getItem: () => JSON.stringify(saved), setItem: () => {} };
    const e = new MockEngine({ storage, connectDelayMs: 10 });
    expect(e.config.style.byType).toEqual({});
    expect(e.config.style.matchTheme).toBe(false);
    expect(e.config.style.kind).toBe("solid");
    e.dispose();
  });

  it("loads an older saved config with newer scanning settings defaulted", () => {
    const saved = defaultConfig() as unknown as { scanning: Record<string, boolean> };
    delete saved.scanning.readAppText;
    saved.scanning.terminals = false;
    const storage = { getItem: () => JSON.stringify(saved), setItem: () => {} };
    const e = new MockEngine({ storage, connectDelayMs: 10 });
    expect(e.config.scanning.readAppText).toBe(true);
    expect(e.config.scanning.terminals).toBe(false);
    e.dispose();
  });

  it("limits the performance settings like the engine and defaults them for old saved configs", () => {
    const cfg = defaultConfig();
    cfg.performance = { maxFps: 1000, motionCheckMs: 999_999, ocrThreads: 64 };
    expect(sanitizeConfig(cfg).performance).toEqual({ maxFps: 240, motionCheckMs: 2000, ocrThreads: 4 });
    // 0 means "follow the display" and "every change": both stay.
    cfg.performance = { maxFps: 0, motionCheckMs: 0, ocrThreads: 0 };
    expect(sanitizeConfig(cfg).performance).toEqual({ maxFps: 0, motionCheckMs: 0, ocrThreads: 0 });
    cfg.performance.maxFps = 3;
    expect(sanitizeConfig(cfg).performance.maxFps).toBe(10);

    const saved = defaultConfig() as unknown as { performance?: Record<string, number> };
    delete saved.performance;
    const storage = { getItem: () => JSON.stringify(saved), setItem: () => {} };
    const e = new MockEngine({ storage, connectDelayMs: 10 });
    expect(e.config.performance).toEqual(defaultConfig().performance);
    e.dispose();
  });

  it("defaults the game settings for old saved configs and keeps partial ones", () => {
    const saved = defaultConfig() as unknown as { game?: Record<string, boolean> };
    delete saved.game;
    const storage = { getItem: () => JSON.stringify(saved), setItem: () => {} };
    const e = new MockEngine({ storage, connectDelayMs: 10 });
    expect(e.config.game).toEqual({ mode: false, hideHighlights: true, skipMovingPictures: false });
    e.dispose();
    saved.game = { skipMovingPictures: true };
    const e2 = new MockEngine({ storage, connectDelayMs: 10 });
    expect(e2.config.game).toEqual({ mode: false, hideHighlights: true, skipMovingPictures: true });
    e2.dispose();
  });

  it("keeps the read-app-text setting", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const cfg = defaultConfig();
    cfg.scanning.readAppText = false;
    await t.call("config.set", { config: cfg });
    const got = await t.call("config.get", {});
    expect(got.scanning.readAppText).toBe(false);
  });

  it("sanitises the overlay settings and fills them in for old saved configs", () => {
    const cfg = defaultConfig();
    cfg.viewer.overlay.opacity = 0;
    cfg.viewer.overlay.thickness = 40;
    cfg.viewer.overlay.color = "nope";
    const s = sanitizeConfig(cfg);
    expect(s.viewer.overlay.opacity).toBe(20);
    expect(s.viewer.overlay.thickness).toBe(8);
    expect(s.viewer.overlay.color).toBe("#56b4e9");

    const saved = new Map<string, string>([["veil-mock-config", JSON.stringify({ viewer: { preview: false, highlights: false } })]]);
    const old = new MockEngine({ storage: { getItem: (k) => saved.get(k) ?? null, setItem: () => {} }, connectDelayMs: 10 });
    expect(old.config.viewer.preview).toBe(false);
    expect(old.config.viewer.overlay).toEqual(defaultConfig().viewer.overlay);
    expect(old.config.viewer.headsUp).toBe(true);
    old.dispose();
  });

  it("starts highlights like the engine and applies a changed setting live", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const set = async (f: (c: ReturnType<typeof defaultConfig>) => void) => {
      const c = structuredClone(engine.config);
      f(c);
      await t.call("config.set", { config: c });
    };
    await set((c) => (c.viewer.overlay.show = "never"));
    await t.call("practice.set", { enabled: true });
    expect(lastStatus().highlights).toBe(false);
    expect(lastStatus().preview).toBe(true);
    await set((c) => (c.viewer.overlay.show = "practice_only"));
    expect(lastStatus().highlights).toBe(true);
    await t.call("practice.set", { enabled: false });
    await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await vi.advanceTimersByTimeAsync(100);
    expect(lastStatus().highlights).toBe(false);
    await set((c) => {
      c.viewer.overlay.show = "always";
      c.viewer.highlights = true;
    });
    expect(lastStatus().highlights).toBe(true);
    await set((c) => (c.viewer.overlay.style = "glow"));
    expect(lastStatus().highlights).toBe(true);
  });

  it("simulates disconnects for the UI's offline states", async () => {
    const t = engine.transport();
    const states: string[] = [];
    t.onConnection((c) => states.push(c.state));
    await vi.advanceTimersByTimeAsync(10);
    engine.debug.disconnect();
    await expect(t.call("status.get", {})).rejects.toMatchObject({ code: "not_ready" });
    engine.debug.reconnect();
    await vi.advanceTimersByTimeAsync(10);
    expect(states).toEqual(["connected", "disconnected", "connecting", "connected"]);
  });
});

describe("MockEngine Discord gate", () => {
  it("hides a shown channel again like the engine, and tells Discord mods", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    engine.status = { ...engine.status, state: "live", discordShown: "dm" };
    await expect(t.call("discord.hideShown", {})).resolves.toEqual({});
    expect(events.some((e) => e.event === "discordHideShown")).toBe(true);
    expect(lastStatus().discordShown).toBeNull();
    const statuses = events.filter((e) => e.event === "status");
    expect(statuses.at(-1)).toMatchObject({ data: { discordShown: null } });
  });

  it("sanitises picked channels like the engine and defaults them for old saved configs", () => {
    const c = defaultConfig();
    c.discord.privateChannels = [
      { id: " 200000000000000001 ", name: "  #mods  " },
      { id: "200000000000000001", name: "duplicate" },
      { id: "nope", name: "bad" },
    ];
    expect(sanitizeConfig(c).discord.privateChannels).toEqual([{ id: "200000000000000001", name: "#mods" }]);
    const storage = new Map<string, string>([["veil-mock-config", JSON.stringify({ discord: { autoProtect: false } })]]);
    const old = new MockEngine({
      latencyMs: 0,
      connectDelayMs: 0,
      storage: { getItem: (k) => storage.get(k) ?? null, setItem: (k, v) => void storage.set(k, v) },
    });
    expect(old.config.discord).toEqual({
      autoProtect: false,
      streamControls: true,
      allowShow: true,
      privateChannels: [],
      pasteGuard: true,
      muteSoundsLive: false,
      qrLoginWarning: true,
    });
    old.dispose();
  });
});

describe("MockEngine PIN lock and settings files", () => {
  it("guards settings and weakening controls like the engine, with backoff", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    await t.call("lock.set", { pin: "2468" });
    expect(await t.call("lock.status", {})).toMatchObject({ set: true, unlocked: true });
    await t.call("lock.lock", {});
    expect(events.some((e) => e.event === "lock")).toBe(true);
    await expect(t.call("config.set", { config: defaultConfig() })).rejects.toMatchObject({ code: "locked" });
    await expect(t.call("control.reveal", {})).rejects.toMatchObject({ code: "locked" });
    // Covering and reading stay open.
    await expect(t.call("config.get", {})).resolves.toBeTruthy();
    await t.call("session.start", { realSourceId: "screen:0:0", context: { kind: "standalone" } });
    await expect(t.call("control.panic", { on: true })).resolves.toEqual({ on: true });

    for (let i = 0; i < 2; i++) expect(await t.call("lock.unlock", { pin: "1111" })).toEqual({ ok: false, retryMs: null });
    expect(await t.call("lock.unlock", { pin: "1111" })).toEqual({ ok: false, retryMs: 30_000 });
    expect((await t.call("lock.unlock", { pin: "2468" })).ok).toBe(false);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(await t.call("lock.unlock", { pin: "2468" })).toEqual({ ok: true, retryMs: null });
    await expect(t.call("config.set", { config: defaultConfig() })).resolves.toBeTruthy();
    await expect(t.call("lock.unlock", { pin: "12" })).rejects.toMatchObject({ code: "bad_request" });

    // Unlocks run out after five quiet minutes.
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    await expect(t.call("config.set", { config: defaultConfig() })).rejects.toMatchObject({ code: "locked" });
    expect((await t.call("lock.clear", { pin: "2468" })).ok).toBe(true);
    await expect(t.call("config.set", { config: defaultConfig() })).resolves.toBeTruthy();
  });

  it("exports, previews and imports settings files, refusing anything else", async () => {
    const t = engine.transport();
    await vi.advanceTimersByTimeAsync(10);
    const config = defaultConfig();
    config.strictness = "paranoid";
    config.personalWords = ["Example Place"];
    await t.call("config.set", { config });
    const { text } = await t.call("config.export", {});
    const doc = JSON.parse(text);
    expect(doc.format).toBe("veil-settings");
    expect(doc.config.onboarded).toBeUndefined();

    await t.call("config.set", { config: defaultConfig() });
    const preview = await t.call("config.importPreview", { text });
    expect(preview.changes.map((c) => c.key)).toEqual(expect.arrayContaining(["strictness", "personalWords"]));
    expect(engine.config.strictness).toBe("balanced");
    const saved = await t.call("config.import", { text });
    expect(saved.strictness).toBe("paranoid");
    expect(saved.personalWords).toEqual(["Example Place"]);

    await expect(t.call("config.importPreview", { text: "not json" })).rejects.toMatchObject({ code: "bad_request" });
    await expect(t.call("config.importPreview", { text: '{"hello":1}' })).rejects.toMatchObject({ code: "bad_request" });
    const newer = await t.call("config.importPreview", {
      text: JSON.stringify({ format: "veil-settings", formatVersion: 9, config: { strictness: "relaxed", holograms: true } }),
    });
    expect(newer.newer).toBe(true);
    expect(newer.skipped).toEqual(["holograms"]);

    // Locked: preview is open, import needs the PIN.
    await t.call("lock.set", { pin: "2468" });
    await t.call("lock.lock", {});
    await expect(t.call("config.importPreview", { text })).resolves.toBeTruthy();
    await expect(t.call("config.import", { text })).rejects.toMatchObject({ code: "locked" });
  });
});
