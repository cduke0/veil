// The preview's paint model mirrors veil-capture's highlight_style.rs. These
// tests use the same numbers as the Rust tests so the two can't drift apart
// unnoticed.

import { describe, expect, it } from "vitest";
import { applyOverlayPreset, CATEGORIES, CATEGORY_GROUP, defaultOverlay, OVERLAY_PRESETS, OVERLAY_STYLES, type Category, type OverlayConfig, type OverlayStyle } from "@shared/config";
import {
  appear,
  AppearTracker,
  buildOps,
  CHECKING_COLOR,
  colorFor,
  contrastInk,
  drawOps,
  FADE_MS,
  iconGlyph,
  labelText,
  MARK_RADIUS,
  markFor,
  markOps,
  PULSE_MS,
  SAFE_GROUP_COLORS,
  resolveLook,
  type OpsContext,
  type PaintItem,
  type PaintOp,
  type RectF,
} from "@/lib/overlayStyle";

const BOUNDS: RectF = { left: 0, top: 0, right: 1920, bottom: 1080 };

/** The single-colour Classic look these tests start from (the default is Pins, by kind). */
function classicOverlay(): OverlayConfig {
  return applyOverlayPreset({ ...defaultOverlay(), colorMode: "single" }, "classic");
}

function look(style: OverlayStyle, patch: Partial<OverlayConfig> = {}) {
  return resolveLook({ ...classicOverlay(), style, padding: 0, animation: "none", ...patch }, false);
}

function item(x: number, y: number, w: number, h: number, category: Category, bornMs = 0): PaintItem {
  return { rect: { x, y, w, h }, category, bornMs };
}

function ops(l: ReturnType<typeof look>, items: PaintItem[], now = 0, scale = 1) {
  return buildOps(l, items.map((i) => ({ ...i })), BOUNDS, scale, now);
}

const isDashed = (o: PaintOp) => (o.op === "stroke" || o.op === "line") && o.dashed;

