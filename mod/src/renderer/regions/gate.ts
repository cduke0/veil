// The DM / private channel gate. While live or practising, an open DM, group
// DM or a server channel the user picked as private is covered whole, unless
// the user pressed Show on it, and then only for that visit: navigating to
// another channel, closing it or the stream ending hides it again.
//
// Pure: the runtime passes in what Discord's stores and the URL say. When the
// two disagree, or the open channel isn't loaded yet, the gate is "unknown":
// the area stays covered and Show isn't offered. Channel ids stay in memory
// here; only kinds ("dm", "private_channel"...) ever leave the page.

import type { DiscordGate, GateKind } from "@shared/protocol";
import { ChannelType } from "../stream/context";

/** What ChannelStore says about a channel (only the fields the gate reads). */
export interface GateChannel {
  type?: unknown;
  parent_id?: unknown;
}

export interface GateInput {
  /** SelectedChannelStore's channel id; undefined when the store is missing. */
  selectedId: string | null | undefined;
  /** ChannelStore's record for `selectedId`; null/undefined when it isn't loaded or the store is missing. */
  channel: GateChannel | null | undefined;
  /** location.pathname */
  pathname: string;
  /** Server channels the user picked as private. */
  privateIds: ReadonlySet<string>;
  /** The DMs and private channels categories are on (the gate hides nothing the user doesn't hide). */
  hideDms: boolean;
  hidePrivate: boolean;
}

export interface GateView {
  /** The open channel, or null. Never leaves the page. */
  channelId: string | null;
  /** The open channel is one the gate hides; null when there's nothing to hide. */
  kind: GateKind | null;
  /** The stores and the URL agree and the channel is loaded. */
  known: boolean;
  /** The URL points at a channel (so its chat is on screen). */
  channelRoute: boolean;
}

export interface ChannelRoute {
  /** "@me" for DMs, else the server id. */
  guildId: string;
  channelId: string | null;
}

/** "/channels/@me/123", "/channels/456/789/1011" -> where Discord is. Null for other pages. */
export function parseChannelRoute(pathname: string): ChannelRoute | null {
  const m = /^\/channels\/(@me|\d+)(?:\/(\d+))?/.exec(pathname);
  if (!m) return null;
  return { guildId: m[1]!, channelId: m[2] ?? null };
}

const THREAD_TYPES: ReadonlySet<number> = new Set([10, 11, 12]);

function str(v: unknown): string | null {
  return typeof v === "string" && v.length > 0 ? v : null;
}

/** The kind the gate hides this channel as, or null. */
export function kindOfChannel(id: string, channel: GateChannel, privateIds: ReadonlySet<string>): GateKind | null {
  if (channel.type === ChannelType.DM) return "dm";
  if (channel.type === ChannelType.GROUP_DM) return "group_dm";
  if (privateIds.has(id)) return "private_channel";
  // Threads and forum posts inside a picked channel.
  const parent = str(channel.parent_id);
  if (parent && typeof channel.type === "number" && THREAD_TYPES.has(channel.type) && privateIds.has(parent)) {
    return "private_channel";
  }
  return null;
}

function allowedKind(kind: GateKind | null, input: GateInput): GateKind | null {
  if (kind === "private_channel") return input.hidePrivate ? kind : null;
  if (kind === "dm" || kind === "group_dm") return input.hideDms ? kind : null;
  return null;
}

/**
 * What's open, from the stores with the URL as a cross-check (and as the
 * only source when the stores are missing). Either one saying "this is a DM
 * or a private channel" is enough to hide it.
 */
export function resolveGateView(input: GateInput): GateView {
  const route = parseChannelRoute(input.pathname);
  const routeId = route?.channelId ?? null;
  const storeAvailable = input.selectedId !== undefined;
  const selected = storeAvailable ? (input.selectedId ?? null) : null;
  let known = true;
  let kind: GateKind | null = null;

  if (selected) {
    const ch = input.channel;
    if (ch && typeof ch.type === "number") kind = kindOfChannel(selected, ch, input.privateIds);
    else known = false; // selected but not loaded yet
  }
  if (route && routeId) {
    if (route.guildId === "@me") kind ??= "dm";
    else if (input.privateIds.has(routeId)) kind ??= "private_channel";
    // Without the stores a thread of a picked channel looks like any other channel.
    else if (!storeAvailable && input.privateIds.size > 0) known = false;
  }
  if (storeAvailable && routeId && selected !== routeId) known = false; // mid-navigation
  if (!known && kind === null) {
    // Can't tell: assume the worst that's possible here.
    if (route?.guildId === "@me" && routeId) kind = "dm";
    else if (input.privateIds.size > 0) kind = "private_channel";
    else if (!route || route.guildId === "@me") kind = selected || routeId ? "dm" : null;
  }
  return {
    channelId: selected ?? routeId,
    kind: allowedKind(kind, input),
    known,
    channelRoute: routeId !== null,
  };
}

