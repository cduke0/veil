import { describe, expect, it } from "vitest";
import { findDisplayForSource, parseScreenSourceId, toPhysicalRect } from "../src/main/displays";
import { createEngineLauncher, isPidAlive, SPAWN_MIN_INTERVAL_MS } from "../src/main/engineLauncher";
import { channelFromExeName, detectMods, hwndFromBuffer, parseBuildInfo } from "../src/main/host";
import { engineInfoPath, offMarkerPath, parseEngineInfo, parseInstallManifest } from "../src/main/paths";

describe("host info", () => {
  it("turns a native window handle buffer into a decimal HWND", () => {
    const b8 = Buffer.alloc(8);
    b8.writeBigUInt64LE(0x1a2b3cn);
    expect(hwndFromBuffer(b8)).toBe(String(0x1a2b3c));
    const b4 = Buffer.alloc(4);
    b4.writeUInt32LE(123456);
    expect(hwndFromBuffer(b4)).toBe("123456");
    expect(hwndFromBuffer(null)).toBe("0");
  });

  it("reads version and channel from build_info.json", () => {
    expect(parseBuildInfo('{"releaseChannel":"stable","version":"1.0.9271"}')).toEqual({ version: "1.0.9271", channel: "stable" });
    expect(parseBuildInfo('\ufeff{"releaseChannel":"canary","version":"1.0.700"}')).toEqual({ version: "1.0.700", channel: "canary" });
    expect(parseBuildInfo('{"releaseChannel":"weird"}')).toEqual({ version: null, channel: "unknown" });
    expect(parseBuildInfo("not json")).toEqual({ version: null, channel: "unknown" });
    expect(parseBuildInfo(null)).toEqual({ version: null, channel: "unknown" });
  });

  it("falls back to the exe name for the channel", () => {
    expect(channelFromExeName("C:\\x\\Discord.exe")).toBe("stable");
    expect(channelFromExeName("C:\\x\\DiscordPTB.exe")).toBe("ptb");
    expect(channelFromExeName("C:\\x\\DiscordCanary.exe")).toBe("canary");
    expect(channelFromExeName("C:\\x\\DiscordDevelopment.exe")).toBe("development");
    expect(channelFromExeName("C:\\x\\electron.exe")).toBe("unknown");
  });
});

describe("other mod detection", () => {
  it("finds asar-shim mods from the module cache and app.asar", () => {
    expect(
      detectMods({
        cacheKeys: ["C:\\Users\\someone\\AppData\\Roaming\\Vencord\\dist\\patcher.js", "C:\\Discord\\resources\\_app.asar\\index.js"],
        appAsarHead: 'require("C:\\\\Users\\\\someone\\\\AppData\\\\Roaming\\\\Vencord\\\\dist\\\\patcher.js")',
      }),
    ).toEqual(["vencord"]);
    expect(detectMods({ cacheKeys: ["C:\\x\\Equicord\\dist\\desktop\\patcher.js", "C:\\x\\vencord-ish\\y.js"] })).toEqual(["equicord"]);
    expect(detectMods({ appAsarHead: 'require("C:\\\\x\\\\replugged\\\\dist\\\\main.js")' })).toEqual(["replugged"]);
  });

  it("finds BetterDiscord's line in desktop_core/index.js and ignores Veil's own", () => {
    const index = [
      'try { require("C:\\\\Veil\\\\app\\\\mod\\\\main.js"); } catch (e) { console.error("[veil] loader failed", e); } // veil-loader',
      'require("C:\\\\Users\\\\someone\\\\AppData\\\\Roaming\\\\BetterDiscord\\\\data\\\\betterdiscord.asar");',
      "module.exports = require('./core.asar');",
    ].join("\r\n");
    expect(detectMods({ coreIndexText: index })).toEqual(["betterdiscord"]);
  });

  it("flags unknown loaders", () => {
    expect(detectMods({ coreIndexText: 'require("C:\\\\Other\\\\loader.js");\nmodule.exports = require(\'./core.asar\');' })).toEqual(["unknown"]);
    expect(detectMods({ appAsarHead: 'xx{"files":{}}require("C:\\\\Some\\\\loader.js")' })).toEqual(["unknown"]);
  });

  it("reports nothing for a clean install and never returns paths", () => {
    expect(detectMods({ coreIndexText: "module.exports = require('./core.asar');", cacheKeys: ["C:\\Discord\\x.js"] })).toEqual([]);
  });
});

