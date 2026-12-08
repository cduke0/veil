// Selector registry, measurement, diffing and the reporter loop against a
// synthetic Discord-like DOM with hashed class names. No real Discord markup.

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { DomRegion, Params } from "@shared/protocol";
import { RegionDiffer, sameRegions } from "../src/renderer/regions/diff";
import {
  clipRect,
  GATE_FALLBACK_KEY,
  gateCategory,
  isDmRoute,
  matchGroup,
  matchGroups,
  measureRegions,
  resolvedGroups,
  type RectLike,
} from "../src/renderer/regions/measure";
import { RegionReporter, SAFETY_MS, THROTTLE_MS } from "../src/renderer/regions/reporter";
import { readTheme, schemeOfColor } from "../src/renderer/regions/theme";
import { cls, inviteInputs, privateChannelEntries, SELECTOR_GROUPS, type SelectorGroup } from "../src/renderer/regions/selectors";

/** Synthetic app shell. data-rect="x,y,w,h" stands in for layout (jsdom has none). */
const FIXTURE = `
<div class="app_a1b2c3">
  <nav class="guilds_x9y8z7" aria-label="Servers"></nav>
  <div class="sidebar_d4e5f6">
    <nav class="privateChannels_q1w2e3 scroller_zz" data-rect="72,0,240,600">
      <div class="channel_aa11"><a href="/channels/@me/111">friend</a></div>
    </nav>
    <section class="panels__35e86" data-rect="72,600,240,120">
      <div class="actionButtons_kk22"></div>
    </section>
  </div>
  <div class="chat_r4t5y6 base_x" data-rect="312,0,700,720">
    <section class="title_aa upperContainer_bb" data-rect="312,0,700,48"></section>
    <main class="chatContent__aa99">
      <ol data-list-id="chat-messages">
        <li><a href="https://discord.gg/abcDEF" data-rect="400,300,120,18">discord.gg/abcDEF</a></li>
        <li><a href="https://discord.com/invite/xyz" data-rect="400,330,140,18">invite</a></li>
        <li><a href="https://example.com/discord.gg" data-rect="400,360,100,18">not an invite</a></li>
      </ol>
    </main>
    <aside class="membersWrap_mm1" data-rect="1100,48,240,672"></aside>
  </div>
  <div class="layerContainer_l1">
    <div class="toast_t0a5t" data-rect="900,650,300,50"></div>
  </div>
</div>`;

function rectOf(el: Element): RectLike {
  const r = el.getAttribute("data-rect");
  if (!r) return { x: 0, y: 0, width: 0, height: 0 };
  const [x, y, w, h] = r.split(",").map(Number) as [number, number, number, number];
  return { x, y, width: w, height: h };
}

const VIEW = { w: 1280, h: 720 };

beforeEach(() => {
  document.body.innerHTML = FIXTURE;
});
afterEach(() => {
  document.body.innerHTML = "";
});

const group = (id: string): SelectorGroup => SELECTOR_GROUPS.find((g) => g.id === id)!;

