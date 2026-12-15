import { describe, expect, it } from "vitest";
import { buildSelfTest, criticalProblems, sameReport, type Probe } from "../src/renderer/selfTest";

const healthy = (): Probe => ({
  webpack: true,
  dispatcher: true,
  interceptor: true,
  streamingStore: true,
  verify: true,
  engine: "connected",
  outputSourceId: "window:1:0",
  streamerModeStore: true,
  channelStores: true,
  mediaEngineSetters: 2,
  streamSound: true,
  muteSounds: true,
  domGroups: new Map([
    ["dm_list", true],
    ["account_details", false],
  ]),
  uiChecks: [{ id: "ui:settings_mount", ok: false, critical: true, message: "Couldn't add Veil to Discord's settings." }],
});

describe("self-test", () => {
  it("is available when every critical check passes; DOM and UI misses are warnings", () => {
    const r = buildSelfTest(healthy());
    expect(criticalProblems(r)).toEqual([]);
    const ids = r.checks.map((c) => c.id);
    for (const id of ["webpack", "flux_dispatcher", "flux_interceptor", "stream_store", "stream_verify", "engine_connected", "output_source"]) {
      expect(r.checks.find((c) => c.id === id)?.critical, id).toBe(true);
    }
    expect(ids).toContain("dom:dm_list");
    expect(r.checks.find((c) => c.id === "dom:account_details")).toMatchObject({ ok: false, critical: false });
    // UI checks are never critical, whatever the UI said.
    expect(r.checks.find((c) => c.id === "ui:settings_mount")).toMatchObject({ ok: false, critical: false });
  });

  it("lists plain-English problems for critical failures", () => {
    const p = { ...healthy(), engine: "disconnected" as const, outputSourceId: null, interceptor: false };
    const problems = criticalProblems(buildSelfTest(p));
    expect(problems).toEqual([
      "Veil couldn't install its Go Live hook.",
      "The Veil engine isn't running.",
      "Veil's protected window isn't ready yet.",
    ]);
    expect(criticalProblems(buildSelfTest({ ...healthy(), engine: "engine_missing" }))[0]).toMatch(/installed/);
    expect(criticalProblems(buildSelfTest({ ...healthy(), engine: "off" }))[0]).toMatch(/turned off/);
  });

  it("a stream sound miss is only a warning", () => {
    const r = buildSelfTest({ ...healthy(), streamSound: false });
    expect(criticalProblems(r)).toEqual([]);
    expect(r.checks.find((c) => c.id === "stream_sound")).toMatchObject({ ok: false, critical: false });
    expect(buildSelfTest(healthy()).checks.find((c) => c.id === "stream_sound")).toMatchObject({ ok: true, critical: false });
  });

  it("a sound mute miss is only a warning", () => {
    const r = buildSelfTest({ ...healthy(), muteSounds: false });
    expect(criticalProblems(r)).toEqual([]);
    expect(r.checks.find((c) => c.id === "mute_sounds")).toMatchObject({ ok: false, critical: false });
  });

  it("compares reports", () => {
    const a = buildSelfTest(healthy());
    expect(sameReport(a, buildSelfTest(healthy()))).toBe(true);
    expect(sameReport(a, buildSelfTest({ ...healthy(), verify: false }))).toBe(false);
    expect(sameReport(null, a)).toBe(false);
  });
});
