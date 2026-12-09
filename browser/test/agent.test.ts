import { afterAll, afterEach, beforeAll, describe, expect, it, onTestFinished } from "vitest";
import { Agent, LOST_HOLD_MS, RESEND_MS } from "../src/content/agent";
import { ContentScript } from "../src/content/script";
import type { ContentChrome, Port } from "../src/shared/chrome";
import { RECONNECT, type TabReport, type ToBackground } from "../src/shared/messages";
import { FakeEvent, FakePort, ManualScheduler } from "./fakes";

// jsdom has no layout. Text: 8 px per UTF-16 unit from the parent's data-x,
// on the line at its data-y. Elements: their data-rect "x,y,w,h".
const CHAR_W = 8;
const proto = {
  rangeRects: Object.getOwnPropertyDescriptor(Range.prototype, "getClientRects"),
  elementRect: Object.getOwnPropertyDescriptor(Element.prototype, "getBoundingClientRect"),
};

beforeAll(() => {
  Object.defineProperty(Range.prototype, "getClientRects", {
    configurable: true,
    value(this: Range) {
      const parent = this.startContainer.parentElement;
      const x = Number(parent?.dataset.x ?? 0);
      const y = Number(parent?.dataset.y ?? 0);
      return [new DOMRect(x + this.startOffset * CHAR_W, y, (this.endOffset - this.startOffset) * CHAR_W, 16)];
    },
  });
  Object.defineProperty(Element.prototype, "getBoundingClientRect", {
    configurable: true,
    value(this: HTMLElement) {
      const [x = 0, y = 0, w = 0, h = 0] = (this.dataset.rect ?? "").split(",").map(Number);
      return new DOMRect(x, y, w, h);
    },
  });
});

afterAll(() => {
  if (proto.rangeRects) Object.defineProperty(Range.prototype, "getClientRects", proto.rangeRects);
  else delete (Range.prototype as Partial<Range>).getClientRects;
  if (proto.elementRect) Object.defineProperty(Element.prototype, "getBoundingClientRect", proto.elementRect);
});

