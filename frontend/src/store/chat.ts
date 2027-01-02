import { personal, type Saved } from "@/lib/personalStickers";
import { isImage } from "@/lib/mediaTypes";
import { forgetContactLastSeen } from "./presence";
import { isNativeWindowMinimized } from "@/lib/nativeWindowVisibility";
import {
  resetOutgoingMediaPreviews,
  pruneOutgoingMediaPreviews,
} from "./outgoingMediaPreviews";
import { createRosterObservation } from "@/lib/rosterObservation";
import { presence as rosterPresenceApi } from "@/lib/api/diagnostics";
import type { RosterTicket } from "@/lib/syncInvalidation";
import { groupOperationObservation } from "./outgoingIntent/groupOperations";
import { receptionKinds } from "@/lib/api/reception";
import {
  scheduleRefreshDeadline,
  startRecoveryRefresh,
  RECOVERY_REFRESH_MS,
} from "@/lib/recoveryRefresh";
import {
  expireCompatibility,
  visibleUntil,
  startChatExpiry,
} from "./chatExpiry";
import {
  reception as receptionApi,
  type HostReception,
} from "@/lib/api/reception";
import { createReceptionDelivery } from "./receptionDelivery";
import {
  restoreReceptionSnapshot,
  type ReceptionSnapshot,
  saveReceptionSnapshot,
} from "@/lib/receptionSnapshot";
import type { NodeIdentity, PersonalConversationState } from "@/lib/types";
import { useDrafts } from "./drafts";
import { usePacks } from "./packs";
import { stickerPackId, stickerById } from "@/lib/stickerPacks";
import { attachOrigin, splitOrigin } from "@/lib/stickerOrigin";
import { snapshotSticker } from "@/lib/stickerMedia";
import { mentionIndex, mentionsName } from "@/lib/mentions";
import { useAuth } from "./auth";
import {
  createContactExpiry,
  createRosterRefresh,
  createContactHistoryRefresh,
  UNKNOWN_SENDER_REPAIR_MS,
} from "./rosterRefresh";
import {
  notifySyncInvalidation,
  setPushStateSupport,
  supportsPushState,
} from "@/lib/syncInvalidation";
import { NativeReadUnavailable, readWithDeadline } from "@/lib/readDeadline";
import { releaseOutgoingMediaPreview } from "./outgoingMediaPreviews";
import { notifyIncomingFileDismissed } from "@/lib/incomingFileDismissal";
import { saveAttachment } from "@/lib/attachmentSave";
import { create } from "zustand";
import { createChannelActions, type ChannelActions } from "./channelActions";
import { createChannelRefresh } from "./channelRefresh";
import { chat } from "@/lib/api/chat";
import { contactPolicy, favorites as favoritesApi } from "@/lib/api/contacts";
import { errorMessage } from "@/lib/error";
import { clientCompatibilityIssue } from "@/lib/clientCompatibility";
import { useSettings } from "./settings";
import { createMessageAlert, bindActionSounds } from "@/lib/ringtones";
import { subscribeNodeEvents } from "@/lib/events";
import {
  loadPendingUnread,
  loadUnread,
  queueReceptionPersistence,
  flushReceptionPersistence,
  loadReceptionLedger,
  loadUnreadOverflow,
  loadFullHistoryBaselines,
} from "@/lib/unreadStorage";
import {
  emptyReception,
  markConversationsRead,
  suppressIdentities,
  expireReception,
  applyAccountSeen,
  mergeReception,
  receiveIdentity,
  viewIdentities,
  receptionPatch,
  type ConversationReception,
} from "./reception";
import {
  applyChatCallSignal,
  observeCallPeerRoster,
  applyChatFileProgress,
  applyChatProfile,
  chatAudioBusy,
  finishChatAvatarIdentity,
  resetChatFileAvailability,
  resetChatFiles,
  stopChatCalls,
  syncChatAvatarIdentity,
} from "./chatRuntimeEffects";
import {
  captureOwner,
  captureChatOwner,
  registerRuntimeSnapshot,
} from "./ownership";
import {
  type OutgoingIntentContext,
  sendIntent,
  beginSendIntent,
  dispatchIntent,
  refreshDeliveryStatuses,
  refreshGroupOperationIntents,
  cancelGroupOperationIntent,
  settleGroupSendIntents,
  submitGroupControlIntent,
} from "./outgoingIntent";
import type { GroupOperationOutcome } from "./accountGroupOperations";
import {
  type ConversationHistoryState,
  emptyConversationHistory,
  reloadConversation,
  requestConversationReload,
  requestLiveHistory,
  resumeLiveHistory,
  revealConversationIdentity,
  scanConversationHistory,
} from "./conversationHistory";
import {
  convKey,
  completeSendIntentState,
  expireConversationMessages,
  openConversationState,
  withConversationCacheBudget,
  deleteConversationMessage,
  clearConversationMessages,
} from "./conversationState";
export { convKey, fromHistoryItem } from "./conversationState";
import type {
  AccountInfo,
  ChannelInfo,
  ChannelMemberInfo,
  ChannelMessageEvent,
  DmReceivedEvent,
  FavoriteInfo,
  FileReceivedEvent,
  PeerInfo,
  ReactionInfo,
  ReceptionCursor,
  ReceptionScope,
} from "@/lib/types";
import type {
  ClientCompatibilityIssue,
  ClientCompatibilityObservation,
} from "@/lib/clientCompatibility";

import type {
  ChatMessage,
  Conversation,
  SearchTarget,
} from "./conversationModel";
export type {
  ConvKind,
  ChatMessage,
  Conversation,
  SearchTarget,
} from "./conversationModel";

/** Cap on the received-files tray list. */
const INCOMING_FILES_CAP = 300;

export interface IncomingFile {
  wallClock?: number;
  conversationKey?: string;
  messageId?: string | null;
  protection?: import("@/lib/types").MessageProtection | null;
  expiresAtMs?: number | null;
  fromName: string;
  name: string;
  size: number;
  mime: string;
  fileConv: string;
  /** Inline media (media button) vs generic attachment (attach button), by sender intent. */
  media: boolean;
}

/** Stable empty favorites map so a "no favorites yet" selector keeps a constant ref. */
export const NO_FAVORITES: Record<string, FavoriteInfo> = {};

/** The name to show for a contact: its user-set alias if any, else the announced name. */
export function displayName(
  favorites: Record<string, FavoriteInfo>,
  id: string,
  announced: string,
): string {
  return favorites[id]?.custom_alias || announced;
}

/** Total boot window, including time spent waiting for native reads. */
const BOOT_TIMEOUT_MS = 30_000;
const BOOT_POLL_MS = 500;
const BOOT_RECOVERY_INTERVAL_MS = 10_000;

/** Both startup and full runtime identities bind persisted reception exactly once. */
function applyVerifiedIdentity(
  set: Set,
  identity: NodeIdentity,
  ready: boolean,
  committed: ReceptionSnapshot | null = null,
) {
  const owner = identity.owner;
  const acct = identity.account_id;
  const persistedUnread = committed?.unread ?? loadUnread(owner, acct);
  const persistedPendingUnread =
    committed?.pendingUnknownUnread ?? loadPendingUnread(owner, acct);
  const persistedReception = emptyReception(
    committed?.ledger ?? loadReceptionLedger(owner, acct),
    committed?.overflowUnread ?? loadUnreadOverflow(owner, acct),
  );
  set((state) => {
    const sameScope = state.unreadOwner === owner && state.myAccountId === acct;
    const invalidateScope = state.unreadOwner !== "" && !sameScope;
    const replacedScope =
      invalidateScope ||
      (state.myAccountId !== "" && state.myAccountId !== acct);
    if (replacedScope) resetOutgoingMediaPreviews();
    const retainLive =
      sameScope &&
      (!committed || state.deliveryRuntime === identity.runtime_id);
    const hydrated = retainLive
      ? state
      : mergeReception(
          { ...persistedReception, unread: persistedUnread },
          replacedScope || committed
            ? { ...emptyReception(), unread: {} }
            : state,
        );
    const expiryPatch = receptionPatch(
      hydrated,
      expireReception(hydrated, Date.now()),
    );
    const reception = { ...hydrated, ...expiryPatch };
    const unread = reception.unread;
    const pendingUnknownUnread = retainLive
      ? state.pendingUnknownUnread
      : { ...persistedPendingUnread };
    if (!sameScope && !replacedScope)
      for (const [sender, count] of Object.entries(state.pendingUnknownUnread))
        pendingUnknownUnread[sender] = Math.min(
          1_000_000,
          (pendingUnknownUnread[sender] ?? 0) + count,
        );
    return {
      ...(invalidateScope ? invalidateConversationIdentity(state) : {}),
      ...expiryPatch,
      ...(!retainLive
        ? {
            ...reception,
            accountSeen: reception.accountSeen,
            historyBaselines: Object.keys(persistedReception.ledger),
            historyFullBaselines:
              committed?.historyFullBaselines ??
              loadFullHistoryBaselines(owner, acct),
            ...(committed ? { reception: committed.reception } : {}),
          }
        : {}),
      identityEpoch: invalidateScope
        ? state.identityEpoch + 1
        : state.identityEpoch,
      historyRevision: identity.history_revision ?? null,
      myId: identity.device_id,
      myAccountId: acct,
      unread,
      pendingUnknownUnread,
      unreadOwner: owner,
      receptionCursor:
        committed?.cursor ??
        (state.deliveryRuntime && state.deliveryRuntime === identity.runtime_id
          ? state.receptionCursor
          : null),
      installedRuntime: identity.runtime_id ?? null,
      deliveryRuntime: identity.supports_bounded_delivery
        ? (identity.runtime_id ?? null)
        : null,
      ready,
      bootFailed: false,
    };
  });
}

/**
 * Poll my_id/account_id until the node finishes opening (post-login KDF unlock takes a
 * moment), then mark ready and refresh the roster. Returns true once ready, false if the
 * boot window is exhausted. `isCancelled` lets a caller (e.g. logout) abort the loop;
 * when cancelled we stop quietly without flipping any flags.
 */
async function pollUntilReady(
  set: Set,
  get: Get,
  isCancelled: () => boolean,
  singleAttempt = false,
  waitForHint?: (timeout: number) => Promise<void>,
): Promise<boolean> {
  const deadline = performance.now() + BOOT_TIMEOUT_MS;
  while (performance.now() < deadline && !isCancelled()) {
    const owner = captureOwner().owner;
    if (!owner) return false;
    const identityEpoch = get().identityEpoch;
    const superseded = () =>
      isCancelled() || get().identityEpoch !== identityEpoch;
    let observedStartup:
      Awaited<ReturnType<typeof chat.ownerStartupIdentity>> | undefined;
    try {
      const identity = await readWithDeadline(
        () => chat.ownerIdentity(owner),
        Math.min(10_000, deadline - performance.now()),
      );
      if (superseded() || performance.now() >= deadline) return false;
      if (identity.owner !== owner)
        throw new Error("Node identity is not ready for this owner");
      // Remember the native ticket even when the node was already ready at the
      // first poll, so a later transient outage cannot look like a new startup.
      const startup = await readWithDeadline(
        () => chat.ownerStartupIdentity(owner),
        Math.max(1, Math.min(2_000, deadline - performance.now())),
      ).catch(() => undefined);
      if (superseded() || performance.now() >= deadline) return false;
      if (startup === null && get().startupId !== null) {
        observedStartup = null;
        throw new Error("Runtime startup retired during identity observation");
      }
      if (startup?.owner === owner && startup.startup_id) {
        if (
          startup.phase !== "ready" ||
          startup.account_id !== identity.account_id ||
          startup.device_id !== identity.device_id
        ) {
          observedStartup = startup;
          throw new Error(
            "Runtime startup changed during identity observation",
          );
        }
        set({ startupId: startup.startup_id });
      }
      if (
        identity.display_name &&
        useAuth.getState().user?.id === owner &&
        useAuth.getState().user?.display_name !== identity.display_name
      )
        useAuth.setState((state) => ({
          user: state.user
            ? { ...state.user, display_name: identity.display_name! }
            : null,
        }));
      let committed: ReceptionSnapshot | null = null;
      if (
        identity.supports_bounded_delivery &&
        identity.runtime_id &&
        get().deliveryRuntime !== identity.runtime_id
      ) {
        committed = await restoreReceptionSnapshot({
          owner,
          account_id: identity.account_id,
          device_id: identity.device_id,
          runtime_id: identity.runtime_id,
        });
        if (superseded() || performance.now() >= deadline) return false;
      }
      applyVerifiedIdentity(set, identity, true, committed);
      const acct = identity.account_id;
      setPushStateSupport(identity.supports_push_state ? owner : null);
      syncChatAvatarIdentity(
        acct,
        () => !isCancelled(),
        !!identity.supports_bounded_delivery,
      );
      // Identity completes boot. Roster/history hydration owns its separate
      // bounded lane and must not extend the startup deadline or hold bootBusy.
      void get().refreshRoster();
      return true;
    } catch {
      if (superseded()) return false;
      try {
        const startup =
          observedStartup !== undefined
            ? observedStartup
            : await readWithDeadline(
                () => chat.ownerStartupIdentity(owner),
                Math.max(1, Math.min(2_000, deadline - performance.now())),
              );
        if (superseded() || performance.now() >= deadline) return false;
        if (startup === null && get().startupId !== null) {
          resetOutgoingMediaPreviews();
          resetChatFileAvailability();
          set((state) => ({
            ...invalidateConversationIdentity(state),
            identityEpoch: state.identityEpoch + 1,
            myId: "",
            myAccountId: "",
            startupId: null,
          }));
        }
        if (startup?.owner === owner && startup.startup_id) {
          const hasIdentity =
            (startup.phase === "identity" || startup.phase === "ready") &&
            Boolean(startup.account_id && startup.device_id);
          const changed = get().startupId !== startup.startup_id;
          if ((changed || !hasIdentity) && get().myAccountId) {
            resetOutgoingMediaPreviews();
            resetChatFileAvailability();
            set((state) => ({
              ...invalidateConversationIdentity(state),
              identityEpoch: state.identityEpoch + 1,
              myId: "",
              myAccountId: "",
            }));
          }
          set({ startupId: startup.startup_id });
          if (hasIdentity)
            applyVerifiedIdentity(
              set,
              {
                owner,
                device_id: startup.device_id!,
                account_id: startup.account_id!,
              },
              false,
            );
        }
      } catch {
        // Older native hosts and transient observation failures retain the
        // existing full-runtime retry path; they never grant startup identity.
      }
      if (isCancelled() || singleAttempt) return false;
      const remaining = deadline - performance.now();
      if (remaining <= 0) return false;
      const retryAfter = Math.min(BOOT_POLL_MS, remaining);
      if (waitForHint) await waitForHint(retryAfter);
      else await new Promise((resolve) => setTimeout(resolve, retryAfter));
    }
  }
  return false;
}