describe("selector registry", () => {
  it("matches hashed classes by prefix, including double-underscore hashes and later class positions", () => {
    expect(cls("panels")).toEqual(['[class^="panels_"]', '[class*=" panels_"]']);
    expect(document.querySelector(cls("panels").join(","))).not.toBeNull(); // panels__35e86
    expect(document.querySelector(cls("upperContainer").join(","))).not.toBeNull(); // second class
    expect(document.querySelector(cls("chat").join(","))?.className).toContain("chat_r4t5y6"); // not chatContent
  });

  it("every group has a unique id, a Discord category and at least one selector or a probe", () => {
    const ids = new Set(SELECTOR_GROUPS.map((g) => g.id));
    expect(ids.size).toBe(SELECTOR_GROUPS.length);
    for (const g of SELECTOR_GROUPS) {
      expect(g.category.startsWith("discord_")).toBe(true);
      expect(g.selectors.length > 0 || typeof g.probe === "function").toBe(true);
      // Every selector must parse.
      for (const s of g.selectors) expect(() => document.querySelector(s)).not.toThrow();
    }
  });

  it("drops matches nested inside another match of the same group", () => {
    const els = matchGroup(document, group("dm_chat"));
    expect(els).toHaveLength(1);
    expect(els[0]!.className).toContain("chat_");
  });

  it("finds real invite links only", () => {
    const els = matchGroup(document, group("invite_links"));
    expect(els.map((e) => e.getAttribute("href"))).toEqual(["https://discord.gg/abcDEF", "https://discord.com/invite/xyz"]);
  });

  it("finds the invite modal field by its value without keeping it", () => {
    document.body.insertAdjacentHTML(
      "beforeend",
      `<div class="modal_m"><div class="inputWrapper_w" data-rect="500,300,300,40"><input class="input_i" /></div><input class="input_i" /></div>`,
    );
    const inputs = document.querySelectorAll<HTMLInputElement>(".modal_m input");
    inputs[0]!.value = "https://discord.gg/someCode";
    inputs[1]!.value = "just text";
    const found = inviteInputs(document);
    expect(found).toHaveLength(1);
    expect(found[0]!.className).toBe("inputWrapper_w");
  });

  it("one unparsable selector doesn't break the other groups", () => {
    const bad: SelectorGroup = { id: "bad", category: "discord_dms", selectors: [":::nope(", ...cls("privateChannels")] };
    const m = matchGroups(document, [bad, group("toasts")]);
    expect(m.get("bad")).toHaveLength(1);
    expect(m.get("toasts")).toHaveLength(1);
  });

  it("reports which groups resolve", () => {
    const r = resolvedGroups(document, SELECTOR_GROUPS);
    expect(r.get("dm_list")).toBe(true);
    expect(r.get("invite_links")).toBe(true);
    expect(r.get("toasts")).toBe(true);
    expect(r.get("account_details")).toBe(false);
  });
});