afterEach(() => {
  document.body.innerHTML = "";
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function setup(html: string) {
  document.body.innerHTML = html;
  const schedule = new ManualScheduler();
  const out: ToBackground[] = [];
  const agent = new Agent({
    win: window,
    send: (msg) => out.push(structuredClone(msg)),
    shadowRoot: (el) => el.shadowRoot,
    canOpenClosed: true,
    schedule,
  });
  const take = <T extends ToBackground["type"]>(type: T) => {
    const got = out.filter((m) => m.type === type) as Extract<ToBackground, { type: T }>[];
    out.length = 0;
    return got;
  };
  return { agent, schedule, out, take };
}

describe("agent", () => {
  it("does nothing until told to work", () => {
    const { schedule, out } = setup("<p>Call 555-0100 today</p>");
    schedule.flush();
    expect(out).toEqual([]);
  });

  it("scans, measures and reports only when something changed", async () => {
    const { agent, schedule, out, take } = setup(
      `<p data-x="10" data-y="50">Call 555-0100 today</p>
       <input type="password" value="hunter2" data-rect="20,80,200,24">
       <img data-rect="0,300,100,100"><img data-rect="0,0,10,10">`,
    );
    agent.setWorking(true);
    schedule.flush();
    const [scan] = out.filter((m) => m.type === "scan");
    expect(scan).toEqual({
      type: "scan",
      req: 1,
      blocks: [{ id: 0, text: "Call 555-0100 today", before: "", after: "", field: false }],
    });
    const [first] = take("report");
    expect(first?.report).toEqual({
      ready: true,
      complete: false,
      measuredAt: expect.any(Number),
      dpr: window.devicePixelRatio,
      viewport: { w: window.innerWidth, h: window.innerHeight },
      hits: [],
      passwords: [{ rect: { x: 20, y: 80, w: 200, h: 24 }, revealed: false }],
      media: [{ x: 0, y: 300, w: 100, h: 100 }],
    } satisfies TabReport);

    agent.onScanned(1, [{ block: 0, start: 5, end: 13, category: "phone", confidence: 0.9 }]);
    schedule.flush();
    const [second] = take("report");
    expect(second?.report.complete).toBe(true);
    // "555-0100" is units 5..13: x 10 + 40, 64 wide, padded by 2.
    expect(second?.report.hits).toEqual([{ rect: { x: 48, y: 48, w: 68, h: 20 }, category: "phone", confidence: 0.9 }]);

    window.dispatchEvent(new Event("resize"));
    schedule.flush();
    expect(out).toEqual([]);

    const input = document.querySelector("input") as HTMLInputElement;
    input.type = "text";
    await settle();
    schedule.flush();
    const [revealed] = take("report");
    expect(revealed?.report.passwords).toEqual([{ rect: { x: 20, y: 80, w: 200, h: 24 }, revealed: true }]);
    agent.setWorking(false);
  });

  it("keeps covering an edited hit and reports incomplete until the rescan", async () => {
    const { agent, schedule, out, take } = setup(`<p data-x="0" data-y="0">Call 555-0100 today</p>`);
    agent.setWorking(true);
    schedule.flush();
    agent.onScanned(1, [{ block: 0, start: 5, end: 13, category: "phone", confidence: 0.9 }]);
    schedule.flush();
    out.length = 0;

    (document.querySelector("p")?.firstChild as Text).data = "Call 555-0199 today";
    await settle();
    schedule.flush();
    const scans = out.filter((m) => m.type === "scan");
    const [report] = take("report");
    expect(scans).toMatchObject([{ req: 2, blocks: [{ text: "Call 555-0199 today" }] }]);
    expect(report?.report.complete).toBe(false);
    expect(report?.report.hits).toHaveLength(1);

    agent.onScanFailed(2);
    schedule.flush();
    expect(take("report")[0]?.report.complete ?? false).toBe(false);
    schedule.advance(1_000);
    expect(out.filter((m) => m.type === "scan")).toMatchObject([{ req: 3 }]);
    agent.setWorking(false);
  });

  it("stops observing when told to stop", async () => {
    const { agent, schedule, out } = setup("<p>one</p>");
    agent.setWorking(true);
    schedule.flush();
    agent.setWorking(false);
    out.length = 0;
    document.body.insertAdjacentHTML("beforeend", "<p>two</p>");
    await settle();
    schedule.flush();
    agent.onScanned(1, []);
    schedule.flush();
    expect(out).toEqual([]);
  });

  it("reports elements with a background picture as media, but not icons or gradients", () => {
    const { agent, schedule, take } = setup(
      `<div style="background-image: url(a.png)" data-rect="0,500,200,100">banner</div>
       <div style="background-image: url(c.png)" data-rect="0,700,300,20">a line of text as a picture</div>
       <span style="background-image: url(b.png)" data-rect="0,0,24,24">icon</span>
       <div style="background-image: linear-gradient(red, blue)" data-rect="0,100,400,300">gradient</div>
       <div data-rect="0,0,500,500">plain</div>`,
    );
    agent.setWorking(true);
    schedule.flush();
    expect(take("report")[0]?.report.media).toEqual([
      { x: 0, y: 500, w: 200, h: 100 },
      { x: 0, y: 700, w: 300, h: 20 },
    ]);
    agent.setWorking(false);
  });

  it("reports incomplete for a page with more media than the limit", () => {
    const imgs = Array.from({ length: 300 }, (_, i) => `<img data-rect="${i},0,40,40">`).join("");
    const { agent, schedule, take } = setup(imgs);
    agent.setWorking(true);
    schedule.flush();
    const [r] = take("report");
    expect(r?.report.media).toHaveLength(256);
    expect(r?.report.complete).toBe(false);
    agent.setWorking(false);
  });

  it("stamps reports with the wall clock", () => {
    document.body.innerHTML = "<p>nothing here</p>";
    const schedule = new ManualScheduler();
    const out: ToBackground[] = [];
    const agent = new Agent({
      win: window,
      send: (msg) => out.push(structuredClone(msg)),
      shadowRoot: (el) => el.shadowRoot,
      canOpenClosed: true,
      schedule,
      wall: () => 1_765_000_000_123,
    });
    agent.setWorking(true);
    schedule.flush();
    const reports = out.filter((m) => m.type === "report");
    expect(reports.length).toBeGreaterThan(0);
    for (const r of reports) if (r.type === "report") expect(r.report.measuredAt).toBe(1_765_000_000_123);
    agent.setWorking(false);
  });

  it("says a change was read even when the report is the same, at most every RESEND_MS", () => {
    const { agent, schedule, take } = setup("<p>nothing to find</p>");
    agent.setWorking(true);
    schedule.flush();
    agent.onScanned(1, []);
    schedule.flush();
    expect(take("report").at(-1)?.report.complete).toBe(true);

    // A scroll changes what's on screen but nothing in the report.
    window.dispatchEvent(new Event("scroll"));
    schedule.flush();
    expect(take("report")).toEqual([]);
    schedule.advance(RESEND_MS);
    const [again] = take("report");
    expect(again?.report.complete).toBe(true);
    // Nothing changed since: nothing more.
    schedule.advance(RESEND_MS * 3);
    expect(take("report")).toEqual([]);
    agent.setWorking(false);
  });

  it("holds reports incomplete for a while after text went unscanned", async () => {
    const { agent, schedule, take } = setup("<p>stays</p><p id='gone'>here briefly</p>");
    agent.setWorking(true);
    schedule.flush();
    // The scan hasn't come back when the text goes again.
    document.getElementById("gone")?.remove();
    await settle();
    schedule.flush();
    agent.onScanned(1, []);
    schedule.flush();
    expect(take("report").every((r) => !r.report.complete)).toBe(true);
    schedule.advance(LOST_HOLD_MS - 1);
    expect(take("report").every((r) => !r.report.complete)).toBe(true);
    schedule.advance(1);
    expect(take("report").at(-1)?.report.complete).toBe(true);
    agent.setWorking(false);
  });

  it("looks at hidden text again when the pointer or focus moves", () => {
    // jsdom has no checkVisibility: display, up the tree, as far as its styles go.
    Object.defineProperty(Element.prototype, "checkVisibility", {
      configurable: true,
      value(this: Element) {
        for (let e: Element | null = this; e; e = e.parentElement) if (getComputedStyle(e).display === "none") return false;
        return true;
      },
    });
    onTestFinished(() => {
      delete (Element.prototype as Partial<Element>).checkVisibility;
    });
    const { agent, schedule, out, take } = setup(
      `<style>.menu { display: none }</style><p>visible</p><div class="menu"><p>shown on hover</p></div>`,
    );
    agent.setWorking(true);
    schedule.flush();
    agent.onScanned(1, []);
    schedule.flush();
    out.length = 0;
    // CSS shows it with no change to the DOM (as :hover would).
    const sheet = document.styleSheets[0] as CSSStyleSheet;
    sheet.deleteRule(0);
    schedule.flush();
    expect(out).toEqual([]);

    document.querySelector("p")?.dispatchEvent(new Event("pointerover", { bubbles: true }));
    schedule.flush();
    const scans = out.filter((m) => m.type === "scan");
    expect(scans).toMatchObject([{ blocks: [{ text: "shown on hover" }] }]);
    expect(take("report").every((r) => !r.report.complete)).toBe(true);
    agent.setWorking(false);
  });
});

describe("content script", () => {
  function fakeChrome() {
    const ports: FakePort[] = [];
    const onMessage = new FakeEvent<(msg: unknown) => void>();
    const c: ContentChrome & { runtime: { id?: string } } = {
      runtime: {
        id: "jgfbonmlcggkojkjolonafjchgmbhpae",
        connect: ({ name }): Port => {
          const p = new FakePort(name);
          ports.push(p);
          return p;
        },
        onMessage,
      },
    };
    return { c, ports, onMessage };
  }

  it("works while the background says so and reconnects when asked", () => {
    const { c, ports, onMessage } = fakeChrome();
    const script = new ContentScript(c, window, new ManualScheduler());
    script.start();
    expect(ports.map((p) => p.name)).toEqual(["veil"]);
    ports[0]?.receive({ type: "state", work: true });
    expect(script.working).toBe(true);
    ports[0]?.receive({ type: "state", work: false });
    expect(script.working).toBe(false);

    ports[0]?.receive({ type: "state", work: true });
    ports[0]?.drop();
    expect(script.working).toBe(false);
    onMessage.emit({ type: RECONNECT });
    expect(ports).toHaveLength(2);
    onMessage.emit({ type: RECONNECT });
    expect(ports).toHaveLength(2);
    script.dispose();
  });

  it("shuts down for good once the extension is gone", () => {
    const { c, ports, onMessage } = fakeChrome();
    const script = new ContentScript(c, window, new ManualScheduler());
    script.start();
    ports[0]?.receive({ type: "state", work: true });
    c.runtime.id = undefined;
    ports[0]?.drop();
    onMessage.emit({ type: RECONNECT });
    expect(ports).toHaveLength(1);
    expect(onMessage.listeners).toHaveLength(0);
  });
});