describe("overlay look", () => {
  it("resolves every preset in both colour modes", () => {
    const items = [item(100, 100, 240, 24, "email"), item(400, 300, 300, 200, "unverified"), item(0, 0, 50, 20, "password")];
    for (const p of OVERLAY_PRESETS) {
      for (const colorMode of ["single", "by_group"] as const) {
        for (const reduce of [false, true]) {
          const l = resolveLook({ ...applyOverlayPreset(classicOverlay(), p), colorMode }, reduce);
          expect(l.opacity).toBeGreaterThan(0);
          const { ops: out } = buildOps(l, items.map((i) => ({ ...i })), BOUNDS, 1, 10_000);
          expect(out.length).toBeGreaterThan(0);
          let depth = 0;
          for (const o of out) {
            if (o.op === "pushClip") depth++;
            if (o.op === "popClip") depth--;
            expect(depth).toBeGreaterThanOrEqual(0);
          }
          expect(depth).toBe(0);
        }
      }
    }
  });

  it("clamps numbers and falls back on a bad colour, like the engine", () => {
    const l = resolveLook({ ...classicOverlay(), opacity: 0, thickness: 99, color: "blue" }, false);
    expect(l.opacity).toBe(0.2);
    expect(l.thickness).toBe(8);
    expect(l.color[3]).toBe(1);
  });

  it("colours by mode, with the same palette as veil-capture", () => {
    const single = resolveLook({ ...classicOverlay(), color: "#ff0000" }, false);
    expect(colorFor(single, "email")).toEqual([1, 0, 0, 1]);
    expect(colorFor(single, "unverified")).toEqual([1, 0, 0, 1]);
    const byGroup = resolveLook({ ...classicOverlay(), colorMode: "by_group" }, false);
    const hex = (c: number[]) => "#" + c.slice(0, 3).map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("");
    expect(colorFor(byGroup, "unverified")).toEqual(CHECKING_COLOR);
    expect(hex(colorFor(byGroup, "email"))).toBe("#56b4e9");
    expect(hex(colorFor(byGroup, "password"))).toBe("#d55e00");
    expect(hex(colorFor(byGroup, "payment_card"))).toBe("#009e73");
    expect(hex(colorFor(byGroup, "manual"))).toBe("#8e7cff");
    for (const c of CATEGORIES) expect(colorFor(byGroup, c)[3]).toBe(1);
  });

  it("labels name the kind of thing, never the content", () => {
    expect(labelText("email")).toBe("Email");
    expect(labelText("api_key")).toBe("Key / token");
    expect(labelText("unverified")).toBe("Checking");
    const l = look("outline", { labels: "tag" });
    const tagOf = (items: PaintItem[]) => ops(l, items).ops.find((o) => o.op === "tag") as { text: string; x: number; top: number };
    const tags = ops(l, [item(100, 100, 200, 20, "phone")]).ops.filter((o) => o.op === "tag");
    expect(tags).toHaveLength(1);
    // A line of text: beside it.
    const line = tagOf([item(100, 100, 200, 20, "phone")]);
    expect(line.text).toBe("Phone");
    expect(line.x).toBeGreaterThan(300);
    expect(line.top).toBeGreaterThanOrEqual(95);
    expect(line.top).toBeLessThanOrEqual(105);
    // No room on the right: above. A big area: above its corner.
    expect(tagOf([item(1800, 100, 110, 20, "phone")]).top).toBeLessThan(100);
    const big = tagOf([item(100, 100, 300, 200, "phone")]);
    expect(big.x).toBeLessThanOrEqual(100);
    expect(big.top).toBeLessThan(100);
    // At the top edge it moves inside.
    expect(tagOf([item(100, 2, 300, 200, "phone")]).top).toBeGreaterThanOrEqual(2);
    // Labels come after every shape.
    const both = ops(l, [item(100, 100, 200, 20, "phone"), item(500, 100, 200, 20, "email")]).ops;
    const first = both.findIndex((o) => o.op === "tag");
    expect(both.slice(first).every((o) => o.op === "tag")).toBe(true);
    // Icons: a badge with the kind's glyph.
    const icon = ops(look("outline", { labels: "icon" }), [item(100, 100, 200, 20, "password")]).ops;
    expect(icon.some((o) => o.op === "badge" && o.glyph === "")).toBe(true);
    expect(iconGlyph("email")).not.toBe(iconGlyph("unverified"));
  });

  it("treats unverified areas as configured", () => {
    const unv = [item(100, 100, 200, 100, "unverified")];
    expect(ops(look("outline"), unv).ops.some(isDashed)).toBe(true);
    expect(ops(look("outline", { unverified: "same" }), unv).ops.some(isDashed)).toBe(false);
    const maxAlpha = (o: PaintOp[]) => Math.max(...o.map((x) => (x.op === "stroke" || x.op === "fill" ? x.color[3] : 0)));
    const same = maxAlpha(ops(look("outline", { unverified: "same" }), unv).ops);
    const dim = maxAlpha(ops(look("outline", { unverified: "dimmer" }), unv).ops);
    expect(dim).toBeCloseTo(same * 0.5, 5);
    expect(ops(look("outline", { unverified: "hidden" }), unv).ops).toEqual([]);
    for (const s of ["tint", "blocks", "dots"] as const) expect(ops(look(s), unv).ops.some(isDashed)).toBe(true);
    for (const s of OVERLAY_STYLES) expect(ops(look(s), [item(10, 10, 80, 20, "email")]).ops.some(isDashed)).toBe(false);
  });

  it("keeps corners in the corners and underlines below", () => {
    const corners = ops(look("corners"), [item(100, 100, 400, 200, "email")]).ops;
    const clips = corners.flatMap((o) => (o.op === "pushClip" ? [o.rect] : []));
    expect(clips).toHaveLength(4);
    for (const c of clips) {
      expect(c.right - c.left).toBeLessThan(60);
      expect(c.left <= 300 && c.right >= 300).toBe(false);
    }
    const under = ops(look("underline"), [item(100, 100, 300, 30, "email")]).ops;
    for (const o of under) {
      expect(o.op).toBe("line");
      if (o.op === "line") expect(Math.min(o.y0, o.y1) - o.width / 2).toBeGreaterThanOrEqual(130 - 1e-3);
    }
  });

  it("scales with DPI in whole pixels and pads like the engine", () => {
    for (const [scale, want] of [
      [1, 2],
      [1.5, 3],
      [2, 4],
      [1.25, 3],
    ] as const) {
      const out = ops(look("outline"), [item(100, 100, 300, 30, "email")], 0, scale).ops;
      const last = [...out].reverse().find((o) => o.op === "stroke");
      expect(last && last.op === "stroke" && last.width).toBe(want);
    }
    const tint = ops(look("tint", { padding: 4 }), [item(100, 100, 50, 20, "email")]).ops[0];
    expect(tint).toMatchObject({ op: "fill", rect: { left: 96, top: 96, right: 154, bottom: 124 } });
    expect(ops(look("outline"), [item(5000, 5000, 50, 20, "email")]).ops).toEqual([]);
  });

  it("times entrances and respects reduce motion", () => {
    expect(appear("none", 0, false).alpha).toBe(1);
    expect(appear("fade", 0, false)).toEqual({ alpha: 0, pulse: null });
    const mid = appear("fade", FADE_MS / 2, false).alpha;
    expect(mid).toBeGreaterThan(0.5);
    expect(mid).toBeLessThan(1);
    expect(appear("fade", FADE_MS, false).alpha).toBe(1);
    expect(appear("pulse", 300, false).pulse).toBeCloseTo(300 / PULSE_MS, 6);
    expect(appear("pulse", PULSE_MS, false).pulse).toBeNull();
    const reduced = appear("pulse", 100, true);
    expect(reduced.pulse).toBeNull();
    expect(reduced.alpha).toBeGreaterThan(0);

    const l = look("outline", { animation: "pulse" });
    const born = [item(100, 100, 50, 20, "email", 1000)];
    const running = ops(l, born, 1100);
    expect(running.until).toBe(1000 + PULSE_MS);
    expect(ops(l, born, 1000 + PULSE_MS).until).toBeNull();
    const strokes = (o: PaintOp[]) => o.filter((x) => x.op === "stroke").length;
    expect(strokes(running.ops)).toBe(strokes(ops(l, born, 5000).ops) + 1);
    const rm = resolveLook({ ...classicOverlay(), padding: 0, animation: "pulse" }, true);
    expect(ops(rm, born, 1100).until).toBe(1000 + FADE_MS);
  });

  it("tracks moved highlights without animating them again", () => {
    const t = new AppearTracker();
    const a = { rect: { x: 100, y: 100, w: 200, h: 20 }, category: "email" as const };
    expect(t.update([a], 1000)[0]!.bornMs).toBe(1000);
    expect(t.update([a], 1500)[0]!.bornMs).toBe(1000);
    const moved = { rect: { x: 100, y: 88, w: 200, h: 20 }, category: "email" as const };
    const b = { rect: { x: 100, y: 300, w: 200, h: 20 }, category: "phone" as const };
    const r = t.update([moved, b], 2000);
    expect(r.map((x) => x.bornMs)).toEqual([1000, 2000]);
    expect(t.update([{ ...moved, category: "password" }], 3000)[0]!.bornMs).toBe(3000);
  });

  it("picks readable ink for tags", () => {
    const dark = contrastInk([0x56 / 255, 0xb4 / 255, 0xe9 / 255, 1]);
    const light = contrastInk([0, 0x72 / 255, 0xb2 / 255, 1]);
    expect(dark[0]).toBeLessThan(0.2);
    expect(light[0]).toBe(1);
  });
});

