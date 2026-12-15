import type { ChannelInfo } from "@/lib/types";

type ChannelAuthority = Pick<
  ChannelInfo,
  | "owner"
  | "can_manage"
  | "shared_reference"
  | "account_access"
  | "previous_account"
>;

/** Account role is independent of signer availability. Legacy IPC only applies when account access is absent. */
export function canManageChannel(
  channel: ChannelAuthority | null | undefined,
  myDeviceId: string,
): boolean {
  if (!channel || channel.previous_account) return false;
  if (channel.account_access !== undefined)
    return channel.account_access?.role === "owner";
  if (channel.shared_reference) return false;
  if (channel.can_manage !== undefined) return channel.can_manage === true;
  return myDeviceId !== "" && channel.owner === myDeviceId;
}

type ChannelParticipation = Partial<
  Pick<
    ChannelInfo,
    | "account_access"
    | "shared_reference"
    | "pending_invite"
    | "left"
    | "dissolved"
    | "archived"
    | "previous_account"
  >
>;
/** Resolve lifecycle flags from account authority, falling back only for legacy rows. */
export function channelLifecycle(channel: ChannelParticipation | undefined) {
  const access = channel?.account_access;
  if (access === undefined)
    return {
      accessPending: false,
      archived: channel?.archived === true,
      dissolved: channel?.dissolved === true,
      left: channel?.left === true,
    };

  const role = access?.role;
  return {
    accessPending: role === undefined || role === "unknown",
    archived: false,
    dissolved: role === "dissolved",
    left: role === "left",
  };
}

export function canParticipateChannel(
  channel: ChannelParticipation | null | undefined,
): boolean {
  if (!channel || channel.previous_account) return false;
  if (channel.account_access !== undefined)
    return (
      channel.account_access?.role === "owner" ||
      channel.account_access?.role === "member"
    );
  return (
    !channel.shared_reference &&
    !channel.pending_invite &&
    !channel.left &&
    !channel.dissolved &&
    !channel.archived
  );
}
export function isChannelInvitation(
  channel: ChannelParticipation | null | undefined,
): boolean {
  if (!channel || channel.previous_account) return false;
  if (channel.account_access !== undefined)
    return channel.account_access?.role === "invited";
  return channel.pending_invite === true;
}

/** An accepted native account pair is independent of device count or presence.
 * Legacy temporary groups never change shape when members leave. */
export function channelCapabilities(channel?: ChannelInfo, self?: string) {
  const temporary = channel?.temporary;
  const fixed = temporary?.fixed_pair === true;
  const peer = channel?.temporary_peer;
  const access = channel?.account_access;
  return {
    directPeer:
      fixed &&
      peer &&
      self &&
      peer !== self &&
      access?.account_id === self &&
      !channel?.shared_reference &&
      !channel?.directory_reconciling &&
      !channel?.pending_invite &&
      !channel?.archived &&
      !channel?.left &&
      !channel?.dissolved &&
      canParticipateChannel(channel)
        ? peer
        : undefined,
    groupVoice: !fixed,
    manageMembers: !fixed,
    groupSettings: !temporary,
    announcements: !temporary,
    transferOwnership: !temporary,
  };
}
