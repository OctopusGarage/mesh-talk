import {
  canParticipateChannel,
  channelLifecycle,
  isChannelInvitation,
} from "../channelPermissions";
import type { TFunction } from "i18next";
import type {
  AccountInfo,
  ChannelInfo,
  FavoriteInfo,
  PeerInfo,
  PresenceMap,
} from "@/lib/types";
import { isContactPeer, peerAccountKey } from "@/lib/rosterProjection";
import { displayIdentity } from "@/lib/displayIdentity";
import {
  OFFLINE,
  OFFLINE_FOLD_AGE_SECS,
  presenceStatus,
} from "@/store/presence";
import type { Conversation } from "@/store/chat";

/** The same row contract drives pinned, ordinary and virtualized sections. */
export interface ConversationListRow {
  id: string;
  conv: Conversation;
  pinned: boolean;
  channel: boolean;
  temporary?: boolean;
  subtitle: string;
  prioritizeSubtitle: boolean;
  personal?: boolean;
  /** Native roster evidence, independent of which conversations were opened. */
  neverChatted?: boolean;
  deletable?: boolean;
  /** Rename edits the announced name, not the displayed personal alias. */
  renameName: string;
}

type Favorites = Readonly<
  Record<string, Pick<FavoriteInfo, "pinned" | "custom_alias" | "hidden">>
>;

/** Pure projection: stable source order within pins, contacts, groups and restoration. */
export function conversationList(
  accounts: readonly AccountInfo[],
  channels: readonly ChannelInfo[],
  favorites: Favorites,
  t: TFunction,
  ownAccount?: string,
  personalReady = true,
) {
  const pinnedRows: ConversationListRow[] = [];
  const accountRows: ConversationListRow[] = [];
  const channelRows: ConversationListRow[] = [];
  const hiddenChannels: ConversationListRow[] = [];
  const previousAccountRows: ConversationListRow[] = [];
  if (ownAccount && personalReady) {
    accountRows.push({
      id: ownAccount,
      conv: { kind: "account", id: ownAccount, name: t("personal.title") },
      renameName: t("personal.title"),
      channel: false,
      personal: true,
      pinned: false,
      subtitle: t("personal.description"),
      prioritizeSubtitle: false,
    });
  }
  for (const a of accounts) {
    const id = a.account_id;
    if (id === ownAccount) continue;
    const identity = displayIdentity({ accountId: id, accounts, favorites });
    const renameName = identity.canonicalName;
    const row: ConversationListRow = {
      id,
      renameName,
      channel: false,
      conv: {
        kind: "account",
        id,
        name: identity.name,
      },
      pinned: favorites[id]?.pinned ?? false,
      neverChatted: a.contact_expires_at_ms != null,
      subtitle: t("sidebar.devices", { count: a.device_count }),
      prioritizeSubtitle: false,
    };
    (row.pinned ? pinnedRows : accountRows).push(row);
  }
  for (const c of channels) {
    const id = c.channel_id;
    const participant = canParticipateChannel(c);
    const { accessPending, archived, dissolved, left } = channelLifecycle(c);
    const referenceOnly = c.shared_reference && c.account_access === undefined;
    const lifecycleCaption = c.previous_account
      ? t("conversation.previousAccountChannel")
      : participant
        ? null
        : accessPending
          ? t("conversation.groupAccessPending", {
              defaultValue: "Updating group access…",
            })
          : referenceOnly
            ? t("conversation.sharedReference")
            : dissolved
              ? t("conversation.dissolvedChannel")
              : archived
                ? t("conversation.archivedChannel")
                : left
                  ? t("conversation.leftChannel")
                  : isChannelInvitation(c)
                    ? t("conversation.pendingInvite")
                    : null;
    const row: ConversationListRow = {
      id,
      channel: true,
      ...(c.temporary && { temporary: true }),
      renameName: c.name,
      deletable: !c.previous_account && (left || dissolved),
      conv: {
        kind: "channel",
        id,
        name: favorites[id]?.custom_alias || c.name,
      },
      pinned: !c.previous_account && (favorites[id]?.pinned ?? false),
      subtitle:
        lifecycleCaption ??
        t("conversation.members", { count: c.member_count }),
      prioritizeSubtitle: lifecycleCaption !== null,
    };
    if (c.previous_account && !favorites[id]?.hidden) {
      previousAccountRows.push(row);
      continue;
    }
    (favorites[id]?.hidden
      ? hiddenChannels
      : row.pinned
        ? pinnedRows
        : channelRows
    ).push(row);
  }
  return {
    pinnedRows,
    accountRows,
    channelRows,
    hiddenChannels,
    previousAccountRows,
    listSize: pinnedRows.length + accountRows.length + channelRows.length,
  };
}

