import { precedingText } from "./translationQueue";
import { ScreenPermissionDialog } from "./DevicePermissions";
import { Close as CloseMore } from "@radix-ui/react-popover";
import { ConversationMain, ConversationMore } from "./ConversationTranslation";
import {
  ForwardDialog,
  CameraCaptureDialog,
  ScreenshotEditor,
  ReactionSummaryDialog,
} from "./chatViews";
import { warmChatViews } from "./warmChatViews";
import { TemporaryLauncher } from "./CreateChannelDialog";
import { TemporaryNotice } from "./TemporaryChat";
import { RecallMode } from "./RecallMode";
import { Infinity as RecallIcon } from "lucide-react";
import { PANE_OVERSCROLL } from "@/lib/desktopScroll";
import { useSettings } from "@/store/settings";
import { InlineMediaScrollingContext } from "./inlineMediaScrolling";
import {
  concealmentKey,
  useConcealmentLookup,
} from "@/store/messageConcealment";
import { isTauri } from "@tauri-apps/api/core";
import { LanReviewDialog } from "./LanReviewDialog";
import type { FavoriteSource } from "@/lib/api/messageFavorites";
import { useMessageArrivalMotion } from "./useMessageArrivalMotion";
import { DeleteChatDialog } from "./DeleteChatDialog";
import {
  channelCapabilities,
  canParticipateChannel,
  channelLifecycle,
  isChannelInvitation,
} from "./channelPermissions";
import { PendingGroupControls } from "./GroupControlStatus";
import {
  ChannelAnnouncementStrip,
  AnnouncementPublication,
} from "./ChannelAnnouncement";
import { withAnnouncementPublications } from "@/lib/groupAnnouncements";
import { ConversationBio } from "./ConversationHeaders";
import { useMessageCollection } from "./favorites/useMessageCollection";
import {
  CollectionToolbar,
  FavoriteEditor,
} from "./favorites/MessageCollection";
import { canForward, forwardSource } from "./forwarding/selection";
import type { ForwardSource } from "@/lib/api/messageForwarding";
import {
  canCollect,
  copyableSelection,
  MAX_FAVORITE_MESSAGES,
  selectionSource,
} from "./favorites/selection";
import { useFavoriteMembership } from "./favorites/useFavoriteMembership";
import { displayIdentity } from "@/lib/displayIdentity";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
} from "react";
import { Virtuoso } from "react-virtuoso";
import { AnimatePresence, motion } from "framer-motion";
import { ChevronDown, CircleAlert, MessagesSquare, Upload } from "lucide-react";
import { useTranslation } from "react-i18next";
import { messageSummary } from "@/lib/messagePresentation";
import { usePacks } from "@/store/packs";
import { needsCustomWindowControls } from "@/lib/platform";
import { ConversationReceptionStatus } from "./ReceptionStatus";
import { HistorySelectionAction } from "./SelectionPanel";
import { Composer } from "./Composer";
import { useDrafts } from "@/store/drafts";
import {
  EmptyState,
  StartupFailureState,
  UnlockingState,
} from "./ConversationStates";
import { ChannelHeader, DmHeader, PersonalHeader } from "./ConversationHeaders";
import {
  estimateMessageRowHeights,
  messageRowKey,
  useConversationViewport,
} from "./useConversationViewport";
import { useConversationNavigation } from "./useConversationNavigation";
import { MessageBubble } from "./MessageBubble";
import { MembersDialog } from "./MembersDialog";
import { PendingChannelInvite } from "./PendingChannelInvite";
import { VerifyContactDialog } from "./VerifyContactDialog";
import { MemberProfileDialog } from "./MemberProfileDialog";
import type { MemberProfileTarget } from "./memberProfileDetails";
import { CallButtons } from "./CallDialog";
import { GroupVoiceEntry } from "./GroupVoiceControls";
import { ConversationHistoryDialog } from "./ConversationHistoryDialog";
import { AttachmentReceiveSettings } from "./AttachmentReceiveSettings";
import { TransferBar } from "./TransferBar";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { rosterProjection } from "@/lib/rosterProjection";
import { mentionIndex, mentionsName } from "@/lib/mentions";
import { useCalls } from "@/store/calls";
import { formatDay, formatTime } from "@/lib/format";
import { cn } from "@/lib/utils";
import { ease, useMotionOK } from "@/lib/motion";
import { useAuth } from "@/store/auth";
import { convKey, displayName, useChat, type ChatMessage } from "@/store/chat";
import { useAttachmentIntake } from "./attachments/useAttachmentIntake";
import type { ChannelMemberInfo, ReactionInfo } from "@/lib/types";

/** Virtual rows claim arrival motion when their first mounted render commits. */
function ArrivalBubble({
  fresh,
  onMounted,
  ...props
}: Omit<ComponentProps<typeof MessageBubble>, "fresh"> & {
  fresh: () => boolean;
  onMounted: () => void;
}) {
  const [enter] = useState(fresh);
  useLayoutEffect(onMounted, [onMounted]);
  return <MessageBubble {...props} fresh={enter} />;
}

/** A quiet centered date separator between days in the message log. */
function DaySeparator({ label }: { label: string }) {
  return (
    <div className="mx-auto flex max-w-[820px] items-center justify-center px-5 py-4">
      <span className="font-mono text-[11px] uppercase tracking-wide text-muted-foreground">
        {label}
      </span>
    </div>
  );
}

// Stable empty references. Returning a fresh `[]` from a zustand selector makes
// useSyncExternalStore read a new snapshot on every render → an infinite render loop
// ("Maximum update depth exceeded") that tears the whole app down to a blank screen.
const NO_MESSAGES: ChatMessage[] = [];
const NO_IDS: string[] = [];
const NO_REACTIONS: ReactionInfo[] = [];

function reachableGroupVoiceDevices(members: readonly ChannelMemberInfo[]) {
  const devices = new Set<string>();
  const accounts = new Set<string>();
  for (const member of members) {
    if (member.pending) continue;
    devices.add(member.user_id);
    if (member.account_id) accounts.add(member.account_id);
  }

  // Read the latest roster when a call starts, rather than capturing routes
  // from the render that created the button.
  return useChat
    .getState()
    .peers.filter(
      (peer) =>
        !peer.post_office &&
        (peer.directly_reachable !== false ||
          peer.relay_call_available === true) &&
        (devices.has(peer.user_id) ||
          (peer.account_id && accounts.has(peer.account_id))),
    )
    .map((peer) => peer.user_id);
}