/** Invalidate every history projection after durable account-personal deletion. */
function deletedChatState(state: ChatState, key: string): Partial<ChatState> {
  const without = <T>(values: Record<string, T>): Record<string, T> =>
    Object.fromEntries(Object.entries(values).filter(([id]) => id !== key));
  return {
    ...clearConversationMessages(state, key),
    reactions: without(state.reactions),
    unread: without(state.unread),
    unreadIds: without(state.unreadIds),
    lateUnreadIds: without(state.lateUnreadIds),
    overflowUnread: without(state.overflowUnread),
    ledger: without(state.ledger),
    reception: without(state.reception),
    ...(state.accountSeen ? { accountSeen: without(state.accountSeen) } : {}),
    cacheOrder: state.cacheOrder.filter((id) => id !== key),
    historyBaselines: state.historyBaselines.filter((id) => id !== key),
    historyFullBaselines: state.historyFullBaselines.filter((id) => id !== key),
    historyScanQueue: state.historyScanQueue.filter(
      (conversation) => convKey(conversation) !== key,
    ),
  };
}

// --- per-conversation API dispatch ----------------------------------------

/** Native account ownership is authoritative, including certified sibling devices. */
export function reactionFromMe(
  reaction: ReactionInfo,
  _selfId?: string,
): boolean {
  return reaction.from_me;
}
/** Whether this conversation is a channel (drives the `is_channel` flag on the lifecycle
 * commands; 1:1 chats are account-addressed). */
const isChannelConv = (c: Conversation) => c.kind === "channel";

export interface ChatState
  extends ConversationHistoryState, OutgoingIntentContext, ChannelActions {
  onChannelHistoryLoaded: (group: string) => void;
  bootBusy: boolean;
  bootRequest: number;
  /** Native startup ticket; distinct from the frontend run and account identity. */
  startupId: string | null;
  receptionCursor: ReceptionCursor | null;
  /** Runtime identity exists independently of the bounded receipt protocol. */
  installedRuntime: string | null;
  deliveryRuntime: string | null;
  rosterRequest: number;
  favoritesRequest: number;
  ready: boolean;
  personalConversationStates: Record<string, PersonalConversationState>;
  personalHistoryFloors: Record<string, string>;
  myAccountId: string;
  expiryNow: number;
  peers: PeerInfo[];
  accounts: AccountInfo[];
  channels: ChannelInfo[];
  /** Each channel's members (by channel_id), cached for the composite group avatar. */
  channelMembersById: Record<string, ChannelMemberInfo[]>;
  searchTarget: (SearchTarget & { key: string; request: number }) | null;
  unreadOwner: string;
  pendingUnknownUnread: Record<string, number>;
  members: ChannelMemberInfo[];
  // The active channel's owner (device user_id). Only the owner may change membership.
  channelOwner: string;
  incomingFiles: IncomingFile[];
  // Per-contact UI prefs (pin + custom alias), keyed by account_id/channel_id. Persisted
  // on the Rust side; mirrored here so the sidebar can sort/rename without a roundtrip.
  favorites: Record<string, FavoriteInfo>;
  error: string | null; // transient action error (file/reaction send), surfaced to the user
  compatibilityNotice: ClientCompatibilityIssue | null;
  compatibilityByAccount: Record<string, ClientCompatibilityObservation>;
  bootFailed: boolean; // identity did not resolve within the latest boot window

  resetForLock: () => void;
  cancelGroupOperation: (id: string) => Promise<GroupOperationOutcome>;
  refreshGroupOperations: () => Promise<void>;
  start: () => () => void;
  retryBoot: (background?: boolean) => void;
  loadFavorites: () => Promise<void>;
  togglePinned: (id: string, pinned: boolean) => Promise<void>;
  setChannelHidden: (id: string, hidden: boolean) => Promise<void>;
  setAlias: (id: string, alias: string | null) => Promise<boolean>;
  dismissFile: (fileConv: string) => void;
  clearError: () => void;
  setCompatibilityNotice: (issue: ClientCompatibilityIssue | null) => void;
  setCompatibilityIssues: (
    accountIds: string[],
    issue: ClientCompatibilityIssue | null,
  ) => void;
  refreshRoster: () => Promise<void>;
  refreshChannels: (channelId?: string | null) => Promise<void>;
  deleteContact: (account: string, clearHistory?: boolean) => Promise<boolean>;
  deleteLeftChannel: (channelId: string) => Promise<boolean>;
  open: (c: Conversation, target?: SearchTarget) => Promise<void>;
  markActiveRead: () => void;
  markConversationRead: (key: string) => void;
  markAllRead: () => void;
  dismissPendingUnread: (sender: string) => void;
  applyAccountReadReceipts: (
    owner: string,
    accountId: string,
    key: string,
    ids: string[],
  ) => void;
  markLegacyActiveRead: () => void;
  markMessagesViewed: (key: string, ids: string[]) => void;
  revealUnread: (key: string, id: string) => Promise<boolean>;
  send: (text: string, replyTo: string | null) => Promise<void>;
  admitTextAndWait: (
    text: string,
    replyTo: string | null,
    expiresAtMs?: number | null,
    protection?: import("@/lib/types").MessageProtection | null,
  ) => Promise<boolean>;
  admitText: (
    text: string,
    replyTo: string | null,
    expiresAtMs?: number | null,
    protection?: import("@/lib/types").MessageProtection | null,
  ) => boolean;
  dismissFailedSend: (clientId: string) => void;
  retry: (clientId: string) => Promise<void>;
  sendFile: (
    path: string,
    media: boolean,
    expiresAtMs?: number | null,
    localPreview?: Blob,
    transferMode?: import("@/lib/types").AttachmentTransferMode,
    staged?: { imageDimensions?: [number, number] },
  ) => Promise<void>;
  admitImage: (
    path: string,
    protection: import("@/lib/types").MessageProtection,
    expiresAtMs?: number | null,
    onAccepted?: () => void,
  ) => Promise<"refused" | "failed" | "accepted">;
  saveFile: (fileConv: string, dest: string) => Promise<void>;
  toggleReaction: (
    target: string,
    emoji: string,
    remove?: boolean,
  ) => Promise<void | string | GroupOperationOutcome>;
  /** Delete one message from this device only (local). */
  deleteMessage: (target: string) => Promise<void>;
  /** Recall (unsend) one of my own messages within the 2-minute window. */
  recallMessage: (target: string) => Promise<boolean>;
  /** Clear all local history for the active conversation. */
  clearConversation: () => Promise<boolean>;
  /** Send an animated sticker (by id) as its own message; `fallback` is its emoji char. */
  sendSticker: (
    stickerId: string,
    fallback: string,
    expiresAtMs?: number | null,
    saved?: Saved,
  ) => Promise<void>;
}

function invalidateConversationIdentity(state: ChatState): Partial<ChatState> {
  return {
    compatibilityNotice: null,
    compatibilityByAccount: {},
    accountSeen: undefined,
    personalConversationStates: {},
    personalHistoryFloors: {},
    ...emptyConversationHistory(),
    historyRevision: state.historyRevision,
    activeRequest: state.activeRequest,
    loadingRequest: state.loadingRequest,
    ready: false,
    unreadOwner: "",
    pendingUnknownUnread: {},
    searchTarget: null,
    members: [],
    channelOwner: "",
    statusBusy: false,
    groupOperations: {},
    groupOperationIssue: undefined,
  };
}

/** One empty session snapshot for initial state, login, and app lock. */
function emptySessionData() {
  return {
    accountSeen: undefined,
    personalConversationStates: {},
    personalHistoryFloors: {},
    ...emptyConversationHistory(),
    expiryNow: Date.now(),
    identityEpoch: 0,
    bootBusy: false,
    bootRequest: 0,
    startupId: null,
    receptionCursor: null,
    installedRuntime: null,
    deliveryRuntime: null,
    statusBusy: false,
    groupOperations: {},
    groupOperationIssue: undefined,
    rosterRequest: 0,
    favoritesRequest: 0,
    ready: false,
    myId: "",
    myAccountId: "",
    peers: [],
    accounts: [],
    channels: [],
    channelMembersById: {},
    searchTarget: null,
    unreadOwner: "",
    pendingUnknownUnread: {},
    members: [],
    channelOwner: "",
    incomingFiles: [],
    favorites: NO_FAVORITES,
    error: null,
    compatibilityNotice: null,
    compatibilityByAccount: {},
    bootFailed: false,
  };
}

// The coordinator captures owner/runtime authority when work is requested.
// Its callbacks are lazy because the store itself is initialized below.
const channelRefresh = createChannelRefresh({
  read: () => useChat.getState(),
  write: (patch) => {
    useChat.setState((state) => {
      const next = patch(state);
      if (next.channels)
        next.channels = next.channels.filter((channel) => {
          const personal =
            state.personalConversationStates[`channel:${channel.channel_id}`];
          return !(personal?.hidden && personal.local_cleanup_complete);
        });
      return next;
    });
    refreshChannelRecovery(useChat.setState, useChat.getState);
  },
  capture: () => captureChat(useChat.getState),
  commands: chat,
});

const rosterRefresh: () => Promise<void> = createRosterRefresh({
  capture: () => captureChat(useChat.getState),
  refresh: (hasPending) =>
    refreshRosterSnapshot(useChat.setState, useChat.getState, hasPending),
});

const presenceRosterRefresh = createRosterRefresh<RosterTicket>({
  capture: () => captureChat(useChat.getState),
  refresh: (hasPending, ticket) =>
    refreshRosterSnapshot(
      useChat.setState,
      useChat.getState,
      hasPending,
      true,
      ticket,
    ),
});

/** Apply explicit local-complete floors before archive work can refill deleted caches. */
function applyPersonalConversationStates(
  rawSet: Set,
  get: Get,
  lease: ReturnType<typeof captureChat>,
  rows: PersonalConversationState[] | null,
): { changed: boolean; reloadActive: boolean } {
  if (
    !lease.current() ||
    !lease.owner ||
    !Array.isArray(rows) ||
    rows.some(
      (row) =>
        !row ||
        !["account", "channel"].includes(row.conversation?.kind) ||
        typeof row.conversation.id !== "string" ||
        typeof row.hidden !== "boolean" ||
        typeof row.local_cleanup_complete !== "boolean" ||
        (row.history_floor !== null && typeof row.history_floor !== "string"),
    )
  )
    return { changed: false, reloadActive: false };
  const states = Object.fromEntries(
    rows.map((row) => [convKey({ ...row.conversation, name: "" }), row]),
  );
  if (
    JSON.stringify(states) === JSON.stringify(get().personalConversationStates)
  )
    return { changed: false, reloadActive: false };
  let reloadActive = false;
  rawSet((state) => {
    let next = {
      ...state,
      personalConversationStates: states,
      personalHistoryFloors: { ...state.personalHistoryFloors },
    };
    for (const [key, personal] of Object.entries(states)) {
      if (!personal.local_cleanup_complete) continue;
      if (
        personal.history_floor &&
        next.personalHistoryFloors[key] !== personal.history_floor
      ) {
        reloadActive ||=
          !personal.hidden && !!next.active && convKey(next.active) === key;
        useDrafts.getState().discard(lease.owner!, lease.generation, key);
        next = { ...next, ...deletedChatState(next, key) };
        next.personalHistoryFloors[key] = personal.history_floor;
      }
      if (personal.hidden) {
        const { kind, id } = personal.conversation;
        if (kind === "account")
          next.accounts = next.accounts.filter(
            (account) => account.account_id !== id,
          );
        else
          next.channels = next.channels.filter(
            (channel) => channel.channel_id !== id,
          );
        const unread = { ...next.unread };
        delete unread[key];
        next.unread = unread;
        if (next.active && convKey(next.active) === key)
          next = {
            ...next,
            active: null,
            members: [],
            channelOwner: "",
            searchTarget: null,
            historyError: null,
            historyFailure: null,
            activeRequest: next.activeRequest + 1,
            loading: false,
          };
      }
    }
    return next;
  });
  return { changed: true, reloadActive };
}

