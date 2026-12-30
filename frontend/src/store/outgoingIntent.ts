import { playActionSound } from "@/lib/ringtones";
import {
  retainOutgoingMediaPreview,
  releaseOutgoingMediaPreview,
} from "./outgoingMediaPreviews";
import type {
  GroupOperationContext,
  GroupOperationTicket,
} from "./accountGroupOperations";
export {
  submitGroupControlIntent,
  refreshGroupOperationIntents,
  cancelGroupOperationIntent,
  GROUP_OPERATION_TICKET_CAP,
} from "./outgoingIntent/groupOperations";
import { submitGroupMessageIntent } from "./outgoingIntent/groupOperations";
import type { AccountGroupOperationStatus } from "@/lib/types";
import { rememberOriginal } from "@/lib/savedDownloads";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import { chat } from "@/lib/api/chat";
import { errorMessage, sendFailReason } from "@/lib/error";
import { clientCompatibilityIssue } from "@/lib/clientCompatibility";
import { captureChatOwner } from "./ownership";
import { useTransfers } from "./transfers";
import {
  type ConversationCacheState,
  convKey,
  applyProjection,
  completeSendIntentState,
} from "./conversationState";
export {
  reconcileMessages,
  applyProjection,
  fromHistoryItem,
} from "./conversationState";
import type {
  ChatMessage,
  Conversation,
  SendIntent,
  SendPayload,
} from "./conversationModel";
export type { SendIntent, SendPayload } from "./conversationModel";
/** Outgoing work owns intent/cache transitions and serial delivery projection. */
export interface OutgoingIntentState extends ConversationCacheState {
  statusBusy: boolean;
  /** Body-free native operation lifecycle; message payloads remain in intents. */
  groupOperations?: Record<string, GroupOperationTicket>;
  groupOperationIssue?: Parameters<GroupOperationContext["report"]>[0];
}

export interface OutgoingIntentContext extends OutgoingIntentState {
  onAccountMessageCommitted?: (account?: string, senderDevice?: string) => void;
  onGroupOperationTerminal?: (
    status: import("@/lib/types").AccountGroupOperationStatus,
  ) => void;
  expiryNow?: number;
  runEpoch: number;
  identityEpoch: number;
  active: Conversation | null;
  myId: string;
  myAccountId: string;
  reload: () => Promise<boolean>;
  refreshStatuses: (
    conversation?: Conversation,
    invalidate?: boolean,
  ) => Promise<void>;
  setError: (error: unknown) => void;
  setCompatibilityNotice?: (
    issue: import("@/lib/clientCompatibility").ClientCompatibilityIssue | null,
  ) => void;
}

type Get = () => OutgoingIntentContext;
type Set = (
  partial:
    | Partial<OutgoingIntentState>
    | ((state: OutgoingIntentContext) => Partial<OutgoingIntentState>),
) => void;

export const SEND_INTENT_CAP = 256;

let clientIdCounter = 0;
/** A process-unique id for an optimistic message bubble. */
function nextClientId(): string {
  clientIdCounter += 1;
  return `c${clientIdCounter}`;
}

type StatusRefreshRun = {
  current(): boolean;
  visibleChannel?: string;
  dirty: Map<string, Conversation>;
};
// One lane per aggregate store; old owner/runtime work cannot mark a new run dirty.
const statusRefreshRuns = new WeakMap<Get, StatusRefreshRun>();
const MAX_DIRTY_STATUS_CONVERSATIONS = 50;

function showingChannel(get: Get, id: string) {
  const active = get().active;
  return active?.kind === "channel" && active.id === id && isRefreshVisible();
}

