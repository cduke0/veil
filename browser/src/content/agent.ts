// The content script's work while its tab matters: keep the text model up
// to date, have the engine scan what changed, measure hits, password fields
// and media, and report when the result changes. Nothing runs while it
// doesn't: no observers, no listeners, no timers, no page text kept.

import type { TabReport, ToBackground } from "../shared/messages";
import { LIMITS, type BrowserHit, type BrowserPageHit, type BrowserPassword } from "../shared/protocol";
import { type Chunk, PieceQueue, dedupeHits, hitsByPiece, piecesOf, scaledLimits, takeChunk } from "./chunk";
import { contextOf, nextTextBlock } from "./context";
import { MEDIA_SELECTOR, isRendered, isShadowRoot } from "./dom";
import { Media, STYLE_CHECKS_PER_PASS } from "./media";
import { type Box, HIT_PAD, boxOf, clipToViewport, mergeLines, sameReport, textRects } from "./measure";
import type { Scheduler } from "./schedule";
import { type Block, TextModel, type TextHit } from "./textModel";

/** Work per idle slice. */
export const SLICE_MS = 6;
/** Field values and hidden elements are checked again this often. */
export const TICK_MS = 500;
export const MAX_IN_FLIGHT = 2;
export const RETRY_MS = 1_000;
/**
 * After the page changed, a complete report goes out even when nothing in
 * it is new: it tells the engine the change has been read. At most this
 * often while changes keep coming (scrolling, say).
 */
export const RESEND_MS = 100;
/**
 * Text that went before it was reported (see `TextModel.onLost`) keeps
 * reports incomplete this long: the engine trusts a report for what the
 * screen showed a little before it was measured.
 */
export const LOST_HOLD_MS = 250;
/** CSS can show hidden text with no change to the DOM: hidden elements are checked again after these. */
const STYLE_STATE_EVENTS = ["pointerover", "pointerout", "focusin", "focusout"] as const;
/** How far up from the event's target generated content is checked again. */
const STYLE_PATH_MAX = 32;
/** Like STYLE_STATE_EVENTS, but they don't leave a shadow tree. */
const ROOT_STYLE_EVENTS = ["transitionend", "animationend"] as const;

const OBSERVE: MutationObserverInit = {
  childList: true,
  characterData: true,
  subtree: true,
  // A password field shown as text, and things that show or hide.
  attributes: true,
  attributeFilter: ["type", "value", "class", "style", "hidden", "open"],
};

export interface AgentDeps {
  win: Window;
  send(msg: ToBackground): void;
  /** Open or closed shadow root of `el`, null when none (or it can't be had). */
  shadowRoot(el: Element): ShadowRoot | null;
  canOpenClosed: boolean;
  schedule: Scheduler;
  /** Wall clock, Unix ms (Date.now by default). */
  wall?: () => number;
}

/** One block's scan, possibly in several pieces and requests. */
interface Job {
  block: Block;
  snapshot: string;
  outstanding: number;
  hits: TextHit[];
  failed: boolean;
}

export class Agent {
  private watch: Watch | null = null;
  private nextReq = 1;

  constructor(private readonly deps: AgentDeps) {}

  get working(): boolean {
    return this.watch !== null;
  }

  setWorking(on: boolean): void {
    if (on === this.working) return;
    if (on) {
      this.watch = new Watch(this.deps, () => this.nextReq++);
      this.watch.start();
    } else {
      this.watch?.stop();
      this.watch = null;
    }
  }

  onScanned(req: number, hits: readonly BrowserHit[]): void {
    this.watch?.scanned(req, hits);
  }

  onScanFailed(req: number): void {
    this.watch?.failed(req);
  }
}

class Watch {
  private readonly model: TextModel;
  private readonly media: Media;
  private readonly observer: MutationObserver;
  private readonly resize: ResizeObserver | null;
  private readonly range: Range;
  private readonly listeners: [EventTarget, string, EventListener, AddEventListenerOptions][] = [];
  private tick: number | undefined;
  private stopped = false;
  private slicing = false;
  private measuring = false;
  private recheck = false;
  private jobs = new Map<Block, Job>();
  private outbox = new PieceQueue<Job>();
  private inFlight = new Map<number, Chunk<Job>>();
  private retryAt = 0;
  private scale = 1;
  private last: TabReport | null = null;
  /** Bumped by anything that may change what the page shows; `sentGen` is what the last report saw. */
  private gen = 0;
  private sentGen = 0;
  private lastSendAt = Number.NEGATIVE_INFINITY;
  private lostAt = Number.NEGATIVE_INFINITY;
  private remeasureQueued = false;