let rosterObservationSequence = 0;
let publishedRosterObservation = 0;
let publishedIdentityObservation = 0;

// Qualification for skipping a descriptive account read, never an authority cache.
let publishedAccountRoster: {
  projection: string;
  current(): boolean;
} | null = null;
// One publication order for account-list reads initiated by either discovery,
// full reconciliation, or a contact deadline/first committed message.
let accountObservationFloor = 0;
function visibleAccountRows(rows: AccountInfo[], state: ChatState) {
  return rows.filter((row) => {
    const personal =
      state.personalConversationStates[`account:${row.account_id}`];
    return !(personal?.hidden && personal.local_cleanup_complete);
  });
}
const refreshContactRows = createRosterRefresh({
  capture: () => captureChat(useChat.getState),
  refresh: async (hasPending) => {
    const get = useChat.getState;
    const lease = captureChat(get);
    const observation = ++rosterObservationSequence;
    const current = () =>
      lease.current() &&
      get().ready &&
      !hasPending() &&
      observation >= accountObservationFloor;
    try {
      const rows = await readWithDeadline(() => chat.listAccounts());
      if (!current()) return;
      const identity = await readWithDeadline(() =>
        chat.ownerIdentity(lease.owner!),
      );
      const state = get();
      if (
        !current() ||
        identity.owner !== lease.owner ||
        identity.account_id !== state.myAccountId ||
        identity.device_id !== state.myId ||
        (identity.runtime_id !== undefined &&
          identity.runtime_id !== state.installedRuntime)
      )
        return;
      accountObservationFloor = observation;
      const accounts = visibleAccountRows(rows, state);
      if (JSON.stringify(accounts) !== JSON.stringify(state.accounts))
        useChat.setState({ accounts });
    } catch {
      // Retain the last published list. Activation and the existing recovery
      // refresh retry an unavailable native snapshot without a hot deadline.
    }
  },
});
function requestContactRoster(): Promise<void> {
  if (!useChat.getState().ready) return Promise.resolve();
  accountObservationFloor = ++rosterObservationSequence;
  return refreshContactRows();
}
const contactHistoryHints = createContactHistoryRefresh(requestContactRoster);

function accountRosterProjection(peers: PeerInfo[]): string {
  return JSON.stringify(
    peers
      .map(({ user_id, account_id, name, post_office, online }) =>
        JSON.stringify([user_id, account_id, name, post_office, online]),
      )
      .sort(),
  );
}

function transientIdentityRead(error: unknown) {
  return (
    error instanceof NativeReadUnavailable || runtimeAdmissionTimeout(error)
  );
}

function runtimeAdmissionTimeout(error: unknown) {
  return (
    typeof error === "object" &&
    error !== null &&
    "kind" in error &&
    error.kind === "internal" &&
    "message" in error &&
    error.message === "runtime admission timed out"
  );
}

async function refreshRosterSnapshot(
  rawSet: Set,
  get: Get,
  hasPending: () => boolean,
  presenceOnly = false,
  ticket?: RosterTicket,
) {
  const lease = captureChat(get);
  const set = guardedSet(rawSet, lease.current);
  if (!lease.current()) return;
  if (!get().ready) return;
  const observation = ++rosterObservationSequence;
  // Presence observations must not cancel a full state refresh in flight.
  const request = get().rosterRequest + (presenceOnly ? 0 : 1);
  if (!presenceOnly) set({ rosterRequest: request });
  const requestCurrent = () =>
    lease.current() && get().rosterRequest === request && !hasPending();
  try {
    // A qualified roster event already carries an exact-runtime identity with
    // its peer snapshot. If it fails, distinguish lost runtime authority from
    // an unavailable roster using the owning identity command.
    let observed:
      Awaited<ReturnType<typeof rosterPresenceApi.observeRoster>> | undefined;
    if (presenceOnly && ticket) {
      // Give synchronous event consumers a chance to retire this lease before
      // requesting the shared snapshot.
      await Promise.resolve();
      if (!requestCurrent()) return;
      try {
        observed = (await ticket.read(lease.owner!)).value;
      } catch {
        if (!requestCurrent()) return;
      }
    }
    // Only a live session can tolerate a missed observation. Keep the original
    // native permit charged and allow one fresh read in the same roster lane.
    const canRecheck = () =>
      requestCurrent() &&
      get().ready &&
      observation >= publishedIdentityObservation;
    const readIdentity = () =>
      readWithDeadline(() => chat.ownerIdentity(lease.owner!));
    let identity = observed?.identity;
    if (!identity) {
      try {
        identity = await readIdentity();
      } catch (error) {
        if (!canRecheck()) return;
        if (!transientIdentityRead(error)) {
          set({ ready: false });
          return;
        }
        await new Promise<void>((resolve) =>
          scheduleRefreshDeadline(BOOT_POLL_MS, resolve),
        );
        if (!canRecheck()) return;
        try {
          identity = await readIdentity();
        } catch {
          if (canRecheck()) set({ ready: false });
          return;
        }
      }
    }
    if (!requestCurrent() || !get().ready) return;
    if (identity.owner !== lease.owner) {
      set({ ready: false });
      return;
    }
    if (
      identity.device_id !== get().myId ||
      identity.account_id !== get().myAccountId ||
      (identity.runtime_id !== undefined &&
        identity.runtime_id !== get().installedRuntime)
    ) {
      // Runtime/account replacement can happen without a host logout. Invalidate
      // old in-flight conversation work; the run's owned ticker performs fresh boot.
      resetOutgoingMediaPreviews();
      resetChatFileAvailability();
      rawSet((state) => ({
        ...invalidateConversationIdentity(state),
        identityEpoch: state.identityEpoch + 1,
        // The replacement identity is already resolved. Bind new arrivals to it
        // while retryBoot hydrates its persisted state, after dropping old work.
        myId: identity.device_id,
        myAccountId: identity.account_id,
      }));
      get().retryBoot();
      return;
    }
    // Identity metadata has its own publication point: a newer identity can
    // finish before its roster reads. Replacement checks above remain mandatory.
    if (observation >= publishedIdentityObservation) {
      publishedIdentityObservation = observation;
      if (
        identity.display_name &&
        useAuth.getState().user?.id === lease.owner &&
        useAuth.getState().user?.display_name !== identity.display_name
      )
        useAuth.setState((state) => ({
          user: state.user
            ? { ...state.user, display_name: identity.display_name! }
            : null,
        }));
    }
    if (!publishedAccountRoster?.current()) publishedAccountRoster = null;
    // Keep full reads concurrent. Heartbeats first inspect cheap discovery facts;
    // route-only changes still publish peers without rereading account history/policy.
    if (presenceOnly && ticket && !observed) return;
    const observedPeers = presenceOnly
      ? (observed?.peers ?? (await readWithDeadline(() => chat.listPeers())))
      : null;
    if (!requestCurrent()) return;
    const reuseAccounts =
      presenceOnly &&
      publishedAccountRoster?.current() &&
      publishedAccountRoster.projection ===
        accountRosterProjection(observedPeers!);
    const [peersSnapshot, listedAccounts, personal] = await Promise.all([
      observedPeers === null
        ? readWithDeadline(() => chat.listPeers())
        : Promise.resolve(observedPeers),
      reuseAccounts
        ? Promise.resolve(null)
        : readWithDeadline(() => chat.listAccounts()),
      presenceOnly
        ? Promise.resolve(null)
        : readWithDeadline(() =>
            chat.personalConversationStates(lease.owner!, identity.account_id),
          ).catch(() => null),
    ]);
    if (!requestCurrent()) return;
    const personalEffects = applyPersonalConversationStates(
      rawSet,
      get,
      lease,
      personal,
    );
    // Full state work can wait on personal documents after its roster facts
    // were read. Keep any newer published presence while still applying those
    // personal documents and continuing the full history reconciliation.
    const publishObservation = observation >= publishedRosterObservation;
    // Reusing accounts only observes presence. It must not supersede a pending
    // full account read of durable metadata independent of discovery facts.
    const publishAccounts =
      listedAccounts !== null && observation >= accountObservationFloor;
    const peers = publishObservation ? peersSnapshot : get().peers;
    const accounts =
      presenceOnly && !publishAccounts
        ? get().accounts
        : visibleAccountRows(
            publishAccounts ? listedAccounts! : get().accounts,
            get(),
          );
    setPushStateSupport(identity.supports_push_state ? lease.owner : null);
    const channelWork = presenceOnly
      ? Promise.resolve()
      : personalEffects.changed
        ? channelRefresh.invalidate()
        : isNativeWindowMinimized() ||
            (typeof document !== "undefined" &&
              document.visibilityState === "hidden")
          ? Promise.resolve()
          : channelRefresh.ifDue();
    // Polling returns fresh arrays even when discovery has not changed. Preserve
    // the previous references so sidebar subscribers do not redraw every tick.
    if (publishObservation) publishedRosterObservation = observation;
    if (publishAccounts) {
      accountObservationFloor = observation;
      publishedAccountRoster = {
        projection: accountRosterProjection(peersSnapshot),
        current: lease.current,
      };
    }
    const previous = get();
    const peersChanged =
      previous.peers !== peers &&
      JSON.stringify(previous.peers) !== JSON.stringify(peers);
    const accountsChanged =
      previous.accounts !== accounts &&
      JSON.stringify(previous.accounts) !== JSON.stringify(accounts);
    const resolved = peers.filter(
      (peer) => peer.account_id && previous.pendingUnknownUnread[peer.user_id],
    );
    if (peersChanged || accountsChanged || resolved.length) {
      const unread = { ...previous.unread };
      const pendingUnknownUnread = { ...previous.pendingUnknownUnread };
      for (const peer of resolved) {
        const key = `account:${peer.account_id}`;
        unread[key] = (unread[key] ?? 0) + pendingUnknownUnread[peer.user_id];
        delete pendingUnknownUnread[peer.user_id];
      }
      set({
        ...(peersChanged ? { peers } : {}),
        ...(accountsChanged ? { accounts } : {}),
        ...(resolved.length ? { unread, pendingUnknownUnread } : {}),
      });
    }
    if (peersChanged && lease.current()) observeCallPeerRoster(peers);
    if (presenceOnly) return;
    await channelWork;
    if (!requestCurrent()) return;
    const channels = get().channels;
    refreshChannelRecovery(rawSet, get);
    if (personalEffects.reloadActive && get().active) await get().reload();
    if (!requestCurrent()) return;
    if (identity.history_revision !== undefined) {
      await scanConversationHistory(
        rawSet,
        get,
        [
          // Saved Messages belongs to the runtime even when the contact
          // directory has no row for our own account.
          ...Array.from(
            new Set([
              ...accounts.map((account) => account.account_id),
              identity.account_id,
            ]),
          ).map((accountId): Conversation => ({
            kind: "account",
            id: accountId,
            name: "",
          })),
          ...channels.map((channel): Conversation => ({
            kind: "channel",
            id: channel.channel_id,
            name: channel.name,
          })),
        ],
        identity.history_revision,
        () => lease.current() && get().rosterRequest === request,
        get().deliveryRuntime !== null,
      );
      if (!requestCurrent()) return;
    }
  } catch {
    // node may still be starting; ignore
  }
}

