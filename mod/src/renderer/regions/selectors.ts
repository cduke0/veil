// The one registry of DOM selectors for areas of Discord to hide while live.
//
// Discord's CSS classes are hashed per build ("privateChannels_a1b2c3",
// "privateChannels__35e86"), so classes are matched by prefix, never by full
// name. Each group lists several fallbacks; every selector that matches
// contributes, and the self-test reports which groups resolved. A missing
// group is a warning, not a block: Streamer Mode and the engine's own
// detection still apply.

import { isChannelId, type Category } from "@shared/config";

/**
 * "gated": an open DM, group DM or picked private channel is hidden by the
 * gate (see gate.ts). Those groups take the gate's category at measure time.
 */
export type GroupCondition = "gated";

export interface SelectorGroup {
  /** Stable id: region keys and self-test check ids derive from it. */
  id: string;
  category: Category;
  selectors: readonly string[];
  /** Only measured while this holds (e.g. a gated DM or private channel is open). */
  when?: GroupCondition;
  /** Matches CSS can't express (e.g. input values). Must not read or keep text. */
  probe?: (root: ParentNode) => Element[];
  /** Cap on regions from this group per frame. */
  max?: number;
}

/** `[class^="p_"], [class*=" p_"]` for each prefix: matches hashed class names by prefix. */
export function cls(...prefixes: string[]): string[] {
  return prefixes.flatMap((p) => [`[class^="${p}_"]`, `[class*=" ${p}_"]`]);
}

const INVITE_LINK_RE = /(?:^|\/\/|\s)(?:www\.)?(?:discord\.gg|discord(?:app)?\.com\/invite)\/[\w-]+/i;

/** Inputs showing an invite link (the "Invite people" modal's copy field). */
export function inviteInputs(root: ParentNode): Element[] {
  const out: Element[] = [];
  let inputs: NodeListOf<HTMLInputElement>;
  try {
    inputs = root.querySelectorAll("input");
  } catch {
    return out;
  }
  for (const input of inputs) {
    // Tested in place, never stored or logged.
    if (INVITE_LINK_RE.test(input.value ?? "")) out.push(input.parentElement ?? input);
  }
  return out;
}

function queryAllSafe(root: ParentNode, selector: string): Element[] {
  try {
    return [...root.querySelectorAll(selector)];
  } catch {
    return [];
  }
}

/** A person's row in Discord's Friends list, and the list navigator key it carries. */
const PEOPLE_KEY_PREFIX = "people-list___";
const PEOPLE_ROWS = [...cls("peopleListItem"), `[data-list-item-id^="${PEOPLE_KEY_PREFIX}"]`].join(", ");
const PEOPLE_KEY_RE = /^people-list___(\d{1,25})$/;

/** Whose row this is: a user id, or null when the row carries no key Veil can read. */
function rowUserId(row: Element): string | null {
  let key: string | null = null;
  try {
    key =
      row.getAttribute("data-list-item-id") ??
      row.querySelector("[data-list-item-id]")?.getAttribute("data-list-item-id") ??
      row.closest("[data-list-item-id]")?.getAttribute("data-list-item-id") ??
      null;
  } catch {
    key = null;
  }
  return key ? (PEOPLE_KEY_RE.exec(key)?.[1] ?? null) : null;
}

/**
 * Rows of the Friends list that are friend requests (incoming or sent).
 * `pending` is the set of their user ids from Discord's relationships; null
 * when those can't be read. Fail closed: without it, or for a row whose
 * person can't be told, the row is covered.
 */
export function friendRequestRows(root: ParentNode, pending: ReadonlySet<string> | null): Element[] {
  const out: Element[] = [];
  const all = queryAllSafe(root, PEOPLE_ROWS);
  // A row and the keyed element inside it are one person.
  const rows = all.filter((el) => !all.some((other) => other !== el && other.contains(el)));
  for (const row of rows) {
    const id = pending ? rowUserId(row) : null;
    if (!pending || id === null || pending.has(id)) out.push(row);
  }
  return out;
}

/** The friend request group for the current relationships (see friendRequestRows). */
export function friendRequestGroup(pending: ReadonlySet<string> | null): SelectorGroup {
  return {
    id: "friend_requests",
    category: "discord_friend_request",
    max: 48,
    selectors: [],
    probe: (root) => friendRequestRows(root, pending),
  };
}

/** Where Discord shows someone's profile (popout, full profile, a DM's side panel). */
const PROFILE_CONTAINERS = cls(
  "userPopoutOuter",
  "userPopoutInner",
  "userProfileOuter",
  "userProfileInner",
  "userProfileModalOuter",
  "userProfileModalInner",
  "biteSizeOuter",
  "fullSizeOuter",
  "profilePanel",
  "userPanelOuter",
);

