// The page's text as blocks: runs of text nodes under the same nearest
// block element, plus one block per text field. Kept up to date from
// mutation records by re-reading only the block elements they touch.
//
// The work is a stack of block elements to (re)read, so it can be sliced
// across frames. Reading a block element takes its own text and queues the
// block elements nested in it, but only new ones (or ones inside inserted
// subtrees): an existing nested block has mutation records of its own.

import {
  BUTTON_INPUT_TYPES,
  SKIP_TAGS,
  TEXT_INPUT_TYPES,
  canHostShadow,
  composedParent,
  fieldText,
  isBlock,
} from "./dom";

export interface TextHit {
  start: number;
  end: number;
  category: string;
  confidence: number;
}

export interface Block {
  readonly id: number;
  readonly kind: "text" | "field";
  /** Text blocks: the block element they sit in. Fields: the input itself. */
  readonly el: Element;
  /** Text blocks: their nodes, where each starts in `text`, and how many line breaks (`<br>`) come before it. */
  nodes: Text[];
  starts: number[];
  breaks: number[];
  text: string;
  /** Scanned as an input's value (the protocol's `field`). */
  field: boolean;
  /** Offsets into `scanned`. */
  hits: TextHit[];
  /** The text `hits` belong to; null until scanned. */
  scanned: string | null;
}

export interface ModelEnv {
  /** The element's shadow root, open or closed; null when there is none or it can't be had. */
  shadowRoot(el: Element): ShadowRoot | null;
  isRendered(el: Element): boolean;
  /** Closed shadow roots can be opened (chrome.dom.openOrClosedShadowRoot). */
  canOpenClosed: boolean;
}

interface Item {
  el: Element;
  /** Re-read nested blocks even when they're known. */
  force: boolean;
}

interface Run {
  nodes: Text[];
  starts: number[];
  breaks: number[];
  text: string;
  pendingBreaks: number;
}

/**
 * Hits on `before` moved onto `after`: those in the unchanged start stay,
 * those in the unchanged end shift, and one touching the edit grows to
 * cover it. Keeps things covered until the new text is scanned.
 */
export function rebaseHits(before: string, after: string, hits: readonly TextHit[]): TextHit[] {
  const max = Math.min(before.length, after.length);
  let head = 0;
  while (head < max && before.charCodeAt(head) === after.charCodeAt(head)) head++;
  let tail = 0;
  while (
    tail < max - head &&
    before.charCodeAt(before.length - 1 - tail) === after.charCodeAt(after.length - 1 - tail)
  ) {
    tail++;
  }
  const oldEditEnd = before.length - tail;
  const newEditEnd = after.length - tail;
  const shift = after.length - before.length;
  const out: TextHit[] = [];
  for (const h of hits) {
    // A hit that ends where text is inserted grows over it (more digits typed, say).
    const start = h.start <= head ? h.start : h.start > oldEditEnd ? h.start + shift : head;
    const end = h.end < head ? h.end : h.end >= oldEditEnd ? h.end + shift : newEditEnd;
    if (end > start) out.push({ ...h, start, end });
  }
  return out;
}

const TEXT_NODE = 3;
const ELEMENT_NODE = 1;
const DOCUMENT_NODE = 9;

export class TextModel {
  readonly blocks = new Set<Block>();
  /** Blocks that need a scan: new, changed, or next to a changed one. */
  readonly dirty = new Set<Block>();
  readonly withHits = new Set<Block>();
  /** Text blocks whose text changed: the block after each needs a scan with new context. */
  readonly changedText = new Set<Block>();
  /** Inputs that are or were password fields, still in the page. */
  readonly passwords = new Set<HTMLInputElement>();
  readonly shadowRoots = new Set<ShadowRoot>();
  /** A custom element may hide a closed shadow root we can't open. */
  unopenable = false;
  /** Called for every element read (for the background-image check). */
  onElement: (el: Element) => void = () => {};
  onShadowRoot: (root: ShadowRoot) => void = () => {};
  /**
   * Text went, or changed, before what it held was reported: unscanned, or
   * with hits not measured yet. The screen may have shown it meanwhile.
   */
  onLost: () => void = () => {};