/** Records canvas calls; measureText says each character is 6 px wide. */
function recorder() {
  const calls: string[] = [];
  const ctx = new Proxy({} as Record<string, unknown>, {
    get(target, key: string) {
      if (key in target) return target[key];
      if (key === "measureText") return (s: string) => ({ width: s.length * 6 });
      return (...args: unknown[]) => calls.push(`${key}(${args.map((a) => (Array.isArray(a) ? `[${a.join(",")}]` : String(a))).join(",")})`);
    },
    set(target, key: string, value) {
      target[key] = value;
      calls.push(`${key}=${String(value)}`);
      return true;
    },
  });
  return { ctx: ctx as unknown as OpsContext, calls };
}

describe("drawOps", () => {
  it("draws dashes in multiples of the width, balances clips and skips overlapping tags", () => {
    const l = look("corners", { labels: "tag" });
    const { ops: out } = ops(l, [item(100, 100, 120, 20, "unverified"), item(102, 104, 120, 20, "email")]);
    const { ctx, calls } = recorder();
    const placed = drawOps(ctx, out, BOUNDS);
    expect(calls.filter((c) => c === "save()").length).toBe(calls.filter((c) => c === "restore()").length);
    expect(calls).toContain("setLineDash([6,5])");
    // Two tags at nearly the same place: only one is drawn.
    expect(placed).toHaveLength(1);
    expect(calls.filter((c) => c.startsWith("fillText(")).length).toBe(1);
  });

  it("keeps tags inside the surface and inside blocks", () => {
    const l = look("outline", { labels: "tag" });
    const { ops: out } = buildOps(l, [item(1900, 300, 20, 20, "email")], BOUNDS, 1, 0);
    const placed = drawOps(recorder().ctx, out, BOUNDS);
    expect(placed[0]!.right).toBeLessThanOrEqual(1920);
    const blocks = buildOps(look("blocks", { labels: "tag" }), [item(100, 100, 30, 20, "email")], BOUNDS, 1, 0).ops;
    expect(drawOps(recorder().ctx, blocks, BOUNDS)).toHaveLength(0);
  });
});