const createChatState = (rawSet: Set, get: Get): ChatState => ({
  ...emptySessionData(),
  runEpoch: 0,

  clearError: () => rawSet({ error: null }),
  setCompatibilityNotice: (issue) => rawSet({ compatibilityNotice: issue }),
  setCompatibilityIssues: (accountIds, issue) =>
    rawSet((state) => {
      const next = { ...state.compatibilityByAccount };
      for (const accountId of accountIds) {
        if (issue) next[accountId] = { issue, observedAt: Date.now() };
        else delete next[accountId];
      }
      return { compatibilityByAccount: next };
    }),
  cancelGroupOperation: (id) => cancelGroupOperationIntent(rawSet, get, id),
  refreshGroupOperations: () => refreshGroupOperationIntents(rawSet, get),
  onGroupOperationTerminal: (status) => {
    const lease = captureChat(get);
    const accountId = get().myAccountId;
    if (!lease.current() || accountId !== status.account_id) return;
    settleGroupSendIntents(rawSet, get, status);
    if (!lease.current() || status.phase.kind !== "committed") return;
    const active = get().active;
    const activeGroup =
      active?.kind === "channel" && active.id === status.group;
    const messageOperation = ["text", "sticker", "file"].includes(status.kind);
    if (
      activeGroup &&
      (messageOperation ||
        status.kind === "reaction" ||
        status.kind === "recall")
    )
      void get()
        .reload()
        .then(() => {
          if (lease.current() && get().myAccountId === accountId)
            settleGroupSendIntents(rawSet, get, status);
        })
        .catch(() => {});
    if (
      !messageOperation &&
      status.kind !== "reaction" &&
      status.kind !== "recall"
    )
      void get()
        .reconcileCommitted(status)
        .catch(() => {});
  },
  setError: (error) => {
    const message = errorMessage(error);
    const compatibility =
      clientCompatibilityIssue(error) ?? clientCompatibilityIssue(message);
    rawSet({
      error: message,
      ...(compatibility ? { compatibilityNotice: compatibility } : {}),
    });
  },

  resetForLock: () => {
    resetOutgoingMediaPreviews();
    publishedAccountRoster = null;
    setPushStateSupport(null);
    lastUnknownSenderRefresh = 0;
    rawSet((state) => ({
      ...emptySessionData(),
      runEpoch: state.runEpoch + 1,
    }));
    resetChatFiles();
  },

  loadFavorites: async () => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const request = get().favoritesRequest + 1;
    set({ favoritesRequest: request });
    try {
      const list = await readWithDeadline(() => favoritesApi.get(lease.owner!));
      if (!lease.current() || get().favoritesRequest !== request) return;
      const map: Record<string, FavoriteInfo> = {};
      for (const f of list) map[f.id] = f;
      set({ favorites: map });
    } catch {
      // Keep the last acknowledged preferences if the reread fails.
    }
  },

  // Project only acknowledged writes, even when the follow-up read fails.
  togglePinned: async (id, pinned) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    try {
      await favoritesApi.setFavorite(lease.owner!, id, pinned);
      set((s) => {
        const prev = s.favorites[id];
        return {
          favorites: {
            ...s.favorites,
            [id]: {
              id,
              pinned,
              custom_alias: prev?.custom_alias ?? null,
              hidden: prev?.hidden ?? false,
            },
          },
        };
      });
      if (lease.current())
        notifySyncInvalidation({ owner: lease.owner!, kind: "contacts" });
    } catch (e) {
      set({ error: `Couldn't update pin: ${errorMessage(e)}` });
    }
    if (lease.current()) await get().loadFavorites();
  },

  setAlias: async (id, alias) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return false;
    const trimmed = alias?.trim() ? alias.trim() : null;
    try {
      await favoritesApi.setAlias(lease.owner!, id, trimmed);
      set((s) => {
        const prev = s.favorites[id];
        return {
          favorites: {
            ...s.favorites,
            [id]: {
              id,
              pinned: prev?.pinned ?? false,
              custom_alias: trimmed,
              hidden: prev?.hidden ?? false,
            },
          },
        };
      });
      if (lease.current())
        notifySyncInvalidation({ owner: lease.owner!, kind: "contacts" });
    } catch (e) {
      set({ error: `Couldn't rename contact: ${errorMessage(e)}` });
      if (lease.current()) await get().loadFavorites();
      return false;
    }
    if (lease.current()) await get().loadFavorites();
    return lease.current();
  },

  setChannelHidden: async (id, hidden) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    try {
      await favoritesApi.setChannelHidden(lease.owner!, id, hidden);
      set((s) => {
        const prev = s.favorites[id];
        return {
          favorites: {
            ...s.favorites,
            [id]: {
              id,
              pinned: prev?.pinned ?? false,
              custom_alias: prev?.custom_alias ?? null,
              hidden,
            },
          },
          active:
            hidden && s.active?.kind === "channel" && s.active.id === id
              ? null
              : s.active,
        };
      });
      if (lease.current())
        notifySyncInvalidation({ owner: lease.owner!, kind: "contacts" });
    } catch (e) {
      set({
        error: `Couldn't update channel visibility: ${errorMessage(e)}`,
      });
    }
    if (lease.current()) await get().loadFavorites();
  },

  // Re-attempt the node-id poll after a boot failure (events + roster interval from the
  // original start() are still live, so we only need to re-resolve my_id/account_id).
  retryBoot: (background = false) => {
    const lease = captureChat(get, false);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    if (get().bootBusy) return;
    const request = get().bootRequest + 1;
    set({
      bootFailed: background && get().bootFailed,
      ready: false,
      bootBusy: true,
      bootRequest: request,
    });
    void (async () => {
      // Stop UI continuation when the captured owner/run or boot request is superseded.
      const ok = await pollUntilReady(
        set,
        get,
        () => !lease.current() || get().bootRequest !== request,
        background,
      );
      if (ok && lease.current() && get().bootRequest === request)
        void get().loadFavorites();
      if (get().bootRequest === request)
        set({ bootBusy: false, bootFailed: !ok });
    })();
  },

  saveFile: async (fileConv, dest) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    try {
      const path = await saveAttachment({ fileConv, name: "" }, lease, {
        mode: "as",
        destination: dest,
      });
      if (path && lease.current()) get().dismissFile(fileConv);
    } catch (e) {
      set({ error: `Couldn't save file: ${errorMessage(e)}` });
    }
  },

  dismissFile: (fileConv) => {
    notifyIncomingFileDismissed(fileConv);
    rawSet((s) => ({
      incomingFiles: s.incomingFiles.filter((f) => f.fileConv !== fileConv),
    }));
  },

  start: () => {
    resetOutgoingMediaPreviews();
    rawSet((s) => ({ runEpoch: s.runEpoch + 1 }));
    const lease = captureChat(get, false);
    const set = guardedSet(rawSet, lease.current);
    // Fresh slate per login (the store survives logout/login of a different account).
    lastUnknownSenderRefresh = 0;
    resetChatFiles();
    stopChatCalls();
    set({
      ...emptySessionData(),
      bootBusy: true,
      bootRequest: 1,
    });
    // Load favorites only after the captured owner's identity boot succeeds.
    // Poll my_id until the node finishes opening (post-login KDF unlock takes a moment).
    let cancelled = false;
    let pendingBootHint = false;
    let wakeBoot: (() => void) | undefined;
    const waitForBootHint = (timeout: number) => {
      if (pendingBootHint) {
        pendingBootHint = false;
        return Promise.resolve();
      }
      return new Promise<void>((resolve) => {
        const timer = setTimeout(() => wakeBoot?.(), timeout);
        wakeBoot = () => {
          clearTimeout(timer);
          wakeBoot = undefined;
          resolve();
        };
      });
    };
    const bootRequest = get().bootRequest;
    void (async () => {
      const ok = await pollUntilReady(
        set,
        get,
        () =>
          cancelled || !lease.current() || get().bootRequest !== bootRequest,
        false,
        waitForBootHint,
      );
      if (ok && lease.current()) void get().loadFavorites();
      // Publish one outcome so the control timer selects the right recovery
      // interval without observing an idle, still-starting intermediate state.
      if (!cancelled && lease.current() && get().bootRequest === bootRequest)
        set({ bootBusy: false, bootFailed: !ok });
    })();

    let delivery: ReturnType<
      typeof createReceptionDelivery<HostReception>
    > | null = null;
    let deliveryRuntime: string | null = null;
    let receiptCursor: ReceptionCursor | null = null;
    let receiptScope: ReceptionScope | null = null;
    let receiptPending = false;
    let receiptDirty = false;
    const snapshot = (cursor: ReceptionCursor) => {
      const state = get();
      return {
        cursor,
        ledger: state.ledger,
        overflowUnread: state.overflowUnread,
        unread: state.unread,
        pendingUnknownUnread: state.pendingUnknownUnread,
        historyFullBaselines: state.historyFullBaselines,
        reception: state.reception,
      };
    };
    const delayedSave =
      "Saving received messages is taking longer than usual. Automatically retrying.";
    let retryingAdmission = false;
    function resetAdmission() {
      if (retryingAdmission && lease.current() && get().error === delayedSave)
        set({ error: null });
      retryingAdmission = false;
    }
    const failReception = (error: unknown) => {
      if (retryingAdmission && runtimeAdmissionTimeout(error)) {
        if (lease.current() && !get().error) set({ error: delayedSave });
        return;
      }
      const message = `Couldn't save received messages: ${errorMessage(error)}`;
      if (lease.current() && get().error !== message) set({ error: message });
    };
    // Coalesce read-state edits behind one outstanding profile write. Page
    // persistence waits for the same lane before confirming native delivery.
    let running: Promise<void> | null = null;
    let queued: { scope: ReceptionScope; value: ReceptionSnapshot } | null =
      null;
    function persistSnapshot(
      scope: ReceptionScope,
      value: ReceptionSnapshot,
    ): Promise<void> {
      queued = { scope, value };
      if (running) return running;
      running = Promise.resolve().then(async () => {
        try {
          while (queued) {
            const next = queued;
            queued = null;
            if (receiptScope !== next.scope || !lease.current()) continue;
            // Native admission expires before staging the snapshot. Re-enter
            // once after that five-second wait, preferring a newer queued edit.
            // Repeated failures belong to the delivery pump's normal backoff.
            try {
              await saveReceptionSnapshot(next.scope, next.value);
            } catch (error) {
              if (receiptScope !== next.scope || !lease.current()) continue;
              if (runtimeAdmissionTimeout(error)) {
                if (!retryingAdmission) {
                  retryingAdmission = true;
                  queued ??= next;
                  continue;
                }
              } else resetAdmission();
              throw error;
            }
            if (receiptScope === next.scope) resetAdmission();
          }
        } finally {
          running = null;
        }
      });
      return running;
    }
    const synchronizeDelivery = () => {
      const state = get();
      const runtime = state.ready ? state.deliveryRuntime : null;
      if (runtime === deliveryRuntime) return;
      delivery?.stop();
      delivery = null;
      deliveryRuntime = runtime;
      receiptCursor = null;
      receiptScope = null;
      resetAdmission();
      receiptPending = false;
      receiptDirty = false;
      if (!runtime || !lease.current() || !lease.owner) return;
      const scope: ReceptionScope = {
        owner: lease.owner,
        account_id: state.myAccountId,
        device_id: state.myId,
        runtime_id: runtime,
      };
      try {
        receiptCursor = state.receptionCursor ?? null;
        receiptScope = scope;
        // A restored cursor proves the saved snapshot, not equality with live
        // state changed while delivery was unavailable. Establish that once.
        receiptDirty = true;
        let firstPull = true;
        let avatarIdentityLoaded = false;
        delivery = createReceptionDelivery({
          scope,
          cursor: receiptCursor,
          current: () =>
            lease.current() &&
            get().ready &&
            get().deliveryRuntime === runtime &&
            get().myAccountId === scope.account_id &&
            get().myId === scope.device_id,
          pull: async (after, through) => {
            try {
              const page = await receptionApi.pull(
                scope,
                after,
                through,
                firstPull,
              );
              firstPull = false;
              return page;
            } catch (error) {
              // The host may have reserved a page whose IPC reply was lost.
              // No page was applied, so replace that reservation on retry.
              firstPull = true;
              throw error;
            }
          },
          prepare: async (page) => {
            receiptPending = true;
            if (receiptCursor === null) {
              receiptDirty = false;
              try {
                await persistSnapshot(scope, snapshot(page.after));
              } catch (error) {
                if (receiptScope === scope) receiptDirty = true;
                throw error;
              }
              if (receiptScope !== scope) return;
              receiptCursor = page.after;
            }
          },
          apply: (page) => {
            for (const receipt of page.receipts) {
              switch (receipt.kind) {
                case "dm":
                  get_handleDm(set, get, receipt.event);
                  break;
                case "channel":
                  get_handleChannel(set, get, receipt.event);
                  break;
                case "file":
                  get_handleFile(set, get, receipt.event);
                  break;
                case "profile":
                  applyChatProfile(receipt.event);
                  break;
                case "call":
                  applyChatCallSignal(receipt.event, get().myId, get().peers);
                  break;
                case "progress":
                  applyChatFileProgress(receipt.event);
                  break;
                case "state":
                  for (const kind of receptionKinds(receipt.event))
                    applyInvalidation(kind);
                  break;
              }
            }
            if (page.complete && !avatarIdentityLoaded) {
              avatarIdentityLoaded = true;
              finishChatAvatarIdentity(
                () =>
                  lease.current() &&
                  get().deliveryRuntime === runtime &&
                  get().myAccountId === scope.account_id &&
                  get().myId === scope.device_id,
              );
            }
          },
          persist: async (cursor) => {
            // Observation-only wakes can reserve an empty page at the already
            // committed prefix. They still ACK, without rewriting the ledger.
            if (
              receiptDirty ||
              receiptCursor?.epoch !== cursor.epoch ||
              receiptCursor?.sequence !== cursor.sequence
            ) {
              receiptDirty = false;
              try {
                await persistSnapshot(scope, snapshot(cursor));
              } catch (error) {
                if (receiptScope === scope) receiptDirty = true;
                throw error;
              }
              if (receiptScope !== scope) return;
            }
            receiptCursor = cursor;
            receiptPending = false;
            set({ receptionCursor: cursor });
            if (receiptDirty) void delivery?.wake();
          },
          acknowledge: (page) => receptionApi.acknowledge(scope, page),
          failed: failReception,
        });
        void delivery.wake();
      } catch (error) {
        failReception(error);
      }
    };
    const stopReceptionObservation = useChat.subscribe((state, previous) => {
      synchronizeDelivery();
      // A restore can precede readiness after reconnect.
      if (state.ready && !previous.ready && lease.current())
        resumeLiveHistory(rawSet, get);
      const changed = durableReceptionChanged(state, previous);
      if (receiptScope && lease.current() && changed) receiptDirty = true;
      if (
        receiptScope &&
        receiptCursor &&
        !receiptPending &&
        lease.current() &&
        changed
      ) {
        const scope = receiptScope;
        receiptDirty = false;
        void persistSnapshot(scope, snapshot(receiptCursor)).catch((error) => {
          if (receiptScope === scope && lease.current()) {
            receiptDirty = true;
            failReception(error);
            void delivery?.wake();
          }
        });
      }
    });
    const wakeReception = () => {
      synchronizeDelivery();
      void delivery?.wake();
    };
    synchronizeDelivery();
    const policy = () => useSettings.getState().local;
    const expiry = startChatExpiry({
      policy,
      get,
      current: lease.current,
      expire: (now) => {
        const local = policy();
        const target = get().searchTarget;
        const context =
          target && "context" in target
            ? target.context.filter((row) => visibleUntil(row, local) > now)
            : null;
        const expiredFiles = get().incomingFiles.filter(
          (file) => visibleUntil(file, local) <= now,
        );
        set((state) => ({
          ...expireConversationMessages(state, now, local),
          ...(target &&
          "context" in target &&
          context &&
          context.length !== target.context.length
            ? { searchTarget: { ...target, context } }
            : {}),
          ...receptionPatch(state, expireReception(state, now, local)),
          incomingFiles: expiredFiles.length
            ? state.incomingFiles.filter(
                (file) => visibleUntil(file, local) > now,
              )
            : state.incomingFiles,
          compatibilityByAccount: expireCompatibility(
            state.compatibilityByAccount,
            now,
          ),
          expiryNow: now,
          ...(state.channels.some(
            (c) => c.temporary && c.temporary.expires_at_ms <= now,
          ) && {
            channels: state.channels.filter(
              (c) => !c.temporary || c.temporary.expires_at_ms > now,
            ),
          }),
        }));
        for (const file of expiredFiles)
          notifyIncomingFileDismissed(file.fileConv);
      },
    });
    const contactExpiry = createContactExpiry(() => {
      if (lease.current() && get().ready) requestContactRoster();
    });
    const observeContactDeadline = () =>
      contactExpiry.observe(
        lease.current() && get().ready ? get().accounts : [],
      );
    const expire = expiry.refresh;
    const alert = createMessageAlert();
    const actions = bindActionSounds((action) => {
      const { local, owner, notificationsEnabled } = useSettings.getState();
      if (
        !lease.current() ||
        owner !== lease.owner ||
        !notificationsEnabled ||
        !local.sound ||
        local.profile !== "original" ||
        typeof document === "undefined" ||
        document.hidden ||
        chatAudioBusy()
      )
        return false;
      if (action === "send") return local.sendSound;
      if (action === "ready") return local.saveSound;
      return true;
    });
    const stopPolicy = useSettings.subscribe((current, old) => {
      if (
        current.owner !== old.owner ||
        current.local.tone !== old.local.tone ||
        current.local.profile !== old.local.profile ||
        !current.local.sound ||
        !current.notificationsEnabled
      )
        alert.stop();
      if (
        current.local !== old.local ||
        current.owner !== old.owner ||
        !current.notificationsEnabled
      )
        actions.stop();
      if (
        current.local.windowMs !== old.local.windowMs ||
        current.local.hiddenThrough !== old.local.hiddenThrough
      )
        expiry.refresh();
    });
    const stopExpiryObservation = useChat.subscribe((state, previous) => {
      if (state.channels !== previous.channels && lease.current()) {
        const temporary = previous.channels.filter((c) => c.temporary);
        if (temporary.length) {
          const activeIds = new Set(
            state.channels.filter((c) => !c.dissolved).map((c) => c.channel_id),
          );
          for (const { channel_id: id } of temporary) {
            if (activeIds.has(id)) continue;
            const key = "channel:" + id;
            if (lease.owner)
              useDrafts.getState().discard(lease.owner, lease.generation, key);
            rawSet((current) => ({
              ...deletedChatState(current, key),
              channels: current.channels.some((c) => c.channel_id === id)
                ? current.channels.filter((c) => c.channel_id !== id)
                : current.channels,
              incomingFiles: current.incomingFiles.filter(
                (f) => f.conversationKey !== key,
              ),
              ...(current.active &&
                convKey(current.active) === key && {
                  active: null,
                  members: [],
                  channelOwner: "",
                  searchTarget: null,
                  historyError: null,
                  historyFailure: null,
                  activeRequest: current.activeRequest + 1,
                  loading: false,
                }),
            }));
          }
        }
        expiry.schedule();
      }
      if (
        state.accounts !== previous.accounts ||
        state.ready !== previous.ready
      )
        observeContactDeadline();
      if (
        state.messages !== previous.messages &&
        state.active?.kind === "channel"
      ) {
        const channel = state.channels.find(
          (c) => c.channel_id === state.active?.id,
        );
        const info = channel?.temporary;
        if (channel && info?.idle_ms) {
          const key = convKey(state.active);
          if (state.messages[key] !== previous.messages[key]) {
            const rows = state.messages[key];
            const latest = rows?.[rows.length - 1];
            if (
              latest?.id &&
              !latest.pending &&
              !latest.failed &&
              !latest.call &&
              !latest.announcement &&
              latest.wallClock + info.idle_ms > info.expires_at_ms &&
              info.expires_at_ms !== info.hard_deadline_ms
            )
              void state.refreshChannels(channel.channel_id);
          }
        }
      }
      if (
        state.messages !== previous.messages ||
        state.intents !== previous.intents ||
        state.ledger !== previous.ledger ||
        state.incomingFiles !== previous.incomingFiles ||
        state.searchTarget !== previous.searchTarget
      ) {
        pruneOutgoingMediaPreviews();
        expiry.schedule();
      } else if (
        state.compatibilityByAccount !== previous.compatibilityByAccount
      ) {
        expiry.schedule();
      }
    });
    observeContactDeadline();
    let lastRecoveryHint = -Infinity;
    const hintRecovery = () => {
      if (
        !lease.current() ||
        get().ready ||
        get().bootBusy ||
        performance.now() - lastRecoveryHint < BOOT_RECOVERY_INTERVAL_MS
      )
        return;
      lastRecoveryHint = performance.now();
      get().retryBoot(get().bootFailed);
    };
    let nextRosterHint = 0;
    let rosterHintRuntime: string | undefined;
    let cancelRosterHint: (() => void) | undefined;
    const resetRosterHints = () => {
      cancelRosterHint?.();
      cancelRosterHint = undefined;
      nextRosterHint = 0;
      rosterHintRuntime = undefined;
    };
    const resumeReception = () => {
      // Activation has its own full reads. A hidden view needs no trailing hint.
      resetRosterHints();
      if (
        typeof document === "undefined" ||
        document.visibilityState !== "hidden"
      )
        hintRecovery();
    };
    const flushReceipts = () => flushReceptionPersistence();
    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", flushReceipts);
      window.addEventListener("focus", expire);
      window.addEventListener("focus", resumeReception);
    }
    if (typeof document !== "undefined") {
      document.addEventListener?.("visibilitychange", flushReceipts);
      document.addEventListener?.("visibilitychange", expire);
      document.addEventListener?.("visibilitychange", resumeReception);
    }

    let rosterBusy = false;
    let rosterDirty = false;
    const refreshRoster = async (invalidate = false) => {
      if (rosterBusy) {
        rosterDirty ||= invalidate;
        return;
      }
      rosterBusy = true;
      try {
        do {
          rosterDirty = false;
          await get().refreshRoster();
        } while (rosterDirty && lease.current());
      } finally {
        rosterBusy = false;
      }
    };
    const stopRosterRecovery = startRecoveryRefresh(
      () => {
        if (!lease.current() || !get().ready) return;
        wakeReception();
        void refreshRoster();
        void get().refreshStatuses();
      },
      {
        intervalMs: () =>
          supportsPushState(lease.owner) ? RECOVERY_REFRESH_MS : 2000,
      },
    );
    const stopPresentationRecovery = startRecoveryRefresh(
      () => {
        if (!lease.current() || !get().ready) return;
        resumeLiveHistory(rawSet, get);
        void channelRefresh.ifDue();
        // Native restores can arrive without focus or visibilitychange.
        // The shared status reader coalesces simultaneous window hints.
        if (get().active?.kind === "channel") void get().refreshStatuses();
      },
      { background: false, intervalMs: null },
    );
    // Focus and visibility can describe one restore. Coalesce only those hints;
    // a real invalidation during the read still needs a follow-up page.
    const stopControlActivation = startRecoveryRefresh(
      () => {
        if (lease.current() && get().ready)
          void refreshGroupOperationIntents(rawSet, get);
      },
      { intervalMs: null },
    );
    const controlObservation = groupOperationObservation(rawSet, get);
    let controlTimer: ReturnType<typeof setTimeout> | undefined;
    let bootTimerArmed = false;
    const scheduleControl = () => {
      // Group demand may change continuously while the node is down.
      if (bootTimerArmed && !get().ready && !get().bootBusy) return;
      bootTimerArmed = false;
      if (controlTimer !== undefined) clearTimeout(controlTimer);
      controlTimer = undefined;
      if (cancelled || !lease.current()) return;
      const state = get();
      if (!state.ready && state.bootBusy) return;
      bootTimerArmed = !state.ready;
      controlTimer = setTimeout(
        () => {
          controlTimer = undefined;
          bootTimerArmed = false;
          if (cancelled || !lease.current()) return;
          if (get().ready)
            void refreshGroupOperationIntents(rawSet, get, false);
          else get().retryBoot(get().bootFailed);
          scheduleControl();
        },
        !state.ready && state.bootFailed
          ? BOOT_RECOVERY_INTERVAL_MS
          : state.ready && !controlObservation.pending()
            ? RECOVERY_REFRESH_MS
            : 2000,
      );
    };
    const stopControlObservation = useChat.subscribe((state, previous) => {
      if (
        state.ready !== previous.ready ||
        state.bootBusy !== previous.bootBusy ||
        state.bootFailed !== previous.bootFailed ||
        state.groupOperations !== previous.groupOperations
      )
        scheduleControl();
    });
    const stopControlDemand = controlObservation.subscribe(scheduleControl);
    scheduleControl();

    const applyInvalidation = (rawKind: unknown) => {
      const kind = receptionKinds({ kinds: [rawKind] })[0] ?? "state";
      if (
        kind === "documents" ||
        kind === "sync_status" ||
        kind === "read_receipts"
      ) {
        // Qualified producers changed no group/personal inputs. Existing auxiliary
        // readers retain their broad compatibility wake without a chat-wide scan.
        notifySyncInvalidation({
          owner: lease.owner!,
          kind: "state",
          scope: kind,
        });
        return;
      }
      const rosterLease = kind === "roster" ? captureChat(get) : undefined;
      const ticket =
        kind === "roster"
          ? createRosterObservation(
              lease.owner!,
              async () => {
                const value = await rosterPresenceApi.observeRoster(
                  lease.owner!,
                );
                if (
                  value.identity.owner !== lease.owner ||
                  value.identity.device_id !== get().myId ||
                  value.identity.account_id !== get().myAccountId ||
                  (value.identity.runtime_id !== undefined &&
                    value.identity.runtime_id !== get().installedRuntime)
                )
                  throw new Error("Roster source identity changed");
                return value;
              },
              rosterLease!.current,
            )
          : undefined;
      notifySyncInvalidation({
        owner: lease.owner!,
        kind: kind === "private_delivery" ? "delivery" : kind,
        rosterObservation: ticket,
      });
      // Neither private retries nor transfer progress changes group custody.
      // A legacy delivery wake still covers both DM and group projections.
      if (kind === "private_delivery" || kind === "files") {
        if (get().active?.kind !== "channel")
          void get().refreshStatuses(undefined, true);
        return;
      }
      if (kind === "state") {
        // The roster refresh already admits group repair through the shared
        // cooldown and visibility gate. Group-specific wakes still run directly.
        void refreshRoster(true);
        void get().refreshStatuses(undefined, true);
      } else if (kind === "roster") void presenceRosterRefresh(ticket);
      else void get().refreshStatuses(undefined, true);
      if (kind !== "roster") void refreshGroupOperationIntents(rawSet, get);
    };

    const matchesRuntime = (scope: ReceptionScope) => {
      const state = get();
      return (
        lease.current() &&
        scope.owner === lease.owner &&
        scope.account_id === state.myAccountId &&
        scope.device_id === state.myId &&
        scope.runtime_id === state.deliveryRuntime
      );
    };
    const rosterVisible = (scope: ReceptionScope) =>
      get().ready &&
      matchesRuntime(scope) &&
      (typeof document === "undefined" ||
        document.visibilityState !== "hidden");
    const publishRosterHint = (scope: ReceptionScope) => {
      if (!rosterVisible(scope)) return;
      // Keep the first renewal prompt. A stream of renewals cannot push
      // the next observation back or allocate a ticket per notification.
      rosterHintRuntime = scope.runtime_id;
      nextRosterHint = performance.now() + 3000;
      applyInvalidation("roster");
    };
    const unlisten = subscribeNodeEvents({
      onMessageAlert: (mention) => {
        const { local, owner, notificationsEnabled } = useSettings.getState();
        if (
          lease.current() &&
          owner === lease.owner &&
          notificationsEnabled !== false &&
          local.sound
        ) {
          actions.stop();
          if (local.profile === "quiet") alert.play(local.tone, true);
          else
            alert.play(
              mention && local.profile === "original" ? "mention" : local.tone,
            );
        }
      },
      onReceptionWake: (scope) => {
        // Runtime installation emits this wake. It can accelerate a fresh
        // identity read, and only that read can confirm the current runtime.
        if (
          lease.current() &&
          scope.owner === lease.owner &&
          get().bootBusy &&
          get().bootRequest === bootRequest
        ) {
          if (wakeBoot) wakeBoot();
          else pendingBootHint = true;
        }
        if (scope.owner === lease.owner) hintRecovery();
        if (matchesRuntime(scope)) wakeReception();
      },
      onPhoneRemarksChanged: (scope) => {
        if (!matchesRuntime(scope)) return;
        void get().loadFavorites();
        notifySyncInvalidation({ owner: scope.owner, kind: "contacts" });
      },
      onRosterChanged: (scope) => {
        // These hints only update the roster presentation. Activation uses a
        // fresh snapshot, and durable receipt wakes have their own handler.
        if (!rosterVisible(scope)) return;
        const delay = nextRosterHint - performance.now();
        if (
          delay > 0 &&
          rosterHintRuntime === scope.runtime_id &&
          typeof document !== "undefined" &&
          document.hasFocus?.() === false
        ) {
          cancelRosterHint ??= scheduleRefreshDeadline(delay, () => {
            cancelRosterHint = undefined;
            publishRosterHint(scope);
          });
          return;
        }
        resetRosterHints();
        publishRosterHint(scope);
      },
      onStateChanged: (e) => {
        const state = get();
        if (
          !lease.current() ||
          !state.ready ||
          e.owner !== lease.owner ||
          e.account_id !== state.myAccountId ||
          e.device_id !== state.myId
        )
          return;
        applyInvalidation(e.kind);
      },
      onIntegrationMessageAccepted: (e) => {
        const state = get();
        if (
          !lease.current() ||
          !state.ready ||
          e.owner !== lease.owner ||
          e.account_id !== state.myAccountId
        )
          return;
        if (e.destination.kind === "account")
          state.onAccountMessageCommitted?.(e.destination.id);
        if (
          !state.active ||
          e.destination.kind !== state.active.kind ||
          e.destination.id !== state.active.id
        )
          return;
        // Outgoing delegated sends do not count as inbound notifications. Fetch
        // their content through the same guarded history path as ordinary sends.
        void requestLiveHistory(rawSet, get);
      },

      onDm: (e) => {
        if (lease.current()) get_handleDm(set, get, e);
      },
      onChannelChanged: (e) => {
        const state = get();
        if (
          !lease.current() ||
          !state.ready ||
          e.owner !== lease.owner ||
          e.account_id !== state.myAccountId ||
          e.device_id !== state.myId
        )
          return;
        notifySyncInvalidation({ owner: e.owner, kind: "state" });
        void state.refreshChannels(e.channel_id);
        void refreshGroupOperationIntents(rawSet, get);
      },
      onChannelMessage: (e) => {
        if (lease.current()) get_handleChannel(set, get, e);
      },
      onFile: (e) => {
        if (lease.current()) get_handleFile(set, get, e);
      },
      onFileProgress: (e) => {
        if (lease.current()) applyChatFileProgress(e);
      },
      onAccountProfile: (event) => {
        const state = get();
        if (
          lease.current() &&
          useAuth.getState().user?.id === event.user.id &&
          state.myAccountId === event.account_id &&
          state.myId === event.device_id
        ) {
          useAuth.setState({
            user: event.user,
            ...(event.saved_session != null
              ? { savedSession: event.saved_session }
              : {}),
          });
          notifySyncInvalidation({
            owner: event.user.id,
            kind: "account_profile",
          });
        }
      },
      onProfile: (e) => {
        if (lease.current()) applyChatProfile(e);
      },
      onCallSignal: (e) => {
        if (lease.current()) applyChatCallSignal(e, get().myId, get().peers);
      },
    });

    return () => {
      cancelled = true;
      wakeBoot?.();
      delivery?.stop();
      stopReceptionObservation();
      flushReceptionPersistence();
      if (typeof window !== "undefined")
        window.removeEventListener("pagehide", flushReceipts);
      if (typeof document !== "undefined")
        document.removeEventListener?.("visibilitychange", flushReceipts);
      resetRosterHints();
      stopRosterRecovery();
      stopPresentationRecovery();
      stopControlActivation();
      stopControlObservation();
      stopControlDemand();
      if (controlTimer !== undefined) clearTimeout(controlTimer);
      stopExpiryObservation();
      contactExpiry.stop();
      stopPolicy();
      expiry.stop();
      if (typeof window !== "undefined") {
        window.removeEventListener("focus", expire);
        window.removeEventListener("focus", resumeReception);
      }
      if (typeof document !== "undefined") {
        document.removeEventListener?.("visibilitychange", expire);
        document.removeEventListener?.("visibilitychange", resumeReception);
      }
      alert.stop();
      actions.release();
      unlisten();
      if (get().runEpoch === lease.run) {
        resetOutgoingMediaPreviews();
        stopChatCalls();
        rawSet((s) => ({
          runEpoch: s.runEpoch + 1,
          ready: false,
          groupOperations: {},
          groupOperationIssue: undefined,
        }));
      }
    };
  },

  deleteContact: async (account, clearHistory = false) => {
    const lease = captureChat(get);
    const expectedAccount = get().myAccountId;
    if (
      !lease.current() ||
      !lease.owner ||
      !get().ready ||
      !expectedAccount.trim() ||
      account === expectedAccount
    )
      return false;
    try {
      await contactPolicy.delete(
        lease.owner,
        expectedAccount,
        account,
        clearHistory,
      );
      if (!lease.current() || get().myAccountId !== expectedAccount)
        return false;
      forgetContactLastSeen(lease.owner, expectedAccount, account);
      // A snapshot read before the explicit deletion cannot reopen its row.
      accountObservationFloor = ++rosterObservationSequence;
      if (clearHistory)
        useDrafts
          .getState()
          .discard(lease.owner, lease.generation, `account:${account}`);
      rawSet((state) => {
        const unread = { ...state.unread };
        delete unread[`account:${account}`];
        const closing =
          state.active?.kind === "account" && state.active.id === account;
        return {
          ...(clearHistory
            ? deletedChatState(state, `account:${account}`)
            : {}),
          ...(clearHistory
            ? { reactions: { ...state.reactions, [`account:${account}`]: [] } }
            : {}),
          accounts: state.accounts.filter((a) => a.account_id !== account),
          unread,
          rosterRequest: state.rosterRequest + 1,
          ...(closing
            ? {
                active: null,
                searchTarget: null,
                historyError: null,
                historyFailure: null,
                activeRequest: state.activeRequest + 1,
                loading: false,
              }
            : {}),
        };
      });
      return true;
    } catch {
      return false;
    }
  },

  deleteLeftChannel: async (channelId) => {
    const lease = captureChat(get);
    const account = get().myAccountId;
    if (!lease.current() || !lease.owner || !account || !get().ready)
      return false;
    try {
      await chat.deleteLeftChannel(lease.owner, account, channelId);
      if (!lease.current() || get().myAccountId !== account) return false;
      const key = `channel:${channelId}`;
      useDrafts.getState().discard(lease.owner, lease.generation, key);
      rawSet((state) => {
        const unread = { ...state.unread };
        delete unread[key];
        const closing =
          state.active?.kind === "channel" && state.active.id === channelId;
        return {
          ...deletedChatState(state, key),
          channels: state.channels.filter((c) => c.channel_id !== channelId),
          rosterRequest: state.rosterRequest + 1,
          reactions: { ...state.reactions, [key]: [] },
          unread,
          ...(closing
            ? {
                active: null,
                members: [],
                channelOwner: "",
                searchTarget: null,
                historyError: null,
                historyFailure: null,
                activeRequest: state.activeRequest + 1,
                loading: false,
              }
            : {}),
        };
      });
      void channelRefresh.invalidate();
      return true;
    } catch {
      return false;
    }
  },

  refreshChannels: (channelId = null) => channelRefresh.request(channelId),

  refreshRoster: () => rosterRefresh(),
  onAccountMessageCommitted: (account, senderDevice) => {
    const state = get();
    if (!state.ready || account === state.myAccountId) return;
    if (
      account &&
      state.accounts.some(
        (row) =>
          row.account_id === account && row.contact_expires_at_ms == null,
      )
    )
      return;
    if (account) contactHistoryHints.observe("account", account);
    else if (senderDevice) contactHistoryHints.observe("device", senderDevice);
    else void requestContactRoster();
  },

  open: async (c, target) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const request = get().activeRequest + 1;
    set((state) => openConversationState(state, c, target, request));
    await get().reload();
    if (!lease.current() || get().activeRequest !== request) return;
    if (
      (!target || !("reference" in target)) &&
      !get().loading &&
      get().historyError !== convKey(c) &&
      isConversationVisible()
    )
      set((state) => ({
        unread: {
          ...state.unread,
          [convKey(c)]:
            (state.unreadIds[convKey(c)]?.length ?? 0) +
            (state.overflowUnread[convKey(c)] ?? 0),
        },
      }));
    if (c.kind === "channel") {
      try {
        const baseline = get().members;
        const ownerBaseline = get().channelOwner;
        const info = await readWithDeadline(() => chat.channelMembers(c.id));
        if (!lease.current() || get().activeRequest !== request) return;
        // A newer active-view refresh wins; a background avatar-only update
        // from before navigation must not discard this navigation's details.
        if (get().members === baseline && get().channelOwner === ownerBaseline)
          set({ members: info.members, channelOwner: info.owner });
      } catch {
        /* ignore */
      }
    }
  },

  markLegacyActiveRead: () => {
    const state = get();
    if (
      !state.active ||
      state.loading ||
      state.historyError === convKey(state.active) ||
      !isConversationVisible()
    )
      return;
    const key = convKey(state.active);
    const tracked =
      (state.unreadIds[key]?.length ?? 0) + (state.overflowUnread[key] ?? 0);
    if (state.unread[key] !== tracked)
      rawSet({ unread: { ...state.unread, [key]: tracked } });
  },

  applyAccountReadReceipts: (owner, accountId, key, ids) => {
    const state = get();
    if (
      !state.ready ||
      state.unreadOwner !== owner ||
      state.myAccountId !== accountId
    )
      return;
    rawSet(receptionPatch(state, applyAccountSeen(state, key, ids)));
  },

  markActiveRead: () => {
    const { active, loading, historyError } = get();
    if (
      !active ||
      loading ||
      historyError === convKey(active) ||
      !isConversationVisible()
    )
      return;
    const key = convKey(active);
    rawSet((state) => markConversationsRead(state, [key]));
  },

  markConversationRead: (key) => {
    if (!canReviewUnread(get()) || !/^(account|channel):.+/u.test(key)) return;
    rawSet((state) => markConversationsRead(state, [key]));
  },

  markAllRead: () => {
    if (!canReviewUnread(get())) return;
    rawSet((state) => ({
      ...markConversationsRead(state, [
        ...new Set([
          ...Object.keys(state.unread),
          ...Object.keys(state.ledger),
          ...Object.keys(state.overflowUnread),
        ]),
      ]),
      pendingUnknownUnread: {},
    }));
  },

  dismissPendingUnread: (sender) => {
    if (!canReviewUnread(get())) return;
    rawSet((state) => ({
      pendingUnknownUnread: Object.fromEntries(
        Object.entries(state.pendingUnknownUnread).filter(
          ([id]) => id !== sender,
        ),
      ),
    }));
  },

  markMessagesViewed: (key, ids) => {
    const state = get();
    if (
      !state.ready ||
      !state.active ||
      convKey(state.active) !== key ||
      state.loading ||
      state.historyError === key ||
      !isConversationVisible()
    )
      return;
    const present = new Set(
      (state.messages[key] ?? []).flatMap((row) => (row.id ? [row.id] : [])),
    );
    const viewed = ids.filter(
      (id) =>
        present.has(id) &&
        state.ledger[key]?.[id]?.seen !== true &&
        !state.ledger[key]?.[id]?.suppressed,
    );
    if (!viewed.length) return;
    rawSet((state) =>
      receptionPatch(state, viewIdentities(state, key, viewed)),
    );
  },

  revealUnread: (key, id) => revealConversationIdentity(rawSet, get, key, id),

  reload: () => reloadConversation(rawSet, get),
  onChannelHistoryLoaded: (group) => {
    const lease = captureChat(get);
    // A committed operation may precede the first snapshot containing its file.
    // Only revisit unresolved sends, never resubmit or infer identity by name.
    for (const intent of Object.values(get().intents)) {
      if (!lease.current()) return;
      if (
        intent.message.id ||
        !intent.operationId ||
        intent.conversation.kind !== "channel" ||
        intent.conversation.id !== group
      )
        continue;
      const status = get().groupOperations?.[intent.operationId]?.status;
      if (status?.phase.kind === "committed" && status.group === group)
        settleGroupSendIntents(rawSet, get, status);
    }
  },
  refreshStatuses: (conversation, invalidate) =>
    refreshDeliveryStatuses(rawSet, get, conversation, invalidate),

  send: async (text, replyTo) => {
    const lease = captureChat(get);
    if (!lease.current()) return;
    const c = get().active;
    if (!get().ready || !c || !text.trim()) return;
    await sendIntent(rawSet, get, c, { kind: "text", text, replyTo });
  },

  // The composer needs an immediate admission answer so it never clears a draft that
  // could not enter the local optimistic queue. Delivery still settles asynchronously.
  admitText: (text, replyTo, expiresAtMs, protection) => {
    const lease = captureChat(get);
    if (!lease.current()) return false;
    const c = get().active;
    if (!get().ready || !c || !text.trim()) return false;
    const dispatch = beginSendIntent(rawSet, get, c, {
      kind: "text",
      text,
      replyTo,
      expiresAtMs,
      protection,
    });
    if (!dispatch) return false;
    void dispatch;
    return true;
  },

  // Account composers retain the draft until the core has durably accepted it.
  admitTextAndWait: async (text, replyTo, expiresAtMs, protection) => {
    const lease = captureChat(get);
    if (!lease.current()) return false;
    const c = get().active;
    if (!get().ready || !c || !text.trim()) return false;
    return (
      beginSendIntent(
        rawSet,
        get,
        c,
        {
          kind: "text",
          text,
          replyTo,
          expiresAtMs,
          protection,
        },
        { waitForHydration: false, retainFailure: !protection },
      ) ?? false
    );
  },

  dismissFailedSend: (clientId) => {
    const state = get();
    const intent = state.intents[clientId];
    if (
      !captureChat(get).current() ||
      !state.active ||
      !intent ||
      convKey(state.active) !== convKey(intent.conversation) ||
      !intent.message.failed ||
      intent.message.pending ||
      intent.message.id
    )
      return;
    rawSet(completeSendIntentState(state, intent.conversation, clientId, null));
    releaseOutgoingMediaPreview(clientId);
  },

  // Re-send a previously-failed optimistic bubble (reusing its clientId/text/replyTo).
  // Clears the failed state, shows pending again, then runs the same dispatch as send().
  retry: async (clientId) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const c = get().active;
    if (!get().ready || !c) return;
    const key = convKey(c);
    const intent = get().intents[clientId];
    const orig = intent?.message;
    if (
      !intent ||
      convKey(intent.conversation) !== key ||
      !orig?.failed ||
      orig.failReason === "file-too-large" ||
      orig.id
    )
      return;
    const pending: ChatMessage = {
      ...orig,
      pending: true,
      failed: false,
      failReason: undefined,
      wallClock: Date.now(),
    };
    set((s) => ({
      intents: { ...s.intents, [clientId]: { ...intent, message: pending } },
      messages: {
        ...s.messages,
        [key]: (s.messages[key] ?? []).map((m) =>
          m.clientId === clientId ? pending : m,
        ),
      },
    }));
    await dispatchIntent(rawSet, get, { ...intent, message: pending });
  },

  admitImage: async (path, protection, expiresAtMs, onAccepted) => {
    const lease = captureChat(get);
    const c = get().active;
    if (!lease.current() || !get().ready || !c) return "refused";
    const admission = beginSendIntent(
      rawSet,
      get,
      c,
      { kind: "file", path, media: true, expiresAtMs, protection },
      { waitForHydration: false, onAccepted },
    );
    if (!admission) return "refused";
    // Local transfer gives the bubble sole retry ownership, including native failure.
    return (await admission) ? "accepted" : "failed";
  },
  sendFile: async (
    path,
    media,
    expiresAtMs,
    localPreview,
    transferMode,
    staged,
  ) => {
    const lease = captureChat(get);
    const c = get().active;
    if (!lease.current() || !get().ready || !c) {
      if (staged) throw new Error("Attachment was not queued");
      return;
    }
    const imageDimensions = staged
      ? staged.imageDimensions
      : media && isImage(path)
        ? await chat
            .localImageDimensions(lease.owner!, path)
            .catch(() => undefined)
        : undefined;
    if (!lease.current()) return;
    const sending = beginSendIntent(
      rawSet,
      get,
      c,
      {
        kind: "file",
        path,
        media,
        imageDimensions,
        expiresAtMs,
        transferMode,
      },
      { localPreview, waitForHydration: !staged },
    );
    localPreview = undefined;
    if (staged) {
      // Once registered, the intent owns the staged source and any retry.
      // Composer edits must not wait for native submission or history.
      if (!sending) throw new Error("Attachment was not queued");
      void sending;
    } else if (sending) await sending;
  },

  toggleReaction: async (target, emoji, remove) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const c = get().active;
    if (!c) return;
    const key = convKey(c);
    // Native channel ownership includes certified siblings, even when they are offline.
    const selfId = c.kind === "account" ? get().myAccountId : get().myId;
    const mine = (get().reactions[key] ?? []).find(
      (r) =>
        r.target === target && r.emoji === emoji && reactionFromMe(r, selfId),
    );
    try {
      if (c.kind === "channel") {
        const outcome = await submitGroupControlIntent(rawSet, get, c.id, {
          kind: "react",
          target,
          emoji,
          remove: remove ?? Boolean(mine),
        });
        if (outcome.kind === "not_admitted") throw outcome.error;
        if (outcome.kind === "capacity")
          throw new Error("Too many pending group actions.");
        return outcome;
      }
      await chat.reactAccount(c.id, target, emoji, remove ?? Boolean(mine));
      // Only reload if still on this conversation (matches send/sendFile).
      if (lease.current() && get().active && convKey(get().active!) === key)
        await get().reload();
    } catch (e) {
      const detail = errorMessage(e);
      set({ error: `Couldn't update reaction: ${detail}` });
      return detail;
    }
  },

  deleteMessage: async (target) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const c = get().active;
    if (!c) return;
    const key = convKey(c);
    try {
      await chat.deleteMessage(c.id, target, isChannelConv(c));
      if (!lease.current()) return;
      set((state) => ({
        ...deleteConversationMessage(state, key, target),
        ...receptionPatch(state, suppressIdentities(state, key, [target])),
      }));
      if (get().active && convKey(get().active!) === key) await get().reload();
    } catch (e) {
      set({ error: `Couldn't delete message: ${errorMessage(e)}` });
    }
  },

  recallMessage: async (target) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return false;
    const c = get().active;
    if (!c) return false;
    const key = convKey(c);
    try {
      if (c.kind === "channel") {
        const outcome = await submitGroupControlIntent(rawSet, get, c.id, {
          kind: "recall",
          target,
        });
        if (outcome.kind === "not_admitted") throw outcome.error;
        if (outcome.kind === "capacity")
          throw new Error("Too many pending group actions.");
        return (
          outcome.kind === "committed" ||
          outcome.kind === "pending" ||
          outcome.kind === "unconfirmed"
        );
      }
      await chat.recallMessage(c.id, target, false);
      if (lease.current() && get().active && convKey(get().active!) === key)
        await get().reload();
      return true;
    } catch (e) {
      set({ error: `Couldn't recall message: ${errorMessage(e)}` });
      return false;
    }
  },

  clearConversation: async () => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return false;
    const c = get().active;
    if (!c) return false;
    const key = convKey(c);
    const snapshot = get();
    const ids = Object.keys(snapshot.ledger[key] ?? {});
    const overflow = snapshot.overflowUnread[key] ?? 0;
    const legacy = Math.max(
      0,
      (snapshot.unread[key] ?? 0) -
        (snapshot.unreadIds[key]?.length ?? 0) -
        overflow,
    );
    try {
      await chat.clearConversation(c.id, isChannelConv(c));
      if (!lease.current()) return false;
      set((state) => {
        const next = suppressIdentities(state, key, ids);
        const remainingOverflow = Math.max(
          0,
          (state.overflowUnread[key] ?? 0) - overflow,
        );
        const patch = receptionPatch(state, {
          ...emptyReception(
            next.ledger,
            { ...next.overflowUnread, [key]: remainingOverflow },
            next.accountSeen,
          ),
          reception: next.reception,
        });
        return {
          ...clearConversationMessages(state, key),
          ...patch,
          unread: {
            ...(patch.unread ?? state.unread),
            [key]: Math.max(
              0,
              (patch.unread?.[key] ?? state.unread[key] ?? 0) - legacy,
            ),
          },
        };
      });
      if (get().active && convKey(get().active!) === key) await get().reload();
      return true;
    } catch (e) {
      set({ error: `Couldn't clear history: ${errorMessage(e)}` });
      return false;
    }
  },

  sendSticker: async (stickerId, fallback, expiresAtMs, saved) => {
    const lease = captureChat(get);
    const set = guardedSet(rawSet, lease.current);
    if (!lease.current()) return;
    const c = get().active;
    if (!get().ready || !c) return;
    const catalog = usePacks.getState().packs;
    const packScope = usePacks.getState().scope;
    const lib = personal(packScope);
    const packId = stickerPackId(stickerId, catalog);
    const entry = catalog.find((pack) => pack.id === packId);
    let installed;
    try {
      const pack =
        !saved && entry && packId
          ? await usePacks
              .getState()
              .readPack(
                packId,
                () =>
                  lease.current() &&
                  usePacks.getState().scope === packScope &&
                  Boolean(get().active) &&
                  convKey(get().active!) === convKey(c),
              )
          : undefined;
      if (
        !lease.current() ||
        usePacks.getState().scope !== packScope ||
        usePacks.getState().packs.find((pack) => pack.id === packId) !==
          entry ||
        !get().active ||
        convKey(get().active!) !== convKey(c)
      )
        return;
      installed = saved
        ? await lib?.read(saved)
        : pack
          ? stickerById(stickerId, [pack])
          : undefined;
      if (saved && (!installed || installed.id !== stickerId))
        throw new Error("Missing personal sticker");
      if (
        !lease.current() ||
        !get().active ||
        convKey(get().active!) !== convKey(c)
      )
        return;
      if (entry && !installed)
        throw new Error("Installed sticker artwork is unavailable");
    } catch (error) {
      set({ error: `Couldn't send sticker: ${errorMessage(error)}` });
      return;
    }
    if (installed) {
      let stagedPath: string | undefined;
      let transferred = false;
      try {
        const snapshot = snapshotSticker(installed, fallback);
        const art = splitOrigin(snapshot.bytes, snapshot.mime).art;
        snapshot.bytes = art;
        if (!saved && expiresAtMs == null && packId && entry) {
          const origin = usePacks.getState().marketplaceOrigin(packId);
          if (origin) {
            try {
              snapshot.bytes = attachOrigin(art, snapshot.mime, {
                ...origin,
                version: entry.version,
              });
            } catch {
              // Invalid local provenance must not prevent sending the artwork.
              snapshot.bytes = art;
            }
          }
        }
        stagedPath = await chat.writeTempFile(
          Array.from(snapshot.bytes),
          snapshot.ext,
          snapshot.name,
        );
        if (
          !lease.current() ||
          !get().active ||
          convKey(get().active!) !== convKey(c)
        )
          return;
        const sending = beginSendIntent(
          rawSet,
          get,
          c,
          {
            kind: "file",
            path: stagedPath,
            media: true,
            expiresAtMs,
            stickerMedia: {
              name: snapshot.name,
              size: snapshot.bytes.length,
              mime: snapshot.mime,
            },
          },
          {
            localPreview: new Blob([new Uint8Array(snapshot.bytes)], {
              type: snapshot.mime,
            }),
          },
        );
        if (!sending) return;
        // The ordinary file intent owns this immutable path through retry.
        transferred = true;
        if (
          (await sending) &&
          expiresAtMs == null &&
          lease.current() &&
          lib?.current()
        )
          void lib.add(installed, true).catch(() => {});
      } catch (error) {
        set({ error: `Couldn't send sticker: ${errorMessage(error)}` });
      } finally {
        if (stagedPath && !transferred)
          await chat.deleteTempFile(stagedPath).catch(() => {});
      }
      return;
    }
    await sendIntent(rawSet, get, c, {
      kind: "sticker",
      stickerId,
      fallback,
      expiresAtMs,
    });
  },

  ...createChannelActions({
    read: get,
    write: rawSet,
    capture: () => captureChat(get),
    commands: chat,
    deleteCommittedHistory: (group) => {
      const lease = captureChat(get);
      if (!lease.current() || !lease.owner) return;
      const key = `channel:${group}`;
      useDrafts.getState().discard(lease.owner, lease.generation, key);
      rawSet((state) => ({
        ...deletedChatState(state, key),
        reactions: { ...state.reactions, [key]: [] },
        channels: state.channels.filter(
          (channel) => channel.channel_id !== group,
        ),
        rosterRequest: state.rosterRequest + 1,
      }));
      void channelRefresh.invalidate();
    },
    submitControl: (group, operation) =>
      submitGroupControlIntent(rawSet, get, group, operation),
    refreshRoster: async () => {
      await get().refreshChannels();
      await get().refreshRoster();
    },
    open: (conversation) => get().open(conversation),
    reportError: (message) => rawSet({ error: message }),
  }),
});

