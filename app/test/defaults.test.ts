import { describe, expect, it } from "vitest";
import { fillDefaults } from "@/store/defaults";

describe("fillDefaults", () => {
  const defaults = {
    words: ["a"],
    on: true,
    key: "x" as string | null,
    nested: { level: 2, deeper: { flag: false } },
  };

  it("adds what's missing at any depth", () => {
    expect(fillDefaults({ nested: { deeper: {} } }, defaults)).toEqual(defaults);
    expect(fillDefaults(undefined, defaults)).toEqual(defaults);
  });

  it("keeps what is there, lists, nulls and falsy values included", () => {
    const value = { words: [], on: false, key: null, nested: { level: 0, deeper: { flag: true } } };
    expect(fillDefaults(value, defaults)).toEqual(value);
  });

  it("keeps fields the defaults don't know", () => {
    expect(fillDefaults({ extra: 1 }, defaults)).toEqual({ ...defaults, extra: 1 });
  });

  it("doesn't touch the defaults it was given", () => {
    const before = structuredClone(defaults);
    const out = fillDefaults({}, defaults);
    out.nested.level = 9;
    out.words.push("b");
    expect(defaults).toEqual(before);
  });
});
