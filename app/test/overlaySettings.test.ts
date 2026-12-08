import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { defaultConfig, highlightsStartOn, type Config } from "@shared/config";
import { sceneAt } from "@/components/overlay/OverlayPreview";
import { OverlaySettings } from "@/pages/Highlights";
import { overlayVisibility, setOverlayPreset, setOverlayVisibility } from "@/store/configEdit";

/** The default config with one highlight colour instead of colours by kind. */
function singleColour(): Config {
  const c = defaultConfig();
  c.viewer.overlay.colorMode = "single";
  return c;
}

function render(config: Config): string {
  return renderToStaticMarkup(createElement(OverlaySettings, { config, update: () => {} }));
}

describe("overlay visibility", () => {
  it("is one choice over show and the older highlights switch", () => {
    const c = defaultConfig();
    expect(overlayVisibility(c)).toBe("always");
    c.viewer.highlights = false;
    expect(overlayVisibility(c)).toBe("practice_only");
    for (const v of ["always", "practice_only", "never"] as const) {
      setOverlayVisibility(c, v);
      expect(overlayVisibility(c)).toBe(v);
      expect(c.viewer.highlights).toBe(v === "always");
      // What the engine will do with it.
      expect(highlightsStartOn(c.viewer, false)).toBe(v === "always");
      expect(highlightsStartOn(c.viewer, true)).toBe(v !== "never");
    }
  });

  it("applies a preset without touching colour or visibility", () => {
    const c = defaultConfig();
    c.viewer.overlay.color = "#ff00ff";
    setOverlayVisibility(c, "never");
    setOverlayPreset(c, "pins");
    expect(c.viewer.overlay).toMatchObject({ style: "dots", labels: "icon", animation: "pulse", color: "#ff00ff", show: "never" });
  });
});

describe("Highlights settings", () => {
  it("labels every control", () => {
    const html = render(singleColour());
    for (const label of [
      "Show highlights",
      "Highlight looks",
      "Colour by",
      "Highlight colour",
      "Pick any colour",
      "Colour as hex",
      "Design",
      "Not checked yet",
      "Labels",
      "When something new is hidden",
    ]) {
      expect(html).toContain(`aria-label="${label}"`);
    }
    for (const slider of ["Opacity", "Thickness", "Corner roundness", "Padding"]) expect(html).toContain(slider);
    // The preview describes itself; the fake screen is hidden from screen readers.
    expect(html).toContain('role="img"');
    expect(html).toMatch(/Preview of your highlights/);
  });

  it("marks the matching preset and says Custom when none match", () => {
    const html = render(defaultConfig());
    expect(html).toMatch(/role="radio" aria-checked="true"[^>]*>.*?Pins/);
    expect(html).not.toContain(">Custom<");
    const c = defaultConfig();
    c.viewer.overlay.thickness = 7;
    const custom = render(c);
    expect(custom).toContain(">Custom<");
    // Only the presets: the Design choice has a "Pins" too.
    const start = custom.indexOf('aria-label="Highlight looks"');
    const looks = custom.slice(start, custom.indexOf('role="radiogroup"', start + 1));
    expect(looks).not.toMatch(/aria-checked="true"[^>]*>(?:(?!<\/button>).)*Pins/);
  });

  it("shows swatches for one colour and a legend by kind", () => {
    const one = render(singleColour());
    expect(one).toContain('aria-label="Sky"');
    expect(one).not.toContain('aria-label="Colours by kind of thing"');
    // The default colours by kind.
    const byKind = render(defaultConfig());
    expect(byKind).toContain('aria-label="Colours by kind of thing"');
    expect(byKind).toContain("Not checked yet");
    expect(byKind).not.toContain('aria-label="Sky"');
  });

  it("disables sliders a design doesn't use and explains why", () => {
    const c = defaultConfig();
    c.viewer.overlay.style = "underline";
    expect(render(c)).toContain("Underlines have no corners.");
    c.viewer.overlay.style = "blocks";
    expect(render(c)).toContain("Blocks has no lines.");
  });

  it("says when highlights are off", () => {
    const c = defaultConfig();
    setOverlayVisibility(c, "never");
    const html = render(c);
    expect(html).toContain("Highlights are off. Viewers are still protected.");
    expect(html).toContain("Preview: highlights are off.");
  });

  it("has a heads-up notes switch with a sample note", () => {
    const c = defaultConfig();
    expect(c.viewer.headsUp).toBe(true);
    const on = render(c);
    expect(on).toContain("Heads-up notes");
    expect(on).toContain('role="switch"');
    expect(on).toContain('aria-label="Example heads-up note: Your password manager is open. It&#x27;s hidden."');
    expect(on).toContain("A banking or payment page");
    c.viewer.headsUp = false;
    const off = render(c);
    expect(off).toContain("Veil still hides everything; it just doesn&#x27;t tell you.");
    expect(off).not.toContain("Example heads-up note");
  });
});

describe("preview scenario", () => {
  it("brings a notification in, checks an area, then lets the notification go", () => {
    expect(sceneAt(0)).toEqual({ toast: false, checked: false });
    expect(sceneAt(1500)).toEqual({ toast: true, checked: false });
    expect(sceneAt(3500)).toEqual({ toast: true, checked: true });
    expect(sceneAt(6000)).toEqual({ toast: false, checked: true });
    expect(sceneAt(7000)).toEqual(sceneAt(0));
  });
});
