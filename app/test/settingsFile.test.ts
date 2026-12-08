import { describe, expect, it } from "vitest";
import { exportFileName, formatWait, pinInput, summarizeImport, validPin } from "@/lib/settingsFile";

describe("settings file helpers", () => {
  it("summarizes an import preview by section", () => {
    const lines = summarizeImport({
      formatVersion: 1,
      newer: false,
      changes: [
        { key: "strictness", before: null, after: null },
        { key: "personalWords", before: 1, after: 3 },
        { key: "style.kind" },
        { key: "style.color" },
        { key: "futureSection.x" },
      ],
      skipped: [],
    });
    expect(lines).toEqual([
      { section: "strictness", label: "Strictness", detail: null },
      { section: "personalWords", label: "Your personal words", detail: "1 → 3" },
      { section: "style", label: "How hidden things look", detail: "2 settings" },
      { section: "futureSection", label: "futureSection", detail: null },
    ]);
  });

  it("names exports by date", () => {
    expect(exportFileName(new Date(2026, 11, 6))).toBe("veil-settings-2026-12-06.json");
  });

  it("keeps PINs to 4-12 digits", () => {
    expect(validPin("1234")).toBe(true);
    expect(validPin("123")).toBe(false);
    expect(validPin("1234567890123")).toBe(false);
    expect(validPin("12a4")).toBe(false);
    expect(pinInput(" 12-34 5x6789012345")).toBe("123456789012");
  });

  it("says how long to wait", () => {
    expect(formatWait(400)).toBe("1 s");
    expect(formatWait(30_000)).toBe("30 s");
    expect(formatWait(120_000)).toBe("2 min");
    expect(formatWait(3_600_000)).toBe("1 h");
  });
});