describe("display bounds", () => {
  const displays = [
    { id: 2528732444, bounds: { x: 0, y: 0, width: 1280, height: 720 } },
    { id: 2779098405, bounds: { x: 1280, y: 0, width: 1920, height: 1080 } },
  ];

  it("parses screen source ids", () => {
    expect(parseScreenSourceId("screen:1:0")).toBe("1");
    expect(parseScreenSourceId("screen:-1:0")).toBe("-1");
    expect(parseScreenSourceId("window:1234:0")).toBeNull();
  });

  it("maps a source to its display through desktopCapturer's display_id", () => {
    const sources = [
      { id: "screen:0:0", display_id: "2528732444" },
      { id: "screen:1:0", display_id: "2779098405" },
    ];
    expect(findDisplayForSource("screen:1:0", sources, displays)?.id).toBe(2779098405);
    expect(findDisplayForSource("screen:0:0", sources, displays)?.id).toBe(2528732444);
  });

  it("accepts a direct display id and otherwise refuses to guess", () => {
    expect(findDisplayForSource("screen:2779098405:0", [], displays)?.id).toBe(2779098405);
    expect(findDisplayForSource("screen:1:0", [], displays)).toBeNull();
  });

  it("converts to physical pixels with the DPI mapping", () => {
    const scaled = toPhysicalRect(displays[1]!, (r) => ({ x: r.x * 1.5, y: r.y * 1.5, width: r.width * 1.5, height: r.height * 1.5 }));
    expect(scaled).toEqual({ x: 1920, y: 0, w: 2880, h: 1620 });
  });
});

describe("install.json and engine.json", () => {
  it("parses a valid install manifest", () => {
    const m = parseInstallManifest(
      JSON.stringify({ version: "0.1.0", appPath: "C:\\V\\Veil.exe", enginePath: "C:\\V\\veil-engine.exe", cliPath: "C:\\V\\veil.exe", modDir: "C:\\V\\mod", dev: false }),
    );
    expect(m).toMatchObject({ appPath: "C:\\V\\Veil.exe", enginePath: "C:\\V\\veil-engine.exe", modDir: "C:\\V\\mod", dev: false });
    expect(parseInstallManifest('{"version":"1"}')).toBeNull();
    expect(parseInstallManifest("nope")).toBeNull();
  });

  it("validates engine.json", () => {
    const ok = { pipe: "\\\\.\\pipe\\veil-engine-abc", token: "fake-token", pid: 10, engineVersion: "0.1.0", protocolVersion: 1 };
    expect(parseEngineInfo(JSON.stringify(ok))).toEqual(ok);
    expect(parseEngineInfo(JSON.stringify({ ...ok, pipe: "C:\\evil" }))).toBeNull();
    expect(parseEngineInfo(JSON.stringify({ ...ok, token: "" }))).toBeNull();
    expect(parseEngineInfo(JSON.stringify({ ...ok, pid: -1 }))).toBeNull();
  });
});

describe("engine launcher", () => {
  const install = { version: "0.1.0", appPath: null, enginePath: "C:\\V\\veil-engine.exe", cliPath: "", modDir: "C:\\V\\mod", dev: false };

  it("spawns at most once per interval and reports a missing install", () => {
    let t = 0;
    const spawned: string[] = [];
    const l = createEngineLauncher({
      readInstall: () => install,
      exists: () => true,
      isOff: () => false,
      spawnDetached: (exe) => {
        spawned.push(exe);
        return true;
      },
      now: () => t,
    });
    expect(l.ensure()).toBe("spawned");
    t += 1000;
    expect(l.ensure()).toBe("pending");
    t += SPAWN_MIN_INTERVAL_MS;
    expect(l.ensure()).toBe("spawned");
    expect(spawned).toEqual([install.enginePath, install.enginePath]);

    const missing = createEngineLauncher({ readInstall: () => null, exists: () => true, isOff: () => false, spawnDetached: () => true, now: () => 0 });
    expect(missing.ensure()).toBe("missing");
    const noExe = createEngineLauncher({ readInstall: () => install, exists: () => false, isOff: () => false, spawnDetached: () => true, now: () => 0 });
    expect(noExe.ensure()).toBe("missing");
  });

  it("starts nothing while Veil is turned off, and starts it once it's back on", () => {
    let off = true;
    const spawned: string[] = [];
    const l = createEngineLauncher({
      readInstall: () => install,
      exists: () => true,
      isOff: () => off,
      spawnDetached: (exe) => (spawned.push(exe), true),
      now: () => 0,
    });
    expect(l.ensure()).toBe("off");
    expect(l.ensure()).toBe("off");
    expect(spawned).toEqual([]);
    off = false;
    expect(l.ensure()).toBe("spawned");
    expect(spawned).toEqual([install.enginePath]);
  });

  it("looks for the off marker next to engine.json", () => {
    const env = { LOCALAPPDATA: "C:\\Users\\x\\AppData\\Local" };
    expect(offMarkerPath(env).replace(/off\.json$/, "")).toBe(engineInfoPath(env).replace(/engine\.json$/, ""));
    expect(offMarkerPath(env)).toMatch(/Veil[\\/]off\.json$/);
  });

  it("probes pids without signalling", () => {
    expect(isPidAlive(1, () => undefined)).toBe(true);
    expect(isPidAlive(1, () => { throw Object.assign(new Error("x"), { code: "EPERM" }); })).toBe(true);
    expect(isPidAlive(1, () => { throw Object.assign(new Error("x"), { code: "ESRCH" }); })).toBe(false);
  });
});
