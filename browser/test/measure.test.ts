import { describe, expect, it } from "vitest";
import { type Box, clipToViewport, mergeLines, nodeAt, sameReport, textRects } from "../src/content/measure";
import type { TabReport } from "../src/shared/messages";

/**
 * A range over fake layout: text node `i` sits on line `i` (20 px apart),
 * every UTF-16 unit is 10 px wide.
 */
class FakeRange {
  private node: Text | null = null;
  private start = 0;
  private end = 0;
  constructor(private readonly lines: Map<Text, number>) {}
  setStart(node: Text, offset: number): void {
    if (offset > node.data.length) throw new DOMException("IndexSizeError");
    this.node = node;
    this.start = offset;
  }
  setEnd(node: Text, offset: number): void {
    if (offset > node.data.length) throw new DOMException("IndexSizeError");
    this.end = offset;
  }
  getClientRects(): DOMRect[] {
    const line = this.node ? (this.lines.get(this.node) ?? 0) : 0;
    return [new DOMRect(this.start * 10, line * 20, (this.end - this.start) * 10, 16)];
  }
}

function layout(...data: string[]) {
  const nodes = data.map((d) => document.createTextNode(d));
  const starts: number[] = [];
  let at = 0;
  for (const n of nodes) {
    starts.push(at);
    at += n.data.length;
  }
  const range = new FakeRange(new Map(nodes.map((n, i) => [n, i]))) as unknown as Range;
  return { nodes, starts, range };
}

const box = (left: number, top: number, right: number, bottom: number): Box => ({ left, top, right, bottom });

describe("UTF-16 offsets to ranges", () => {
  it("finds the node an offset falls in", () => {
    expect([0, 5, 6, 12, 13, 99].map((o) => nodeAt([0, 6, 13], o))).toEqual([0, 0, 1, 1, 2, 2]);
  });

  it("maps a hit inside one node", () => {
    const { nodes, starts, range } = layout("Hello ", "wörld😀", "!");
    // "wörld😀" starts at 6; the emoji is two units (11..13).
    expect(textRects(nodes, starts, 8, 13, range)).toEqual([box(20, 20, 70, 36)]);
  });

  it("maps a hit across nodes to one rect per node", () => {
    const { nodes, starts, range } = layout("call 555-", "0100", " now");
    expect(textRects(nodes, starts, 5, 13, range)).toEqual([box(50, 0, 90, 16), box(0, 20, 40, 36)]);
  });

  it("skips the line breaks between nodes", () => {
    // "a\nbc": the second node starts at 2.
    const { nodes, range } = layout("a", "bc");
    expect(textRects(nodes, [0, 2], 0, 4, range)).toEqual([box(0, 0, 10, 16), box(0, 20, 20, 36)]);
  });

  it("clamps offsets to text that got shorter", () => {
    const { nodes, starts, range } = layout("abcdef");
    (nodes[0] as Text).data = "abc";
    expect(textRects(nodes, starts, 1, 6, range)).toEqual([box(10, 0, 30, 16)]);
    expect(textRects(nodes, starts, 4, 6, range)).toEqual([]);
  });
});

describe("rects", () => {
  it("merges boxes on the same line", () => {
    expect(mergeLines([box(50, 0, 90, 16), box(0, 1, 40, 17), box(0, 20, 40, 36)])).toEqual([
      box(0, 0, 90, 17),
      box(0, 20, 40, 36),
    ]);
  });

  it("keeps boxes that barely overlap vertically apart", () => {
    expect(mergeLines([box(0, 0, 10, 16), box(0, 12, 10, 28)])).toHaveLength(2);
  });

  it("pads and clips to the viewport", () => {
    expect(clipToViewport(box(10, 10, 30, 26), 800, 600, 2)).toEqual({ x: 8, y: 8, w: 24, h: 20 });
    expect(clipToViewport(box(-5, 590, 30, 620), 800, 600, 2)).toEqual({ x: 0, y: 588, w: 32, h: 12 });
    expect(clipToViewport(box(0, -40, 30, -20), 800, 600, 2)).toBeNull();
    expect(clipToViewport(box(801, 0, 900, 20), 800, 600)).toBeNull();
  });
});

describe("sameReport", () => {
  const report = (x: number, extra: Partial<TabReport> = {}): TabReport => ({
    ready: true,
    complete: true,
    measuredAt: 1_000,
    dpr: 1,
    viewport: { w: 800, h: 600 },
    hits: [{ rect: { x, y: 10, w: 50, h: 16 }, category: "email", confidence: 0.9 }],
    passwords: [{ rect: { x: 0, y: 0, w: 100, h: 20 }, revealed: false }],
    media: [{ x: 0, y: 100, w: 64, h: 64 }],
    ...extra,
  });

  it("ignores movement within half a pixel", () => {
    expect(sameReport(report(10), report(10.4))).toBe(true);
    expect(sameReport(report(10), report(10.6))).toBe(false);
  });

  it("notices any other change", () => {
    expect(sameReport(report(10), report(10, { complete: false }))).toBe(false);
    expect(sameReport(report(10), report(10, { dpr: 1.25 }))).toBe(false);
    expect(sameReport(report(10), report(10, { media: [] }))).toBe(false);
    expect(
      sameReport(report(10), report(10, { passwords: [{ rect: { x: 0, y: 0, w: 100, h: 20 }, revealed: true }] })),
    ).toBe(false);
    expect(
      sameReport(report(10), report(10, { hits: [{ rect: { x: 10, y: 10, w: 50, h: 16 }, category: "phone", confidence: 0.9 }] })),
    ).toBe(false);
  });
});