export async function refreshDeliveryStatuses(
  rawSet: Set,
  get: Get,
  conversation?: Conversation,
  invalidate = false,
) {
  const lease = captureChatOwner(get);
  const set: Set = (partial) => {
    if (lease.current()) rawSet(partial);
  };
  const c = conversation ?? get().active;
  if (!lease.current() || !c) return;
  // Historical group copy counts are presentation only. Private delivery
  // also settles accepted intents and transfers while the view is hidden.
  if (c.kind === "channel" && !showingChannel(get, c.id)) return;
  const key = convKey(c);
  if (get().statusBusy) {
    const run = statusRefreshRuns.get(get);
    // A restore can race the previous view's read or a private delivery.
    const needsChannel = c.kind === "channel" && run?.visibleChannel !== c.id;
    if ((invalidate || needsChannel) && run?.current()) {
      run.dirty.delete(key);
      run.dirty.set(key, c);
      if (run.dirty.size > MAX_DIRTY_STATUS_CONVERSATIONS)
        run.dirty.delete(run.dirty.keys().next().value!);
    }
    return;
  }
  const run: StatusRefreshRun = {
    current: lease.current,
    visibleChannel: c.kind === "channel" ? c.id : undefined,
    dirty: new Map(),
  };
  statusRefreshRuns.set(get, run);
  let stopVisibility: (() => void) | undefined;
  set({ statusBusy: true });
  try {
    if (c.kind === "channel") {
      const ids = [
        ...new Set(
          (get().messages[key] ?? [])
            .filter((m) => m.fromMe && m.id)
            .map((m) => m.id!),
        ),
      ];
      const channelCurrent = () =>
        lease.current() &&
        run.visibleChannel === c.id &&
        showingChannel(get, c.id);
      if (!ids.length || !channelCurrent()) return;
      // A hide and restore can both occur before the native read returns.
      stopVisibility = subscribeRefreshActivation(
        () => {
          if (!isRefreshVisible()) run.visibleChannel = undefined;
        },
        { background: false },
      );
      const requestedIds = new Set(ids);
      const replicas = new Map<
        string,
        { members: number; postOffices: number }
      >();
      for (let i = 0; i < ids.length; i += 256) {
        const rows = await readWithDeadline(() =>
          chat.channelCustodyStatuses(c.id, ids.slice(i, i + 256)),
        );
        if (!channelCurrent()) return;
        for (const row of rows)
          replicas.set(row.id, {
            members: row.replicas,
            postOffices: row.post_offices ?? 0,
          });
      }
      set((s) => {
        const current = s.messages[key];
        if (!current) return { messages: s.messages };
        let changed = false;
        const next = current.map((m) => {
          if (!m.fromMe || !m.id || !requestedIds.has(m.id)) return m;
          const counts = replicas.get(m.id);
          if (
            m.replicas === counts?.members &&
            m.postOfficeCopies === counts?.postOffices
          )
            return m;
          changed = true;
          return {
            ...m,
            replicas: counts?.members,
            postOfficeCopies: counts?.postOffices,
          };
        });
        return {
          messages: changed ? { ...s.messages, [key]: next } : s.messages,
        };
      });
      return;
    }
    // The shared serial ticker also recovers capacity-fallback accepted intents.
    // reload's status refresh sees statusBusy and cannot recursively poll.
    if (
      get().active &&
      convKey(get().active!) === key &&
      Object.values(get().intents).some(
        (i) =>
          convKey(i.conversation) === key &&
          i.acceptanceHistoryOnly &&
          i.message.id,
      )
    ) {
      await get().reload();
      if (!lease.current()) return;
    }
    const state = get();
    const transfers = useTransfers.getState().transfers;
    const messages = [
      ...(state.messages[key] ?? []),
      ...Object.values(state.intents)
        .filter((intent) => convKey(intent.conversation) === key)
        .map((intent) => intent.message),
    ];
    const requested = new Set<string>();
    const fileIds = new Set<string>();
    for (const message of messages) {
      if (!message.fromMe || !message.id) continue;
      if (message.file) fileIds.add(message.id);
      if (
        message.delivery !== "delivered" ||
        (message.file && !transfers[message.id]?.delivered)
      )
        requested.add(message.id);
    }
    const ids = [...requested];
    const projection = new Map<string, "awaiting" | "delivered">();
    const custodyTimes = new Map<string, number>();
    const timings = new Map<string, ChatMessage["deliveryTiming"]>();
    const observations = new Map<string, ChatMessage["deliveryObservation"]>();
    const custody = new Map<string, ChatMessage["deliveryCustody"]>();
    for (let i = 0; i < ids.length; i += 256) {
      if (!lease.current()) return;
      const batch = ids.slice(i, i + 256);
      const requestedBatch = new Set(batch);
      const rows = await readWithDeadline(() =>
        chat.deliveryStatuses(lease.owner!, c.id, batch),
      );
      if (!lease.current()) return;
      const sampledAt = performance.now();
      for (const row of rows) {
        if (!requestedBatch.has(row.id)) continue;
        projection.set(row.id, row.status);
        if (row.status === "delivered" && row.timing)
          timings.set(row.id, row.timing);
        if (
          row.status === "awaiting" &&
          (row.custody === "post_office" ||
            row.custody === "recipient_registered_office")
        ) {
          custody.set(row.id, row.custody);
          if (row.custody_at) custodyTimes.set(row.id, row.custody_at);
        }
        const fact = row.observation;
        if (
          c.id !== get().myAccountId &&
          row.status === "awaiting" &&
          fact &&
          (fact.kind === "attempting" || fact.kind === "retry_scheduled") &&
          Number.isFinite(fact.age_ms) &&
          fact.age_ms >= 0
        ) {
          observations.set(row.id, {
            kind: fact.kind,
            ageMs: fact.age_ms,
            sampledAt,
            ...((fact.reason === "post_office_disabled" ||
              fact.reason === "no_known_route" ||
              fact.reason === "attempt_timed_out") && { reason: fact.reason }),
          });
        }
        if (fileIds.has(row.id)) {
          if (row.file_progress)
            useTransfers
              .getState()
              .applyUploadStatus(row.id, row.file_progress);
          else if (row.status === "delivered")
            // Older status providers cannot report chunk custody. End the
            // placeholder without ever presenting an unverified 100%.
            useTransfers.getState().applyUploadStatus(row.id, {
              done: 0,
              total: 0,
              delivered: true,
              offerOnly: true,
            });
        }
      }
    }
    set((state) => {
      const currentMessages = state.messages[key] ?? [];
      let messages: ChatMessage[] | undefined;
      for (const [index, message] of currentMessages.entries()) {
        const next = applyProjection(
          message,
          projection,
          observations,
          custody,
          timings,
          custodyTimes,
        );
        if (next === message) continue;
        messages ??= currentMessages.slice();
        messages[index] = next;
      }
      let intents: typeof state.intents | undefined;
      for (const [id, intent] of Object.entries(state.intents)) {
        if (convKey(intent.conversation) !== key) continue;
        const message = applyProjection(
          intent.message,
          projection,
          observations,
          custody,
          timings,
          custodyTimes,
        );
        if (message === intent.message) continue;
        intents ??= { ...state.intents };
        intents[id] = { ...intent, message };
      }
      if (!messages && !intents) return state;
      return {
        messages: messages
          ? { ...state.messages, [key]: messages }
          : state.messages,
        intents: intents ?? state.intents,
      };
    });
  } catch {
    /* A missing projection response is not a delivery claim or send failure. */
  } finally {
    stopVisibility?.();
    const ownsRun = statusRefreshRuns.get(get) === run;
    if (ownsRun) statusRefreshRuns.delete(get);
    set({ statusBusy: false });
    if (ownsRun) {
      for (const pending of run.dirty.values()) {
        if (!lease.current()) break;
        // Retain this pending hint if a different current read acquired the
        // lane first. Recheck visibility and selection at dispatch.
        await refreshDeliveryStatuses(rawSet, get, pending, true);
      }
    }
  }
}