  constructor(
    private readonly deps: AgentDeps,
    private readonly nextReq: () => number,
  ) {
    const { win } = deps;
    this.model = new TextModel({ shadowRoot: deps.shadowRoot, isRendered, canOpenClosed: deps.canOpenClosed });
    this.media = new Media((el, pseudo) => win.getComputedStyle(el, pseudo));
    this.model.onElement = (el) => this.media.check(el);
    this.model.onShadowRoot = (root) => this.watchRoot(root);
    this.model.onLost = () => {
      this.lostAt = deps.schedule.now();
      this.gen++;
    };
    this.observer = new MutationObserver((records) => this.onMutations(records));
    this.resize = typeof ResizeObserver === "function" ? new ResizeObserver(() => this.requestMeasure()) : null;
    this.range = win.document.createRange();
  }

  start(): void {
    const { win } = this.deps;
    const doc = win.document;
    if (doc.documentElement) this.model.start(doc.documentElement);
    this.watchRoot(doc);
    this.listen(win, "scroll", this.onScroll, { capture: true, passive: true });
    this.listen(win, "resize", this.onLayout);
    this.listen(doc, "visibilitychange", this.onLayout);
    this.listen(doc, "fullscreenchange", this.onLayout);
    if (win.visualViewport) {
      this.listen(win.visualViewport, "resize", this.onLayout);
      this.listen(win.visualViewport, "scroll", this.onLayout);
    }
    for (const type of STYLE_STATE_EVENTS) this.listen(doc, type, this.onStyleState, { capture: true, passive: true });
    this.listen(win, "hashchange", this.onStyleState);
    this.resize?.observe(doc.documentElement);
    this.tick = win.setInterval(() => this.onTick(), TICK_MS);
    this.requestWork();
  }

  stop(): void {
    this.stopped = true;
    this.observer.disconnect();
    this.resize?.disconnect();
    for (const [target, type, fn, opts] of this.listeners) target.removeEventListener(type, fn, opts);
    this.listeners.length = 0;
    this.deps.win.clearInterval(this.tick);
    this.jobs.clear();
    this.outbox.clear();
    this.inFlight.clear();
  }

  scanned(req: number, hits: readonly BrowserHit[]): void {
    const chunk = this.inFlight.get(req);
    if (!chunk) return;
    this.inFlight.delete(req);
    this.scale = Math.min(1, this.scale * 2);
    const found = hitsByPiece(chunk, hits);
    for (const piece of chunk.pieces) {
      piece.block.hits.push(...(found.get(piece) ?? []));
      this.settle(piece.block);
    }
    this.requestWork();
    this.requestMeasure();
  }

  failed(req: number): void {
    const chunk = this.inFlight.get(req);
    if (!chunk) return;
    this.inFlight.delete(req);
    // Smaller requests next time (the reply may have been too big), after a pause.
    this.scale = Math.max(1 / 64, this.scale / 2);
    this.retryAt = this.deps.schedule.now() + RETRY_MS;
    for (const piece of chunk.pieces) {
      piece.block.failed = true;
      this.settle(piece.block);
    }
    this.deps.schedule.later(() => this.requestWork(), RETRY_MS);
    this.requestMeasure();
  }

  // ---------------------------------------------------------------------------

  private watchRoot(root: Document | ShadowRoot): void {
    this.observer.observe(root, OBSERVE);
    // `change` and `scroll` don't leave a shadow tree, and a closed one
    // hides the real target of `input` from the document.
    this.listen(root, "input", this.onInput, { capture: true });
    this.listen(root, "change", this.onInput, { capture: true });
    for (const type of ROOT_STYLE_EVENTS) this.listen(root, type, this.onStyleState, { capture: true, passive: true });
    if (isShadowRoot(root)) this.listen(root, "scroll", this.onScroll, { capture: true, passive: true });
  }

  private listen(target: EventTarget, type: string, fn: EventListener, opts: AddEventListenerOptions = {}): void {
    target.addEventListener(type, fn, opts);
    this.listeners.push([target, type, fn, opts]);
  }

  private readonly onInput = (e: Event): void => {
    const target = e.composedPath()[0];
    if (!(target instanceof Element)) return;
    this.gen++;
    this.model.inputChanged(target);
    this.requestWork();
  };

  private readonly onScroll = (): void => {
    this.gen++;
    this.requestMeasure();
  };