describe("measurement", () => {
  it("measures visible groups as padded, outward-rounded, clipped CSS rects", () => {
    const m = measureRegions(document, SELECTOR_GROUPS, { conditions: new Set(), viewport: VIEW, rectOf, pad: 2 });
    const byKey = Object.fromEntries(m.regions.map((r) => [r.key, r]));
    expect(byKey["dm_list:0"]).toEqual({ key: "dm_list:0", category: "discord_dms", rect: { x: 70, y: 0, w: 244, h: 602 } });
    expect(byKey["invite_links:0"]?.category).toBe("discord_invite");
    expect(byKey["invite_links:1"]).toBeTruthy();
    expect(byKey["toasts:0"]?.rect).toEqual({ x: 898, y: 648, w: 304, h: 54 });
    // DM chat groups only count while a DM is open.
    expect(m.regions.some((r) => r.key.startsWith("dm_chat"))).toBe(false);
    expect(m.matched).toContain("dm_list");
  });

  it("includes the open DM, its header and member list when a DM is open", () => {
    const m = measureRegions(document, SELECTOR_GROUPS, { conditions: new Set(["gated"]), viewport: VIEW, rectOf });
    const keys = m.regions.map((r) => r.key);
    expect(keys).toContain("dm_chat:0");
    expect(keys).toContain("dm_header:0");
    expect(keys).toContain("dm_members:0");
    // The member list hangs off the right edge: clipped to the viewport.
    const members = m.regions.find((r) => r.key === "dm_members:0")!;
    expect(members.rect.x + members.rect.w).toBeLessThanOrEqual(VIEW.w);
  });

  it("skips hidden and off-screen elements", () => {
    expect(clipRect({ x: 0, y: 0, width: 0, height: 10 }, 2, 100, 100)).toBeNull();
    expect(clipRect({ x: 200, y: 0, width: 10, height: 10 }, 2, 100, 100)).toBeNull();
    expect(clipRect({ x: Number.NaN, y: 0, width: 10, height: 10 }, 2, 100, 100)).toBeNull();
    expect(clipRect({ x: 10.4, y: 10.6, width: 5.2, height: 5.2 }, 0, 100, 100)).toEqual({ x: 10, y: 10, w: 6, h: 6 });
  });

  it("never puts text in a region", () => {
    const m = measureRegions(document, SELECTOR_GROUPS, { conditions: new Set(["gated"]), viewport: VIEW, rectOf });
    const json = JSON.stringify(m.regions);
    expect(json).not.toContain("friend");
    expect(json).not.toContain("abcDEF");
    for (const r of m.regions) expect(Object.keys(r).sort()).toEqual(["category", "key", "rect"]);
  });

  it("gives the open channel's area the gate's category", () => {
    const m = measureRegions(document, SELECTOR_GROUPS, {
      conditions: new Set(["gated"]),
      viewport: VIEW,
      rectOf,
      gateCategory: gateCategory("private_channel"),
    });
    const byKey = Object.fromEntries(m.regions.map((r) => [r.key, r.category]));
    expect(byKey["dm_chat:0"]).toBe("discord_private_channel");
    expect(byKey["dm_header:0"]).toBe("discord_private_channel");
    expect(byKey["dm_list:0"]).toBe("discord_dms"); // not a gated group
    expect(gateCategory("dm")).toBe("discord_dms");
    expect(gateCategory("group_dm")).toBe("discord_dms");
  });

  it("covers the whole window when a gated channel's chat can't be found", () => {
    const gated = { conditions: new Set(["gated"] as const), viewport: VIEW, rectOf, gateCategory: "discord_dms" as const };
    // Found: no fallback.
    let m = measureRegions(document, SELECTOR_GROUPS, { ...gated, gateFallback: true });
    expect(m.regions.some((r) => r.key === GATE_FALLBACK_KEY)).toBe(false);
    // A Discord update renamed the chat's classes; only the text box is still found.
    document.querySelector(".chatContent__aa99")!.insertAdjacentHTML(
      "beforeend",
      `<form class="channelTextArea_t1" data-rect="320,660,680,50"></form>`,
    );
    document.querySelector('[class^="chat_"]')!.className = "renamed_zz";
    document.querySelector('[class^="chatContent_"]')!.className = "renamed_yy";
    document.querySelector('[data-list-id="chat-messages"]')!.removeAttribute("data-list-id");
    m = measureRegions(document, SELECTOR_GROUPS, { ...gated, gateFallback: true });
    expect(m.regions.some((r) => r.key === "dm_composer:0")).toBe(true);
    expect(m.regions.find((r) => r.key === GATE_FALLBACK_KEY)).toEqual({
      key: GATE_FALLBACK_KEY,
      category: "discord_dms",
      rect: { x: 0, y: 0, w: VIEW.w, h: VIEW.h },
    });
    // Not on a channel page, or not gated: nothing to cover.
    m = measureRegions(document, SELECTOR_GROUPS, { ...gated, gateFallback: false });
    expect(m.regions.some((r) => r.key === GATE_FALLBACK_KEY)).toBe(false);
    m = measureRegions(document, SELECTOR_GROUPS, { ...gated, conditions: new Set(), gateFallback: true });
    expect(m.regions.some((r) => r.key === GATE_FALLBACK_KEY)).toBe(false);
  });

  it("covers picked channels in the channel list, by id only", () => {
    document.body.insertAdjacentHTML(
      "beforeend",
      `<nav class="sidebar_s1"><ul>
        <li><a data-list-item-id="channels___200000000000000001" href="/channels/300000000000000001/200000000000000001" data-rect="72,100,240,32">mods</a></li>
        <li><a data-list-item-id="channels___200000000000000002" href="/channels/300000000000000001/200000000000000002" data-rect="72,132,240,32">general</a></li>
      </ul></nav>`,
    );
    expect(privateChannelEntries([])).toBeNull();
    expect(privateChannelEntries(['1"], body, [x="'])).toBeNull(); // never reaches a selector
    const group = privateChannelEntries(["200000000000000001", "not-an-id"])!;
    expect(group.category).toBe("discord_private_channel");
    const m = measureRegions(document, [...SELECTOR_GROUPS, group], { conditions: new Set(), viewport: VIEW, rectOf });
    const entries = m.regions.filter((r) => r.key.startsWith("private_channel_entries"));
    expect(entries).toEqual([
      { key: "private_channel_entries:0", category: "discord_private_channel", rect: { x: 70, y: 98, w: 244, h: 36 } },
    ]);
  });

  it("detects DM routes", () => {
    expect(isDmRoute("/channels/@me/123456")).toBe(true);
    expect(isDmRoute("/channels/@me")).toBe(false);
    expect(isDmRoute("/channels/1/2")).toBe(false);
  });
});

