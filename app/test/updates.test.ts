import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EngineState } from "@shared/protocol";
import { createMockHost, MOCK_NEXT_VERSION, type MockHost } from "@/engine/mockHost";
import type { UpdateErrorKind, UpdateStatus } from "@/engine/types";
import { UPDATE_COPY } from "@/lib/copy";
import { checkBusy, mayRestart, promptFor, updateLine } from "@/lib/updates";

const status = (patch: Partial<UpdateStatus> = {}): UpdateStatus => ({
  current: "0.1.0",
  supported: true,
  state: "idle",
  version: null,
  percent: null,
  error: null,
  checkedAt: null,
  ...patch,
});

describe("the status line", () => {
  it("says where the updater is", () => {
    expect(updateLine(status())).toBe("Not checked yet.");
    expect(updateLine(status({ state: "checking" }))).toBe("Checking…");
    expect(updateLine(status({ state: "downloading", version: "0.2.0", percent: 40 }))).toBe("Downloading Veil 0.2.0…");
    expect(updateLine(status({ state: "up_to_date" }))).toBe("Veil is up to date.");
    expect(updateLine(status({ state: "ready", version: "0.2.0" }))).toBe("Veil 0.2.0 is ready. It installs when you restart Veil.");
  });

  it("names a failure by its kind only", () => {
    const kinds: UpdateErrorKind[] = ["network", "server", "invalid", "untrusted", "too_large", "disk"];
    for (const kind of kinds) {
      const line = updateLine(status({ state: "failed", error: kind }));
      expect(line).toBe(`Couldn't check for updates: ${UPDATE_COPY.errors[kind]}.`);
    }
  });

  it("says when this copy doesn't update itself", () => {
    expect(updateLine(status({ supported: false, state: "ready", version: "9.9.9" }))).toBe(UPDATE_COPY.line.unsupported);
  });
});

describe("the rules", () => {
  it("restarts only while no stream or practice session runs", () => {
    expect(mayRestart("idle")).toBe(true);
    for (const s of ["practice", "starting", "live", "stopping"] as EngineState[]) expect(mayRestart(s)).toBe(false);
  });

  it("prompts once per ready version", () => {
    expect(promptFor(null, new Set())).toBeNull();
    expect(promptFor(status({ state: "downloading", version: "0.2.0" }), new Set())).toBeNull();
    expect(promptFor(status({ state: "ready", version: "0.2.0" }), new Set())).toBe("0.2.0");
    expect(promptFor(status({ state: "ready", version: "0.2.0" }), new Set(["0.2.0"]))).toBeNull();
    // A newer download asks again.
    expect(promptFor(status({ state: "ready", version: "0.3.0" }), new Set(["0.2.0"]))).toBe("0.3.0");
  });

  it("waits for a running check", () => {
    expect(checkBusy(status({ state: "checking" }))).toBe(true);
    expect(checkBusy(status({ state: "downloading" }))).toBe(true);
    expect(checkBusy(status({ state: "ready" }))).toBe(false);
    expect(checkBusy(null)).toBe(false);
  });
});

describe("the mock host's updater", () => {
  let engine: EngineState;
  let host: MockHost;
  let seen: UpdateStatus[];

  beforeEach(() => {
    vi.useFakeTimers();
    engine = "idle";
    host = createMockHost("onboarded", new URLSearchParams(), { engineState: () => engine });
    seen = [];
    host.updates.onStatus((s) => seen.push(s));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("finds nothing until a version is offered", async () => {
    expect((await host.updates.check()).state).toBe("checking");
    await vi.advanceTimersByTimeAsync(2000);
    expect((await host.updates.status()).state).toBe("up_to_date");
    await expect(host.updates.restart()).rejects.toMatchObject({ code: "not_ready" });
  });

  it("downloads an offered version and refuses to restart during a stream", async () => {
    host.debug.updateReady();
    await vi.advanceTimersByTimeAsync(2000);
    expect(seen.map((s) => s.state)).toEqual(["checking", "downloading", "downloading", "downloading", "downloading", "ready"]);
    expect(await host.updates.status()).toMatchObject({ state: "ready", version: MOCK_NEXT_VERSION });

    engine = "live";
    await expect(host.updates.restart()).rejects.toMatchObject({ code: "busy" });
    engine = "idle";
    const done = host.updates.restart();
    await vi.advanceTimersByTimeAsync(1000);
    await done;
    expect(await host.updates.status()).toMatchObject({ current: MOCK_NEXT_VERSION, state: "up_to_date", version: null });
  });

  it("fails a check with an error kind", async () => {
    host.debug.updateCheckFails();
    await vi.advanceTimersByTimeAsync(2000);
    expect(await host.updates.status()).toMatchObject({ state: "failed", error: "network" });
  });
});
