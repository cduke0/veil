// Where a Go Live happens (DM, group DM, server voice, Stage, call), from the
// channel type. Pure: the caller passes in what ChannelStore returned.

import type { StreamContext, StreamKind } from "@shared/protocol";
import { str } from "./actions";

/** Discord channel types (stable public API values). */
export const ChannelType = {
  GUILD_TEXT: 0,
  DM: 1,
  GUILD_VOICE: 2,
  GROUP_DM: 3,
  GUILD_STAGE_VOICE: 13,
} as const;

export interface ChannelInfo {
  type?: number | null;
  guild_id?: string | null;
}

export interface StreamHint {
  /** STREAM_START's streamType: "guild" | "call". */
  streamType?: string | null;
  guildId?: string | null;
}

export function streamKindFor(channel: ChannelInfo | null | undefined, hint: StreamHint = {}): StreamKind {
  switch (channel?.type) {
    case ChannelType.DM:
      return "dm";
    case ChannelType.GROUP_DM:
      return "group_dm";
    case ChannelType.GUILD_STAGE_VOICE:
      return "stage";
    case ChannelType.GUILD_VOICE:
      return "guild_voice";
  }
  if (str(channel?.guild_id) || str(hint.guildId) || hint.streamType === "guild") return "guild_voice";
  if (hint.streamType === "call") return "call";
  return "unknown";
}

export function streamContextFor(
  action: { guildId?: unknown; channelId?: unknown; streamType?: unknown },
  lookupChannel: (id: string) => ChannelInfo | null | undefined,
): StreamContext {
  const channelId = str(action.channelId);
  let channel: ChannelInfo | null | undefined = null;
  if (channelId) {
    try {
      channel = lookupChannel(channelId);
    } catch {
      channel = null;
    }
  }
  const guildId = str(action.guildId) ?? str(channel?.guild_id);
  return {
    kind: streamKindFor(channel, { streamType: str(action.streamType), guildId }),
    guildId,
    channelId,
  };
}
