// Element classes the text walk cares about. Names are `localName`s, which
// are lower case for HTML in both HTML and XHTML documents.

import { LIMITS } from "../shared/protocol";

/** Elements that start a new block of text. */
export const BLOCK_TAGS = new Set([
  "html", "body", "p", "div", "li", "ul", "ol", "dl", "dt", "dd", "table", "caption", "thead", "tbody",
  "tfoot", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "section",
  "article", "header", "footer", "nav", "aside", "main", "form", "fieldset", "legend", "figure",
  "figcaption", "label", "button", "option", "summary", "details", "address", "hgroup", "dialog",
  "menu", "center", "search", "hr",
]);

/** Never walked for text: not rendered, or read some other way (fields, media). */
export const SKIP_TAGS = new Set([
  "script", "style", "noscript", "template", "textarea", "select", "head", "title", "meta", "link",
  "iframe", "frame", "frameset", "object", "embed", "canvas", "svg", "video", "audio", "img", "picture",
]);

/** Text under these is never page text (for before/after context). */
export const NON_TEXT_PARENTS = new Set(["script", "style", "noscript", "template", "title"]);

/** `<input>` types whose value is text worth scanning. */
export const TEXT_INPUT_TYPES = new Set(["text", "email", "tel", "search", "url", "number"]);

/** `<input>` types that show their value as a button label. */
export const BUTTON_INPUT_TYPES = new Set(["button", "submit", "reset"]);

/** Built-in elements attachShadow() accepts; custom elements (a "-" in the name) can have one too. */
const SHADOW_HOSTS = new Set([
  "article", "aside", "blockquote", "body", "div", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header",
  "main", "nav", "p", "section", "span",
]);

export function canHostShadow(el: Element): boolean {
  return SHADOW_HOSTS.has(el.localName) || el.localName.includes("-");
}

export const MEDIA_SELECTOR = "img, picture, video, canvas, iframe, frame, embed, object, svg";

export function isBlock(el: Element): boolean {
  return BLOCK_TAGS.has(el.localName);
}

/** False when it renders nothing (display: none, unslotted, ...). Unknown means rendered. */
export function isRendered(el: Element): boolean {
  if (typeof el.checkVisibility !== "function" || el.checkVisibility()) return true;
  // display: contents has no box of its own, but its children render.
  return el.ownerDocument.defaultView?.getComputedStyle(el).display === "contents";
}

export function isShadowRoot(node: Node): node is ShadowRoot {
  return node.nodeType === Node.DOCUMENT_FRAGMENT_NODE && "host" in node;
}

/** The parent in the composed tree: a shadow root leads to its host. */
export function composedParent(node: Node): Node | null {
  return isShadowRoot(node) ? node.host : node.parentNode;
}

/** The value or label text an element-backed block shows, capped to one block. */
export function fieldText(el: Element): string {
  let text = "";
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    text = el.value;
  } else if (el instanceof HTMLSelectElement) {
    text = Array.from(el.selectedOptions, (o) => o.text).join("\n");
  }
  return capUnits(text, LIMITS.maxBlockUnits);
}

/** The first `max` UTF-16 units, never ending inside a surrogate pair. */
export function capUnits(s: string, max: number): string {
  if (s.length <= max) return s;
  const end = isHighSurrogate(s.charCodeAt(max - 1)) ? max - 1 : max;
  return s.slice(0, end);
}

/** The last `max` UTF-16 units, never starting inside a surrogate pair. */
export function tailUnits(s: string, max: number): string {
  if (s.length <= max) return s;
  let start = s.length - max;
  if (isLowSurrogate(s.charCodeAt(start))) start++;
  return s.slice(start);
}

export function isHighSurrogate(code: number): boolean {
  return code >= 0xd800 && code <= 0xdbff;
}

export function isLowSurrogate(code: number): boolean {
  return code >= 0xdc00 && code <= 0xdfff;
}

/** Lone surrogates become U+FFFD (same length, so offsets still line up). */
export function wellFormed(s: string): string {
  const f = (s as { toWellFormed?: () => string }).toWellFormed;
  if (typeof f === "function") return f.call(s);
  return s.replace(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/g, "�");
}