  private readonly onLayout = (): void => {
    this.gen++;
    this.requestMeasure();
  };

  private readonly onStyleState = (e: Event): void => {
    this.gen++;
    this.recheck = true;
    // :hover and :focus hold up the tree: what those elements' ::before and
    // ::after show may change with them.
    let n = 0;
    for (const t of e.composedPath()) {
      if (!(t instanceof Element)) continue;
      this.media.check(t, true);
      if (++n >= STYLE_PATH_MAX) break;
    }
    this.requestWork();
  };

  private onMutations(records: MutationRecord[]): void {
    this.gen++;
    for (const r of records) {
      if (r.type !== "attributes" || r.attributeName === "type" || r.attributeName === "value") continue;
      this.recheck = true;
      this.media.check(r.target as Element, true);
    }
    this.model.mutations(records);
    this.requestWork();
  }

  /** The slice that follows measures too, after the re-check. */
  private onTick(): void {
    this.model.pollFields();
    this.recheck = true;
    this.requestWork();
  }

  /** The hidden elements still need a look (asked for, or a pass under way). */
  private get rechecking(): boolean {
    return this.recheck || this.model.rechecking;
  }

  private requestWork(): void {
    if (this.slicing || this.stopped) return;
    this.slicing = true;
    this.deps.schedule.idle(() => {
      this.slicing = false;
      if (!this.stopped) this.slice();
    });
  }

  private slice(): void {
    const { schedule } = this.deps;
    const start = schedule.now();
    const more = () => schedule.now() - start < SLICE_MS;
    // A pass goes on where the last slice left it; one asked for meanwhile follows it.
    if (this.recheck && !this.model.rechecking) {
      this.recheck = false;
      this.model.beginRecheck();
    }
    if (this.model.rechecking) this.model.recheckHidden(more);
    const walked = this.model.work(more);
    this.media.classify(STYLE_CHECKS_PER_PASS, more);
    this.sendScans(more);
    this.requestMeasure();
    if (!walked || this.rechecking || this.media.unchecked > 0 || this.model.changedText.size > 0 || this.canSend()) {
      this.requestWork();
    }
  }

  /** Blocks wait for a scan and there's room to send one. */
  private canSend(): boolean {
    return (
      (this.model.dirty.size > 0 || this.outbox.length > 0) &&
      this.inFlight.size < MAX_IN_FLIGHT &&
      this.deps.schedule.now() >= this.retryAt
    );
  }

  private sendScans(more: () => boolean): void {
    const model = this.model;
    // A changed block also changes the context of the one after it.
    for (const b of model.changedText) {
      if (!more()) break;
      model.changedText.delete(b);
      const next = nextTextBlock(b, (t) => model.blockOf(t));
      if (next) model.dirty.add(next);
    }
    if (this.deps.schedule.now() < this.retryAt) return;
    const limits = scaledLimits(this.scale);
    for (const b of model.dirty) {
      if (this.outbox.length >= 2 * limits.maxBlocks || (this.outbox.length > 0 && !more())) break;
      model.dirty.delete(b);
      if (!model.blocks.has(b)) continue;
      if (!/\S/.test(b.text)) {
        this.jobs.delete(b);
        model.setHits(b, b.text, []);
        continue;
      }
      const { before, after } = contextOf(b);
      const job: Job = { block: b, snapshot: b.text, outstanding: 0, hits: [], failed: false };
      const pieces = piecesOf(job, b.text, b.field, before, after);
      job.outstanding = pieces.length;
      this.jobs.set(b, job);
      this.outbox.push(...pieces);
    }
    while (this.inFlight.size < MAX_IN_FLIGHT && this.outbox.length > 0) {
      const chunk = takeChunk(this.outbox, limits);
      const req = this.nextReq();
      this.inFlight.set(req, chunk);
      this.deps.send({ type: "scan", req, blocks: chunk.blocks });
    }
  }

  /** One piece of `job` is answered; the last one commits its hits (or puts the block back). */
  private settle(job: Job): void {
    if (--job.outstanding > 0) return;
    const b = job.block;
    if (this.jobs.get(b) !== job) return;
    this.jobs.delete(b);
    if (!this.model.blocks.has(b)) return;
    if (job.failed) this.model.dirty.add(b);
    else if (b.text === job.snapshot) this.model.setHits(b, job.snapshot, dedupeHits(job.hits));
    // Changed meanwhile: it's dirty already and goes out again.
  }

