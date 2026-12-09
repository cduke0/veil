import { describe, expect, it } from "vitest";
import {
  DEFAULT_LIMITS,
  type Piece,
  PieceQueue,
  dedupeHits,
  hitsByPiece,
  jsonLength,
  piecesOf,
  splitText,
  takeChunk,
  utf8Length,
} from "../src/content/chunk";
import { LIMITS } from "../src/shared/protocol";

const LONE_SURROGATE = /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/;

function queueOf(pieces: Piece<number>[]): PieceQueue<number> {
  const q = new PieceQueue<number>();
  q.push(...pieces);
  return q;
}

function piece(block: number, text: string, before = "", after = ""): Piece<number> {
  return { block, offset: 0, text, before, after, field: false };
}

function drain(q: PieceQueue<number>) {
  const chunks = [];
  while (q.length > 0) chunks.push(takeChunk(q));
  return chunks;
}

describe("splitText", () => {
  it("leaves short text whole", () => {
    expect(splitText("short")).toEqual([{ offset: 0, text: "short" }]);
  });

  it("splits long text into overlapping pieces within the block limit", () => {
    const text = Array.from({ length: 50_000 }, (_, i) => String.fromCharCode(97 + (i % 26))).join("");
    const parts = splitText(text);
    expect(parts.map((p) => p.offset)).toEqual([0, 19_744, 39_488]);
    for (const p of parts) {
      expect(p.text.length).toBeLessThanOrEqual(LIMITS.maxBlockUnits);
      expect(text.slice(p.offset, p.offset + p.text.length)).toBe(p.text);
    }
    for (let i = 1; i < parts.length; i++) {
      const prev = parts[i - 1] as { offset: number; text: string };
      expect(prev.offset + prev.text.length - (parts[i]?.offset ?? 0)).toBe(LIMITS.maxContextUnits);
    }
    const last = parts[parts.length - 1];
    expect((last?.offset ?? 0) + (last?.text.length ?? 0)).toBe(text.length);
  });

  it("never cuts a surrogate pair", () => {
    const text = "😀".repeat(40);
    for (const [max, overlap] of [
      [4, 1],
      [7, 2],
      [9, 3],
      [2, 1],
    ] as const) {
      const parts = splitText(text, max, overlap);
      for (const p of parts) {
        expect(p.text.length).toBeLessThanOrEqual(max);
        expect(LONE_SURROGATE.test(p.text)).toBe(false);
      }
      const last = parts[parts.length - 1];
      expect((last?.offset ?? 0) + (last?.text.length ?? 0)).toBe(text.length);
    }
  });
});

describe("piecesOf", () => {
  it("gives a split block's pieces each other's text as context", () => {
    const text = "a".repeat(20_000) + "b".repeat(10_000);
    const pieces = piecesOf(1, text, true, "label", "next");
    expect(pieces).toHaveLength(2);
    const [first, second] = pieces as [Piece<number>, Piece<number>];
    expect(first.before).toBe("label");
    expect(first.after).toBe("b".repeat(256));
    expect(second.before).toBe("a".repeat(256));
    expect(second.after).toBe("next");
    expect(second.offset).toBe(19_744);
    expect(first.field && second.field).toBe(true);
  });

  it("replaces lone surrogates without moving offsets", () => {
    const [p] = piecesOf(1, "ab\ud800cd", false, "", "");
    expect(p?.text).toBe("ab�cd");
  });
});

