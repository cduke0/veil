import { describe, expect, it } from "vitest";
import { Media, generatesText, hasPicture } from "../src/content/media";

describe("generated content", () => {
  it("counts text, attributes and pictures, not glyphs, quotes or counters", () => {
    expect(generatesText(undefined)).toBe(false);
    expect(generatesText("none")).toBe(false);
    expect(generatesText("normal")).toBe(false);
    expect(generatesText('"*"')).toBe(false);
    expect(generatesText('"•"')).toBe(false);
    expect(generatesText('""')).toBe(false);
    expect(generatesText("open-quote")).toBe(false);
    expect(generatesText('counter(item) ". "')).toBe(false);
    expect(generatesText('"ab"')).toBe(false);
    expect(generatesText('"Reach me at visitor@example.com"')).toBe(true);
    expect(generatesText("attr(data-tooltip)")).toBe(true);
    expect(generatesText('url("card.png")')).toBe(true);
  });

  it("tells pictures from gradients", () => {
    expect(hasPicture("none")).toBe(false);
    expect(hasPicture("linear-gradient(red, blue)")).toBe(false);
    expect(hasPicture("repeating-radial-gradient(red, blue)")).toBe(false);
    expect(hasPicture('url("a.png")')).toBe(true);
    expect(hasPicture('linear-gradient(red, blue), url("a.png")')).toBe(true);
    expect(hasPicture('image-set("a.png" 1x)')).toBe(true);
  });
});

describe("media", () => {
  function styles(map: Map<string, Partial<CSSStyleDeclaration>>) {
    return (el: Element, pseudo?: string) => {
      const s = map.get(`${el.id}${pseudo ?? ""}`) ?? {};
      return {
        backgroundImage: "none",
        content: "none",
        getPropertyValue: () => "",
        ...s,
      } as unknown as CSSStyleDeclaration;
    };
  }

  it("reports an element whose ::before or ::after draws text, at any size", () => {
    document.body.innerHTML = `<span id="a">x</span><span id="b">y</span>`;
    const a = document.getElementById("a") as Element;
    const b = document.getElementById("b") as Element;
    a.getBoundingClientRect = () => new DOMRect(10, 10, 12, 12);
    b.getBoundingClientRect = () => new DOMRect(50, 10, 12, 12);
    const map = new Map<string, Partial<CSSStyleDeclaration>>([["a::after", { content: "attr(data-email)" }]]);
    const media = new Media(styles(map));
    media.check(a);
    media.check(b);
    media.classify(10, () => true);
    expect(media.measure([document], 800, 600).rects).toEqual([{ x: 10, y: 10, w: 12, h: 12 }]);

    // Hovered: b's ::before shows text now. Checked again when asked.
    map.set("b::before", { content: '"visitor@example.com"' });
    media.check(b);
    media.classify(10, () => true);
    expect(media.generatedCount).toBe(1);
    media.check(b, true);
    media.check(b, true);
    expect(media.unchecked).toBe(1);
    media.classify(10, () => true);
    expect(media.generatedCount).toBe(2);
    document.body.innerHTML = "";
  });
});