export const useChat = create<ChatState>(
  withConversationCacheBudget(createChatState),
);

/** UI recovery observations do not change the durable reception commit. */
function durableReceptionChanged(state: ChatState, previous: ChatState) {
  if (
    state.ledger !== previous.ledger ||
    state.overflowUnread !== previous.overflowUnread ||
    state.unread !== previous.unread ||
    state.pendingUnknownUnread !== previous.pendingUnknownUnread ||
    state.historyFullBaselines !== previous.historyFullBaselines
  )
    return true;
  if (state.reception === previous.reception) return false;
  // Batch progress is recovery state, unlike phase/check-time presentation.
  return [
    ...new Set([
      ...Object.keys(state.reception),
      ...Object.keys(previous.reception),
    ]),
  ].some((key) => {
    const next = state.reception[key];
    const prior = previous.reception[key];
    return (
      (next?.received ?? 0) !== (prior?.received ?? 0) ||
      next?.batchId !== prior?.batchId ||
      (next?.processing ?? false) !== (prior?.processing ?? false)
    );
  });
}

function refreshChannelRecovery(set: Set, get: Get) {
  const recoveryEntries = get()
    .channels.filter(
      (channel) =>
        Object.prototype.hasOwnProperty.call(channel, "recovery") ||
        channel.dissolved ||
        channel.left ||
        channel.archived,
    )
    .map((channel): [string, ConversationReception] => {
      const key = `channel:${channel.channel_id}`;
      const prior = get().reception[key];
      const evidence =
        channel.dissolved || channel.left || channel.archived
          ? null
          : channel.recovery;
      const phase = prior?.processing
        ? ("catching_up" as const)
        : evidence?.phase === "waiting_for_peer"
          ? ("waiting" as const)
          : evidence?.phase === "catching_up"
            ? ("catching_up" as const)
            : ("idle" as const);
      return [
        key,
        {
          ...prior,
          phase,
          received: prior?.received ?? 0,
          checkedAt: evidence?.checked_at ?? undefined,
        },
      ];
    });
  // One follow-up when an active group's recovery settles after a deferred
  // read. Unchanged idle observations and permanent failures never poll.
  const before = get();
  const active = before.active;
  const key = active?.kind === "channel" ? convKey(active) : null;
  const prior = key ? before.reception[key]?.phase : undefined;
  const retry =
    key &&
    before.historyError === key &&
    !before.loading &&
    (before.historyFailure === "pending" || before.historyFailure === "busy") &&
    (prior === "catching_up" || prior === "waiting") &&
    recoveryEntries.some(([id, next]) => id === key && next.phase === "idle");
  if (recoveryEntries.length)
    set((state) => ({
      reception: Object.fromEntries(
        Object.entries({
          ...state.reception,
          ...Object.fromEntries(recoveryEntries),
        }).slice(-64),
      ),
    }));
  if (retry && get().active === active && get().historyError === key)
    void requestConversationReload(set, get);
}