  private nextId = 1;
  private root: Element | null = null;
  private stack: Item[] = [];
  private stale = new Set<Element>();
  private added = new Set<Node>();
  private sweepNeeded = false;
  private runsOf = new Map<Element, Block[]>();
  private fieldOf = new Map<Element, Block>();
  private blockOfNode = new WeakMap<Text, Block>();
  private known = new WeakSet<Element>();
  private seenPassword = new WeakSet<HTMLInputElement>();
  /** Elements skipped as not rendered, and the block element they sit in. */
  private hidden = new Map<Element, Element>();
  /** The hidden elements the current re-check pass goes through, and how far it got. */
  private recheckList: Element[] = [];
  private recheckNext = 0;

  constructor(private readonly env: ModelEnv) {}

  start(root: Element): void {
    this.root = root;
    this.stack.push({ el: root, force: true });
  }

  /** Walking left to do. */
  get busy(): boolean {
    return this.stack.length > 0 || this.stale.size > 0 || this.sweepNeeded;
  }

  blockOf(node: Text): Block | undefined {
    return this.blockOfNode.get(node);
  }

  /** Walk until `more()` says stop. True when nothing is left. */
  work(more: () => boolean): boolean {
    while (more()) {
      const stale = this.stale.values().next();
      if (!stale.done) {
        this.stale.delete(stale.value);
        if (stale.value.isConnected) this.read(stale.value, false);
        continue;
      }
      const item = this.stack.pop();
      if (item) {
        if (item.el.isConnected) this.read(item.el, item.force);
        continue;
      }
      if (this.sweepNeeded) {
        this.sweep();
        continue;
      }
      this.added.clear();
      return true;
    }
    return !this.busy;
  }

  mutations(records: MutationRecord[]): void {
    const seen = new Set<Node>();
    for (const r of records) {
      if (r.type === "attributes") {
        this.attributeChanged(r.target as Element, r.attributeName ?? "");
        continue;
      }
      if (r.type === "childList") {
        for (const n of r.addedNodes) this.added.add(n);
        if (r.removedNodes.length > 0) this.sweepNeeded = true;
      }
      if (seen.has(r.target)) continue;
      seen.add(r.target);
      const b = r.type === "characterData" ? this.blockOfNode.get(r.target as Text) : undefined;
      if (b && this.blocks.has(b) && r.target.isConnected) this.reread(b);
      else this.markAround(r.target);
    }
  }

  /** `class`, `style`, ... changed: something hidden may show now. */
  attributeChanged(el: Element, name: string): void {
    if (name === "type" && el instanceof HTMLInputElement) this.onInput(el);
    else if (name === "value") this.inputChanged(el);
  }

  /** An `input`/`change` event, or a value attribute, on `el`. */
  inputChanged(el: Element): void {
    const b = this.fieldOf.get(el);
    if (b) this.refreshField(b);
    else if (el instanceof HTMLInputElement && el.isConnected) this.onInput(el);
  }

  /** Values set by script fire no event: read every field again. */
  pollFields(): void {
    for (const [el, b] of this.fieldOf) {
      if (el.isConnected) this.refreshField(b);
      else this.dropField(el);
    }
    for (const p of this.passwords) {
      if (p.isConnected) this.onInput(p);
      else this.passwords.delete(p);
    }
  }

  /** A re-check pass is under way. */
  get rechecking(): boolean {
    return this.recheckNext < this.recheckList.length;
  }

  /** Start a new pass over the hidden elements (dropping one under way). */
  beginRecheck(): void {
    this.recheckList = [...this.hidden.keys()];
    this.recheckNext = 0;
  }

  /**
   * Elements skipped as hidden that show now are read. False when `more()`
   * ran out first: the next call goes on from there. Starts a pass when
   * none is under way.
   */
  recheckHidden(more: () => boolean): boolean {
    if (!this.rechecking) this.beginRecheck();
    while (this.recheckNext < this.recheckList.length) {
      if (!more()) return false;
      const el = this.recheckList[this.recheckNext++] as Element;
      const ctx = this.hidden.get(el);
      if (ctx === undefined) continue;
      if (!el.isConnected) {
        this.hidden.delete(el);
      } else if (this.env.isRendered(el)) {
        this.hidden.delete(el);
        this.added.add(el);
        this.stale.add(ctx.isConnected ? ctx : (this.root ?? el));
      }
    }
    this.recheckList = [];
    this.recheckNext = 0;
    return true;
  }

