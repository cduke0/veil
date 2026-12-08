// The DM / private channel gate: what's open (stores + URL, failing closed
// when they disagree) and the show-for-this-visit state machine. Synthetic
// ids only.

import { describe, expect, it } from "vitest";
import {
  channelLabel,
  DmGate,
  kindOfChannel,
  NO_GATE,
  parseChannelRoute,
  resolveGateView,
  type GateInput,
  type GateView,
} from "../src/renderer/regions/gate";

const DM = "100000000000000001";
const GROUP = "100000000000000002";
const MODS = "200000000000000001";
const GENERAL = "200000000000000002";
const THREAD = "200000000000000003";
const GUILD = "300000000000000001";

const CHANNELS: Record<string, { type: number; parent_id?: string }> = {
  [DM]: { type: 1 },
  [GROUP]: { type: 3 },
  [MODS]: { type: 0 },
  [GENERAL]: { type: 0 },
  [THREAD]: { type: 11, parent_id: MODS },
};

function input(selected: string | null | undefined, pathname: string, patch: Partial<GateInput> = {}): GateInput {
  return {
    selectedId: selected,
    channel: typeof selected === "string" ? (CHANNELS[selected] ?? null) : null,
    pathname,
    privateIds: new Set([MODS]),
    hideDms: true,
    hidePrivate: true,
    ...patch,
  };
}

const dmRoute = (id: string) => `/channels/@me/${id}`;
const guildRoute = (id: string) => `/channels/${GUILD}/${id}`;

describe("routes", () => {
  it("reads DM, server channel and message routes, and nothing else", () => {
    expect(parseChannelRoute(dmRoute(DM))).toEqual({ guildId: "@me", channelId: DM });
    expect(parseChannelRoute(`${guildRoute(MODS)}/400000000000000001`)).toEqual({ guildId: GUILD, channelId: MODS });
    expect(parseChannelRoute("/channels/@me")).toEqual({ guildId: "@me", channelId: null });
    expect(parseChannelRoute("/store")).toBeNull();
    expect(parseChannelRoute("/channels/abc/def")).toBeNull();
  });
});

describe("what's open", () => {
  it("hides DMs and group DMs, from the stores", () => {
    expect(resolveGateView(input(DM, dmRoute(DM)))).toEqual({ channelId: DM, kind: "dm", known: true, channelRoute: true });
    expect(resolveGateView(input(GROUP, dmRoute(GROUP))).kind).toBe("group_dm");
  });

  it("hides picked channels and threads inside them, not other channels", () => {
    expect(resolveGateView(input(MODS, guildRoute(MODS))).kind).toBe("private_channel");
    expect(resolveGateView(input(THREAD, guildRoute(THREAD))).kind).toBe("private_channel");
    expect(resolveGateView(input(GENERAL, guildRoute(GENERAL)))).toEqual({
      channelId: GENERAL,
      kind: null,
      known: true,
      channelRoute: true,
    });
    expect(kindOfChannel(GENERAL, { type: 0, parent_id: MODS }, new Set([MODS]))).toBeNull(); // a category's child isn't a thread
  });

  it("hides nothing on pages without a channel", () => {
    expect(resolveGateView(input(null, "/channels/@me"))).toEqual({ channelId: null, kind: null, known: true, channelRoute: false });
  });

  it("follows the category switches", () => {
    expect(resolveGateView(input(DM, dmRoute(DM), { hideDms: false })).kind).toBeNull();
    expect(resolveGateView(input(MODS, guildRoute(MODS), { hidePrivate: false })).kind).toBeNull();
    expect(resolveGateView(input(MODS, guildRoute(MODS), { hideDms: false })).kind).toBe("private_channel");
  });

  it("falls back to the URL without the stores", () => {
    expect(resolveGateView(input(undefined, dmRoute(DM)))).toMatchObject({ channelId: DM, kind: "dm", known: true });
    expect(resolveGateView(input(undefined, guildRoute(MODS)))).toMatchObject({ kind: "private_channel", known: true });
    // A thread of a picked channel looks like any channel by URL: unknown, hidden.
    expect(resolveGateView(input(undefined, guildRoute(THREAD)))).toMatchObject({ kind: "private_channel", known: false });
    // Nothing picked: a server channel can't be private.
    expect(resolveGateView(input(undefined, guildRoute(GENERAL), { privateIds: new Set() }))).toMatchObject({ kind: null, known: true });
  });

  it("fails closed mid-navigation and while a channel loads", () => {
    // The URL already says DM, the store still says a server channel.
    expect(resolveGateView(input(GENERAL, dmRoute(DM)))).toMatchObject({ kind: "dm", known: false });
    // The store already says DM, the URL still says a server channel.
    expect(resolveGateView(input(DM, guildRoute(GENERAL)))).toMatchObject({ kind: "dm", known: false });
    // Not loaded yet.
    expect(resolveGateView(input(DM, dmRoute(DM), { channel: null }))).toMatchObject({ kind: "dm", known: false });
    expect(resolveGateView(input(GENERAL, guildRoute(GENERAL), { channel: undefined }))).toMatchObject({
      kind: "private_channel",
      known: false,
    });
    // ...unless nothing there could be hidden.
    expect(resolveGateView(input(GENERAL, guildRoute(GENERAL), { channel: null, privateIds: new Set() }))).toMatchObject({
      kind: null,
    });
  });
});