  private requestMeasure(): void {
    if (this.stopped || this.measuring) return;
    this.measuring = true;
    this.deps.schedule.frame(() => {
      this.measuring = false;
      if (!this.stopped) this.measure();
    });
  }

  /** Measure again in `ms` (once, however often asked). */
  private remeasureIn(ms: number): void {
    if (this.remeasureQueued) return;
    this.remeasureQueued = true;
    this.deps.schedule.later(() => {
      this.remeasureQueued = false;
      this.requestMeasure();
    }, ms);
  }

  private measure(): void {
    const { win } = this.deps;
    const doc = win.document;
    const measuredAt = (this.deps.wall ?? Date.now)();
    const now = this.deps.schedule.now();
    const lostHold = this.lostAt + LOST_HOLD_MS - now;
    const vw = win.innerWidth;
    const vh = win.innerHeight;
    // Pinch zoom: rects are relative to the layout viewport, the screen shows the visual one.
    const vv = win.visualViewport;
    const pinched = !!vv && Math.abs(vv.scale - 1) > 0.01;
    const view = (b: Box): Box =>
      vv && pinched
        ? {
            left: (b.left - vv.offsetLeft) * vv.scale,
            top: (b.top - vv.offsetTop) * vv.scale,
            right: (b.right - vv.offsetLeft) * vv.scale,
            bottom: (b.bottom - vv.offsetTop) * vv.scale,
          }
        : b;

    const hits: BrowserPageHit[] = [];
    for (const b of this.model.withHits) {
      if (hits.length > LIMITS.maxHits) break;
      if (b.kind === "field") {
        const rect = clipToViewport(view(boxOf(b.el.getBoundingClientRect())), vw, vh);
        if (!rect) continue;
        for (const h of strongestPerCategory(b.hits)) hits.push({ rect, category: h.category, confidence: h.confidence });
        continue;
      }
      for (const h of b.hits) {
        for (const line of mergeLines(textRects(b.nodes, b.starts, h.start, h.end, this.range))) {
          const rect = clipToViewport(view(line), vw, vh, HIT_PAD);
          if (rect) hits.push({ rect, category: h.category, confidence: h.confidence });
        }
      }
    }
    const passwords: BrowserPassword[] = [];
    for (const p of this.model.passwords) {
      if (!p.isConnected) continue;
      const rect = clipToViewport(view(boxOf(p.getBoundingClientRect())), vw, vh);
      if (rect) passwords.push({ rect, revealed: p.type !== "password" });
    }
    this.media.classify(STYLE_CHECKS_PER_PASS, () => true);
    const media = this.media.measure([doc, ...this.model.shadowRoots], vw, vh, view);

    const full = doc.fullscreenElement;
    const complete =
      lostHold <= 0 &&
      !this.model.busy &&
      !this.rechecking &&
      this.model.dirty.size === 0 &&
      this.model.changedText.size === 0 &&
      this.jobs.size === 0 &&
      this.media.unchecked === 0 &&
      (doc.contentType === "text/html" || doc.contentType === "application/xhtml+xml") &&
      hits.length <= LIMITS.maxHits &&
      passwords.length <= LIMITS.maxPasswords &&
      media.visible <= LIMITS.maxMedia &&
      !this.model.unopenable &&
      !(full && (full.matches(MEDIA_SELECTOR) || full.querySelector(MEDIA_SELECTOR))) &&
      !pinched;

    const report: TabReport = {
      ready: true,
      complete,
      measuredAt,
      dpr: win.devicePixelRatio,
      viewport: { w: vw, h: vh },
      hits: hits.slice(0, LIMITS.maxHits),
      passwords: passwords.slice(0, LIMITS.maxPasswords),
      media: media.rects,
    };
    if (lostHold > 0) this.remeasureIn(lostHold);
    if (this.last && sameReport(this.last, report)) {
      // Nothing new in it: only worth sending complete, after a change.
      if (!complete || this.gen === this.sentGen) return;
      const wait = this.lastSendAt + RESEND_MS - now;
      if (wait > 0) {
        this.remeasureIn(wait);
        return;
      }
    }
    this.last = report;
    this.sentGen = this.gen;
    this.lastSendAt = now;
    this.deps.send({ type: "report", report });
  }
}

/** A field is covered whole: one hit per category is enough. */
function strongestPerCategory(hits: readonly TextHit[]): TextHit[] {
  const best = new Map<string, TextHit>();
  for (const h of hits) {
    const known = best.get(h.category);
    if (!known || known.confidence < h.confidence) best.set(h.category, h);
  }
  return [...best.values()];
}