// --- incoming event handlers (module fns to keep the store object lean) -----

export type Set = (
  partial: Partial<ChatState> | ((s: ChatState) => Partial<ChatState>),
) => void;
export type Get = () => ChatState;

function captureChat(get: Get, identitySensitive = true) {
  return captureChatOwner(get, identitySensitive);
}

registerRuntimeSnapshot(() => ({
  runEpoch: useChat.getState().runEpoch,
  identityEpoch: useChat.getState().identityEpoch,
  accountId: useChat.getState().myAccountId,
}));

export function captureChatOwnership() {
  const lease = captureChat(useChat.getState);
  return {
    ...lease,
    current: () => lease.current() && useChat.getState().ready,
  };
}

function guardedSet(set: Set, current: () => boolean): Set {
  return (partial) => {
    if (current()) set(partial);
  };
}

function bump(set: Set, key: string, active: boolean) {
  if (!active) {
    set((s) => ({ unread: { ...s.unread, [key]: (s.unread[key] ?? 0) + 1 } }));
  }
}

function canReviewUnread(state: ChatState): boolean {
  return (
    Boolean(state.myAccountId) &&
    state.unreadOwner === useAuth.getState().user?.id &&
    isConversationVisible()
  );
}

function isConversationVisible(): boolean {
  return (
    typeof document !== "undefined" &&
    document.visibilityState === "visible" &&
    document.hasFocus()
  );
}