describe("the gate", () => {
  const view = (channelId: string | null, kind: GateView["kind"], known = true): GateView => ({
    channelId,
    kind,
    known,
    channelRoute: channelId !== null,
  });
  const dm = view(DM, "dm");
  const mods = view(MODS, "private_channel");

  it("covers nothing until live or practising", () => {
    const g = new DmGate();
    expect(g.covers(dm)).toBe(false);
    expect(g.show(dm, true)).toBe(false);
    expect(g.ui(dm, true)).toEqual(NO_GATE);
    expect(g.report(dm)).toEqual({ kind: null, shown: false });
    g.setActive(true);
    expect(g.covers(dm)).toBe(true);
    expect(g.covers(view(GENERAL, null))).toBe(false);
    expect(g.ui(dm, true)).toEqual({ kind: "dm", shown: false, canShow: true });
  });

  it("shows the open DM for this visit only", () => {
    const g = new DmGate();
    g.setActive(true);
    expect(g.show(dm, true)).toBe(true);
    expect(g.covers(dm)).toBe(false);
    expect(g.report(dm)).toEqual({ kind: "dm", shown: true });
    expect(g.ui(dm, true)).toEqual({ kind: "dm", shown: true, canShow: false });
    expect(g.shownChannel(dm)).toBe(DM);

    // Leaving hides it again, and coming back finds it hidden.
    expect(g.observe(mods)).toBe(true);
    expect(g.covers(mods)).toBe(true);
    expect(g.covers(dm)).toBe(true);
  });

  it("hides again on navigation, closing, Hide and the end of the stream", () => {
    const g = new DmGate();
    g.setActive(true);

    g.show(dm, true);
    expect(g.navigate(DM)).toBe(false); // re-selecting the same DM keeps it
    expect(g.navigate(GENERAL)).toBe(true);
    expect(g.covers(dm)).toBe(true);

    g.show(dm, true);
    expect(g.navigate(null)).toBe(true); // to the friends list

    g.show(dm, true);
    expect(g.closed(GROUP)).toBe(false);
    expect(g.closed(DM)).toBe(true);

    g.show(dm, true);
    expect(g.hide()).toBe(true);
    expect(g.hide()).toBe(false);

    g.show(dm, true);
    expect(g.setActive(false)).toBe(true);
    expect(g.covers(dm)).toBe(false); // nothing is captured
    g.setActive(true);
    expect(g.covers(dm)).toBe(true); // the next stream starts hidden
  });

  it("never shows what it isn't sure about, or when Show is off", () => {
    const g = new DmGate();
    g.setActive(true);
    expect(g.show(dm, false)).toBe(false);
    expect(g.ui(dm, false)).toEqual({ kind: "dm", shown: false, canShow: false });
    const unsure = view(DM, "dm", false);
    expect(g.show(unsure, true)).toBe(false);
    expect(g.covers(unsure)).toBe(true);
    expect(g.show(view(GENERAL, null), true)).toBe(false);

    // Shown, then the view becomes uncertain: hidden again.
    g.show(dm, true);
    expect(g.observe(unsure)).toBe(true);
    expect(g.covers(dm)).toBe(true);

    // Shown, then the channel stops being one Veil hides (unpicked, or DMs switched off).
    g.show(mods, true);
    expect(g.observe(view(MODS, null))).toBe(true);
    expect(g.covers(mods)).toBe(true);
  });

  it("reports kinds only", () => {
    const g = new DmGate();
    g.setActive(true);
    g.show(mods, true);
    const json = JSON.stringify([g.report(mods), g.ui(mods, true)]);
    expect(json).not.toContain(MODS);
    expect(json).toContain("private_channel");
  });
});

describe("channel labels", () => {
  it("names a picked channel from what Discord's stores say", () => {
    expect(channelLabel("mods", "Test server")).toBe("#mods (Test server)");
    expect(channelLabel(" mods ", undefined)).toBe("#mods");
    expect(channelLabel(undefined, "Test server")).toBe("A channel in Test server");
    expect(channelLabel(42, null)).toBe("");
    expect([...channelLabel("x".repeat(500), "y")].length).toBe(200);
  });
});
