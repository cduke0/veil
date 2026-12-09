// What the extension can't read, reported as `media` for OCR: pictures,
// video, canvases, frames, plugins, SVG, elements with a CSS background
// picture, and elements whose ::before / ::after draw text or a picture
// (CSS `content`, which isn't in the DOM). Which elements have those is
// learned once per element (computed-style reads), a bounded number at a
// time, and again when the element's class or style changes or the pointer
// or focus moves onto it (:hover can change them).

import { LIMITS, type CssRect } from "../shared/protocol";
import { MEDIA_SELECTOR } from "./dom";
import { clipToViewport, type Box } from "./measure";

/**
 * Pictures smaller than this both ways are icons and left out. One side
 * is enough to hold a line of text (a 300 x 20 picture of an address).
 */
export const MIN_MEDIA = 32;

/** A CSS background or mask value with a picture in it (not just gradients). */
export function hasPicture(value: string | undefined): boolean {
  return !!value && /(?:^|[^-\w])(?:url|image|image-set|-webkit-image-set|cross-fade|-webkit-cross-fade|element|paint)\(/i.test(value);
}

/**
 * A computed `content` that draws something the extension can't read:
 * a picture, an attribute's value, or text with at least three letters or
 * digits (icon-font glyphs, quotes and list counters don't count).
 */
export function generatesText(content: string | undefined): boolean {
  if (!content || content === "none" || content === "normal") return false;
  if (/(?:^|[^-\w])(?:url|attr|image-set|-webkit-image-set)\(/i.test(content)) return true;
  const rest = content
    .replace(/\bcounters?\([^)]*\)/gi, "")
    .replace(/\b(?:no-)?(?:open|close)-quote\b/gi, "");
  let n = 0;
  for (const ch of rest) {
    const c = ch.codePointAt(0) ?? 0;
    if (c >= 0xe000 && c <= 0xf8ff) continue;
    if (/[\p{L}\p{N}]/u.test(ch) && ++n >= 3) return true;
  }
  return false;
}
/** Computed-style reads per measure pass. */
export const STYLE_CHECKS_PER_PASS = 400;

export interface MediaResult {
  rects: CssRect[];
  /** On screen, before the limit. */
  visible: number;
  /** Media elements in the page at all (so scrolling may bring some in). */
  total: number;
}

export class Media {
  private queue: Element[] = [];
  private head = 0;
  private queued = new WeakSet<Element>();
  /** In `queue`, not classified yet. */
  private waiting = new Set<Element>();
  private backgrounds = new Set<Element>();
  private generated = new Set<Element>();

  constructor(private readonly style: (el: Element, pseudo?: string) => CSSStyleDeclaration) {}

  /** Elements whose background image isn't known yet. */
  get unchecked(): number {
    return this.queue.length - this.head;
  }

  get backgroundCount(): number {
    return this.backgrounds.size;
  }

  get generatedCount(): number {
    return this.generated.size;
  }

  /** Learn `el`'s background picture and generated content (again, after something changed). */
  check(el: Element, again = false): void {
    if (this.waiting.has(el) || (this.queued.has(el) && !again)) return;
    this.queued.add(el);
    this.waiting.add(el);
    this.queue.push(el);
  }

  /** Read queued computed styles until `max` are done or `more()` says stop. */
  classify(max: number, more: () => boolean): void {
    for (let i = 0; i < max && this.head < this.queue.length && more(); i++) {
      const el = this.queue[this.head++] as Element;
      if (this.head === this.queue.length) {
        this.queue = [];
        this.head = 0;
      }
      this.waiting.delete(el);
      if (!el.isConnected) {
        this.backgrounds.delete(el);
        this.generated.delete(el);
        continue;
      }
      const s = this.style(el);
      if (hasPicture(s.backgroundImage) || hasPicture(s.getPropertyValue("mask-image"))) this.backgrounds.add(el);
      else this.backgrounds.delete(el);
      if (generatesText(this.style(el, "::before").content) || generatesText(this.style(el, "::after").content)) {
        this.generated.add(el);
      } else {
        this.generated.delete(el);
      }
    }
  }

  /** Media on screen; `view` maps client rects to what the viewport shows (pinch zoom). */
  measure(
    roots: Iterable<Document | ShadowRoot>,
    vw: number,
    vh: number,
    view: (b: Box) => Box = (b) => b,
  ): MediaResult {
    const rects: CssRect[] = [];
    let visible = 0;
    let total = 0;
    const add = (r: DOMRect) => {
      const box = view({ left: r.left, top: r.top, right: r.right, bottom: r.bottom });
      const clipped = clipToViewport(box, vw, vh);
      if (!clipped) return;
      visible++;
      if (rects.length < LIMITS.maxMedia) rects.push(clipped);
    };
    for (const root of roots) {
      for (const el of Array.from(root.querySelectorAll(MEDIA_SELECTOR))) {
        const parent = el.parentElement;
        if (el.localName === "img" && parent?.localName === "picture") continue;
        if (el.localName === "svg" && parent?.closest("svg")) continue;
        total++;
        const r = el.getBoundingClientRect();
        if (bigEnough(r)) add(r);
      }
    }
    for (const el of this.backgrounds) {
      if (!el.isConnected) {
        this.backgrounds.delete(el);
        continue;
      }
      total++;
      const r = el.getBoundingClientRect();
      if (bigEnough(r)) add(r);
    }
    // Text can be small: any size (the element's box; that's where its
    // ::before and ::after nearly always are).
    for (const el of this.generated) {
      if (!el.isConnected) {
        this.generated.delete(el);
        continue;
      }
      total++;
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) add(r);
    }
    return { rects, visible, total };
  }
}

function bigEnough(r: DOMRect): boolean {
  return r.width > 0 && r.height > 0 && (r.width >= MIN_MEDIA || r.height >= MIN_MEDIA);
}