/** Settle only a committed public message identity; acknowledgement stays pending.
 * Canonical history wins over the optimistic body and original local device. */
export function settleGroupSendIntents(
  set: Set,
  get: Get,
  status: AccountGroupOperationStatus,
): void {
  const lease = captureChatOwner(get);
  if (!lease.current() || get().myAccountId !== status.account_id) return;
  if (!["committed", "rejected", "cancelled"].includes(status.phase.kind))
    return;
  if (status.phase.kind === "committed" && !status.primary_event) return;
  const matches = Object.entries(get().intents).filter(
    ([, intent]) =>
      intent.operationId === status.id &&
      intent.conversation.kind === "channel" &&
      intent.conversation.id === status.group &&
      intent.payload.kind === status.kind,
  );
  for (const [clientId, intent] of matches) {
    if (!lease.current()) return;
    if (intent.message.id) continue;
    const key = convKey(intent.conversation);
    let next: ChatMessage | null;
    if (status.phase.kind === "committed") {
      const canonical = get().messages[key]?.find(
        (message) => message.id === status.primary_event,
      );
      const source = status.executions.find((execution) =>
        execution.committed_events.includes(status.primary_event!),
      );
      if (
        intent.payload.kind === "file" &&
        (!canonical?.file?.fileConv || canonical.metadataPending)
      )
        continue;
      if (!canonical && !source) continue;
      next = {
        ...(canonical ?? { ...intent.message, who: source!.device_id }),
        ...(canonical?.file &&
        !canonical.file.imageDimensions &&
        intent.message.file?.imageDimensions
          ? {
              file: {
                ...canonical.file,
                imageDimensions: intent.message.file.imageDimensions,
              },
            }
          : {}),
        id: status.primary_event,
        clientId,
        pending: false,
        failed: false,
        failReason: undefined,
      };
    } else if (status.phase.kind === "cancelled") next = null;
    else
      next = {
        ...intent.message,
        pending: false,
        failed: true,
        failReason: "authorization",
      };
    if (!lease.current()) return;
    set((state) =>
      lease.current()
        ? completeSendIntentState(
            state,
            intent.conversation,
            clientId,
            next,
            Math.max(Date.now(), get().expiryNow ?? 0),
          )
        : {},
    );
    if (next === null) releaseOutgoingMediaPreview(clientId);
    if (
      lease.current() &&
      next?.id &&
      next.file?.fileConv &&
      intent.payload.kind === "file" &&
      !intent.payload.protection &&
      !intent.payload.expiresAtMs &&
      get().intents[clientId]?.message.id === next.id
    )
      rememberOriginal(lease.owner!, next.file.fileConv, intent.payload.path);
    // Complete the durable identity before fallible composer cleanup.
    if (status.phase.kind === "committed" && lease.current())
      intent.onAccepted?.();
  }
}

