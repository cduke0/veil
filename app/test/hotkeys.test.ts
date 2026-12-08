import { describe, expect, it } from "vitest";
import { defaultConfig } from "@shared/config";
import {
  formatHotkey,
  hotkeyIssues,
  hotkeyParts,
  normalizeHotkey,
  parseHotkey,
  recordKey,
  type KeyLike,
} from "@/lib/hotkeys";

function key(code: string, key: string, mods: Partial<Pick<KeyLike, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">> = {}): KeyLike {
  return { code, key, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods };
}

describe("parseHotkey / formatHotkey", () => {
  it("parses the default hotkeys", () => {
    // Protection off, spotlight and reveal start unbound.
    for (const v of Object.values(defaultConfig().hotkeys).filter((v) => v !== "")) {
      const h = parseHotkey(v);
      expect(h).not.toBeNull();
      expect(formatHotkey(h!)).toBe(v);
    }
  });

  it("leaves the newer live controls unbound by default", () => {
    const hk = defaultConfig().hotkeys;
    expect([hk.protectionOff, hk.spotlight, hk.reveal]).toEqual(["", "", ""]);
  });

  it("normalises case, spacing, aliases and modifier order", () => {
    expect(normalizeHotkey("shift + ctrl + f12")).toBe("Ctrl+Shift+F12");
    expect(normalizeHotkey("Control+Alt+k")).toBe("Ctrl+Alt+K");
    expect(normalizeHotkey("win+shift+s")).toBe("Shift+Win+S");
    expect(normalizeHotkey("ctrl+numpad5")).toBe("Ctrl+Numpad5");
    expect(normalizeHotkey("ctrl+num5")).toBe("Ctrl+Numpad5");
    expect(normalizeHotkey("alt+pgup")).toBe("Alt+PageUp");
    expect(normalizeHotkey("ctrl+arrowup")).toBe("Ctrl+Up");
  });

  it("rejects nonsense", () => {
    expect(parseHotkey("")).toBeNull();
    expect(parseHotkey("Ctrl+")).toBeNull();
    expect(parseHotkey("Ctrl+Shift")).toBeNull();
    expect(parseHotkey("Ctrl+A+B")).toBeNull();
    expect(parseHotkey("Ctrl+F25")).toBeNull();
    expect(parseHotkey("Hyper+K")).toBeNull();
    expect(normalizeHotkey("Ctrl+Banana")).toBe("");
  });

  it("splits into keycaps", () => {
    expect(hotkeyParts("Ctrl+Shift+F12")).toEqual(["Ctrl", "Shift", "F12"]);
    expect(hotkeyParts("")).toEqual([]);
  });
});

describe("recordKey", () => {
  it("waits while only modifiers are held", () => {
    expect(recordKey(key("ControlLeft", "Control", { ctrlKey: true }))).toEqual({ kind: "pending", mods: ["Ctrl"] });
    expect(recordKey(key("ShiftLeft", "Shift", { ctrlKey: true, shiftKey: true }))).toEqual({
      kind: "pending",
      mods: ["Ctrl", "Shift"],
    });
  });

  it("records a full combination from the physical key", () => {
    expect(recordKey(key("F12", "F12", { ctrlKey: true, shiftKey: true }))).toEqual({ kind: "done", value: "Ctrl+Shift+F12" });
    // Shifted symbols still map to the physical key.
    expect(recordKey(key("Digit1", "!", { ctrlKey: true, shiftKey: true }))).toEqual({ kind: "done", value: "Ctrl+Shift+1" });
    expect(recordKey(key("KeyP", "π", { altKey: true }))).toEqual({ kind: "done", value: "Alt+P" });
    expect(recordKey(key("Numpad7", "7", { ctrlKey: true }))).toEqual({ kind: "done", value: "Ctrl+Numpad7" });
  });

  it("allows F-keys alone but not typing keys", () => {
    expect(recordKey(key("F9", "F9"))).toEqual({ kind: "done", value: "F9" });
    expect(recordKey(key("PrintScreen", "PrintScreen"))).toEqual({ kind: "done", value: "PrintScreen" });
    expect(recordKey(key("KeyK", "k")).kind).toBe("invalid");
    expect(recordKey(key("KeyK", "K", { shiftKey: true })).kind).toBe("invalid");
  });

  it("uses Escape to cancel and Backspace/Delete to clear", () => {
    expect(recordKey(key("Escape", "Escape"))).toEqual({ kind: "cancel" });
    expect(recordKey(key("Backspace", "Backspace"))).toEqual({ kind: "clear" });
    expect(recordKey(key("Delete", "Delete"))).toEqual({ kind: "clear" });
    // With a modifier, Delete is a real hotkey.
    expect(recordKey(key("Delete", "Delete", { ctrlKey: true, altKey: true }))).toEqual({ kind: "done", value: "Ctrl+Alt+Delete" });
  });
});

describe("hotkeyIssues", () => {
  it("is clean for the defaults", () => {
    const issues = hotkeyIssues(defaultConfig().hotkeys);
    expect(Object.values(issues).flat()).toEqual([]);
  });

  it("flags duplicates on both actions", () => {
    const hk = { ...defaultConfig().hotkeys, pause: "ctrl+shift+F12" };
    const issues = hotkeyIssues(hk);
    expect(issues.panic[0]?.message).toMatch(/Pause screen/);
    expect(issues.pause[0]?.message).toMatch(/Panic/);
  });

  it("flags Windows-reserved combos and common clashes", () => {
    const hk = { ...defaultConfig().hotkeys, pause: "Alt+F4", preview: "Ctrl+Shift+M", highlights: "Ctrl+C" };
    const issues = hotkeyIssues(hk);
    expect(issues.pause[0]).toEqual({ level: "error", message: "Windows already uses this one." });
    expect(issues.preview[0]?.message).toMatch(/Discord/);
    expect(issues.highlights[0]?.level).toBe("warn");
  });

  it("warns when there is no panic key", () => {
    const issues = hotkeyIssues({ ...defaultConfig().hotkeys, panic: "" });
    expect(issues.panic[0]?.level).toBe("warn");
  });

  it("surfaces engine registration failures from health checks", () => {
    const issues = hotkeyIssues(defaultConfig().hotkeys, {
      ok: false,
      checks: [{ id: "hotkey.pick_hide", ok: false, critical: false, message: "Another app already uses this hotkey." }],
    });
    expect(issues.pickHide).toEqual([{ level: "error", message: "Another app already uses this hotkey." }]);
  });
});