/** What the UI shows. */
export interface GateUiState {
  kind: GateKind | null;
  shown: boolean;
  canShow: boolean;
}

export const NO_GATE: GateUiState = { kind: null, shown: false, canShow: false };

export function sameGateState(a: GateUiState, b: GateUiState): boolean {
  return a.kind === b.kind && a.shown === b.shown && a.canShow === b.canShow;
}

/**
 * The state machine. `active` is "live or practising"; `shownId` is the one
 * channel shown for this visit. Everything that ends the visit clears it.
 */
export class DmGate {
  private active = false;
  private shownId: string | null = null;

  get isActive(): boolean {
    return this.active;
  }

  /** Live or practising. Ending the stream hides a shown channel again. Returns true if anything changed. */
  setActive(active: boolean): boolean {
    if (active === this.active) return false;
    this.active = active;
    if (!active) this.shownId = null;
    return true;
  }

  /** Call on every navigation and before every measurement. Leaving the shown channel hides it again. */
  observe(view: GateView): boolean {
    if (this.shownId === null) return false;
    if (view.known && view.kind !== null && view.channelId === this.shownId) return false;
    this.shownId = null;
    return true;
  }

  /**
   * Discord is switching to `channelId` (CHANNEL_SELECT, before its stores
   * catch up): anything else shown is hidden again at once.
   */
  navigate(channelId: string | null): boolean {
    if (this.shownId === null || channelId === this.shownId) return false;
    this.shownId = null;
    return true;
  }

  /** A channel was closed or deleted: if it was the shown one, it's hidden again. */
  closed(channelId: string | null): boolean {
    if (this.shownId === null || channelId !== this.shownId) return false;
    this.shownId = null;
    return true;
  }

  /** The Show button: only for a known, hidden, open channel while active and allowed. */
  show(view: GateView, allowed: boolean): boolean {
    if (!this.canShow(view, allowed)) return false;
    this.shownId = view.channelId;
    return true;
  }

  /** Hide again (Hide button, the app's "hide again", or the engine asking). */
  hide(): boolean {
    if (this.shownId === null) return false;
    this.shownId = null;
    return true;
  }

  canShow(view: GateView, allowed: boolean): boolean {
    return allowed && this.active && view.known && view.kind !== null && view.channelId !== null;
  }

  isShown(view: GateView): boolean {
    return this.active && this.shownId !== null && view.known && view.kind !== null && view.channelId === this.shownId;
  }

  /** The open channel's area must be covered. */
  covers(view: GateView): boolean {
    return this.active && view.kind !== null && !this.isShown(view);
  }

  /** The id shown for this visit, if any (to leave its list entry uncovered). */
  shownChannel(view: GateView): string | null {
    return this.isShown(view) ? this.shownId : null;
  }

  ui(view: GateView, allowed: boolean): GateUiState {
    if (!this.active || view.kind === null) return NO_GATE;
    const shown = this.isShown(view);
    return { kind: view.kind, shown, canShow: !shown && this.canShow(view, allowed) };
  }

  /** What the engine hears: kinds only. */
  report(view: GateView): DiscordGate {
    if (!this.active) return { kind: null, shown: false };
    return { kind: view.kind, shown: this.isShown(view) };
  }
}

/** Longest name kept for a picked channel (mirror of MAX_ENTRY_LEN). */
export const MAX_LABEL_LEN = 200;

/** "#mods (Test server)" from what Discord's stores say; "" when they say nothing. */
export function channelLabel(name: unknown, guild: unknown): string {
  const n = typeof name === "string" ? name.trim() : "";
  const g = typeof guild === "string" ? guild.trim() : "";
  const label = n ? (g ? `#${n} (${g})` : `#${n}`) : g ? `A channel in ${g}` : "";
  return [...label].slice(0, MAX_LABEL_LEN).join("");
}
