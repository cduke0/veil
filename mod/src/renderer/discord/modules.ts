// The Discord internals Veil uses, found by shape. Everything here is
// optional: a missing piece degrades to "protection unavailable" (critical)
// or a self-test warning (non-critical), never to a crash.

import { byProps, type Finder, type FluxStore } from "../webpack/finders";

export interface FluxAction {
  type: string;
  [key: string]: unknown;
}

/** FluxDispatcher interceptors return true to drop an action. */
export type Interceptor = (action: FluxAction) => boolean | void;

export interface FluxDispatcher {
  dispatch(action: FluxAction): unknown;
  subscribe(type: string, cb: (action: FluxAction) => void): void;
  unsubscribe(type: string, cb: (action: FluxAction) => void): void;
  addInterceptor(fn: Interceptor): void;
}

export interface ActiveStream {
  streamType?: string;
  guildId?: string | null;
  channelId?: string | null;
  ownerId?: string | null;
}

export interface StreamingStore extends FluxStore {
  getCurrentUserActiveStream?(): ActiveStream | null | undefined;
}

export interface MediaEngineStore extends FluxStore {
  getMediaEngine?(): object | null | undefined;
}

export interface StreamerModeStore extends FluxStore {
  readonly enabled?: boolean;
  /** "Disable Sounds" in effect (the setting while Streamer Mode is on). */
  readonly disableSounds?: boolean;
}

export interface ChannelLike {
  id?: string;
  type?: number;
  guild_id?: string | null;
  /** Threads: the channel they sit in. */
  parent_id?: string | null;
  name?: string;
}

export interface ChannelStore extends FluxStore {
  getChannel?(id: string): ChannelLike | null | undefined;
}

export interface SelectedChannelStore extends FluxStore {
  getChannelId?(): string | null | undefined;
  getVoiceChannelId?(): string | null | undefined;
}

export interface GuildStore extends FluxStore {
  getGuild?(id: string): { name?: string } | null | undefined;
}

export interface UserStore extends FluxStore {
  getCurrentUser?(): { id?: string } | null | undefined;
}

/**
 * Relationships by user id: a type number (3 incoming friend request, 4 sent)
 * or, on newer builds, an object with a `type`. Only ids and types are read.
 */
export interface RelationshipStore extends FluxStore {
  getMutableRelationships?(): unknown;
  getRelationships?(): unknown;
}

export interface DiscordModules {
  dispatcher: FluxDispatcher | null;
  streaming: StreamingStore | null;
  mediaEngine: MediaEngineStore | null;
  streamerMode: StreamerModeStore | null;
  channels: ChannelStore | null;
  selectedChannel: SelectedChannelStore | null;
  users: UserStore | null;
  /** Only for naming a channel the user picks as private (non-critical). */
  guilds: GuildStore | null;
  /** Which people are friend requests, to cover only those rows (non-critical). */
  relationships: RelationshipStore | null;
}

export const STORE_NAMES = {
  streaming: "ApplicationStreamingStore",
  mediaEngine: "MediaEngineStore",
  streamerMode: "StreamerModeStore",
  channels: "ChannelStore",
  selectedChannel: "SelectedChannelStore",
  users: "UserStore",
  guilds: "GuildStore",
  relationships: "RelationshipStore",
} as const;

export const isDispatcher = byProps("dispatch", "subscribe", "unsubscribe", "addInterceptor");

export function findDispatcher(finder: Finder): FluxDispatcher | null {
  return finder.find<FluxDispatcher>("FluxDispatcher", (m) => isDispatcher(m) && typeof (m as FluxDispatcher).addInterceptor === "function");
}

export function resolveModules(finder: Finder): DiscordModules {
  return {
    dispatcher: findDispatcher(finder),
    streaming: finder.store<StreamingStore>(STORE_NAMES.streaming),
    mediaEngine: finder.store<MediaEngineStore>(STORE_NAMES.mediaEngine),
    streamerMode: finder.store<StreamerModeStore>(STORE_NAMES.streamerMode),
    channels: finder.store<ChannelStore>(STORE_NAMES.channels),
    selectedChannel: finder.store<SelectedChannelStore>(STORE_NAMES.selectedChannel),
    users: finder.store<UserStore>(STORE_NAMES.users),
    guilds: finder.store<GuildStore>(STORE_NAMES.guilds),
    relationships: finder.store<RelationshipStore>(STORE_NAMES.relationships),
  };
}

/** Relationship types that are friend requests: incoming (3) and sent (4). */
export const FRIEND_REQUEST_TYPES: ReadonlySet<number> = new Set([3, 4]);

/**
 * The user ids of pending friend requests, or null when Discord's relationships
 * can't be read (then every row of the Friends list is covered: fail closed).
 */
export function pendingRequestIds(store: RelationshipStore | null): Set<string> | null {
  if (!store) return null;
  const raw = tryCall<unknown>(store, "getMutableRelationships") ?? tryCall<unknown>(store, "getRelationships");
  if (!raw || typeof raw !== "object") return null;
  const out = new Set<string>();
  const add = (id: unknown, v: unknown) => {
    const type = typeof v === "number" ? v : v && typeof v === "object" ? (v as { type?: unknown }).type : undefined;
    if (typeof type === "number" && FRIEND_REQUEST_TYPES.has(type) && (typeof id === "string" || typeof id === "number")) out.add(String(id));
  };
  try {
    if (raw instanceof Map) for (const [id, v] of raw) add(id, v);
    else for (const [id, v] of Object.entries(raw)) add(id, v);
  } catch {
    return null;
  }
  return out;
}

/** Call a method that may not exist on this Discord build; undefined on any failure. */
export function tryCall<T>(obj: unknown, method: string, ...args: unknown[]): T | undefined {
  if (!obj || (typeof obj !== "object" && typeof obj !== "function")) return undefined;
  try {
    const fn = (obj as Record<string, unknown>)[method];
    return typeof fn === "function" ? (fn.apply(obj, args) as T) : undefined;
  } catch {
    return undefined;
  }
}

export function currentUserId(m: Pick<DiscordModules, "users">): string | null {
  const u = tryCall<{ id?: unknown }>(m.users, "getCurrentUser");
  return u && typeof u.id === "string" ? u.id : null;
}
