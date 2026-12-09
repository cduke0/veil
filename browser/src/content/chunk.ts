// Packing blocks into `browser.scan` requests within the engine's limits,
// and mapping the hits back. A block longer than one scan block is split
// into overlapping pieces, so nothing up to the overlap long is cut in two.

import { LIMITS, type BrowserBlock, type BrowserHit } from "../shared/protocol";
import { isHighSurrogate, isLowSurrogate, wellFormed } from "./dom";
import type { TextHit } from "./textModel";

export interface Piece<B = unknown> {
  block: B;
  /** Where `text` starts in the block's text. */
  offset: number;
  text: string;
  before: string;
  after: string;
  field: boolean;
}

export interface Chunk<B = unknown> {
  /** `blocks[i]` is `pieces[i]` on the wire, with id `i`. */
  pieces: Piece<B>[];
  blocks: BrowserBlock[];
}

export interface ChunkLimits {
  maxBlocks: number;
  /** UTF-8 bytes of text, context included. */
  maxTextBytes: number;
  /** Bytes of the JSON the host sends on (one engine line is at most 1 MiB). */
  maxJsonBytes: number;
}

export const DEFAULT_LIMITS: ChunkLimits = {
  maxBlocks: LIMITS.maxBlocks,
  maxTextBytes: LIMITS.maxScanBytes,
  maxJsonBytes: 1_000_000,
};

/** JSON around one block: `{"id":399,"text":"","before":"","after":"","field":false},`. */
const BLOCK_OVERHEAD = 64;
/** The request envelope around the blocks. */
const REQUEST_OVERHEAD = 128;

/** Pieces of at most `max` units, each overlapping the one before by `overlap`. */
export function splitText(
  text: string,
  max: number = LIMITS.maxBlockUnits,
  overlap: number = LIMITS.maxContextUnits,
): { offset: number; text: string }[] {
  if (text.length <= max) return [{ offset: 0, text }];
  const out: { offset: number; text: string }[] = [];
  let start = 0;
  for (;;) {
    let end = Math.min(text.length, start + max);
    if (end < text.length && isHighSurrogate(text.charCodeAt(end - 1))) end--;
    out.push({ offset: start, text: text.slice(start, end) });
    if (end >= text.length) return out;
    let next = end - overlap;
    if (isLowSurrogate(text.charCodeAt(next))) next--;
    // Tiny limits could stop it moving; real ones never do.
    start = next > start ? next : end;
  }
}

/** Pieces for one block, with context from the block's neighbours or its other pieces. */
export function piecesOf<B>(block: B, text: string, field: boolean, before: string, after: string): Piece<B>[] {
  const parts = splitText(text);
  const ctx = LIMITS.maxContextUnits;
  return parts.map((p, i) => ({
    block,
    offset: p.offset,
    text: wellFormed(p.text),
    before: wellFormed(i === 0 ? before : text.slice(Math.max(0, p.offset - ctx), p.offset)),
    after: wellFormed(
      i === parts.length - 1 ? after : text.slice(p.offset + p.text.length, p.offset + p.text.length + ctx),
    ),
    field,
  }));
}

export function utf8Length(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (isHighSurrogate(c) && isLowSurrogate(s.charCodeAt(i + 1))) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}

/** Bytes of `s` as a JSON string body (serde_json's escaping). */
export function jsonLength(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c === 0x22 || c === 0x5c) n += 2;
    else if (c < 0x20) n += c === 0x08 || c === 0x09 || c === 0x0a || c === 0x0c || c === 0x0d ? 2 : 6;
    else if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (isHighSurrogate(c) && isLowSurrogate(s.charCodeAt(i + 1))) {
      n += 4;
      i++;
    } else n += 3;
  }
  return n;
}

/** First in, first out, without Array.shift's copying. */
export class PieceQueue<B> {
  private items: Piece<B>[] = [];
  private head = 0;

  get length(): number {
    return this.items.length - this.head;
  }

  push(...pieces: Piece<B>[]): void {
    for (const p of pieces) this.items.push(p);
  }

  peek(): Piece<B> | undefined {
    return this.items[this.head];
  }

  shift(): Piece<B> | undefined {
    const p = this.items[this.head];
    if (p === undefined) return undefined;
    this.head++;
    if (this.head === this.items.length) {
      this.items = [];
      this.head = 0;
    } else if (this.head > 1024 && this.head * 2 > this.items.length) {
      this.items = this.items.slice(this.head);
      this.head = 0;
    }
    return p;
  }

  clear(): void {
    this.items = [];
    this.head = 0;
  }
}

/**
 * Take pieces off the front of `queue` into one request that fits `limits`.
 * The first piece always goes in (one piece always fits the real limits).
 */
export function takeChunk<B>(queue: PieceQueue<B>, limits: ChunkLimits = DEFAULT_LIMITS): Chunk<B> {
  const pieces: Piece<B>[] = [];
  let textBytes = 0;
  let jsonBytes = REQUEST_OVERHEAD;
  for (let p = queue.peek(); p && pieces.length < limits.maxBlocks; p = queue.peek()) {
    const t = utf8Length(p.text) + utf8Length(p.before) + utf8Length(p.after);
    const j = jsonLength(p.text) + jsonLength(p.before) + jsonLength(p.after) + BLOCK_OVERHEAD;
    if (pieces.length > 0 && (textBytes + t > limits.maxTextBytes || jsonBytes + j > limits.maxJsonBytes)) break;
    queue.shift();
    pieces.push(p);
    textBytes += t;
    jsonBytes += j;
  }
  return {
    pieces,
    blocks: pieces.map((p, id) => ({ id, text: p.text, before: p.before, after: p.after, field: p.field })),
  };
}

/** The engine's hits for `chunk`, as offsets into each block's whole text. Bad ones are dropped. */
export function hitsByPiece<B>(chunk: Chunk<B>, hits: readonly BrowserHit[]): Map<Piece<B>, TextHit[]> {
  const out = new Map<Piece<B>, TextHit[]>();
  for (const h of hits) {
    const piece = chunk.pieces[h.block];
    if (!piece || !Number.isInteger(h.start) || !Number.isInteger(h.end)) continue;
    if (h.start < 0 || h.end <= h.start || h.end > piece.text.length) continue;
    if (typeof h.category !== "string" || typeof h.confidence !== "number") continue;
    const list = out.get(piece) ?? [];
    list.push({
      start: h.start + piece.offset,
      end: h.end + piece.offset,
      category: h.category,
      confidence: h.confidence,
    });
    out.set(piece, list);
  }
  return out;
}

/** Hits found twice (in the overlap of two pieces) once. */
export function dedupeHits(hits: TextHit[]): TextHit[] {
  const seen = new Map<string, TextHit>();
  for (const h of hits) {
    const key = `${h.start}:${h.end}:${h.category}`;
    const known = seen.get(key);
    if (!known || known.confidence < h.confidence) seen.set(key, h);
  }
  return [...seen.values()].sort((a, b) => a.start - b.start || a.end - b.end);
}

/** Scale limits down after failures (a reply too big for Chrome, say). */
export function scaledLimits(scale: number): ChunkLimits {
  return {
    maxBlocks: Math.max(1, Math.floor(DEFAULT_LIMITS.maxBlocks * scale)),
    maxTextBytes: Math.max(1, Math.floor(DEFAULT_LIMITS.maxTextBytes * scale)),
    maxJsonBytes: Math.max(1, Math.floor(DEFAULT_LIMITS.maxJsonBytes * scale)),
  };
}