describe("colour-blind-safe highlights", () => {
  const hex = (c: number[]) => "#" + c.slice(0, 3).map((v) => Math.round(v * 255).toString(16).padStart(2, "0")).join("");
  const chips = (out: PaintOp[]) => out.flatMap((o) => (o.op === "dot" && Math.abs(o.r - MARK_RADIUS) < 1e-4 ? [[o.cx, o.cy] as const] : []));

  it("uses the same palette as veil-capture, only with the option on and by kind", () => {
    const safe = resolveLook({ ...classicOverlay(), colorMode: "by_group", colorBlindSafe: true }, false);
    expect(hex(colorFor(safe, "manual"))).toBe("#0072b2");
    expect(hex(colorFor(safe, "game_server"))).toBe("#dddddd");
    expect(hex(colorFor(safe, "email"))).toBe("#56b4e9");
    expect(hex(colorFor(safe, "password"))).toBe("#d55e00");
    expect(colorFor(safe, "unverified")).toEqual(CHECKING_COLOR);
    const okabeIto = ["#e69f00", "#56b4e9", "#009e73", "#f0e442", "#0072b2", "#d55e00", "#cc79a7", "#dddddd"];
    for (const c of Object.values(SAFE_GROUP_COLORS)) expect(okabeIto).toContain(hex(c));
    const single = resolveLook({ ...classicOverlay(), color: "#ff0000", colorBlindSafe: true }, false);
    expect(colorFor(single, "manual")).toEqual([1, 0, 0, 1]);
  });

  it("gives every kind of thing its own mark", () => {
    const byGroup = new Map<string, string>();
    for (const c of CATEGORIES) {
      if (c === "unverified") continue;
      const g = CATEGORY_GROUP[c];
      const m = markFor(c);
      expect(m).not.toBe("ellipsis");
      if (byGroup.has(g)) expect(byGroup.get(g)).toBe(m);
      byGroup.set(g, m);
    }
    const marks = [...byGroup.values(), markFor("unverified")];
    expect(new Set(marks).size).toBe(marks.length);
    expect(markFor("credential_file")).not.toBe(markFor("password"));
  });

  it("puts a mark by every highlight's top-right corner, like the engine", () => {
    const items = [item(100, 100, 200, 20, "phone"), item(400, 300, 300, 200, "unverified"), item(800, 100, 120, 20, "password")];
    for (const style of OVERLAY_STYLES) {
      expect(chips(ops(look(style), items).ops)).toHaveLength(0);
      const found = chips(ops(look(style, { colorBlindSafe: true }), items).ops);
      expect(found).toHaveLength(3);
      expect(found.some(([x, y]) => Math.abs(x - 301.5) < 0.01 && y <= 125)).toBe(true);
      expect(found.some(([x]) => Math.abs(x - 921.5) < 0.01)).toBe(true);
      expect(chips(ops(look(style, { colorBlindSafe: true, unverified: "hidden" }), items).ops)).toHaveLength(2);
    }
    // After the shapes, before the labels, and a tag beside a line clears it.
    const out = ops(look("outline", { colorBlindSafe: true, labels: "tag" }), [item(100, 100, 200, 20, "phone")]).ops;
    const chip = out.findIndex((o) => o.op === "dot" && Math.abs(o.r - MARK_RADIUS) < 1e-4);
    const tag = out.findIndex((o) => o.op === "tag");
    expect(chip).toBeGreaterThan(0);
    expect(tag).toBeGreaterThan(chip);
    expect((out[tag] as { x: number }).x).toBeGreaterThanOrEqual(310.5);
  });

  it("draws each mark inside its chip, in ink that contrasts with it", () => {
    for (const mark of ["asterisk", "dot", "diamond", "triangle", "square", "ring", "bars", "cross", "plus", "ellipsis"] as const) {
      const out = markOps(mark, 50, 40, 1, SAFE_GROUP_COLORS.notifications, 1);
      expect(out.length).toBeGreaterThanOrEqual(3);
      const shape = out.slice(2);
      for (const o of shape) {
        const pts =
          o.op === "line"
            ? [
                [o.x0, o.y0],
                [o.x1, o.y1],
              ]
            : o.op === "dot"
              ? [[o.cx, o.cy]]
              : o.op === "fill" || o.op === "stroke"
                ? [
                    [o.rect.left, o.rect.top],
                    [o.rect.right, o.rect.bottom],
                  ]
                : [];
        for (const [x, y] of pts) expect(Math.hypot(x! - 50, y! - 40)).toBeLessThan(MARK_RADIUS);
        if ("color" in o) expect(hex(o.color)).toBe("#141418");
      }
    }
  });
});
