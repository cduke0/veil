import { describe, expect, it } from "vitest";
import { currentBrowser, detectBrowser } from "../src/background/browserKind";

const WIN = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko)";
const CHROME_UA = `${WIN} Chrome/131.0.0.0 Safari/537.36`;

const brands = (...names: string[]) => names.map((brand) => ({ brand }));

describe("detectBrowser", () => {
  it("reads the brand list first", () => {
    expect(detectBrowser({ brands: brands("Microsoft Edge", "Chromium", "Not_A Brand"), userAgent: CHROME_UA })).toBe(
      "edge",
    );
    expect(detectBrowser({ brands: brands("Google Chrome", "Chromium", "Not_A Brand"), userAgent: CHROME_UA })).toBe(
      "chrome",
    );
    expect(detectBrowser({ brands: brands("Brave", "Chromium", "Not_A Brand"), userAgent: CHROME_UA })).toBe("brave");
    expect(detectBrowser({ brands: brands("Opera", "Chromium", "Not_A Brand"), userAgent: CHROME_UA })).toBe("opera");
    expect(detectBrowser({ brands: brands("Opera GX", "Chromium"), userAgent: CHROME_UA })).toBe("opera");
    expect(detectBrowser({ brands: brands("Vivaldi", "Chromium"), userAgent: CHROME_UA })).toBe("vivaldi");
  });

  it("falls back to user agent tokens", () => {
    expect(detectBrowser({ userAgent: `${CHROME_UA} Edg/131.0.0.0` })).toBe("edge");
    expect(detectBrowser({ userAgent: `${CHROME_UA} OPR/115.0.0.0` })).toBe("opera");
    expect(detectBrowser({ userAgent: `${CHROME_UA} Vivaldi/7.0` })).toBe("vivaldi");
    expect(detectBrowser({ userAgent: CHROME_UA })).toBe("chrome");
  });

  it("knows Brave by its API when it hides", () => {
    expect(detectBrowser({ brands: brands("Chromium", "Not_A Brand"), userAgent: CHROME_UA, braveApi: true })).toBe(
      "brave",
    );
  });

  it("tells plain Chromium and other browsers apart", () => {
    expect(detectBrowser({ brands: brands("Chromium", "Not_A Brand"), userAgent: CHROME_UA })).toBe("chromium");
    expect(detectBrowser({ userAgent: `${WIN} Firefox/133.0` })).toBe("other");
  });

  it("reads a navigator", () => {
    expect(currentBrowser({ userAgent: CHROME_UA, userAgentData: { brands: brands("Microsoft Edge") } })).toBe("edge");
    expect(currentBrowser({ userAgent: CHROME_UA, brave: {} })).toBe("brave");
  });
});
