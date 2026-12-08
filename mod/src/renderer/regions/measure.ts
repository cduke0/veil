// Find and measure the selector groups. Pure DOM reads: element rects only,
// never text. Rects are CSS pixels relative to the viewport (Discord's window
// is frameless, so that's its client area), rounded outward and padded a
// little: over-covering is allowed, under-covering is not.

import type { Category } from "@shared/config";
import type { DomRegion } from "@shared/protocol";
import type { GroupCondition, SelectorGroup } from "./selectors";

export interface RectLike {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MeasureContext {
  conditions: ReadonlySet<GroupCondition>;
  viewport: { w: number; h: number };
  rectOf?: (el: Element) => RectLike;
  /** CSS px added on every side. */
  pad?: number;
  /** Category for `when: "gated"` groups: the gate's kind (DMs or private channel). */
  gateCategory?: Category;
  /**
   * While gated, the URL shows a channel: if its chat area isn't found (a
   * selector broke after a Discord update), the whole window is covered.
   */
  gateFallback?: boolean;
}

/** The group whose absence means "the gated chat area can't be found". */
export const GATE_CHAT_GROUP = "dm_chat";
export const GATE_FALLBACK_KEY = "gate_fallback:0";

export const DEFAULT_PAD = 2;
const DEFAULT_MAX = 16;

function groupSelector(group: SelectorGroup): string {
  return group.selectors.join(", ");
}

function safeMatches(el: Element, selector: string): boolean {
  try {
    return el.matches(selector);
  } catch {
    return false;
  }
}

/** Slow path: one query per selector, skipping any this engine can't parse. */
function queryEach(root: ParentNode, group: SelectorGroup): Element[] {
  const found: Element[] = [];
  for (const sel of group.selectors) {
    try {
      found.push(...root.querySelectorAll(sel));
    } catch {
      // skip it
    }
  }
  return found;
}

/**
 * Every element of each group, deduplicated, without elements nested in
 * another match of the same group. One document traversal for all groups
 * (a combined selector list), then `matches` on the few hits to sort them.
 */
export function matchGroups(root: ParentNode, groups: readonly SelectorGroup[]): Map<string, Element[]> {
  const out = new Map<string, Element[]>();
  let union: Element[] | null = null;
  const combined = groups.map(groupSelector).filter((s) => s.length > 0).join(", ");
  if (combined) {
    try {
      union = [...root.querySelectorAll(combined)];
    } catch {
      union = null; // an unparsable selector somewhere: per-selector fallback
    }
  } else {
    union = [];
  }
  for (const group of groups) {
    const sel = groupSelector(group);
    const found = new Set<Element>(union ? union.filter((el) => sel.length > 0 && safeMatches(el, sel)) : queryEach(root, group));
    if (group.probe) {
      try {
        for (const el of group.probe(root)) found.add(el);
      } catch {
        // ignore
      }
    }
    const all = [...found];
    out.set(
      group.id,
      all.filter((el) => !all.some((other) => other !== el && other.contains(el))),
    );
  }
  return out;
}

export function matchGroup(root: ParentNode, group: SelectorGroup): Element[] {
  return matchGroups(root, [group]).get(group.id) ?? [];
}

export function clipRect(r: RectLike, pad: number, vw: number, vh: number): { x: number; y: number; w: number; h: number } | null {
  if (![r.x, r.y, r.width, r.height].every(Number.isFinite)) return null;
  if (r.width <= 0 || r.height <= 0) return null;
  const x0 = Math.max(0, Math.floor(r.x - pad));
  const y0 = Math.max(0, Math.floor(r.y - pad));
  const x1 = Math.min(vw, Math.ceil(r.x + r.width + pad));
  const y1 = Math.min(vh, Math.ceil(r.y + r.height + pad));
  if (x1 <= x0 || y1 <= y0) return null;
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

export interface Measurement {
  regions: DomRegion[];
  /** Elements measured (for ResizeObserver). */
  elements: Element[];
  /** Group ids that matched at least one element. */
  matched: string[];
}

export function measureRegions(root: ParentNode, groups: readonly SelectorGroup[], ctx: MeasureContext): Measurement {
  const rectOf = ctx.rectOf ?? ((el: Element) => el.getBoundingClientRect());
  const pad = ctx.pad ?? DEFAULT_PAD;
  const regions: DomRegion[] = [];
  const elements: Element[] = [];
  const matched: string[] = [];
  const active = groups.filter((g) => !g.when || ctx.conditions.has(g.when));
  const byGroup = matchGroups(root, active);
  const gated = ctx.conditions.has("gated");
  let chatFound = false;
  for (const group of active) {
    const els = byGroup.get(group.id) ?? [];
    if (els.length > 0) matched.push(group.id);
    const max = group.max ?? DEFAULT_MAX;
    const category = group.when === "gated" && ctx.gateCategory ? ctx.gateCategory : group.category;
    let n = 0;
    for (const el of els) {
      let rect: RectLike;
      try {
        rect = rectOf(el);
      } catch {
        continue;
      }
      const r = clipRect(rect, pad, ctx.viewport.w, ctx.viewport.h);
      if (!r) continue;
      regions.push({ key: `${group.id}:${n}`, rect: r, category });
      elements.push(el);
      if (group.id === GATE_CHAT_GROUP) chatFound = true;
      if (++n >= max) break;
    }
  }
  if (gated && ctx.gateFallback && !chatFound && ctx.viewport.w > 0 && ctx.viewport.h > 0) {
    // Fail closed: the gated channel is on screen but Veil can't find it.
    regions.push({
      key: GATE_FALLBACK_KEY,
      rect: { x: 0, y: 0, w: Math.ceil(ctx.viewport.w), h: Math.ceil(ctx.viewport.h) },
      category: ctx.gateCategory ?? "discord_dms",
    });
  }
  return { regions, elements, matched };
}

/** Which groups resolve right now (self-test; does not need the conditions). */
export function resolvedGroups(root: ParentNode, groups: readonly SelectorGroup[]): Map<string, boolean> {
  const out = new Map<string, boolean>();
  for (const [id, els] of matchGroups(root, groups)) out.set(id, els.length > 0);
  return out;
}

/** A DM or group DM is open, judged from the URL (fallback when stores are missing). */
export function isDmRoute(pathname: string): boolean {
  return /^\/channels\/@me\/\d+/.test(pathname);
}

/** The category the gate's regions use for a kind. */
export function gateCategory(kind: "dm" | "group_dm" | "private_channel"): Category {
  return kind === "private_channel" ? "discord_private_channel" : "discord_dms";
}
