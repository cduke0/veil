import type { BrowserKind } from "../shared/protocol";

export interface BrowserHints {
  /** navigator.userAgentData.brands, when there is one. */
  brands?: readonly { brand: string }[];
  userAgent: string;
  /** Brave exposes navigator.brave. */
  braveApi?: boolean;
}

const BY_BRAND: [RegExp, BrowserKind][] = [
  [/^microsoft edge$/i, "edge"],
  [/^opera/i, "opera"],
  [/^brave/i, "brave"],
  [/^vivaldi$/i, "vivaldi"],
  [/^google chrome$/i, "chrome"],
];

const BY_UA: [RegExp, BrowserKind][] = [
  [/\bEdg(e|A|iOS)?\//, "edge"],
  [/\bOPR\//, "opera"],
  [/\bVivaldi\//, "vivaldi"],
  [/\bBrave\b/, "brave"],
];

/** Which Chromium browser this is. Vendors that hide themselves read as Chrome. */
export function detectBrowser(h: BrowserHints): BrowserKind {
  const brands = (h.brands ?? []).map((b) => b.brand.trim());
  for (const [re, kind] of BY_BRAND) {
    if (brands.some((b) => re.test(b))) return kind;
  }
  for (const [re, kind] of BY_UA) {
    if (re.test(h.userAgent)) return kind;
  }
  if (h.braveApi) return "brave";
  if (brands.some((b) => /^chromium$/i.test(b))) return "chromium";
  if (/\bChrome\//.test(h.userAgent)) return "chrome";
  return "other";
}

interface NavigatorLike {
  userAgent: string;
  userAgentData?: { brands?: readonly { brand: string }[] };
  brave?: unknown;
}

export function currentBrowser(nav: NavigatorLike): BrowserKind {
  return detectBrowser({
    brands: nav.userAgentData?.brands,
    userAgent: nav.userAgent,
    braveApi: nav.brave !== undefined,
  });
}
