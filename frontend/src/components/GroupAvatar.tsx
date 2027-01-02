import { useShallow } from "zustand/react/shallow";
import { useMemo, useState } from "react";
import { Network } from "lucide-react";
import { IdentityGlyph } from "@/components/identity";
import { useChat } from "@/store/chat";
import { useAvatar } from "@/store/avatars";
import { rosterProjection } from "@/lib/rosterProjection";
import { channelMemberAccounts } from "@/features/chat/channelMemberProjection";
import type { ChannelMemberInfo, PeerInfo } from "@/lib/types";

const NO_MEMBERS: ChannelMemberInfo[] = [];
const NO_PEERS: readonly PeerInfo[] = [];

// A signed account binding takes precedence. Only legacy members without
// one need the current roster, and the montage only displays nine keys.
function selectAvatarSeeds(
  members: readonly ChannelMemberInfo[],
  deviceId: string,
  accountId: string,
) {
  const accepted = members.filter((member) => !member.pending);
  const needsRoster = accepted.some((member) => member.account_id == null);
  let previous: readonly PeerInfo[] | undefined;
  let seeds: string[] = [];
  return ({ peers }: { peers: readonly PeerInfo[] }) => {
    const input = needsRoster ? peers : NO_PEERS;
    if (input === previous) return seeds;
    seeds = channelMemberAccounts(accepted, rosterProjection(input), {
      deviceId,
      accountId,
      ownerId: "",
    })
      .slice(0, 9)
      .map((account) => account.accountId ?? account.representative.user_id);
    previous = input;
    return seeds;
  };
}

/**
 * A WeChat-style group avatar: a square montage of up to 9 account identity glyphs/avatars,
 * derived LIVE from the channel's current members when no private/shared photo exists.
 * Each tile is an account's custom avatar if they set
 * one, else their deterministic IdentityGlyph. Falls back to a mesh sigil until members load.
 */
export function GroupAvatar({
  channelId,
  size = 36,
  title,
}: {
  channelId: string;
  size?: number;
  title?: string;
}) {
  const members = useChat((s) => s.channelMembersById[channelId] ?? NO_MEMBERS);
  const myId = useChat((s) => s.myId);
  const myAccountId = useChat((s) => s.myAccountId);

  // A photo explicitly set for this channel (e.g. a club logo from the gallery) wins over
  // the auto-composite — IdentityGlyph(channelId) renders that avatar.
  const custom = useAvatar(channelId);
  const shared = useChat(
    (s) =>
      s.channels.find((channel) => channel.channel_id === channelId)?.metadata
        ?.cover?.content,
  );
  const channelName = useChat(
    (s) => s.channels.find((c) => c.channel_id === channelId)?.name,
  );
  const label = title ?? (channelName || channelId);
  const photo = custom ?? shared;
  const [broken, setBroken] = useState<string>();
  const showPhoto = photo && broken !== photo;
  const selectSeeds = useMemo(
    () =>
      selectAvatarSeeds(showPhoto ? NO_MEMBERS : members, myId, myAccountId),
    [members, myId, myAccountId, showPhoto],
  );
  const seeds = useChat(useShallow(selectSeeds));
  if (showPhoto) {
    return (
      <img
        src={photo}
        onError={() => setBroken(photo)}
        width={size}
        height={size}
        alt={label}
        title={title}
        className="shrink-0 rounded-[28%] object-cover"
      />
    );
  }

  if (seeds.length === 0) {
    return (
      <div
        className="relative flex shrink-0 items-center justify-center rounded-[28%] border border-border bg-secondary text-muted-foreground"
        style={{ width: size, height: size }}
        title={title}
        role="img"
        aria-label={label}
      >
        <IdentityGlyph seed={"group:" + channelId} size={size - 2} />
        <Network
          aria-hidden="true"
          className="absolute bottom-0 right-0 rounded bg-secondary"
          style={{ width: size * 0.45, height: size * 0.45 }}
        />
      </div>
    );
  }

  const cols = Math.ceil(Math.sqrt(seeds.length));
  const cell = Math.max(8, Math.floor((size - (cols + 1)) / cols));
  return (
    <div
      data-testid="group-avatar"
      className="grid shrink-0 place-content-center gap-px overflow-hidden rounded-[28%] bg-secondary"
      style={{
        width: size,
        height: size,
        gridTemplateColumns: `repeat(${cols}, ${cell}px)`,
      }}
      title={title}
      role="img"
      aria-label={label}
    >
      {seeds.map((seed) => (
        <IdentityGlyph
          key={seed}
          seed={seed}
          size={cell}
          className="!rounded-none"
        />
      ))}
    </div>
  );
}