/**
 * The note box in a profile: the only text area Discord puts there. Covered
 * with its frame. Never reads the note.
 */
export function noteBoxes(root: ParentNode): Element[] {
  return queryAllSafe(root, PROFILE_CONTAINERS.map((p) => `${p} textarea`).join(", ")).map((t) => t.parentElement ?? t);
}

export const SELECTOR_GROUPS: readonly SelectorGroup[] = [
  {
    id: "dm_list",
    category: "discord_dms",
    selectors: [
      ...cls("privateChannels"),
      'nav[aria-label="Private channels"]',
      '[data-list-id^="private-channels"]',
    ],
  },
  // The open channel's area while the gate hides it (DMs, group DMs and
  // picked private channels; the category follows the gate's kind).
  {
    id: "dm_chat",
    category: "discord_dms",
    when: "gated",
    selectors: [...cls("chat"), ...cls("chatContent", "messagesWrapper", "callContainer"), '[data-list-id="chat-messages"]'],
  },
  {
    // Separate from dm_chat: finding only the text box doesn't mean the
    // messages were found (see the gate's fallback in measure.ts).
    id: "dm_composer",
    category: "discord_dms",
    when: "gated",
    selectors: [...cls("channelTextArea")],
  },
  {
    id: "dm_header",
    category: "discord_dms",
    when: "gated",
    selectors: [
      ...cls("upperContainer"),
      'section[aria-label="Channel header"]',
      '[class^="chat_"] > section',
      '[class^="bar_"] [class^="title_"]',
    ],
  },
  {
    id: "dm_members",
    category: "discord_dms",
    when: "gated",
    selectors: [
      ...cls("membersWrap", "profilePanel", "userPanelOuter", "privateChannelRecipientsInviteButton", "searchResultsWrap", "threadSidebar"),
      'aside[class*="membersWrap_"]',
    ],
  },
  {
    id: "invite_links",
    category: "discord_invite",
    max: 48,
    selectors: [
      'a[href*="discord.gg/"]',
      'a[href*="discord.com/invite/"]',
      'a[href*="discordapp.com/invite/"]',
    ],
  },
  {
    id: "invite_embeds",
    category: "discord_invite",
    max: 24,
    selectors: [...cls("invite", "guildInvite", "inviteSplash", "guildInviteContainer")],
  },
  {
    id: "invite_modal",
    category: "discord_invite",
    selectors: [...cls("inviteRow", "inviteRowInput", "inviteLink", "copyInput")],
    probe: inviteInputs,
  },
  {
    id: "account_details",
    category: "discord_account",
    selectors: [...cls("accountProfileCard", "userInfoSection", "fieldList", "accountProfileContainer")],
  },
  {
    id: "account_connections",
    category: "discord_account",
    selectors: [...cls("connectionList", "connectedAccounts", "connectedAccount", "connectionsContainer")],
  },
  {
    id: "account_switcher",
    category: "discord_account",
    selectors: [...cls("accountSwitcher", "switchAccounts", "multiAccount", "accountList")],
  },
  // Replaced at measure time by the runtime with the current friend requests;
  // this default (relationships unknown) covers every row of the Friends list.
  friendRequestGroup(null),
  {
    id: "notes",
    category: "discord_note",
    max: 8,
    selectors: [...cls("note", "noteTextArea", "userNote")],
    probe: noteBoxes,
  },
  {
    id: "toasts",
    category: "discord_toast",
    max: 8,
    selectors: [
      ...cls("toast", "toastContainer", "inAppNotification", "notificationContainer", "notificationPopout"),
      '[class^="layerContainer_"] [role="alert"]',
    ],
  },
];

/** Most picked channels whose list entries are looked for (keeps the selector small). */
export const MAX_ENTRY_IDS = 100;

/**
 * Picked private channels' entries in a server's channel list (and links to
 * them), matched by id. Only digit-only ids ever reach a selector.
 */
export function privateChannelEntries(ids: Iterable<string>): SelectorGroup | null {
  const safe = [...ids].filter(isChannelId).slice(0, MAX_ENTRY_IDS);
  if (safe.length === 0) return null;
  return {
    id: "private_channel_entries",
    category: "discord_private_channel",
    max: 24,
    selectors: safe.flatMap((id) => [`[data-list-item-id="channels___${id}"]`, `a[href$="/${id}"]`]),
  };
}