let lastUnknownSenderRefresh = 0;

function queueUnknownUnread(set: Set, sender: string) {
  set((state) => {
    const pending = state.pendingUnknownUnread;
    if (!pending[sender] && Object.keys(pending).length >= 256) return {};
    return {
      pendingUnknownUnread: {
        ...pending,
        [sender]: Math.min(1_000_000, (pending[sender] ?? 0) + 1),
      },
    };
  });
  // Device-to-account proof for unread attribution is independent of the
  // durable contact list. Preserve one throttled discovery repair on a burst.
  const now = Date.now();
  if (now - lastUnknownSenderRefresh > UNKNOWN_SENDER_REPAIR_MS) {
    lastUnknownSenderRefresh = now;
    void presenceRosterRefresh();
  }
}

function get_handleDm(set: Set, get: Get, e: DmReceivedEvent) {
  // Route to the sender's account conversation (multi-device aware).
  const peer = get().peers.find((p) => p.user_id === e.from);
  const accountId = e.from_account ?? peer?.account_id;
  get().onAccountMessageCommitted?.(accountId ?? undefined, e.from);
  if (!accountId) {
    queueUnknownUnread(set, e.from);
    return;
  }
  const conv: Conversation = {
    kind: "account",
    id: accountId,
    name: e.from_name || peer?.name || "",
  };
  const key = convKey(conv);
  const isActive = get().active != null && convKey(get().active!) === key;
  const messageId = e.message_id;
  if (messageId) {
    // DMs and their history share the logical envelope ID, not each device's
    // transport-event ID. Realtime and history must use one receipt ledger.
    set((state) =>
      receptionPatch(
        state,
        receiveIdentity(state, key, {
          event_id: messageId,
          authored_at: e.authored_at,
          // Direct-message host events do not carry an explicit receipt clock.
          // Capture the first local callback boundary and let the ledger keep
          // it across duplicate callbacks and history reconciliation.
          received_at: Date.now(),
          received_via: e.received_via,
          arrival_kind: "live",
          own_device: accountId === state.myAccountId || e.from === state.myId,
        }),
      ),
    );
  } else {
    // Compatibility for event providers predating logical DM identities.
    bump(set, key, isActive && isConversationVisible());
  }
  if (isActive) void requestLiveHistory(set, get);
}