const R = (key: string, x: number): DomRegion => ({ key, category: "discord_dms", rect: { x, y: 0, w: 10, h: 10 } });

describe("diffing", () => {
  it("compares with a small tolerance", () => {
    expect(sameRegions([R("a", 0)], [R("a", 0.4)])).toBe(true);
    expect(sameRegions([R("a", 0)], [R("a", 2)])).toBe(false);
    expect(sameRegions([R("a", 0)], [R("b", 0)])).toBe(false);
    expect(sameRegions([R("a", 0)], [])).toBe(false);
  });

  it("sends when only the gate changed", () => {
    const d = new RegionDiffer();
    expect(d.hasGate).toBe(false);
    expect(d.next([], 1, { kind: "dm", shown: false })?.seq).toBe(1);
    expect(d.hasGate).toBe(true);
    expect(d.next([], 1, { kind: "dm", shown: false })).toBeNull();
    expect(d.next([], 1, { kind: "dm", shown: true })?.gate).toEqual({ kind: "dm", shown: true });
    expect(d.next([], 1, null)?.gate).toBeNull();
    expect(d.next([], 1, null)).toBeNull();
  });

  it("sends when only the theme changed", () => {
    const d = new RegionDiffer();
    expect(d.next([], 1, null, "dark")?.theme).toBe("dark");
    expect(d.next([], 1, null, "dark")).toBeNull();
    expect(d.next([], 1, null, "light")?.theme).toBe("light");
    expect(d.next([], 1, null, null)?.theme).toBeNull();
  });

  it("sends only changes, with increasing seq, and resends after reset", () => {
    const d = new RegionDiffer();
    expect(d.next([R("a", 0)], 1)).toEqual({ seq: 1, dpr: 1, regions: [R("a", 0)], gate: null, theme: null });
    expect(d.next([R("a", 0)], 1)).toBeNull();
    expect(d.next([R("a", 0)], 1.25)?.seq).toBe(2); // dpr changed
    expect(d.next([], 1.25)?.seq).toBe(3);
    d.reset();
    expect(d.next([], 1.25)?.seq).toBe(4);
  });
});

describe("Discord's theme", () => {
  afterEach(() => {
    document.documentElement.className = "";
    document.body.className = "";
    document.body.style.backgroundColor = "";
  });

  it("reads Discord's theme classes", () => {
    document.documentElement.className = "theme-light visual-refresh";
    expect(readTheme()).toBe("light");
    for (const c of ["theme-dark", "theme-darker", "theme-midnight"]) {
      document.documentElement.className = `font-size-16 ${c}`;
      expect(readTheme()).toBe("dark");
    }
    document.documentElement.className = "";
    document.body.className = "theme-light";
    expect(readTheme()).toBe("light");
  });

  it("falls back to the page's background, else says it can't tell", () => {
    document.body.style.backgroundColor = "rgb(49, 51, 56)";
    expect(readTheme()).toBe("dark");
    document.body.style.backgroundColor = "rgb(255, 255, 255)";
    expect(readTheme()).toBe("light");
    document.body.style.backgroundColor = "";
    expect(readTheme()).toBeNull();
    expect(schemeOfColor("rgba(255, 255, 255, 0)")).toBeNull();
    expect(schemeOfColor("rgb(242 243 245 / 90%)")).toBe("light");
    expect(schemeOfColor("transparent")).toBeNull();
  });

  it("is sent with the regions", () => {
    const sent: Params["discord.regions"][] = [];
    const win = Object.assign(Object.create(window) as Window, {
      requestAnimationFrame: () => 1,
      cancelAnimationFrame: () => undefined,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    });
    let theme: "dark" | "light" = "dark";
    const rep = new RegionReporter({
      measure: () => ({ regions: [], elements: [], gate: { kind: null, shown: false }, theme }),
      send: (p) => sent.push(p),
      dpr: () => 1,
      win,
      now: () => 0,
    });
    rep.setActive(true);
    theme = "light";
    rep.flush();
    expect(sent.map((m) => m.theme)).toEqual(["dark", "light"]);
    rep.setActive(false);
  });
});