  setHits(b: Block, scanned: string, hits: TextHit[]): void {
    b.scanned = scanned;
    b.hits = hits;
    if (hits.length > 0) this.withHits.add(b);
    else this.withHits.delete(b);
  }

  // ---------------------------------------------------------------------------

  /** Read `root`'s own text runs and fields, queueing the block elements nested in it. */
  private read(root: Element, force: boolean): void {
    this.known.add(root);
    this.onElement(root);
    const runs: Run[] = [];
    let run: Run | null = null;
    const nested: Item[] = [];
    const stack: [Node, boolean][] = [];
    this.pushChildren(stack, root, force);
    for (let entry = stack.pop(); entry; entry = stack.pop()) {
      const [node, fresh] = entry;
      if (node.nodeType === TEXT_NODE) {
        const t = node as Text;
        if (t.data.length === 0) continue;
        if (!run) {
          run = { nodes: [], starts: [], breaks: [], text: "", pendingBreaks: 0 };
          runs.push(run);
        }
        if (run.pendingBreaks) run.text += "\n".repeat(run.pendingBreaks);
        run.breaks.push(run.pendingBreaks);
        run.pendingBreaks = 0;
        run.starts.push(run.text.length);
        run.nodes.push(t);
        run.text += t.data;
        continue;
      }
      if (node.nodeType !== ELEMENT_NODE) continue;
      const el = node as Element;
      const tag = el.localName;
      if (tag === "br") {
        if (run) run.pendingBreaks++;
        continue;
      }
      const isInput = tag === "input";
      const isField = isInput || tag === "textarea" || tag === "select";
      if (SKIP_TAGS.has(tag) && !isField) continue;
      if (isInput && (el as HTMLInputElement).type === "password") this.seenPassword.add(el as HTMLInputElement);
      if (!this.env.isRendered(el)) {
        this.hidden.set(el, root);
        continue;
      }
      if (this.hidden.size > 0) this.hidden.delete(el);
      if (isInput) {
        this.onElement(el);
        this.onInput(el as HTMLInputElement);
        continue;
      }
      if (isField) {
        this.ensureField(el, true);
        continue;
      }
      const isFresh = fresh || this.added.has(el);
      if (isBlock(el)) {
        run = null;
        if (isFresh || !this.known.has(el)) nested.push({ el, force: isFresh });
        continue;
      }
      this.onElement(el);
      this.pushChildren(stack, el, isFresh);
    }
    for (let i = nested.length - 1; i >= 0; i--) this.stack.push(nested[i] as Item);
    this.setRuns(root, runs);
  }

  /** Children go on the stack last-first; a shadow root's go on top, since they're what renders. */
  private pushChildren(stack: [Node, boolean][], parent: Element, fresh: boolean): void {
    const light = parent.childNodes;
    for (let i = light.length - 1; i >= 0; i--) stack.push([light[i] as Node, fresh]);
    const shadow = this.shadowOf(parent);
    if (!shadow) return;
    const kids = shadow.childNodes;
    for (let i = kids.length - 1; i >= 0; i--) stack.push([kids[i] as Node, fresh]);
  }

  private shadowOf(el: Element): ShadowRoot | null {
    if (!canHostShadow(el)) return null;
    const root = this.env.shadowRoot(el);
    if (!root) {
      if (!this.env.canOpenClosed && el.localName.includes("-")) this.unopenable = true;
      return null;
    }
    if (!this.shadowRoots.has(root)) {
      this.shadowRoots.add(root);
      this.onShadowRoot(root);
    }
    return root;
  }

  private setRuns(el: Element, runs: Run[]): void {
    const old = this.runsOf.get(el) ?? [];
    const next: Block[] = [];
    for (const r of runs) {
      if (!/\S/.test(r.text)) continue;
      const b = old[next.length] ?? this.newBlock("text", el, false);
      b.nodes = r.nodes;
      b.starts = r.starts;
      b.breaks = r.breaks;
      for (const n of r.nodes) this.blockOfNode.set(n, b);
      if (b.text !== r.text) this.changed(b, r.text);
      next.push(b);
    }
    for (const b of old.slice(next.length)) this.drop(b);
    if (next.length > 0) this.runsOf.set(el, next);
    else this.runsOf.delete(el);
  }