describe("takeChunk", () => {
  it("puts at most 400 blocks in a request", () => {
    const q = queueOf(Array.from({ length: 1000 }, (_, i) => piece(i, `block ${i}`)));
    const chunks = drain(q);
    expect(chunks.map((c) => c.blocks.length)).toEqual([400, 400, 200]);
    expect(chunks[0]?.blocks.map((b) => b.id)).toEqual(Array.from({ length: 400 }, (_, i) => i));
    expect(chunks[1]?.pieces[0]?.block).toBe(400);
  });

  it("keeps text and context within 256 KiB of UTF-8", () => {
    const ascii = drain(queueOf(Array.from({ length: 30 }, (_, i) => piece(i, "a".repeat(20_000)))));
    expect(ascii.map((c) => c.blocks.length)).toEqual([13, 13, 4]);

    const euro = drain(queueOf(Array.from({ length: 10 }, (_, i) => piece(i, "€".repeat(19_000), "x".repeat(256)))));
    for (const c of euro) {
      const bytes = c.blocks.reduce((n, b) => n + utf8Length(b.text) + utf8Length(b.before) + utf8Length(b.after), 0);
      expect(bytes).toBeLessThanOrEqual(LIMITS.maxScanBytes);
    }
    expect(euro[0]?.blocks.length).toBe(4);
  });

  it("keeps the request the host forwards under one engine line", () => {
    const control = "\u0001".repeat(20_000);
    const chunks = drain(queueOf(Array.from({ length: 20 }, (_, i) => piece(i, control))));
    for (const c of chunks) {
      const line = JSON.stringify({ id: 4_294_967_295, method: "browser.scan", params: { blocks: c.blocks } });
      expect(Buffer.byteLength(line)).toBeLessThanOrEqual(DEFAULT_LIMITS.maxJsonBytes);
    }
    expect(chunks.length).toBeGreaterThan(1);
  });

  it("always takes one piece, even past scaled-down limits", () => {
    const q = queueOf([piece(1, "a".repeat(100)), piece(2, "b")]);
    const c = takeChunk(q, { maxBlocks: 400, maxTextBytes: 10, maxJsonBytes: 10 });
    expect(c.pieces.map((p) => p.block)).toEqual([1]);
    expect(q.length).toBe(1);
  });
});

describe("byte counts", () => {
  it.each(["plain", "quote \" and \\ slash", "tab\tnew\nline\r", "\u0000\u001f\u007f", "é€😀", " "])(
    "match JSON.stringify for %j",
    (s) => {
      expect(jsonLength(s)).toBe(Buffer.byteLength(JSON.stringify(s)) - 2);
      expect(utf8Length(s)).toBe(Buffer.byteLength(s));
    },
  );
});

describe("hits", () => {
  it("maps hits back to whole-block offsets and drops bad ones", () => {
    const q = queueOf([
      { block: 7, offset: 0, text: "x".repeat(20_000), before: "", after: "", field: false },
      { block: 7, offset: 19_744, text: "y".repeat(500), before: "", after: "", field: false },
    ]);
    const chunk = takeChunk(q);
    const found = hitsByPiece(chunk, [
      { block: 0, start: 10, end: 20, category: "email", confidence: 0.9 },
      { block: 1, start: 0, end: 5, category: "phone", confidence: 0.8 },
      { block: 1, start: 400, end: 600, category: "phone", confidence: 0.8 },
      { block: 2, start: 0, end: 1, category: "phone", confidence: 0.8 },
      { block: 0, start: 5, end: 5, category: "phone", confidence: 0.8 },
      { block: 0, start: 1.5, end: 3, category: "phone", confidence: 0.8 },
    ]);
    expect(found.get(chunk.pieces[0] as Piece<number>)).toEqual([
      { start: 10, end: 20, category: "email", confidence: 0.9 },
    ]);
    expect(found.get(chunk.pieces[1] as Piece<number>)).toEqual([
      { start: 19_744, end: 19_749, category: "phone", confidence: 0.8 },
    ]);
  });

  it("counts a hit found in two overlapping pieces once", () => {
    const h = (start: number, end: number, confidence: number) => ({ start, end, category: "email", confidence });
    expect(dedupeHits([h(30, 40, 0.5), h(10, 20, 0.9), h(30, 40, 0.7)])).toEqual([h(10, 20, 0.9), h(30, 40, 0.7)]);
  });
});
