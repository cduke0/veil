import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { VAULT_MAX_CHARS, VAULT_MAX_ENTRIES } from "@shared/protocol";
import { MockEngine } from "@/engine/mock";
import { PAGE_IDS } from "@/engine/types";
import { CATEGORY_COPY } from "@/lib/copy";
import { NAV, PAGE_ORDER } from "@/lib/nav";
import { charCount, entryTitle, formatAdded, LENGTH_COPY, MATCHING_COPY, prepareValue, STATUS_COPY, STORAGE_NOTES, VaultModel } from "@/lib/vault";

// Made-up values only.
const VALUE = "fake-vault-Tr0ub4dor&3x";

let engine: MockEngine;
let model: VaultModel;

beforeEach(async () => {
  vi.useFakeTimers();
  engine = new MockEngine({ latencyMs: 0, connectDelayMs: 5 });
  const t = engine.transport();
  model = new VaultModel((method, params) => t.call(method, params));
  await vi.advanceTimersByTimeAsync(5);
});

afterEach(() => {
  engine.dispose();
  vi.useRealTimers();
});

describe("the value form", () => {
  it("checks values the way the engine does", () => {
    expect(prepareValue("  \n").error).toMatch(/Paste or type/);
    expect(prepareValue("abc12").error).toMatch(/at least 6 characters/);
    expect(prepareValue("x".repeat(VAULT_MAX_CHARS + 1)).error).toMatch(/4,096/);
    // A pasted line break is dropped.
    expect(prepareValue(`${VALUE}\r\n`)).toEqual({ value: VALUE, error: null, note: null });
    // Short values: allowed, with a note.
    const short = prepareValue("fake42");
    expect(short.error).toBeNull();
    expect(short.note).toMatch(/stand alone/);
    // Characters, not UTF-16 units.
    expect(charCount("🔑🔑🔑")).toBe(3);
    expect(prepareValue("🔑🔑🔑🔑🔑").error).toMatch(/too short/i);
  });

  it("words dates, titles and states", () => {
    const now = new Date(2026, 11, 6, 15, 0).getTime();
    expect(formatAdded(now - 60_000, now)).toBe("Added today");
    expect(formatAdded(new Date(2026, 11, 5, 23, 0).getTime(), now)).toBe("Added yesterday");
    expect(formatAdded(new Date(2026, 2, 3, 9, 0).getTime(), now)).toBe("Added 3 Mar 2026");
    expect(entryTitle({ label: "  " })).toBe("Untitled secret");
    expect(entryTitle({ label: "Bank" })).toBe("Bank");
    expect(Object.keys(LENGTH_COPY)).toEqual(["short", "medium", "long"]);
    expect(Object.keys(MATCHING_COPY)).toEqual(["full", "whole_word", "exact_only"]);
    expect(Object.keys(STATUS_COPY)).toEqual(["locked", "damaged", "unavailable"]);
    expect(STORAGE_NOTES.join(" ")).toMatch(/only on this PC/);
    expect(CATEGORY_COPY.vault_secret.name).toBeTruthy();
  });

  it("is a page of its own, right after Rules", () => {
    expect(PAGE_IDS).toContain("vault");
    expect(PAGE_ORDER.indexOf("vault")).toBe(PAGE_ORDER.indexOf("rules") + 1);
    expect(NAV.flatMap((s) => s.items).find((i) => i.id === "vault")?.label).toBe("Secrets vault");
  });
});

describe("the Vault page against the mock engine", () => {
  it("adds, lists and removes values, and never gets one back", async () => {
    await model.refresh();
    expect(model.state.listing).toEqual({ status: "ready", entries: [], maxEntries: VAULT_MAX_ENTRIES });

    const seen: string[] = [];
    model.subscribe(() => seen.push(JSON.stringify(model.state)));
    const added = await model.add("  Fake bank login ", `${VALUE}\n`);
    expect(added.ok).toBe(true);
    if (!added.ok) return;
    expect(added.entry).toMatchObject({ label: "Fake bank login", length: "medium", matching: "full" });
    expect(model.state.listing?.entries).toHaveLength(1);
    expect(model.state.busy).toBe(false);

    const short = await model.add("", "fake42");
    expect(short.ok && short.entry.matching).toBe("whole_word");
    const symbols = await model.add("", "@#%^&*()!");
    expect(symbols.ok && symbols.entry.matching).toBe("exact_only");

    // Nothing the page holds or saw holds a value.
    const everything = JSON.stringify([model.state, seen, await engine.transport().call("vault.list", {})]);
    for (const v of [VALUE, "Tr0ub4dor", "fake42", "@#%^&*()!"]) expect(everything).not.toContain(v);

    expect(await model.remove(added.entry.id)).toBeNull();
    expect(model.state.listing?.entries.map((e) => e.matching)).toEqual(["whole_word", "exact_only"]);
    expect(await model.remove(added.entry.id)).toMatch(/isn't in your vault/);
    expect(await model.clear()).toBeNull();
    expect(model.state.listing?.entries).toEqual([]);
  });

  it("explains what it won't save", async () => {
    await model.refresh();
    expect(await model.add("", "abc")).toEqual({ ok: false, error: expect.stringMatching(/at least 6/) });
    expect((await model.add("", VALUE)).ok).toBe(true);
    const dup = await model.add("again", ` ${VALUE} `);
    expect(dup).toEqual({ ok: false, error: "that value is already in your vault" });
    expect(model.state.listing?.entries).toHaveLength(1);
  });

  it("says when the vault can't be opened and starts over after Clear", async () => {
    await model.add("", VALUE);
    engine.debug.setVaultStatus("locked");
    await model.refresh();
    expect(model.state.listing).toMatchObject({ status: "locked", entries: [] });
    const refused = await model.add("", "fake-another-value");
    expect(refused).toEqual({ ok: false, error: expect.stringMatching(/couldn't be opened/) });
    expect(await model.clear()).toBeNull();
    expect(model.state.listing).toMatchObject({ status: "ready", entries: [] });
    expect((await model.add("", "fake-another-value")).ok).toBe(true);
  });

  it("reports an engine that isn't there", async () => {
    engine.debug.disconnect();
    await model.refresh();
    expect(model.state.loading).toBe(false);
    expect(model.state.error).toMatch(/isn't connected/);
    expect(model.state.listing).toBeNull();
  });
});