describe("reporter loop", () => {
  function setupReporter() {
    const sent: Params["discord.regions"][] = [];
    let t = 0;
    let regions: DomRegion[] = [R("a", 0)];
    let rafCb: FrameRequestCallback | null = null;
    const win = Object.assign(Object.create(window) as Window, {
      requestAnimationFrame: (cb: FrameRequestCallback) => {
        rafCb = cb;
        return 1;
      },
      cancelAnimationFrame: () => {
        rafCb = null;
      },
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      MutationObserver: window.MutationObserver,
      ResizeObserver: class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    });
    const rep = new RegionReporter({
      measure: () => ({ regions, elements: [] }),
      send: (p) => sent.push(p),
      dpr: () => 1,
      win,
      now: () => t,
    });
    return {
      rep,
      sent,
      frame: (dt: number) => {
        t += dt;
        const cb = rafCb;
        rafCb = null;
        cb?.(t);
      },
      setRegions: (r: DomRegion[]) => (regions = r),
    };
  }

  it("measures only while active, only when something changed, and clears on stop", () => {
    const s = setupReporter();
    s.rep.tick();
    expect(s.sent).toHaveLength(0); // inactive
    s.rep.setActive(true);
    expect(s.sent).toHaveLength(1);
    s.setRegions([R("a", 5)]);
    s.rep.markDirty();
    s.frame(1);
    expect(s.sent).toHaveLength(1); // throttled
    s.frame(THROTTLE_MS);
    expect(s.sent).toHaveLength(2);
    expect(s.sent[1]!.regions[0]!.rect.x).toBe(5);
    s.frame(THROTTLE_MS);
    expect(s.sent).toHaveLength(2); // nothing dirty
    // Without change signals it still re-checks now and then.
    s.setRegions([R("a", 9)]);
    s.frame(SAFETY_MS);
    expect(s.sent).toHaveLength(3);
    s.rep.setActive(false);
    expect(s.sent.at(-1)!.regions).toEqual([]);
    expect(s.sent.map((m) => m.seq)).toEqual([1, 2, 3, 4]);
  });

  it("sends the gate with the regions, and says it stopped measuring on stop", () => {
    const sent: Params["discord.regions"][] = [];
    let rafCb: FrameRequestCallback | null = null;
    const win = Object.assign(Object.create(window) as Window, {
      requestAnimationFrame: (cb: FrameRequestCallback) => ((rafCb = cb), 1),
      cancelAnimationFrame: () => (rafCb = null),
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
    });
    const rep = new RegionReporter({
      measure: () => ({ regions: [], elements: [], gate: { kind: "group_dm", shown: false } }),
      send: (p) => sent.push(p),
      dpr: () => 1,
      win,
      now: () => 0,
    });
    rep.setActive(true);
    expect(sent).toEqual([{ seq: 1, dpr: 1, regions: [], gate: { kind: "group_dm", shown: false }, theme: null }]);
    // Nothing on screen to hide, but the gate was known: stopping still says so.
    rep.setActive(false);
    expect(sent.at(-1)).toEqual({ seq: 2, dpr: 1, regions: [], gate: null, theme: null });
    expect(rafCb).toBeNull();
  });

  it("flush measures and sends at once, even inside the throttle", () => {
    const s = setupReporter();
    s.rep.setActive(true);
    s.setRegions([R("a", 7)]);
    s.rep.flush();
    expect(s.sent).toHaveLength(2);
    expect(s.sent[1]!.regions[0]!.rect.x).toBe(7);
  });

  it("resync resends the current snapshot", () => {
    const s = setupReporter();
    s.rep.setActive(true);
    s.rep.resync();
    s.frame(THROTTLE_MS);
    expect(s.sent).toHaveLength(2);
    expect(s.sent[1]!.regions).toEqual(s.sent[0]!.regions);
  });

  it("marks dirty on DOM mutations", async () => {
    const s = setupReporter();
    s.rep.setActive(true);
    s.frame(THROTTLE_MS);
    s.setRegions([R("b", 1)]);
    document.body.appendChild(document.createElement("div"));
    await new Promise((r) => setTimeout(r, 0));
    s.frame(THROTTLE_MS);
    expect(s.sent.at(-1)!.regions[0]!.key).toBe("b");
    s.rep.setActive(false);
  });
});
