// Discord's light or dark theme, sent with discord.regions so labels and
// blocks on a protected stream can match it (style.matchTheme). Read from
// Discord's global theme classes on <html> or <body> ("theme-light",
// "theme-dark", "theme-darker", "theme-midnight"), else from the page's
// background colour. Pure DOM reads; null when it can't tell.

import type { ColorScheme } from "@shared/config";

const LIGHT = new Set(["theme-light"]);
const DARK = new Set(["theme-dark", "theme-darker", "theme-midnight"]);

function fromClasses(el: Element | null | undefined): ColorScheme | null {
  if (!el) return null;
  for (const c of Array.from(el.classList)) {
    if (LIGHT.has(c)) return "light";
    if (DARK.has(c)) return "dark";
  }
  return null;
}

/** "rgb(r, g, b)" / "rgba(r, g, b, a)" -> light or dark; null when unknown or see-through. */
export function schemeOfColor(css: string): ColorScheme | null {
  const m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+%?))?\s*\)$/i.exec(css.trim());
  if (!m) return null;
  const alpha = m[4] === undefined ? 1 : m[4].endsWith("%") ? parseFloat(m[4]) / 100 : parseFloat(m[4]);
  if (!(alpha > 0.5)) return null;
  const [r, g, b] = [m[1], m[2], m[3]].map((v) => Number(v) / 255) as [number, number, number];
  const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luma > 0.5 ? "light" : "dark";
}

export function readTheme(doc: Document = document): ColorScheme | null {
  try {
    const byClass = fromClasses(doc.documentElement) ?? fromClasses(doc.body);
    if (byClass) return byClass;
    const view = doc.defaultView;
    if (!view || !doc.body) return null;
    return schemeOfColor(view.getComputedStyle(doc.body).backgroundColor);
  } catch {
    return null;
  }
}