const MAX_VISIBLE_OFFLINE = 5;

/** The roster has already separated pins and applied contact visibility. */
export function groupContacts(
  rows: readonly ConversationListRow[],
  presence: PresenceMap,
) {
  const visible: ConversationListRow[] = [];
  const offline: ConversationListRow[] = [];
  for (const row of rows) {
    if (
      row.personal ||
      presenceStatus(presence[row.id] ?? OFFLINE) !== "offline"
    )
      visible.push(row);
    else offline.push(row);
  }
  const age = (row: ConversationListRow) =>
    presence[row.id]?.last_seen_secs ?? Infinity;
  // Stable ties retain roster order. Unknown ages sort last within each group.
  offline.sort(
    (a, b) =>
      Number(!!a.neverChatted) - Number(!!b.neverChatted) || age(a) - age(b),
  );
  const folded: ConversationListRow[] = [];
  let recentCount = 0;
  for (const row of offline) {
    const seconds = presence[row.id]?.last_seen_secs;
    const fold =
      row.neverChatted ||
      (seconds != null && seconds >= OFFLINE_FOLD_AGE_SECS) ||
      recentCount >= MAX_VISIBLE_OFFLINE;
    if (fold) folded.push(row);
    else {
      recentCount++;
      visible.push(row);
    }
  }
  return { visible, folded };
}

/** One result per mounted list. Ageing can reorder or fold rows, but a
 * renewed device deadline alone must not invalidate the entire sidebar. */
export function selectContactGroups(rows: readonly ConversationListRow[]) {
  let previous: ReturnType<typeof groupContacts> | undefined;
  let observed: PresenceMap | undefined;
  const unchanged = (a: ConversationListRow[], b: ConversationListRow[]) =>
    a.length === b.length && a.every((row, i) => row === b[i]);
  return (state: { map: PresenceMap; contactLayout?: PresenceMap }) => {
    const map = state.contactLayout ?? state.map;
    if (previous && observed === map) return previous;
    const next = groupContacts(rows, map);
    observed = map;
    if (
      previous &&
      unchanged(previous.visible, next.visible) &&
      unchanged(previous.folded, next.folded)
    )
      return previous;
    return (previous = next);
  };
}

/** Count accounts once across devices. A route, name or ordering change
 * must not invalidate the sidebar when the same accounts remain present. */
export function selectSidebarAccounts(ownAccount: string) {
  let observed: readonly PeerInfo[] | undefined;
  let accounts: ReadonlySet<string> = new Set();
  return ({ peers }: { peers: readonly PeerInfo[] }) => {
    if (observed === peers) return accounts;
    const next = new Set<string>();
    let added = false;
    for (const peer of peers) {
      if (!isContactPeer(peer)) continue;
      const id = peerAccountKey(peer);
      if (id === ownAccount) continue;
      next.add(id);
      added ||= !accounts.has(id);
    }
    observed = peers;
    if (added || next.size !== accounts.size) accounts = next;
    return accounts;
  };
}

/** Hidden people still prevent a misleading "stranded" prompt. */
export function sidebarPeopleCounts(
  accounts: ReadonlySet<string>,
  presence: PresenceMap,
  hidden: Readonly<Record<string, unknown>>,
  policyLoaded: boolean,
  promptPresence = presence,
) {
  let networkPeople = 0;
  let onlinePeople = 0;
  for (const id of accounts) {
    if (promptPresence[id]?.online) networkPeople++;
    if (presence[id]?.online && policyLoaded && !hidden[id]) onlinePeople++;
  }
  return { networkPeople, onlinePeople };
}
