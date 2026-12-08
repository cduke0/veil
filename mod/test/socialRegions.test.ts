// Friend requests and notes as DOM regions, against a synthetic Discord-like
// DOM with hashed class names. No real Discord markup, ids or names.

import { afterEach, describe, expect, it } from "vitest";
import { pendingRequestIds, type RelationshipStore } from "../src/renderer/discord/modules";
import { measureRegions, resolvedGroups, type RectLike } from "../src/renderer/regions/measure";
import { friendRequestGroup, friendRequestRows, noteBoxes, SELECTOR_GROUPS } from "../src/renderer/regions/selectors";

const INCOMING = "400000000000000001";
const SENT = "400000000000000002";
const FRIEND = "400000000000000003";

/** The Friends page: two requests and a friend, keyed the way Discord's list navigator keys rows. */
const FRIENDS = `
<div class="peopleColumn_pc1">
  <div class="peopleList_pl1">
    <div class="peopleListItem_r1 x" data-list-item-id="people-list___${INCOMING}" data-rect="300,100,600,62"></div>
    <div class="peopleListItem_r1 x" data-rect="300,162,600,62"><div class="listItemContents_c" data-list-item-id="people-list___${SENT}"></div></div>
    <div class="peopleListItem_r1 x" data-list-item-id="people-list___${FRIEND}" data-rect="300,224,600,62"></div>
  </div>
</div>`;

/** A profile popout with a note, a message box elsewhere, and a note box by class. */
const PROFILES = `
<div class="layerContainer_l">
  <div class="userPopoutOuter_o1" data-rect="500,100,300,500">
    <div class="section_s"><div class="frame_f" data-rect="510,400,280,60"><textarea placeholder=""></textarea></div></div>
  </div>
</div>
<div class="channelTextArea_t"><textarea data-rect="300,680,700,40"></textarea></div>
<div class="note_n9 other" data-rect="1000,300,260,48"></div>`;

function rectOf(el: Element): RectLike {
  const r = el.getAttribute("data-rect");
  if (!r) return { x: 0, y: 0, width: 0, height: 0 };
  const [x, y, w, h] = r.split(",").map(Number) as [number, number, number, number];
  return { x, y, width: w, height: h };
}

const VIEW = { w: 1280, h: 720 };

afterEach(() => {
  document.body.innerHTML = "";
});

function relationships(value: unknown, method: "getRelationships" | "getMutableRelationships" = "getRelationships"): RelationshipStore {
  return {
    getName: () => "RelationshipStore",
    addChangeListener: () => undefined,
    removeChangeListener: () => undefined,
    [method]: () => value,
  } as RelationshipStore;
}

describe("friend requests", () => {
  it("reads pending requests from Discord's relationships, old and new shapes", () => {
    const want = new Set([INCOMING, SENT]);
    expect(pendingRequestIds(relationships({ [INCOMING]: 3, [SENT]: 4, [FRIEND]: 1, "5": 2 }))).toEqual(want);
    expect(
      pendingRequestIds(
        relationships(
          new Map<string, unknown>([
            [INCOMING, { type: 3, nickname: null }],
            [SENT, { type: 4 }],
            [FRIEND, { type: 1 }],
          ]),
          "getMutableRelationships",
        ),
      ),
    ).toEqual(want);
    expect(pendingRequestIds(relationships({}))).toEqual(new Set());
    // Can't read them: null (every row gets covered).
    expect(pendingRequestIds(null)).toBeNull();
    expect(pendingRequestIds(relationships(undefined))).toBeNull();
    expect(pendingRequestIds(relationships("nope"))).toBeNull();
    const throwing = relationships(null);
    (throwing as { getRelationships?: () => unknown }).getRelationships = () => {
      throw new Error("x");
    };
    expect(pendingRequestIds(throwing)).toBeNull();
  });

  it("covers only the rows of pending requests", () => {
    document.body.innerHTML = FRIENDS;
    const rows = friendRequestRows(document, new Set([INCOMING, SENT]));
    expect(rows.map(rectOf).map((r) => r.y)).toEqual([100, 162]);
    const m = measureRegions(document, [friendRequestGroup(new Set([INCOMING, SENT]))], { conditions: new Set(), viewport: VIEW, rectOf });
    expect(m.regions).toEqual([
      { key: "friend_requests:0", category: "discord_friend_request", rect: { x: 298, y: 98, w: 604, h: 66 } },
      { key: "friend_requests:1", category: "discord_friend_request", rect: { x: 298, y: 160, w: 604, h: 66 } },
    ]);
    expect(friendRequestRows(document, new Set())).toEqual([]);
  });

  it("fails closed: unknown relationships or rows it can't tell apart are covered", () => {
    document.body.innerHTML = FRIENDS;
    expect(friendRequestRows(document, null)).toHaveLength(3);
    // A Discord update drops the list keys: every row is covered.
    document.body.innerHTML = FRIENDS.replace(/ data-list-item-id="[^"]*"/g, "");
    expect(friendRequestRows(document, new Set([INCOMING]))).toHaveLength(3);
    // Keyed rows without the row class are still found by their key.
    document.body.innerHTML = `<ul><li data-list-item-id="people-list___${INCOMING}" data-rect="0,0,10,10"></li><li data-list-item-id="people-list___${FRIEND}"></li></ul>`;
    expect(friendRequestRows(document, new Set([INCOMING]))).toHaveLength(1);
  });
});

describe("notes", () => {
  it("covers note boxes in profiles and by class, not other text areas", () => {
    document.body.innerHTML = PROFILES;
    expect(noteBoxes(document).map((el) => el.getAttribute("data-rect"))).toEqual(["510,400,280,60"]);
    const notes = SELECTOR_GROUPS.find((g) => g.id === "notes")!;
    const m = measureRegions(document, [notes], { conditions: new Set(), viewport: VIEW, rectOf });
    expect(m.regions.map((r) => [r.category, r.rect.x, r.rect.y])).toEqual(
      expect.arrayContaining([
        ["discord_note", 1000 - 2, 300 - 2],
        ["discord_note", 510 - 2, 400 - 2],
      ]),
    );
    expect(m.regions).toHaveLength(2);
  });
});

describe("in the registry", () => {
  it("both groups are measured with everything else and show up in the self-test", () => {
    document.body.innerHTML = FRIENDS + PROFILES;
    const resolved = resolvedGroups(document, SELECTOR_GROUPS);
    expect(resolved.get("friend_requests")).toBe(true);
    expect(resolved.get("notes")).toBe(true);
    // The registry's default doesn't know the relationships: every row is covered.
    const m = measureRegions(document, SELECTOR_GROUPS, { conditions: new Set(), viewport: VIEW, rectOf });
    const cats = m.regions.map((r) => r.category);
    expect(cats.filter((c) => c === "discord_friend_request")).toHaveLength(3);
    expect(cats.filter((c) => c === "discord_note")).toHaveLength(2);
    // Nothing on screen: nothing reported.
    document.body.innerHTML = "<div></div>";
    expect(measureRegions(document, SELECTOR_GROUPS, { conditions: new Set(), viewport: VIEW, rectOf }).regions).toEqual([]);
  });
});
