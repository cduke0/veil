import { describe, expect, it } from "vitest";
import {
  ALWAYS_ON,
  applyOverlayPreset,
  CATEGORIES,
  CATEGORY_GROUP,
  CATEGORY_LABEL,
  categoryEnabled,
  DEFAULT_OFF,
  defaultConfig,
  defaultOverlay,
  GAME_CHECK_MS,
  highlightsStartOn,
  matchingOverlayPreset,
  OVERLAY_PRESETS,
  OVERLAY_RANGES,
  OVERLAY_STYLES,
  PERFORMANCE_LIMITS,
  styleFor,
} from "@shared/config";

describe("config mirror", () => {
  it("has a label and group for every category", () => {
    for (const c of CATEGORIES) {
      expect(CATEGORY_LABEL[c]).toBeTruthy();
      expect(CATEGORY_GROUP[c]).toBeTruthy();
    }
  });

  it("treats missing categories as on and always-on ones as on", () => {
    const cfg = defaultConfig();
    expect(categoryEnabled(cfg, "email")).toBe(true);
    cfg.categories.email = false;
    cfg.categories.manual = false;
    expect(categoryEnabled(cfg, "email")).toBe(false);
    expect(categoryEnabled(cfg, "manual")).toBe(true);
  });

  it("starts default-off categories off until switched on, like Category::on_by_default", () => {
    const cfg = defaultConfig();
    expect([...DEFAULT_OFF]).toEqual(["ssh_public_key"]);
    expect(categoryEnabled(cfg, "ssh_public_key")).toBe(false);
    expect(categoryEnabled(cfg, "recovery_code")).toBe(true);
    cfg.categories.ssh_public_key = true;
    expect(categoryEnabled(cfg, "ssh_public_key")).toBe(true);
  });

  it("puts the second detector pass in its groups, gaming included", () => {
    expect(CATEGORY_GROUP.recovery_code).toBe("logins_and_secrets");
    expect(CATEGORY_GROUP.crypto_wallet).toBe("money");
    expect(CATEGORY_GROUP.connection_string).toBe("coding");
    expect(CATEGORY_GROUP.game_server).toBe("gaming");
    expect(CATEGORY_GROUP.lobby_code).toBe("gaming");
    expect(CATEGORY_LABEL.windows_username).toBe("Username");
  });

  it("ends with vault_secret: always on, a login secret, labelled Secret (like category.rs)", () => {
    expect(CATEGORIES.at(-1)).toBe("vault_secret");
    expect(ALWAYS_ON.has("vault_secret")).toBe(true);
    expect(CATEGORY_GROUP.vault_secret).toBe("logins_and_secrets");
    expect(CATEGORY_LABEL.vault_secret).toBe("Secret");
    const cfg = defaultConfig();
    cfg.categories.vault_secret = false;
    expect(categoryEnabled(cfg, "vault_secret")).toBe(true);
  });
});

describe("style config mirror", () => {
  it("defaults like veil-core: one style for everything, no theme", () => {
    expect(defaultConfig().style).toEqual({
      kind: "blur",
      color: "#1e1f22",
      label: true,
      labelShowsType: true,
      blurStrength: 3,
      byType: {},
      matchTheme: false,
    });
  });

  it("picks each type's own style, else the default", () => {
    const s = { ...defaultConfig().style, byType: { password: "solid" as const, email: "pixelate" as const } };
    expect(styleFor(s, "password")).toBe("solid");
    expect(styleFor(s, "email")).toBe("pixelate");
    expect(styleFor(s, "phone")).toBe("blur");
  });
});

describe("performance config mirror", () => {
  it("defaults like veil-core and stays inside its limits", () => {
    const p = defaultConfig().performance;
    expect(p).toEqual({ maxFps: 60, motionCheckMs: 500, ocrThreads: 0 });
    expect(PERFORMANCE_LIMITS).toEqual({ maxFps: [10, 240], motionCheckMs: [0, 2000], ocrThreads: [0, 4] });
  });
});

describe("game config mirror", () => {
  it("defaults like veil-core: only the highlight pause is on", () => {
    expect(defaultConfig().game).toEqual({ mode: false, hideHighlights: true, skipMovingPictures: false });
    expect(GAME_CHECK_MS).toBe(2000);
  });
});

describe("overlay config mirror", () => {
  it("defaults to the Pins look coloured by kind, like veil-core", () => {
    const o = defaultOverlay();
    expect(o).toEqual({
      show: "always",
      style: "dots",
      colorMode: "by_group",
      color: "#56b4e9",
      opacity: 90,
      thickness: 2,
      roundness: 6,
      padding: 2,
      unverified: "dashed",
      labels: "icon",
      animation: "pulse",
      colorBlindSafe: false,
    });
    expect(matchingOverlayPreset(o)).toBe("pins");
    expect(defaultConfig().viewer.overlay).toEqual(o);
  });

  it("has one in-range preset per style that keeps colour and visibility", () => {
    const styles = new Set<string>();
    for (const p of OVERLAY_PRESETS) {
      const base = { ...defaultOverlay(), color: "#ff00ff", colorMode: "by_group" as const, show: "never" as const, colorBlindSafe: true };
      const o = applyOverlayPreset(base, p);
      expect(o.colorBlindSafe).toBe(true);
      expect(o.color).toBe("#ff00ff");
      expect(o.colorMode).toBe("by_group");
      expect(o.show).toBe("never");
      for (const [key, [lo, hi]] of Object.entries(OVERLAY_RANGES)) {
        const v = o[key as keyof typeof OVERLAY_RANGES];
        expect(v).toBeGreaterThanOrEqual(lo);
        expect(v).toBeLessThanOrEqual(hi);
      }
      expect(matchingOverlayPreset(o)).toBe(p);
      styles.add(o.style);
    }
    expect(styles.size).toBe(OVERLAY_STYLES.length);
    expect(matchingOverlayPreset({ ...defaultOverlay(), thickness: 7 })).toBeNull();
  });

  it("turns heads-up notes on by default, like the engine", () => {
    expect(defaultConfig().viewer.headsUp).toBe(true);
  });

  it("combines show with the older highlights switch like the engine", () => {
    const v = defaultConfig().viewer;
    expect(highlightsStartOn(v, false)).toBe(true);
    v.highlights = false;
    expect(highlightsStartOn(v, false)).toBe(false);
    expect(highlightsStartOn(v, true)).toBe(true);
    v.highlights = true;
    v.overlay.show = "practice_only";
    expect(highlightsStartOn(v, false)).toBe(false);
    expect(highlightsStartOn(v, true)).toBe(true);
    v.overlay.show = "never";
    expect(highlightsStartOn(v, true)).toBe(false);
  });
});
