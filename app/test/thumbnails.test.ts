// The source picker's live pictures: what to ask for, in what order, and how
// answers and failures are folded in. Plus the browser preview's made-up ones.

import { describe, expect, it } from "vitest";
import { MOCK_SOURCES } from "@/engine/mock";
import { createMockHost } from "@/engine/mockHost";
import { fitWithin, MOCK_MINIMIZED, mockThumbnail } from "@/engine/mockThumbnails";
import { failThumbnails, mergeThumbnails, thumbnailOrder, thumbnailWidth, type Thumbnails } from "@/lib/thumbnails";

const pic = (n: number) => `data:image/jpeg;base64,${n}`;

describe("asking for pictures", () => {
  it("asks for never-seen cards first, then the stalest, otherwise in order", () => {
    const have: Thumbnails = new Map([
      ["a", { image: pic(1), at: 300 }],
      ["b", { image: null, at: 100 }],
      ["d", { image: pic(2), at: 200 }],
    ]);
    expect(thumbnailOrder(["a", "b", "c", "d", "e"], have)).toEqual(["c", "e", "b", "d", "a"]);
    expect(thumbnailOrder(["x", "y"], new Map())).toEqual(["x", "y"]);
    expect(thumbnailOrder([], have)).toEqual([]);
  });

  it("sizes pictures for the cards at the screen's scale", () => {
    expect(thumbnailWidth(1)).toBe(352);
    expect(thumbnailWidth(1.25)).toBe(440);
    expect(thumbnailWidth(2)).toBe(448);
    expect(thumbnailWidth(0.5)).toBe(320);
    expect(thumbnailWidth(Number.NaN)).toBe(352);
    expect(thumbnailWidth(0)).toBe(352);
  });
});

describe("answers", () => {
  const before: Thumbnails = new Map([
    ["a", { image: pic(1), at: 10 }],
    ["b", { image: pic(2), at: 10 }],
  ]);

  it("replace what was asked and keep what wasn't reached", () => {
    const after = mergeThumbnails(before, [{ id: "a", image: pic(3) }, { id: "c", image: null }], 50);
    expect(after.get("a")).toEqual({ image: pic(3), at: 50 });
    // Not reached in time: the last picture stays.
    expect(after.get("b")).toEqual({ image: pic(2), at: 10 });
    // No picture (minimized, hidden...): the icon.
    expect(after.get("c")).toEqual({ image: null, at: 50 });
    // A window that's minimized now loses its old picture.
    expect(mergeThumbnails(before, [{ id: "b", image: null }], 60).get("b")).toEqual({ image: null, at: 60 });
    expect(before.get("a")).toEqual({ image: pic(1), at: 10 });
  });

  it("change nothing when empty", () => {
    expect(mergeThumbnails(before, [], 50)).toBe(before);
  });

  it("after a failure, cards still waiting show their icon and the rest keep their picture", () => {
    const after = failThumbnails(before, ["a", "c"], 70);
    expect(after.get("a")).toEqual({ image: pic(1), at: 10 });
    expect(after.get("c")).toEqual({ image: null, at: 70 });
    expect(failThumbnails(before, ["a", "b"], 70)).toBe(before);
  });
});

describe("the browser preview's pictures", () => {
  it("are made-up SVGs shaped like each source, within the asked width", () => {
    for (const s of [...MOCK_SOURCES.monitors, ...MOCK_SOURCES.windows]) {
      const url = mockThumbnail(s.sourceId, 384, 1);
      if (s.sourceId === MOCK_MINIMIZED) {
        expect(url).toBeNull();
        continue;
      }
      expect(url?.startsWith("data:image/svg+xml;charset=utf-8,")).toBe(true);
      const svg = decodeURIComponent(url!.slice(url!.indexOf(",") + 1));
      const w = Number(/<svg[^>]* width="(\d+)"/.exec(svg)?.[1]);
      const h = Number(/<svg[^>]* height="(\d+)"/.exec(svg)?.[1]);
      expect(w).toBeLessThanOrEqual(384);
      expect(h).toBeLessThanOrEqual(216);
      expect(Math.abs(w / h - s.rect.w / s.rect.h)).toBeLessThan(0.05);
      // Synthetic shapes only: no text from the source.
      expect(svg).not.toContain("<text");
      expect(svg).not.toContain(s.sourceId);
    }
    expect(mockThumbnail("window:999:0", 384, 1)).toBeNull();
  });

  it("change a little on each refresh, so updates show", () => {
    const id = MOCK_SOURCES.windows[0]!.sourceId;
    expect(mockThumbnail(id, 384, 1)).not.toBe(mockThumbnail(id, 384, 2));
    expect(mockThumbnail(id, 384, 1)).toBe(mockThumbnail(id, 384, 1));
  });

  it("fit like the backend's: shrink to fit, never grow", () => {
    expect(fitWithin(2560, 1440, 384, 216)).toEqual({ w: 384, h: 216 });
    expect(fitWithin(1080, 1920, 384, 216)).toEqual({ w: 122, h: 216 });
    expect(fitWithin(300, 200, 384, 216)).toEqual({ w: 300, h: 200 });
  });

  it("come from the mock host for every id asked", async () => {
    const host = createMockHost(null, new URLSearchParams());
    const ids = [MOCK_SOURCES.monitors[0]!.sourceId, MOCK_MINIMIZED, "nonsense"];
    const answer = await host.sourceThumbnails(ids, 384);
    expect(answer.map((t) => t.id)).toEqual(ids);
    expect(answer.map((t) => t.image !== null)).toEqual([true, false, false]);
  });
});