function acknowledgeGroupIntent(set: Set, get: Get, clientId: string): void {
  const lease = captureChatOwner(get);
  const accepted = get().intents[clientId]?.onAccepted;
  if (!lease.current() || !accepted) return;
  set((state) => {
    const current = state.intents[clientId];
    return current
      ? {
          intents: {
            ...state.intents,
            [clientId]: { ...current, onAccepted: undefined },
          },
        }
      : {};
  });
  if (lease.current()) accepted();
}

/** Bounded local intent storage is independent of the 50-conversation cache. */
export async function sendIntent(
  set: Set,
  get: Get,
  c: Conversation,
  payload: SendPayload,
) {
  const dispatch = beginSendIntent(set, get, c, payload);
  if (dispatch) await dispatch;
}

export function beginSendIntent(
  set: Set,
  get: Get,
  c: Conversation,
  payload: SendPayload,
  options: {
    localPreview?: Blob;
    waitForHydration?: boolean;
    onAccepted?: () => void;
    retainFailure?: boolean;
  } = {},
): Promise<boolean> | null {
  const lease = captureChatOwner(get);
  const accountId = get().myAccountId;
  const current = () => lease.current() && get().myAccountId === accountId;
  if (!current()) return null;
  if (Object.keys(get().intents).length >= SEND_INTENT_CAP) {
    get().setError(
      "Too many pending messages. Resolve a failed send before sending more.",
    );
    return null;
  }
  const clientId = nextClientId();
  const message: ChatMessage = {
    id: null,
    clientId,
    fromMe: true,
    who: get().myId,
    text:
      payload.kind === "text"
        ? payload.protection
          ? ""
          : payload.text
        : payload.kind === "sticker"
          ? payload.fallback
          : "",
    replyTo: payload.kind === "text" ? payload.replyTo : null,
    protection: payload.kind !== "sticker" ? payload.protection : null,
    wallClock: Date.now(),
    expiresAtMs: payload.expiresAtMs,
    pending: true,
    sticker: payload.kind === "sticker" ? payload.stickerId : null,
    metadataPending: payload.kind === "file",
    file:
      payload.kind === "file"
        ? {
            name:
              payload.stickerMedia?.name ||
              payload.path.split(/[\\\\/]/).pop() ||
              "File",
            size: payload.stickerMedia?.size ?? 0,
            mime: payload.stickerMedia?.mime ?? "",
            fileConv: "",
            media: payload.media,
            imageDimensions: payload.imageDimensions,
          }
        : null,
  };
  const intent = {
    conversation: { ...c },
    payload,
    message,
    onAccepted: options.onAccepted,
  };
  const key = convKey(c);
  set((s) =>
    current()
      ? {
          intents: { ...s.intents, [clientId]: intent },
          messages: {
            ...s.messages,
            [key]: [...(s.messages[key] ?? []), message],
          },
        }
      : {},
  );
  // Store subscribers can replace the owner/account during the optimistic write.
  // Never recapture their replacement lease for this original payload.
  if (!current() || get().intents[clientId] !== intent) {
    set((state) =>
      state.intents[clientId] === intent
        ? completeSendIntentState(state, c, clientId, null)
        : {},
    );
    return null;
  }
  if (payload.kind === "file" && !payload.protection && options.localPreview)
    retainOutgoingMediaPreview(
      clientId,
      options.localPreview,
      () =>
        current() &&
        (Boolean(get().intents[clientId]) ||
          Boolean(
            get().messages[key]?.some((row) => row.clientId === clientId),
          )),
    );
  if (!current() || get().intents[clientId] !== intent) {
    releaseOutgoingMediaPreview(clientId);
    set((state) =>
      state.intents[clientId] === intent
        ? completeSendIntentState(state, c, clientId, null)
        : {},
    );
    return null;
  }
  return dispatchIntent(set, get, intent, {
    waitForHydration: options.waitForHydration,
    retainFailure: options.retainFailure,
  });
}

