// Text around a block in document order, so the engine sees labels such as
// "Password" in the cell before a value. Found by walking text nodes from
// the block outwards, so it needs no global order of blocks.

import { LIMITS } from "../shared/protocol";
import { NON_TEXT_PARENTS, capUnits, tailUnits } from "./dom";
import type { Block } from "./textModel";

/** Text nodes looked at per side, at most. */
const MAX_STEPS = 64;

export interface Context {
  before: string;
  after: string;
}

function textWalker(from: Node): TreeWalker {
  const doc = from.ownerDocument ?? (from as Document);
  const root = from.getRootNode();
  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) =>
      NON_TEXT_PARENTS.has(n.parentElement?.localName ?? "") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT,
  });
  walker.currentNode = from;
  return walker;
}

function squash(parts: string[]): string {
  return parts.join(" ").replace(/\s+/g, " ").trim();
}

/** `max` units of text before and after `block` that isn't its own. */
export function contextOf(block: Block, max: number = LIMITS.maxContextUnits): Context {
  const first = block.kind === "field" ? block.el : block.nodes[0];
  const last = block.kind === "field" ? block.el : block.nodes[block.nodes.length - 1];
  if (!first || !last || !first.isConnected) return { before: "", after: "" };
  const own =
    block.kind === "field"
      ? (n: Node) => block.el.contains(n)
      : (n: Node) => block.nodes.includes(n as Text);

  const before: string[] = [];
  let walker = textWalker(first);
  for (let i = 0, units = 0; i < MAX_STEPS && units < max; i++) {
    const n = walker.previousNode();
    if (!n) break;
    if (own(n)) continue;
    const data = (n as Text).data;
    before.unshift(data);
    units += data.length;
  }

  const after: string[] = [];
  walker = textWalker(last);
  for (let i = 0, units = 0; i < MAX_STEPS && units < max; i++) {
    const n = walker.nextNode();
    if (!n) break;
    if (own(n)) continue;
    const data = (n as Text).data;
    after.push(data);
    units += data.length;
  }
  return { before: tailUnits(squash(before), max), after: capUnits(squash(after), max) };
}

/** The first text block after `block` in document order. */
export function nextTextBlock(block: Block, blockOf: (n: Text) => Block | undefined): Block | null {
  const last = block.nodes[block.nodes.length - 1];
  if (block.kind !== "text" || !last?.isConnected) return null;
  const walker = textWalker(last);
  for (let i = 0; i < MAX_STEPS; i++) {
    const n = walker.nextNode() as Text | null;
    if (!n) return null;
    const b = blockOf(n);
    if (b && b !== block && b.kind === "text") return b;
  }
  return null;
}