  /** A text node's data changed: rebuild the block's text from its nodes. */
  private reread(b: Block): void {
    let text = "";
    b.nodes.forEach((n, i) => {
      text += "\n".repeat(b.breaks[i] ?? 0);
      b.starts[i] = text.length;
      text += n.data;
    });
    if (text === b.text) return;
    this.changed(b, text);
  }

  /** Mark the block element around `node` for a re-read, unless it's somewhere we don't read. */
  private markAround(node: Node): void {
    if (!node.isConnected) return;
    let ctx: Element | null = null;
    for (let n: Node | null = node; n; n = composedParent(n)) {
      if (n.nodeType !== ELEMENT_NODE) continue;
      const el = n as Element;
      if (this.hidden.has(el)) return;
      const tag = el.localName;
      if (tag === "textarea" || tag === "select") {
        const b = this.fieldOf.get(el);
        if (b) this.refreshField(b);
        return;
      }
      if (SKIP_TAGS.has(tag)) return;
      if (!ctx && isBlock(el)) ctx = el;
    }
    // Outside any block: the document element itself (it may be a new one).
    const doc = node.nodeType === DOCUMENT_NODE ? (node as Document) : node.ownerDocument;
    const target = ctx ?? doc?.documentElement ?? this.root;
    if (!target) return;
    if (!ctx) this.root = target;
    this.stale.add(target);
  }

  private onInput(input: HTMLInputElement): void {
    const type = input.type;
    if (type === "password") {
      this.seenPassword.add(input);
      this.passwords.add(input);
      this.dropField(input);
      return;
    }
    if (this.seenPassword.has(input)) this.passwords.add(input);
    if (TEXT_INPUT_TYPES.has(type)) this.ensureField(input, true);
    else if (BUTTON_INPUT_TYPES.has(type)) this.ensureField(input, false);
    else this.dropField(input);
  }

  private ensureField(el: Element, field: boolean): void {
    const known = this.fieldOf.get(el);
    if (known) {
      known.field = field;
      this.refreshField(known);
      return;
    }
    const b = this.newBlock("field", el, field);
    this.fieldOf.set(el, b);
    this.changed(b, fieldText(el));
  }

  private refreshField(b: Block): void {
    const text = fieldText(b.el);
    if (text !== b.text) this.changed(b, text);
  }

  private dropField(el: Element): void {
    const b = this.fieldOf.get(el);
    if (!b) return;
    this.fieldOf.delete(el);
    this.drop(b);
  }

  private newBlock(kind: Block["kind"], el: Element, field: boolean): Block {
    const b: Block = {
      id: this.nextId++,
      kind,
      el,
      nodes: [],
      starts: [],
      breaks: [],
      text: "",
      field,
      hits: [],
      scanned: null,
    };
    this.blocks.add(b);
    return b;
  }

  /** `b`'s text is now `text`: it needs a scan, and until then its old hits follow the edit. */
  private changed(b: Block, text: string): void {
    if (this.unreported(b)) this.onLost();
    if (b.hits.length > 0) {
      b.hits = rebaseHits(b.text, text, b.hits);
      if (b.hits.length === 0) this.withHits.delete(b);
    }
    b.text = text;
    b.scanned = null;
    this.dirty.add(b);
    if (b.kind === "text") this.changedText.add(b);
  }

  /** What `b` holds may not have reached a report: never scanned, or found something. */
  private unreported(b: Block): boolean {
    return (b.scanned !== b.text && b.text.trim() !== "") || b.hits.length > 0;
  }

  private drop(b: Block): void {
    if (this.blocks.has(b) && this.unreported(b)) this.onLost();
    this.blocks.delete(b);
    this.dirty.delete(b);
    this.withHits.delete(b);
    this.changedText.delete(b);
  }

  private sweep(): void {
    this.sweepNeeded = false;
    for (const [el, blocks] of this.runsOf) {
      if (el.isConnected) continue;
      this.runsOf.delete(el);
      for (const b of blocks) this.drop(b);
    }
    for (const el of this.fieldOf.keys()) if (!el.isConnected) this.dropField(el);
    for (const p of this.passwords) if (!p.isConnected) this.passwords.delete(p);
    for (const el of this.hidden.keys()) if (!el.isConnected) this.hidden.delete(el);
    for (const r of this.shadowRoots) if (!r.host.isConnected) this.shadowRoots.delete(r);
  }
}