export function ConversationView() {
  const { t } = useTranslation();
  const [deletingChat, setDeletingChat] = useState<{
    id: string;
    name: string;
  } | null>(null);
  const packs = usePacks((s) => s.packs);
  const motionOK = useMotionOK();
  const isConcealed = useConcealmentLookup();
  const active = useChat((s) => s.active);
  const owner = useAuth((s) => s.user?.id ?? null);
  const authGeneration = useAuth((s) => s.generation);
  const receptionScope = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  const myAccountId = useChat((s) => s.myAccountId);
  const isPersonal = active?.kind === "account" && active.id === myAccountId;
  const isChannel = active?.kind === "channel";
  const activeChannel = useChat((s) =>
    isChannel
      ? s.channels.find((channel) => channel.channel_id === active.id)
      : undefined,
  );
  const favorites = useChat((s) => s.favorites);
  const admitText = useChat((s) => s.admitText);
  const admitProtectedText = useChat((s) => s.admitTextAndWait);
  const retry = useChat((s) => s.retry);
  const key = active ? convKey(active) : "";
  const conversationScope = `${owner}:${myAccountId}:${authGeneration}:${receptionScope}:${key}`;
  const savedExpiry = useSettings((state) =>
    state.owner === owner ? (state.expiryByChat[key] ?? null) : null,
  );
  const preferenceState = useSettings((state) => state.preferenceState);
  const [verifiedInvite, setVerifiedInvite] = useState<string | null>(null);
  const onInvitePolicy = useCallback(
    (ready: boolean) => {
      setVerifiedInvite(ready ? conversationScope : null);
    },
    [conversationScope],
  );
  const historySurface = useRef<HTMLDivElement>(null);
  const moreTrigger = useRef<HTMLButtonElement>(null);
  const [recallDialog, setRecallDialog] = useState<string | null>(null);
  if (recallDialog && recallDialog !== conversationScope) setRecallDialog(null);
  const [selection, selectExpiry] = useState<{
    scope: string;
    value: number | null;
  } | null>(null);
  const expiryDurationMs =
    selection?.scope === conversationScope ? selection.value : savedExpiry;
  const setExpiryDurationMs = (value: number | null) => {
    const choice = { scope: conversationScope, value };
    selectExpiry(choice);
    void useSettings
      .getState()
      .setChatExpiry(key, value)
      .catch(() => {
        const auth = useAuth.getState();
        if (auth.user?.id === owner && auth.generation === authGeneration)
          useChat.getState().setError(t("settings.expirySaveFailed"));
      })
      .finally(() =>
        selectExpiry((current) => (current === choice ? null : current)),
      );
  };
  const expiresAtSend = () =>
    isPersonal || expiryDurationMs === null
      ? null
      : Date.now() + expiryDurationMs;
  const toggleReaction = useChat((s) => s.toggleReaction);
  const reactionRemainder = useChat((s) => s.reactionRemainder);
  const [reactionTarget, setReactionTarget] = useState<{
    trigger: HTMLElement | null;
    key: string;
    id: string;
  } | null>(null);
  const openConversation = useChat((s) => s.open);
  const deleteMessage = useChat((s) => s.deleteMessage);
  const [memberProfile, setMemberProfile] =
    useState<MemberProfileTarget | null>(null);
  const dismissFailedSend = useChat((s) => s.dismissFailedSend);
  const [pendingDelete, setPendingDelete] = useState<{
    key: string;
    target: { id: string } | { clientId: string };
    recall?: boolean;
    failed?: boolean;
  } | null>(null);
  const [deletingRequest, setDeleting] = useState<typeof pendingDelete>(null);
  const deleting = !!pendingDelete && deletingRequest === pendingDelete;
  useEffect(() => setMemberProfile(null), [active?.id]);
  const attachments = useAttachmentIntake(t, {
    expiryDurationMs: isPersonal ? null : expiryDurationMs,
    expiresAtSend,
    captureProtection: () => {
      const snapshot = useDrafts.getState().captureProtection(...draftScope);
      return {
        protection: snapshot.protection,
        onAccepted: (batch) => {
          if (!batch && (attachmentDraftCounts.current.get(draftKey) ?? 0) > 0)
            return;
          const applyIf = snapshot.accept();
          if (!applyIf) return;
          setProtectionReset((previous) => ({
            key: draftKey,
            n: (previous?.n ?? 0) + 1,
            applyIf,
          }));
        },
      };
    },
  });
  const recallMessage = useChat((s) => s.recallMessage);
  const sendSticker = useChat((s) => s.sendSticker);
  const myId = useChat((s) => s.myId);
  const members = useChat((s) => s.members);
  const peers = useChat((s) => s.peers);
  const accounts = useChat((s) => s.accounts);
  const roster = rosterProjection(peers);
  // Resolve a channel author's device user_id → display name, so bubbles show names, not raw
  // ids. Channel members win over the general roster (channel-specific naming).
  const memberByDevice = useMemo(() => {
    const map = new Map<string, (typeof members)[number]>();
    for (const m of members) map.set(m.user_id, m);
    return map;
  }, [members]);
  const [forwardingState, setForwardingState] = useState<{
    scope: string;
    source: ForwardSource | null;
  }>({ scope: conversationScope, source: null });
  const forwarding =
    forwardingState.scope === conversationScope ? forwardingState.source : null;
  const setForwarding = (source: ForwardSource | null) =>
    setForwardingState({ scope: conversationScope, source });
  if (forwardingState.scope !== conversationScope)
    setForwardingState({ scope: conversationScope, source: null });
  const reviewScope = `${owner}:${authGeneration}:${receptionScope}`;
  const [review, setReview] = useState<{
    scope: string;
    source: FavoriteSource;
    expiresAt: ChatMessage["expiresAtMs"];
  } | null>(null);
  if (review && review.scope !== reviewScope) setReview(null);
  const reviewDialog = review?.scope === reviewScope && (
    <LanReviewDialog
      key={reviewScope}
      source={review.source}
      expiresAt={review.expiresAt}
      onClose={() => setReview(null)}
    />
  );
  const collection = useMessageCollection(
    active,
    `${owner}:${authGeneration}:${receptionScope}:${key}`,
  );

  useEffect(() => {
    setPendingDelete(null);
  }, [conversationScope]);
  const draftLoadFailed = useDrafts(
    (s) =>
      s.owner === owner &&
      s.generation === authGeneration &&
      s.error === "load",
  );
  const draftsLoaded = useDrafts(
    (s) => s.owner === owner && s.generation === authGeneration && s.loaded,
  );
  useEffect(
    () => () => {
      void useDrafts.getState().flush();
    },
    [key],
  );
  const attachmentDraftCounts = useRef(new Map<string, number>());
  const [protectionReset, setProtectionReset] = useState<{
    key: string;
    n: number;
    applyIf: () => boolean;
  } | null>(null);
  const [acceptedClear, setAcceptedClear] = useState<{
    key: string;
    n: number;
    applyIf: () => boolean;
  } | null>(null);
  const draftKey = `${owner}:${authGeneration}:${key}`;
  const draftScope = [owner!, authGeneration, key] as const;
  const admissionPending = useDrafts(
    (s) =>
      s.owner === owner && s.generation === authGeneration && !!s.pending[key],
  );
  const historyMessages = useChat((s) =>
    active ? (s.messages[key] ?? NO_MESSAGES) : NO_MESSAGES,
  );
  const reactions = useChat((s) =>
    active ? (s.reactions[key] ?? NO_REACTIONS) : NO_REACTIONS,
  );
  const unread = useChat((s) => s.unreadIds[key] ?? NO_IDS);
  const earlier = useChat((s) => s.lateUnreadIds[key] ?? NO_IDS);
  const overflowUnread = useChat((s) => s.overflowUnread[key] ?? 0);
  const markMessagesViewed = useChat((s) => s.markMessagesViewed);
  const loading = useChat((s) => s.loading);
  const historyError = useChat((s) => s.historyError === key);
  const historyFailure = useChat((s) => s.historyFailure);
  const historyNotice =
    historyFailure === "pending"
      ? "redesign.historyPending"
      : historyFailure === "busy"
        ? "redesign.historyBusy"
        : "redesign.historyRefreshFailed";
  const searchTarget = useChat((s) =>
    s.searchTarget?.key === key ? s.searchTarget : null,
  );
  const exactContext =
    searchTarget && "reference" in searchTarget ? searchTarget.context : null;
  const expiryNow = useChat((s) => (exactContext ? s.expiryNow : 0));
  const deletedContextIds = useChat((s) =>
    exactContext ? (s.deleted[key] ?? NO_IDS) : NO_IDS,
  );
  const activeCallId = useCalls((s) => s.callId);
  const capabilities = channelCapabilities(activeChannel, myAccountId);
  const publications = capabilities.announcements
    ? activeChannel?.metadata?.announcement_history
    : undefined;
  const messages = useMemo(() => {
    if (exactContext) {
      const live = new Map(
        historyMessages.filter((row) => row.id).map((row) => [row.id, row]),
      );
      const deleted = new Set(deletedContextIds);
      return exactContext
        .map((row) =>
          row.id && !row.recalled ? (live.get(row.id) ?? row) : row,
        )
        .filter(
          (row) =>
            (!row.id || !deleted.has(row.id)) &&
            (row.expiresAtMs == null || row.expiresAtMs > expiryNow),
        );
    }
    return publications?.length
      ? withAnnouncementPublications(historyMessages, publications, myAccountId)
      : activeCallId
        ? historyMessages.filter((m) => m.call?.call_id !== activeCallId)
        : historyMessages;
  }, [
    exactContext,
    activeCallId,
    historyMessages,
    deletedContextIds,
    expiryNow,
    publications,
    myAccountId,
  ]);
  const copyRows = useMemo(
    () =>
      collection.selecting
        ? copyableSelection(collection.selected, messages, (id) =>
            isConcealed(concealmentKey(owner ?? undefined, key, id)),
          )
        : null,
    [
      collection.selecting,
      collection.selected,
      messages,
      isConcealed,
      owner,
      key,
    ],
  );
  // Retire recalled search snapshots before the bounded live log evicts
  // their replacement. Only this exact search owns the retained rows.
  useLayoutEffect(() => {
    if (!exactContext || !searchTarget || !("context" in searchTarget)) return;
    const recalled = new Map(
      historyMessages
        .filter((row) => row.id && row.recalled)
        .map((row) => [row.id, row]),
    );
    if (
      !recalled.size ||
      !exactContext.some(
        (row) => row.id && !row.recalled && recalled.has(row.id),
      )
    )
      return;
    useChat.setState((state) =>
      state.searchTarget !== searchTarget
        ? state
        : {
            searchTarget: {
              ...searchTarget,
              context: exactContext.map((row) =>
                row.id && !row.recalled ? (recalled.get(row.id) ?? row) : row,
              ),
            },
          },
    );
  }, [exactContext, searchTarget, historyMessages]);
  const deleteOrigin = useRef<{ scope: string; row: string } | null>(null);
  const focusedRow = useRef<string | null>(null);
  useLayoutEffect(() => {
    const previous = focusedRow.current;
    if (!previous) return;
    const current = messages.find((m, i) => messageRowKey(m, i) === previous);
    if (current) {
      if (
        current.recalled &&
        document.hasFocus() &&
        document.activeElement === document.body
      ) {
        const row = Array.from(
          historySurface.current?.querySelectorAll<HTMLElement>(
            "[data-message-id]",
          ) ?? [],
        ).find((el) => el.dataset.messageId === previous);
        (row ?? historySurface.current)?.focus({ preventScroll: true });
      }
      return;
    }
    focusedRow.current = null;
    if (document.hasFocus() && document.activeElement === document.body)
      historySurface.current?.focus({ preventScroll: true });
  }, [messages]);
  const savedMessageIds = useFavoriteMembership(
    active,
    messages,
    `${owner}:${authGeneration}:${receptionScope}:${key}`,
  );
  const closeSearchContext = () => {
    const request = useChat.getState().activeRequest;
    useChat.setState({ searchTarget: null });
    // Let the canonical recent rows replace context before moving their viewport.
    requestAnimationFrame(() => {
      if (
        useChat.getState().activeRequest === request &&
        useAuth.getState().generation === authGeneration
      )
        viewport.jumpToLatest();
    });
  };
  const ready = useChat((s) => s.ready);
  const canWarm = ready && !!active && !!owner;
  useEffect(() => {
    if (canWarm) return warmChatViews();
  }, [canWarm, owner, authGeneration, receptionScope]);
  const bootFailed = useChat((s) => s.bootFailed);
  const myName = useAuth((s) => s.user?.display_name || s.user?.username || "");

  const layout = useSettings((s) => s.chatLayout);
  const heightEstimates = useMemo(
    () =>
      estimateMessageRowHeights(
        messages,
        (message) =>
          isConcealed(concealmentKey(owner ?? undefined, key, message.id)),
        layout.chat_message_spacing,
        layout.chat_text_size,
      ),
    [
      messages,
      isConcealed,
      owner,
      key,
      layout.chat_message_spacing,
      layout.chat_text_size,
    ],
  );
  const viewport = useConversationViewport(
    key,
    messages,
    loading,
    historyError,
    searchTarget,
    exactContext ? undefined : markMessagesViewed,
    layout,
  );

  const {
    navigateReply,
    navigateUnread,
    replyNavigation,
    unavailableUnread,
    clearUnavailableUnread,
  } = useConversationNavigation(key, conversationScope, messages, viewport);

  // Keep only message IDs in this mounted session. A recalled, expired or
  // removed message must never be resurrected from a reply snapshot.
  const [replyIds, setReplyIds] = useState(new Map<string, string>());
  const rememberReply = (message?: ChatMessage) => {
    if (message?.id && replyIds.size >= 32 && !replyIds.has(draftKey)) {
      useChat.getState().setError(t("composer.replyLimit"));
      return;
    }
    setReplyIds((old) => {
      const next = new Map(old);
      next.delete(draftKey);
      if (message?.id) {
        next.set(draftKey, message.id);
      }
      return next;
    });
  };
  // "Re-edit" a recalled message: a (text, bump-counter) pushed into the composer.
  const [prefill, setPrefill] = useState<{
    key: string;
    text: string;
    n: number;
    applyIf?: () => boolean;
  } | null>(null);
  // The viewport owns live-edge intent and reveals navigation while reading history.
  useEffect(() => {
    setPrefill(null);
  }, [key]);

  const isFresh = useMessageArrivalMotion(
    conversationScope,
    messages,
    exactContext !== null || viewport.showJump,
  );

  const replyAuthorName = (message: ChatMessage) =>
    message.fromMe
      ? myName
      : displayIdentity({
          accountId:
            active?.kind === "channel"
              ? roster.accountForMember(
                  memberByDevice.get(message.who) ?? { user_id: message.who },
                )
              : active?.id,
          deviceId: message.who,
          fallbackName:
            active?.kind === "channel"
              ? memberByDevice.get(message.who)?.name
              : active?.name,
          accounts,
          peers,
          favorites,
        }).name;

  const byId = useMemo(() => {
    const m = new Map<string, ChatMessage>();
    for (const msg of messages) if (msg.id) m.set(msg.id, msg);
    return m;
  }, [messages]);

  const inspected =
    reactionTarget?.key === key ? byId.get(reactionTarget.id) : undefined;
  const showReactions =
    !!inspected &&
    !inspected.recalled &&
    (inspected.expiresAtMs == null || inspected.expiresAtMs > Date.now());
  useEffect(() => {
    if (reactionTarget && !showReactions) setReactionTarget(null);
  }, [reactionTarget, showReactions]);
  const replyId = replyIds.get(draftKey);
  const targetMessage = replyId ? byId.get(replyId) : null;
  const replyTo =
    targetMessage &&
    !targetMessage.recalled &&
    (targetMessage.expiresAtMs == null ||
      targetMessage.expiresAtMs > Date.now())
      ? targetMessage
      : null;
  const reactionsByTarget = useMemo(() => {
    const m = new Map<string, ReactionInfo[]>();
    for (const r of reactions) {
      const arr = m.get(r.target) ?? [];
      arr.push(r);
      m.set(r.target, arr);
    }
    return m;
  }, [reactions]);

  const mentionNames = useMemo(
    () =>
      active?.kind === "channel"
        ? members.map((m) => m.name).filter(Boolean)
        : active
          ? [active.name]
          : [],
    [active, members],
  );

  const mentionRoster = useMemo(
    () => mentionIndex([...mentionNames, myName]),
    [mentionNames, myName],
  );
  if (!active) {
    return (
      <main
        className={cn(
          "flex min-w-0 flex-1 flex-col",
          ready && "conversation-canvas",
        )}
      >
        {needsCustomWindowControls() && (
          <div
            aria-hidden
            data-testid="empty-chat-drag-region"
            data-tauri-drag-region
            className="h-10 shrink-0"
          />
        )}
        {reviewDialog}
        {ready ? (
          <EmptyState />
        ) : bootFailed ? (
          <StartupFailureState />
        ) : (
          <UnlockingState />
        )}
      </main>
    );
  }

  const accountAccess = activeChannel?.account_access;
  const sharedReference =
    activeChannel?.shared_reference === true &&
    (!accountAccess || accountAccess.role === "unknown");
  const previousAccount = activeChannel?.previous_account;
  const { accessPending, archived, dissolved, left } =
    channelLifecycle(activeChannel);
  const pendingInvite = isChannel && isChannelInvitation(activeChannel);
  const currentGroup =
    isChannel &&
    !previousAccount &&
    !sharedReference &&
    !archived &&
    !dissolved &&
    !left;
  const readOnly = isChannel && !canParticipateChannel(activeChannel);
  // Reaction `who` is keyed by account id for account conversations, device user-id for channels.
  const selfReactionId = isChannel ? myId : myAccountId;
  // Alias (if set) overrides the conversation's announced name in the header + composer.
  const peer =
    active.kind === "account" && !isPersonal
      ? active.id
      : capabilities.directPeer;
  const peerName = peer
    ? displayIdentity({
        accountId: peer,
        fallbackName: active.kind === "account" ? active.name : undefined,
        accounts,
        peers,
        favorites,
      }).name
    : undefined;
  const headerName = isPersonal
    ? t("personal.title")
    : active.kind === "account"
      ? (peerName ?? active.name)
      : displayName(favorites, active.id, activeChannel?.name ?? active.name);
  const recipient =
    peer && peerName ? { account: peer, name: peerName } : undefined;

  const more = (verify: React.ReactNode, settings?: React.ReactElement) =>
    !isPersonal &&
    (settings ||
      recipient ||
      (isChannel && !readOnly) ||
      (owner && myAccountId && !readOnly)) ? (
      <ConversationMore key={conversationScope} triggerRef={moreTrigger}>
        {active.kind === "channel"
          ? !readOnly && <AttachmentReceiveSettings group={active.id} />
          : recipient && (
              <AttachmentReceiveSettings account={recipient.account} />
            )}
        {owner && myAccountId && !readOnly && (
          <CloseMore asChild>
            <Button
              aria-label={t("recallMode.title")}
              variant="ghost"
              size="sm"
              onClick={() => setRecallDialog(conversationScope)}
            >
              <RecallIcon className="size-4" />
              {t("recallMode.title")}
            </Button>
          </CloseMore>
        )}
        {recipient && active.kind === "account" && (
          <TemporaryLauncher account={active.id} />
        )}
        {settings && (
          <>
            {(recipient || !readOnly) && <div className="my-1 border-t" />}
            <CloseMore asChild>{settings}</CloseMore>
          </>
        )}
        {verify && (
          <>
            <div className="my-1 border-t" />
            {verify}
          </>
        )}
      </ConversationMore>
    ) : null;
  const actions = (settings?: React.ReactElement) =>
    recipient ? (
      <VerifyContactDialog
        key={`verify:${conversationScope}`}
        accountId={recipient.account}
        name={recipient.name}
        actions={(verify) => more(verify, settings)}
      />
    ) : (
      more(null, settings)
    );
  return (
    // min-w-0 lets this flex child shrink below its content's intrinsic width, so a wide
    // message/image wraps within the pane instead of pushing it past the window edge (and
    // getting clipped under the shell's overflow-hidden / behind the sidebar).
    <ConversationMain
      scope={
        owner &&
        myAccountId &&
        (active.kind === "account" ||
          (currentGroup &&
            activeChannel &&
            !activeChannel.temporary &&
            !pendingInvite)) &&
        !isPersonal &&
        !readOnly &&
        !exactContext
          ? {
              owner,
              account: myAccountId,
              peer: isChannel ? "group:" + active.id : active.id,
              generation: authGeneration,
            }
          : null
      }
      className="conversation-canvas relative flex min-w-0 flex-1 flex-col"
      onPointerDownCapture={() => {
        if (!exactContext) useChat.getState().markLegacyActiveRead();
      }}
      onFocusCapture={() => {
        if (!exactContext) useChat.getState().markLegacyActiveRead();
      }}
    >
      <AnimatePresence>
        {attachments.dragOver && (
          <motion.div
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0, pointerEvents: "none" }}
            transition={{ duration: motionOK ? 0.12 : 0.08, ease }}
            className="pointer-events-none absolute inset-0 z-30 flex flex-col items-center justify-center gap-2 bg-background/80"
          >
            <motion.div
              initial={{
                opacity: 0,
                transform: motionOK ? "translateY(4px)" : "none",
              }}
              animate={{
                opacity: 1,
                transform: motionOK ? "translateY(0px)" : "none",
              }}
              exit={{
                opacity: 0,
                transform: motionOK ? "translateY(4px)" : "none",
                pointerEvents: "none",
              }}
              transition={{ duration: motionOK ? 0.12 : 0.08, ease }}
              className="flex flex-col items-center gap-2 rounded-lg border border-dashed border-signal bg-card px-8 py-6 shadow-elevation"
            >
              <Upload className="h-8 w-8 text-signal" />
              <p className="text-sm font-medium">
                {t("conversation.dropToSend", { name: headerName })}
              </p>
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>
      <header
        data-testid="conversation-header"
        data-tauri-drag-region
        data-titlebar-inset
        className="@container flex min-h-[68px] items-center gap-1 border-b bg-card px-5 py-2.5"
      >
        {isPersonal ? (
          <PersonalHeader />
        ) : isChannel ? (
          <ChannelHeader
            temporary={!!activeChannel?.temporary}
            temporaryPeer={recipient}
            id={active.id}
            name={headerName}
            memberCount={activeChannel?.member_count ?? members.length}
            accountAccess={accountAccess}
            sharedReference={sharedReference}
            previousAccount={!!previousAccount}
            archived={archived}
            dissolved={dissolved}
            left={left}
            pendingInvite={pendingInvite}
          />
        ) : (
          <DmHeader id={active.id} name={headerName} />
        )}
        {peer ? (
          <ConversationBio accountId={peer} />
        ) : (
          <div className="flex-1" />
        )}
        <ConversationHistoryDialog
          conversation={{ ...active, name: headerName }}
        />
        {capabilities.groupVoice &&
          currentGroup &&
          owner &&
          !readOnly &&
          !pendingInvite && (
            <GroupVoiceEntry
              group={active.id}
              self={myId}
              owner={owner}
              memberDevices={() => reachableGroupVoiceDevices(members)}
            />
          )}
        {recipient && (
          <CallButtons
            key={`calls:${conversationScope}`}
            accountId={recipient.account}
            name={recipient.name}
          />
        )}
        {isChannel &&
        !previousAccount &&
        (sharedReference || (!archived && !pendingInvite)) ? (
          <MembersDialog
            key={conversationScope}
            dissolved={dissolved}
            renderActions={actions}
            moreTrigger={moreTrigger}
          />
        ) : (
          actions()
        )}
      </header>
      {activeChannel?.temporary && (
        <TemporaryNotice info={activeChannel.temporary} />
      )}
      {!isPersonal && owner && myAccountId && (!readOnly || pendingInvite) && (
        <RecallMode
          key={conversationScope}
          owner={owner}
          expectedAccount={myAccountId}
          convId={active.id}
          isChannel={isChannel}
          onReadyChange={pendingInvite ? onInvitePolicy : undefined}
          open={recallDialog === conversationScope}
          onOpenChange={(open) =>
            setRecallDialog(open ? conversationScope : null)
          }
        />
      )}
      {capabilities.announcements && isChannel && !sharedReference && (
        <ChannelAnnouncementStrip
          key={`${owner}:${authGeneration}:${receptionScope}:${active.id}`}
          channelId={active.id}
        />
      )}
      {collection.error && (
        <p
          role="alert"
          className="break-words border-b px-4 py-2 text-sm text-destructive"
        >
          {collection.error}
        </p>
      )}
      {collection.inspecting && (
        <p
          role="status"
          className="border-b px-4 py-2 text-sm text-muted-foreground"
        >
          {t("common.loading")}
        </p>
      )}
      {collection.selecting && (
        <CollectionToolbar
          copyRows={copyRows}
          inspecting={collection.inspecting}
          selected={collection.selected}
          onCancel={collection.cancel}
          onCollect={() => collection.collect(collection.selected)}
          forwardDisabled={collection.selected.some(
            (message) => !canForward(message),
          )}
          onForward={() => {
            if (
              active &&
              collection.selected.every((message) => canForward(message))
            )
              setForwarding(forwardSource(active, collection.selected));
          }}
        />
      )}
      {forwarding && (
        <ForwardDialog
          cancelLoad={() => setForwarding(null)}
          key={`forward:${conversationScope}`}
          source={forwarding}
          onClose={() => setForwarding(null)}
          onAccepted={(result) => {
            const state = useChat.getState();
            void state.reload();
            void state.refreshRoster();
            if (
              result.items.length > 0 &&
              result.items.every((item) => item.status === "accepted")
            )
              collection.cancel();
          }}
        />
      )}
      {reviewDialog}
      {collection.draft && (
        <FavoriteEditor
          key={`favorite:${owner}:${authGeneration}:${key}`}
          draft={collection.draft}
          onClose={collection.cancel}
        />
      )}
      <ConversationReceptionStatus
        key={`${receptionScope}:${key}`}
        conversation={key}
        refreshIssue={
          historyError && messages.length > 0 ? (
            <div
              className="flex items-center gap-2"
              data-testid="history-refresh-issue"
            >
              <span role="status">{t(historyNotice)}</span>
              <button
                type="button"
                className="rounded px-1 font-medium text-signal hover:underline disabled:opacity-60"
                disabled={loading}
                onClick={() => void useChat.getState().reload()}
              >
                {t("common.retry")}
              </button>
            </div>
          ) : undefined
        }
        overflow={overflowUnread}
        unread={unread}
        earlier={earlier}
        onJump={(id) => void navigateUnread(id)}
        unavailable={!!unavailableUnread && unread.includes(unavailableUnread)}
        onMarkRead={() => {
          useChat.getState().markActiveRead();
          clearUnavailableUnread();
        }}
      />

      <div
        ref={historySurface}
        tabIndex={-1}
        onFocusCapture={(event) => {
          focusedRow.current =
            event.target.closest<HTMLElement>("[data-message-id]")?.dataset
              .messageId ?? null;
        }}
        onBlurCapture={(event) => {
          if (
            event.relatedTarget &&
            !event.currentTarget.contains(event.relatedTarget)
          )
            focusedRow.current = null;
        }}
        className="conversation-log-surface relative flex-1 overflow-hidden outline-none"
      >
        <HistorySelectionAction
          context={
            exactContext ? `${key}:search:${searchTarget?.request}` : key
          }
          enabled={messages.length > 0 && !collection.selecting}
          surface={historySurface}
        />
        {!loading && historyError && messages.length === 0 && (
          <div
            role="alert"
            className="flex h-full flex-col items-center justify-center gap-2 px-4 text-center text-[13px]"
          >
            <CircleAlert
              className="h-4 w-4 shrink-0 text-destructive"
              aria-hidden="true"
            />
            <span>
              {t(
                historyFailure === "pending" || historyFailure === "busy"
                  ? historyNotice
                  : "redesign.historyFailed",
              )}
            </span>
            <button
              type="button"
              onClick={() => void useChat.getState().reload()}
              className="rounded-md px-2 py-1 font-medium text-signal hover:bg-accent"
            >
              {t("common.retry")}
            </button>
          </div>
        )}
        {!loading &&
          !historyError &&
          (viewport.searchMiss ||
            (replyNavigation?.key === key && replyNavigation.unavailable)) && (
            <div
              role="status"
              className="absolute inset-x-4 top-3 z-10 mx-auto max-w-[38rem] rounded-md border bg-card px-4 py-2 text-center text-[13px] shadow-elevation"
            >
              {t("search.contextUnavailable")}
            </div>
          )}
        {exactContext && (
          <div className="absolute right-4 top-3 z-10 rounded-md border bg-card px-3 py-2 text-sm shadow-elevation">
            <button
              type="button"
              onClick={closeSearchContext}
              className="text-signal"
            >
              {t("conversation.jumpToLatest")}
            </button>
          </div>
        )}
        {loading && messages.length === 0 && (
          <div
            role="status"
            aria-busy="true"
            className="history-wait flex h-full flex-col items-center justify-center gap-3 text-sm text-muted-foreground"
          >
            <div aria-hidden="true" className="history-skeleton">
              <span />
              <span />
              <span />
            </div>
            {t("redesign.loadingHistory")}
          </div>
        )}
        {!loading && !historyError && messages.length === 0 && (
          <div
            data-testid="conversation-empty"
            className="conversation-welcome flex h-full flex-col items-center justify-center gap-3 px-6 text-center text-[13px] text-muted-foreground"
          >
            <MessagesSquare
              aria-hidden="true"
              className="h-6 w-6 text-signal"
            />
            <p>
              {t(
                previousAccount
                  ? "conversation.previousAccountEmpty"
                  : pendingInvite
                    ? "conversation.pendingInviteHint"
                    : accessPending
                      ? "conversation.groupAccessPending"
                      : sharedReference
                        ? "conversation.sharedReferenceHint"
                        : dissolved
                          ? "conversation.dissolvedChannelHint"
                          : left
                            ? "conversation.leftChannelHint"
                            : archived
                              ? "conversation.archivedChannelHint"
                              : "redesign.emptyConversation",
              )}
            </p>
          </div>
        )}
        {messages.length > 0 && (
          <InlineMediaScrollingContext.Provider value={viewport.isScrolling}>
            <Virtuoso
              ref={viewport.virtuosoRef}
              scrollerRef={viewport.scrollerRef}
              isScrolling={viewport.onScrollingChange}
              // `key` resets all virtualization state (scroll pos, measured heights) when
              // switching conversations — equivalent to the old `[messages.length, key]` reset.
              key={
                exactContext ? `${key}:search:${searchTarget?.request}` : key
              }
              data={messages}
              // ReceptionStatus batches announcements; row mounts are silent.
              role="log"
              aria-live="off"
              aria-label={t("conversation.messageLog", { name: headerName })}
              className={`h-full py-3 ${PANE_OVERSCROLL}`}
              // Keep a short conversation anchored to the bottom (just above the composer)
              // instead of floating at the top with a large empty gap below it.
              alignToBottom
              // Start pinned to the newest message (chat opens at the bottom).
              initialTopMostItemIndex={viewport.initialIndex}
              atBottomStateChange={viewport.atBottomStateChange}
              rangeChanged={({ startIndex, endIndex }) =>
                viewport.rangeChanged(startIndex, endIndex)
              }
              onScroll={viewport.onScroll}
              onWheel={viewport.stopRestoring}
              onTouchStart={viewport.stopRestoring}
              onPointerDown={viewport.stopRestoring}
              onKeyDown={viewport.stopRestoring}
              onClickCapture={viewport.onClickCapture}
              onLoadCapture={viewport.onLoadCapture}
              // A little tolerance so "at bottom" isn't lost to sub-pixel rounding.
              atBottomThreshold={48}
              heightEstimates={heightEstimates}
              increaseViewportBy={400}
              itemContent={(i, m) => {
                if (m.awaitingFileIdentity && m.pending && !m.id) {
                  return (
                    <div
                      role="status"
                      data-testid="file-confirmation"
                      className="flex justify-end px-4 py-1 text-xs text-muted-foreground"
                    >
                      {t("message.sending")}
                    </div>
                  );
                }
                if (m.call) {
                  const { outgoing, video, outcome, seconds } = m.call;
                  const duration =
                    seconds == null
                      ? null
                      : [Math.floor(seconds / 60), seconds % 60]
                          .map((n) => String(n).padStart(2, "0"))
                          .join(":");
                  return (
                    <div className="py-2 text-center text-xs text-muted-foreground">
                      {(!messages[i - 1] ||
                        formatDay(messages[i - 1].wallClock) !==
                          formatDay(m.wallClock)) && (
                        <DaySeparator label={formatDay(m.wallClock)} />
                      )}
                      {[
                        formatTime(m.wallClock),
                        t(
                          outgoing
                            ? "call.historyOutgoing"
                            : "call.historyIncoming",
                        ),
                        t(video ? "call.video" : "call.voice"),
                        outcome === "completed"
                          ? null
                          : t(
                              outcome === "failed"
                                ? "call.failed"
                                : "call.historyInterrupted",
                            ),
                        duration,
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </div>
                  );
                }
                if (m.announcement)
                  return (
                    <AnnouncementPublication
                      channelId={active.id}
                      value={m.announcement}
                    />
                  );
                const prev = messages[i - 1];
                const next = messages[i + 1];
                const joins = (neighbor?: ChatMessage) =>
                  !!neighbor &&
                  !neighbor.announcement &&
                  !neighbor.call &&
                  neighbor.who === m.who &&
                  neighbor.fromMe === m.fromMe &&
                  formatDay(neighbor.wallClock) === formatDay(m.wallClock) &&
                  Math.abs(neighbor.wallClock - m.wallClock) < 5 * 60_000;
                const grouped = joins(prev) && !m.recalled && !prev?.recalled;
                const showTime =
                  !joins(next) || !!next?.recalled || !!m.failed || !!m.pending;
                // Author name + avatar only earn their place in channels; in a 1:1 DM the
                // conversation header already says who you're talking to, so the per-message
                // author is redundant clutter (and would leak the raw device id).
                const showAuthor = isChannel && !grouped;
                // A date separator opens each new calendar day (and the very first item).
                const showDay =
                  !prev || formatDay(prev.wallClock) !== formatDay(m.wallClock);
                const parent = m.replyTo ? (byId.get(m.replyTo) ?? null) : null;
                const mentioned =
                  isChannel &&
                  !m.fromMe &&
                  mentionsName(m.text, myName, mentionRoster);
                const authorMember = memberByDevice.get(m.who);
                const authorIdentity = displayIdentity({
                  accountId: roster.accountForMember(
                    authorMember ?? { user_id: m.who },
                  ),
                  deviceId: m.who,
                  fallbackName: authorMember?.name,
                  accounts,
                  peers,
                  favorites,
                });
                const authorName = authorIdentity.name;
                const authorAccount = authorIdentity.accountId;
                return (
                  <div
                    tabIndex={-1}
                    data-message-id={messageRowKey(m, i)}
                    className={cn(
                      // This row is a focus fallback. Only its interactive children draw focus.
                      "mx-auto max-w-[820px] px-0 pb-1 outline-none transition-colors duration-500 motion-reduce:transition-none",
                      viewport.highlightedKey === messageRowKey(m, i) &&
                        "rounded-md bg-signal/10",
                    )}
                  >
                    {showDay && <DaySeparator label={formatDay(m.wallClock)} />}
                    {collection.selecting && (
                      <label className="mx-4 flex items-center gap-2 rounded px-2 py-1 text-xs text-muted-foreground">
                        <input
                          type="checkbox"
                          data-testid={`favorite-select-${m.id}`}
                          checked={collection.selected.some(
                            (item) => item.id === m.id,
                          )}
                          disabled={
                            !!activeChannel?.temporary ||
                            !canCollect(m) ||
                            (collection.selected.length >=
                              MAX_FAVORITE_MESSAGES &&
                              !collection.selected.some(
                                (item) => item.id === m.id,
                              ))
                          }
                          onChange={() => collection.toggle(m)}
                          className="h-4 w-4 accent-[hsl(var(--signal))]"
                        />
                        {t("messageFavorites.selectMessage", {
                          text: isConcealed(
                            concealmentKey(owner ?? undefined, key, m.id),
                          )
                            ? t("protectedMessage.localLabel")
                            : messageSummary(m, t, packs).slice(0, 60),
                        })}
                      </label>
                    )}
                    <ArrivalBubble
                      selecting={collection.selecting}
                      readHistory={
                        (active.kind === "account" ||
                          (currentGroup &&
                            activeChannel &&
                            !activeChannel.temporary &&
                            !pendingInvite)) &&
                        !readOnly &&
                        !exactContext &&
                        !m.announcement &&
                        !m.metadataPending &&
                        !isPersonal &&
                        owner &&
                        m.id &&
                        !m.pending &&
                        !m.failed &&
                        !m.call
                          ? (limit) =>
                              precedingText(
                                messages,
                                i,
                                limit,
                                (id) =>
                                  isConcealed(concealmentKey(owner, key, id)),
                                isChannel
                                  ? (device) =>
                                      roster.accountForMember(
                                        memberByDevice.get(device) ?? {
                                          user_id: device,
                                        },
                                      ) || device
                                  : undefined,
                              )
                          : undefined
                      }
                      layout={layout}
                      onForward={
                        canForward(m)
                          ? (message) =>
                              setForwarding(forwardSource(active, [message]))
                          : undefined
                      }
                      onLanReview={
                        isTauri()
                          ? (message) =>
                              setReview({
                                scope: reviewScope,
                                source: selectionSource(active, [message]),
                                expiresAt: message.expiresAtMs,
                              })
                          : undefined
                      }
                      onCollect={
                        !activeChannel?.temporary && canCollect(m)
                          ? (message) => collection.collect([message])
                          : undefined
                      }
                      onSelectMessages={
                        !activeChannel?.temporary && canCollect(m)
                          ? collection.start
                          : undefined
                      }
                      collected={!!m.id && savedMessageIds.has(m.id)}
                      m={m}
                      parent={parent}
                      onNavigateToParent={(id) => void navigateReply(id)}
                      parentNavigationPending={
                        replyNavigation?.key === key &&
                        replyNavigation.id === m.replyTo
                      }
                      parentAuthorName={
                        parent ? replyAuthorName(parent) : undefined
                      }
                      showAuthor={showAuthor}
                      grouped={grouped}
                      showTime={showTime}
                      isChannel={isChannel}
                      isPersonal={isPersonal}
                      readOnly={readOnly || !!exactContext}
                      allowContextReply={
                        !!searchTarget &&
                        "reference" in searchTarget &&
                        searchTarget.followUp &&
                        !readOnly &&
                        !m.protection &&
                        !m.recalled
                      }
                      authorAvatarId={authorAccount ?? m.who}
                      authorName={authorName}
                      onViewAuthor={() =>
                        setMemberProfile({
                          name: authorName,
                          canonicalName: authorIdentity.canonicalName,
                          accountId: authorAccount,
                          deviceId: m.who,
                        })
                      }
                      fresh={() => motionOK && isFresh(m, i)}
                      onMounted={() => isFresh.mounted(m, i)}
                      reactions={
                        m.id ? (reactionsByTarget.get(m.id) ?? []) : []
                      }
                      onMoreReactions={
                        m.id &&
                        (reactionsByTarget.has(m.id) ||
                          reactionRemainder[key]?.includes(m.id))
                          ? (trigger) =>
                              setReactionTarget({ key, id: m.id!, trigger })
                          : undefined
                      }
                      selfReactionId={selfReactionId}
                      myName={myName}
                      mentioned={mentioned}
                      mentionRoster={mentionRoster}
                      onReply={(message) => rememberReply(message)}
                      onReact={toggleReaction}
                      onRetry={retry}
                      onDelete={(msg) => {
                        if (msg.id)
                          setPendingDelete({
                            key: conversationScope,
                            target: { id: msg.id },
                          });
                        else if (msg.failed && msg.clientId)
                          setPendingDelete({
                            key: conversationScope,
                            target: { clientId: msg.clientId },
                          });
                      }}
                      onRecall={(msg) => {
                        deleteOrigin.current = {
                          scope: conversationScope,
                          row: messageRowKey(m, i),
                        };
                        if (msg.id)
                          setPendingDelete({
                            key: conversationScope,
                            target: { id: msg.id },
                            recall: true,
                          });
                      }}
                      onReEdit={(text) =>
                        setPrefill((p) => ({
                          key: draftKey,
                          text,
                          n: (p?.n ?? 0) + 1,
                        }))
                      }
                    />
                  </div>
                );
              }}
              // Stable per-row identity so reactions/edits don't remount unrelated rows.
              computeItemKey={(i, m) => messageRowKey(m, i)}
            />
          </InlineMediaScrollingContext.Provider>
        )}
        <AnimatePresence>
          {viewport.showJump && (
            <motion.button
              data-testid="jump-to-latest"
              type="button"
              initial={{
                opacity: 0,
                transform: motionOK ? "translateY(4px)" : "none",
              }}
              animate={{
                opacity: 1,
                transform: motionOK ? "translateY(0px)" : "none",
              }}
              exit={{
                opacity: 0,
                transform: motionOK ? "translateY(4px)" : "none",
              }}
              transition={{ duration: motionOK ? 0.12 : 0.08, ease }}
              aria-label={t("conversation.jumpToLatest")}
              onClick={() => {
                if (exactContext) closeSearchContext();
                else viewport.jumpToLatest();
              }}
              className="absolute bottom-3 right-4 z-10 rounded-md border bg-card p-2 shadow-elevation hover:bg-accent"
            >
              <ChevronDown className="h-4 w-4" />
            </motion.button>
          )}
        </AnimatePresence>
      </div>

      {isChannel && (
        <div className="mx-auto max-h-56 w-full max-w-[820px] overflow-y-auto px-5">
          <PendingGroupControls
            group={active.id}
            recallTime={(id) => {
              const message = byId.get(id);
              return message ? formatTime(message.wallClock) : undefined;
            }}
            hideMessageOperations
          />
        </div>
      )}
      <TransferBar transferKey={active.id} />

      <Dialog
        open={pendingDelete?.key === conversationScope}
        onOpenChange={(open) => {
          if (!open && !deleting) setPendingDelete(null);
        }}
      >
        <DialogContent
          className="max-w-sm"
          data-testid="delete-message-dialog"
          onCloseAutoFocus={(event) => {
            const origin = deleteOrigin.current;
            deleteOrigin.current = null;
            if (!origin || origin.scope !== conversationScope) return;
            event.preventDefault();
            const active = document.activeElement;
            if (
              active &&
              active !== document.body &&
              !active.closest('[data-testid="delete-message-dialog"]')
            )
              return;
            const row = Array.from(
              historySurface.current?.querySelectorAll<HTMLElement>(
                "[data-message-id]",
              ) ?? [],
            ).find((el) => el.dataset.messageId === origin.row);
            (row ?? historySurface.current)?.focus({ preventScroll: true });
          }}
        >
          <DialogHeader>
            <DialogTitle>
              {t(
                pendingDelete?.recall
                  ? "message.recall"
                  : "message.deleteLocalTitle",
              )}
            </DialogTitle>
            <DialogDescription>
              {t(
                pendingDelete?.recall
                  ? "message.recallDescription"
                  : "message.deleteLocalDescription",
              )}
            </DialogDescription>
          </DialogHeader>
          {pendingDelete?.failed && (
            <p role="alert">{t("message.recallFailed")}</p>
          )}
          <div className="flex flex-wrap justify-end gap-2 [&_button]:h-auto [&_button]:max-w-full [&_button]:whitespace-normal [&_button]:[overflow-wrap:anywhere]">
            <Button
              variant="ghost"
              disabled={deleting}
              onClick={() => setPendingDelete(null)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              data-testid={
                pendingDelete?.recall
                  ? "recall-message-confirm"
                  : "delete-message-confirm"
              }
              disabled={deleting}
              onClick={() => {
                if (!pendingDelete || pendingDelete.key !== conversationScope)
                  return;
                if ("clientId" in pendingDelete.target) {
                  dismissFailedSend(pendingDelete.target.clientId);
                  setPendingDelete(null);
                  return;
                }
                const id = pendingDelete.target.id;
                if (pendingDelete.recall) {
                  const message = byId.get(id);
                  if (
                    message?.expiresAtMs != null &&
                    message.expiresAtMs <= Date.now()
                  ) {
                    setPendingDelete(null);
                    useChat.getState().setError(t("protectedMessage.expired"));
                    return;
                  }
                  if (
                    readOnly ||
                    !message ||
                    message.recalled ||
                    message.pending ||
                    (!message.unlimitedRecall &&
                      Date.now() - message.wallClock > 120_000)
                  ) {
                    setPendingDelete(null);
                    useChat
                      .getState()
                      .setError(
                        t(
                          readOnly ||
                            !message ||
                            message.recalled ||
                            message.pending
                            ? "recallMode.unavailable"
                            : "recallMode.windowClosed",
                        ),
                      );
                    return;
                  }
                }
                setDeleting(pendingDelete);
                void (
                  pendingDelete.recall ? recallMessage(id) : deleteMessage(id)
                )
                  .then((result) => {
                    setPendingDelete((current) =>
                      current !== pendingDelete
                        ? current
                        : pendingDelete.recall && result === false
                          ? { ...pendingDelete, failed: true }
                          : null,
                    );
                  })
                  .finally(() => {
                    setDeleting((current) =>
                      current === pendingDelete ? null : current,
                    );
                  });
              }}
            >
              {deleting
                ? t("common.loading")
                : t(
                    pendingDelete?.recall
                      ? "message.recall"
                      : "message.deleteLocalAction",
                  )}
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      {currentGroup && pendingInvite ? (
        <PendingChannelInvite
          key={key}
          channelId={active.id}
          policyReady={verifiedInvite === conversationScope}
        />
      ) : readOnly ? (
        <div
          className="border-t bg-card px-5 py-4 text-sm text-muted-foreground"
          role="status"
        >
          {deletingChat && (
            <DeleteChatDialog
              key={`${owner}:${authGeneration}:${deletingChat.id}`}
              channelId={deletingChat.id}
              name={deletingChat.name}
              onClose={() => setDeletingChat(null)}
            />
          )}
          {t(
            previousAccount
              ? "conversation.previousAccountChannelHint"
              : sharedReference
                ? activeChannel?.legacy_membership
                  ? "conversation.legacySharedReferenceHint"
                  : "conversation.sharedReferenceHint"
                : accessPending
                  ? "conversation.groupAccessPending"
                  : dissolved
                    ? "conversation.dissolvedChannelHint"
                    : left
                      ? "conversation.leftChannelHint"
                      : "conversation.archivedChannelHint",
            accessPending ? { defaultValue: "Updating group access…" } : {},
          )}
          {!previousAccount && !sharedReference && (left || dissolved) && (
            <Button
              variant="ghost"
              className="ml-3 text-destructive hover:text-destructive"
              onClick={() =>
                setDeletingChat({ id: active.id, name: active.name })
              }
            >
              {t("conversationDeletion.delete")}
            </Button>
          )}
        </div>
      ) : preferenceState === "failed" ? (
        <div className="flex items-center justify-between gap-3 border-t px-5 py-3">
          <p role="alert">{t("composer.preferencesFailed")}</p>
          <Button
            variant="outline"
            onClick={() => void useSettings.getState().load()}
          >
            {t("common.retry")}
          </Button>
        </div>
      ) : draftLoadFailed && owner ? (
        <div className="border-t bg-card px-5 py-4 text-sm text-destructive">
          {t("drafts.loadFailed")}{" "}
          <button
            type="button"
            className="underline"
            onClick={() =>
              void useDrafts
                .getState()
                .start(owner, authGeneration, myAccountId)
            }
          >
            {t("common.retry")}
          </button>
        </div>
      ) : !draftsLoaded || preferenceState === "loading" ? (
        <div
          className="border-t bg-card px-5 py-4 text-sm text-muted-foreground"
          role="status"
        >
          {t("drafts.loading")}
        </div>
      ) : (
        <Composer
          expiryDurationMs={isPersonal ? null : expiryDurationMs}
          onExpiryDurationChange={isPersonal ? undefined : setExpiryDurationMs}
          screenshotAvailable={attachments.screenshotAvailable}
          stagedScreenshot={attachments.stagedScreenshot}
          captureActive={attachments.captureActive}
          onCaptureConsumed={attachments.consumeCapture}
          key={`${owner}:${authGeneration}:${key}`}
          draftScope={draftScope}
          protectionReset={
            protectionReset?.key === draftKey ? protectionReset : undefined
          }
          acceptedClear={
            acceptedClear?.key === draftKey ? acceptedClear : undefined
          }
          onAttachmentDraftChange={(count, edited = true) => {
            attachmentDraftCounts.current.set(draftKey, count);
            if (edited) useDrafts.getState().touch(...draftScope);
          }}
          initialDraft={useDrafts.getState().texts[key] ?? ""}
          initialProtection={useDrafts.getState().protections[key]}
          onProtectionChange={(mode) =>
            useDrafts.getState().setProtection(...draftScope, mode)
          }
          admissionPending={admissionPending}
          onDraftChange={(text) => {
            useDrafts.getState().edit(owner!, authGeneration, key, text);
          }}
          placeholder={
            isChannel
              ? t("conversation.messageChannel", { name: headerName })
              : t("conversation.messageContact", { name: headerName })
          }
          mentionNames={mentionNames}
          myName={myName}
          pendingReplyId={replyTo ? undefined : replyId}
          replyTo={replyTo}
          replyAuthorName={replyTo ? replyAuthorName(replyTo) : undefined}
          prefill={prefill?.key === draftKey ? prefill : null}
          onSendSticker={(id, fallback, saved) => {
            void sendSticker(id, fallback, expiresAtSend(), saved);
          }}
          onCancelReply={() => rememberReply()}
          onAttach={attachments.attachFile}
          allowPlainTransfer={!isPersonal}
          directRecipient={
            owner && recipient
              ? { owner, ...recipient }
              : owner && isPersonal
                ? { owner, account: active.id, name: headerName }
                : undefined
          }
          onAttachDirectory={attachments.attachDirectory}
          onImage={attachments.pickMedia}
          onPhotoLibrary={attachments.pickPhotoLibrary}
          onCamera={attachments.openCamera}
          voicePanel={
            attachments.voiceOpen
              ? {
                  scope:
                    owner && myAccountId
                      ? { owner, account: myAccountId }
                      : undefined,
                  claimOpening: attachments.claimVoice,
                  initial: attachments.voiceTake,
                  current: attachments.voiceCurrent,
                  captureRevision: (expected) => {
                    const unchanged = useDrafts
                      .getState()
                      .captureRevision(...draftScope);
                    return () =>
                      unchanged() &&
                      (useDrafts.getState().texts[key] ?? "") === expected;
                  },
                  restoreDetached(text) {
                    const drafts = useDrafts.getState();
                    drafts.edit(...draftScope, text);
                    const active = useChat.getState().active;
                    if (active && convKey(active) === key) {
                      const applyIf = drafts.captureRevision(...draftScope);
                      setPrefill((p) => ({
                        key: draftKey,
                        n: (p?.n ?? 0) + 1,
                        text,
                        applyIf,
                      }));
                    }
                  },
                  reserveDraft: attachments.reserveVoiceDraft,
                  retain: attachments.retainVoice,
                  onCancel: attachments.cancelVoice,
                  onSend: attachments.sendVoice,
                }
              : undefined
          }
          onVoice={attachments.openVoice}
          onSend={(text, protection) => {
            const request = useChat.getState().activeRequest;
            const current = () => {
              const auth = useAuth.getState();
              const conversation = useChat.getState().active;
              return (
                auth.user?.id === owner &&
                auth.generation === authGeneration &&
                conversation !== null &&
                convKey(conversation) === key
              );
            };
            if (
              !current() ||
              (replyId &&
                (!replyTo ||
                  (replyTo.expiresAtMs != null &&
                    replyTo.expiresAtMs <= Date.now())))
            )
              return false;
            const latest = useDrafts.getState();
            if (
              !latest.loaded ||
              latest.owner !== owner ||
              latest.generation !== authGeneration ||
              (latest.texts[key] ?? "").trim() !== text.trim() ||
              latest.protections[key] !== protection
            )
              return false;
            // Ordinary text transfers immediately; protected text keeps its draft
            // and retry ownership until durable acceptance.
            const admitted = protection
              ? (useDrafts
                  .getState()
                  .admit(...draftScope, text, () =>
                    admitProtectedText(
                      text,
                      replyTo?.id ?? null,
                      expiresAtSend(),
                      protection,
                    ),
                  )
                  ?.then((result) => {
                    const applyIf = result.applyClear;
                    if (applyIf)
                      setAcceptedClear((previous) => ({
                        key: draftKey,
                        n: (previous?.n ?? 0) + 1,
                        applyIf,
                      }));
                    return result.accepted;
                  }) ?? false)
              : admitText(text, replyTo?.id ?? null, expiresAtSend());
            const finish = (accepted: boolean) => {
              if (accepted && replyId)
                setReplyIds((old) => {
                  if (!replyId || old.get(draftKey) !== replyId) return old;
                  const next = new Map(old);
                  next.delete(draftKey);
                  return next;
                });

              if (
                accepted &&
                current() &&
                useChat.getState().activeRequest === request
              ) {
                if (useChat.getState().searchTarget?.key === key)
                  closeSearchContext();
                else viewport.jumpToLatest();
                setPrefill((previous) =>
                  previous === prefill ? null : previous,
                );
              }
              return accepted;
            };
            return typeof admitted === "boolean"
              ? finish(admitted)
              : admitted.then(finish);
          }}
          retainedPolicy={attachments.retainedPolicy}
          onPasteFiles={attachments.pasteFiles}
          onScreenshot={attachments.captureScreenshot}
        />
      )}
      {attachments.cameraOpen && (
        <CameraCaptureDialog
          cancelLoad={attachments.cancelCamera}
          allowVideo={attachments.cameraVideoAllowed}
          onCancel={attachments.cancelCamera}
          onConfirm={attachments.confirmCamera}
          onPickImage={() => {
            attachments.cancelCamera();
            void attachments.pickMedia();
          }}
        />
      )}
      {attachments.permissionNeeded && (
        <ScreenPermissionDialog
          close={attachments.dismissPermission}
          retry={attachments.retryScreenshot}
        />
      )}
      {attachments.screenshotBytes && (
        <ScreenshotEditor
          cancelLoad={attachments.cancelScreenshot}
          bytes={attachments.screenshotBytes}
          onCancel={attachments.cancelScreenshot}
          onSend={attachments.sendScreenshot}
        />
      )}
      {reactionTarget && showReactions && (
        <ReactionSummaryDialog
          cancelLoad={() => setReactionTarget(null)}
          key={`${owner}:${authGeneration}:${receptionScope}:${key}:${reactionTarget.id}`}
          conversation={active}
          target={reactionTarget.id}
          trigger={reactionTarget.trigger}
          projection={reactions}
          readOnly={readOnly || !!exactContext}
          close={() => setReactionTarget(null)}
        />
      )}
      <MemberProfileDialog
        target={memberProfile}
        onOpenChange={(next) => {
          if (!next) setMemberProfile(null);
        }}
        onMessage={(accountId, name) => {
          setMemberProfile(null);
          openConversation({ kind: "account", id: accountId, name });
        }}
      />
    </ConversationMain>
  );
}