export async function dispatchIntent(
  set: Set,
  get: Get,
  intent: SendIntent,
  {
    waitForHydration = true,
    retainFailure = true,
  }: { waitForHydration?: boolean; retainFailure?: boolean } = {},
): Promise<boolean> {
  const lease = captureChatOwner(get);
  const guarded: Set = (partial) => {
    if (lease.current()) set(partial);
  };
  const { conversation: c, payload, message } = intent;
  const key = convKey(c);
  let admitted = false;
  const clientId = message.clientId!;
  const update = (next: ChatMessage | null) =>
    guarded((state) =>
      completeSendIntentState(
        state,
        c,
        clientId,
        next,
        Math.max(Date.now(), get().expiryNow ?? 0),
      ),
    );
  try {
    if (!lease.current()) return false;
    if (c.kind === "channel") {
      // Payload ownership never moves into tickets. Reuse the stored original on retries.
      const current = get().intents[clientId];
      if (!current) return false;
      const original = current.payload;
      const result = await submitGroupMessageIntent(
        set,
        get,
        {
          group: c.id,
          kind: original.kind,
          onReserved(id) {
            let linked = false;
            guarded((state) => {
              const owned = state.intents[clientId];
              if (!owned || owned.operationId) return {};
              linked = true;
              return {
                intents: {
                  ...state.intents,
                  [clientId]: { ...owned, operationId: id },
                },
              };
            });
            return linked && lease.current();
          },
          onNotAdmitted(error) {
            if (!lease.current()) return;
            const owned = get().intents[clientId];
            if (!owned || owned.message.id) return;
            const rejected = { ...owned, operationId: undefined };
            guarded((state) => ({
              intents: { ...state.intents, [clientId]: rejected },
            }));
            if (!lease.current() || get().intents[clientId] !== rejected)
              return;
            // The earlier unconfirmed outcome already transferred the draft to
            // this intent. Retain its payload as the sole retry owner.
            if (payload.kind === "file")
              useTransfers.getState().clear(clientId);
            update({
              ...message,
              pending: false,
              failed: true,
              failReason: sendFailReason(error),
            });
          },
          invoke: (owner, account, id) =>
            original.kind === "text"
              ? chat.submitAccountGroupText(
                  owner,
                  account,
                  id,
                  c.id,
                  original.text,
                  original.replyTo,
                  original.expiresAtMs,
                  original.protection,
                )
              : original.kind === "file"
                ? chat.submitAccountGroupFile(
                    owner,
                    account,
                    id,
                    c.id,
                    original.path,
                    original.media,
                    clientId,
                    original.expiresAtMs,
                    original.protection,
                    original.transferMode,
                  )
                : chat.submitAccountGroupSticker(
                    owner,
                    account,
                    id,
                    c.id,
                    original.stickerId,
                    original.fallback,
                    original.expiresAtMs,
                  ),
        },
        current.operationId,
      );
      if (!lease.current() || result.kind === "stale") return false;
      if (result.kind === "unconfirmed") return true;
      if (result.kind === "capacity")
        throw new Error("Too many pending group operations");
      if (result.kind === "not_admitted") {
        // The coordinator proves that this first attempt could not be admitted.
        if (!current.operationId)
          guarded((state) => {
            const owned = state.intents[clientId];
            return owned
              ? {
                  intents: {
                    ...state.intents,
                    [clientId]: { ...owned, operationId: undefined },
                  },
                }
              : {};
          });
        throw result.error;
      }
      if (result.kind === "pending" || result.kind === "committed") {
        admitted = true;
        acknowledgeGroupIntent(guarded, get, clientId);
        if (lease.current()) playActionSound("send");
      }
      if (!("status" in result)) return false;
      settleGroupSendIntents(guarded, get, result.status);
      if (result.kind === "rejected" || result.kind === "cancelled") {
        if (result.kind === "rejected" && lease.current())
          playActionSound("retry");
        if (!retainFailure) update(null);
        return false;
      }
      if (result.kind === "committed") {
        admitted = true;
        const hydration =
          get().active && convKey(get().active!) === key
            ? get().reload()
            : get().refreshStatuses(c);
        if (waitForHydration) {
          await hydration;
          if (lease.current())
            settleGroupSendIntents(guarded, get, result.status);
        } else
          void hydration
            .then(() => {
              if (lease.current())
                settleGroupSendIntents(guarded, get, result.status);
            })
            .catch(() => {});
      }
      return lease.current();
    }
    let accepted: ChatMessage | null = null;
    if (c.kind === "account") {
      const owner = lease.owner!;
      if (payload.kind === "text")
        accepted = {
          ...message,
          id: await chat.enqueueText(
            owner,
            c.id,
            payload.text,
            payload.replyTo,
            payload.expiresAtMs,
            payload.protection,
          ),
          pending: false,
        };
      else if (payload.kind === "sticker")
        accepted = {
          ...message,
          id: await chat.enqueueSticker(
            owner,
            c.id,
            payload.stickerId,
            payload.fallback,
            payload.expiresAtMs,
          ),
          pending: false,
        };
      else {
        const result = await chat.enqueueFile(
          owner,
          c.id,
          payload.path,
          payload.media,
          clientId,
          payload.expiresAtMs,
          payload.protection,
          payload.transferMode,
        );
        accepted = {
          ...message,
          id: result.id,
          pending: false,
          file: { ...message.file!, fileConv: result.fileConv },
        };
      }
      admitted = true;
      if (!lease.current()) return false;
      playActionSound("send");
      const hadIntent = !!get().intents[clientId];
      update(accepted);
      if (!lease.current()) return false;
      if (
        payload.kind === "file" &&
        !payload.protection &&
        !payload.expiresAtMs &&
        accepted.file?.fileConv &&
        get().intents[clientId]?.message.id === accepted.id
      )
        rememberOriginal(owner, accepted.file.fileConv, payload.path);
      get().onAccountMessageCommitted?.(c.id);
      if (!hadIntent) return true;
    }
    if (!lease.current()) return false;
    if (accepted?.id) {
      intent.onAccepted?.();
      // The durable ID settles admission. Optional UI hydration must not hold the draft.
      const hydration =
        get().active && convKey(get().active!) === key
          ? get().reload()
          : get().refreshStatuses(c);
      if (waitForHydration) await hydration;
      else
        void hydration.catch(() => {
          /* Durable acceptance is not a retryable send failure. */
        });
      return lease.current();
    }
    if (get().active && convKey(get().active!) === key) await get().reload();
    return lease.current();
  } catch (e) {
    if (!lease.current()) return false;
    // Durable acceptance survives hydration failure, even if history already removed the intent.
    if (admitted) return true;
    playActionSound("retry");
    if (payload.kind === "file") useTransfers.getState().clear(clientId);
    // A durable protected-text composer retains its rejected draft and sole retry ownership.
    if (!retainFailure) {
      update(null);
      return false;
    }
    update({
      ...message,
      pending: false,
      failed: true,
      failReason: sendFailReason(e),
    });
    if (payload.kind === "file" && lease.current())
      get().setError(
        /file manifest exceeds transport frame/i.test(errorMessage(e))
          ? "This attachment has too much metadata to send. Try a shorter name or a smaller folder."
          : `Couldn't send file: ${errorMessage(e)}`,
      );
    const compatibility = clientCompatibilityIssue(e);
    if (compatibility && lease.current())
      get().setCompatibilityNotice?.(compatibility);
    return false;
  }
}