function get_handleChannel(set: Set, get: Get, e: ChannelMessageEvent) {
  const state = get();
  if (
    state.ready &&
    !state.channels.some(
      (channel) =>
        channel.channel_id === e.channel_id && !channel.temporary?.idle_ms,
    ) &&
    !state.personalConversationStates[`channel:${e.channel_id}`]?.hidden
  )
    void state.refreshChannels(e.channel_id);
  const conv: Conversation = {
    kind: "channel",
    id: e.channel_id,
    name: e.channel_name,
  };
  const key = convKey(conv);
  if (e.reception_only) {
    set((state) => receptionPatch(state, receiveIdentity(state, key, e)));
    return;
  }
  const isActive = get().active != null && convKey(get().active!) === key;
  if (e.event_id) {
    const own =
      e.own_device ||
      e.from === get().myId ||
      get().peers.some(
        (peer) =>
          peer.user_id === e.from && peer.account_id === get().myAccountId,
      );
    const user = useAuth.getState().user;
    const name = user?.display_name || user?.username || "";
    set((state) =>
      receptionPatch(
        state,
        receiveIdentity(
          state,
          key,
          { ...e, own_device: own },
          !e.protection &&
            mentionsName(
              e.text,
              name,
              isActive && e.text?.includes("@")
                ? mentionIndex([...state.members.map((m) => m.name), name])
                : undefined,
            ),
        ),
      ),
    );
  } else if (!e.own_device) bump(set, key, isActive && isConversationVisible());
  if (isActive) void requestLiveHistory(set, get);
}

function get_handleFile(set: Set, get: Get, e: FileReceivedEvent) {
  if (
    e.is_channel &&
    !e.reception_only &&
    get().channels.some((c) => c.channel_id === e.conv && c.temporary?.idle_ms)
  )
    void get().refreshChannels(e.conv);
  const peer = get().peers.find((p) => p.user_id === e.from);
  const own =
    e.own_device ||
    e.from === get().myId ||
    Boolean(peer?.account_id && peer.account_id === get().myAccountId);
  // Files carry a device ID. The native account list can already know a
  // durable contact even when discovery has no binding for its sender here.
  if (!e.is_channel && !own)
    get().onAccountMessageCommitted?.(peer?.account_id ?? undefined, e.from);
  const key = e.is_channel
    ? `channel:${e.conv}`
    : peer?.account_id
      ? `account:${peer.account_id}`
      : null;
  if (e.reception_only) {
    if (key)
      set((state) => receptionPatch(state, receiveIdentity(state, key, e)));
    return;
  }
  const knownIdentity = Boolean(
    key &&
    e.event_id &&
    Object.prototype.hasOwnProperty.call(get().ledger[key] ?? {}, e.event_id),
  );
  const knownTray = get().incomingFiles.some((f) => f.fileConv === e.file_conv);
  // Identity controls unread/recovery; byte-transfer completion has its own events.
  // A duplicate final callback may still finish its batch after tray deduplication.
  if (key && e.event_id)
    set((state) =>
      receptionPatch(
        state,
        expireReception(
          receiveIdentity(state, key, { ...e, own_device: own }),
          Math.max(Date.now(), state.expiryNow),
        ),
      ),
    );
  if (!e.event_id && knownTray) return;
  if (e.expires_at_ms != null && e.expires_at_ms <= Date.now()) return;
  if (!own && !knownTray && !knownIdentity)
    set((state) => ({
      incomingFiles: [
        {
          fromName: peer?.name || e.from,
          conversationKey: key ?? undefined,
          messageId: e.event_id,
          wallClock: e.authored_at,
          expiresAtMs: e.expires_at_ms,
          name: e.name,
          size: e.size,
          mime: e.mime,
          fileConv: e.file_conv,
          media: e.media,
          protection: e.protection,
        },
        ...state.incomingFiles,
      ].slice(0, INCOMING_FILES_CAP),
    }));
  if (!key) {
    if (!e.is_channel && !own) queueUnknownUnread(set, e.from);
    return;
  }
  const isActive = get().active !== null && convKey(get().active!) === key;
  if (!e.event_id && !own) bump(set, key, isActive && isConversationVisible());
  if (isActive && !knownIdentity) void requestLiveHistory(set, get);
}

useChat.subscribe((state, previous) => {
  if (
    state.runEpoch !== previous.runEpoch ||
    state.identityEpoch !== previous.identityEpoch ||
    state.myAccountId !== previous.myAccountId ||
    (previous.ready && !state.ready)
  )
    contactHistoryHints.reset();
  if (
    state.unreadOwner !== previous.unreadOwner ||
    state.myAccountId !== previous.myAccountId ||
    state.runEpoch !== previous.runEpoch
  )
    flushReceptionPersistence();
  // Bounded runtimes persist the ledger and cursor together in the native profile.
  if (state.deliveryRuntime || !state.unreadOwner || !state.myAccountId) return;
  queueReceptionPersistence(state.unreadOwner, state.myAccountId, {
    ...(state.unread !== previous.unread ? { unread: state.unread } : {}),
    ...(state.pendingUnknownUnread !== previous.pendingUnknownUnread
      ? { pendingUnknownUnread: state.pendingUnknownUnread }
      : {}),
    ...(state.ledger !== previous.ledger ? { ledger: state.ledger } : {}),
    ...(state.overflowUnread !== previous.overflowUnread
      ? { overflowUnread: state.overflowUnread }
      : {}),
    ...(state.historyFullBaselines !== previous.historyFullBaselines
      ? { historyFullBaselines: state.historyFullBaselines }
      : {}),
  });
});
useAuth.subscribe((state, previous) => {
  if (
    state.user?.id !== previous.user?.id ||
    state.generation !== previous.generation
  ) {
    contactHistoryHints.reset();
    flushReceptionPersistence();
  }
});
