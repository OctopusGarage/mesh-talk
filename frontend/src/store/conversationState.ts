import type { StateCreator } from "zustand/vanilla";
import { visibleUntil, type HistoryPolicy } from "./chatExpiry";
import type { HistoryItem, ReactionInfo } from "@/lib/types";
import type {
  ChatMessage,
  Conversation,
  SearchTarget,
  SendIntent,
} from "./conversationModel";

/** Cache data and exact-ID protection travel together across eviction and reopening. */
export interface ConversationCacheState {
  /** Conversation keys in open-recency order; eviction keeps the active conversation. */
  cacheOrder: string[];
  messages: Record<string, ChatMessage[]>;
  reactions: Record<string, ReactionInfo[]>;
  /** Targets with additional summary pages or a retryable projection. Only the active owner is retained. */
  reactionRemainder: Record<string, string[]>;
  historyRequests: Record<string, number>;
  historyLimits: Record<string, number>;
  deleted: Record<string, string[]>;
  intents: Record<string, SendIntent>;
}

export function emptyConversationCache(): ConversationCacheState {
  return {
    cacheOrder: [],
    messages: {},
    reactions: {},
    reactionRemainder: {},
    historyRequests: {},
    historyLimits: {},
    deleted: {},
    intents: {},
  };
}

// Cap how many conversations keep cached message/reaction arrays in memory at once.
// Touching hundreds of conversations in a session would otherwise retain them all until
// logout. Only the cached arrays for the least-recently-opened conversations beyond this
// many are evicted; `unread` (tiny, drives sidebar badges) is never touched, and a reopen
// repopulates from the log via reload(). Active conversation is always retained.
export const CONV_CACHE_LIMIT = 50;
/** Charged retained payload, not a promise about engine/DOM residency. The active
 * page remains usable; only inactive presentation arrays are budget-evicted. */
export const INACTIVE_CONVERSATION_BYTES = 8 * 1024 * 1024;

// Presentation arrays are replaced on every edit. Weak keys reuse their charge
// across navigation without extending the lifetime of an evicted page.
const payloadCharges = new WeakMap<object, number>();
function retainedPayloadBytes(value: readonly unknown[] | undefined): number {
  if (!value) return 0;
  const cached = payloadCharges.get(value);
  if (cached !== undefined) return cached;
  const pending: unknown[] = [value];
  const seen = new WeakSet<object>();
  let bytes = 0;
  while (pending.length && bytes <= INACTIVE_CONVERSATION_BYTES) {
    const item = pending.pop();
    if (typeof item === "string") bytes += item.length * 2;
    else if (item && typeof item === "object" && !seen.has(item)) {
      seen.add(item);
      bytes += 32;
      for (const [key, entry] of Object.entries(item)) {
        bytes += 16 + key.length * 2;
        pending.push(entry);
      }
    } else if (typeof item === "number") bytes += 8;
  }
  payloadCharges.set(value, bytes);
  return bytes;
}

export function boundedConversationMap<T>(
  previous: Record<string, T>,
  key: string,
  value: T,
): Record<string, T> {
  return Object.fromEntries([
    ...Object.entries(previous)
      .filter(([k]) => k !== key)
      .slice(-(CONV_CACHE_LIMIT - 1)),
    [key, value],
  ]);
}

export function sameSearchReference(
  a: import("@/lib/api/chat").SearchReference,
  b: import("@/lib/api/chat").SearchReference,
): boolean {
  return (
    a.kind === b.kind && a.target === b.target && a.message_id === b.message_id
  );
}

export const convKey = (c: Conversation) => `${c.kind}:${c.id}`;

export function fromHistoryItem(h: HistoryItem): ChatMessage {
  return {
    id: h.id,
    ...(h.call && { call: h.call }),
    ...(h.file_message_aliases?.length
      ? { fileMessageAliases: h.file_message_aliases }
      : {}),
    fromMe: h.from_me,
    receivedVia: h.received_via,
    who: h.who,
    text: h.protection ? "" : h.text,
    protection: h.protection,
    wallClock: h.wall_clock,
    expiresAtMs: h.expires_at_ms,
    replyTo: h.reply_to,
    ...(h.unlimited_recall && { unlimitedRecall: true }),
    recalled: h.recalled,
    recalledText: h.protection ? null : h.recalled_text,
    sticker: h.sticker,
    forwarded: h.forwarded,
    file: h.file
      ? {
          name: h.file.name,
          size: h.file.size,
          mime: h.file.mime,
          imageDimensions: h.file.image_dimensions,
          fileConv: h.file.file_conv,
          transferMode: h.file.transfer_mode,
          media: h.file.media,
        }
      : null,
  };
}

export function protectIntentDeletion(
  intent: SendIntent,
  id: string,
): SendIntent {
  if (
    intent.message.id ||
    intent.acceptanceHistoryOnly ||
    intent.deletedIds?.includes(id)
  )
    return intent;
  const deletedIds = intent.deletedIds ?? [];
  return deletedIds.length < 256
    ? { ...intent, deletedIds: [...deletedIds, id] }
    : { ...intent, acceptanceHistoryOnly: true };
}

/** Settle a send against the same cache, deletion, and intent rules as history. */
export function completeSendIntentState(
  state: ConversationCacheState,
  conversation: Conversation,
  clientId: string,
  next: ChatMessage | null,
  now = Date.now(),
) {
  const key = convKey(conversation);
  const intent = state.intents[clientId];
  if (!intent) {
    return next?.id
      ? {
          deleted: boundedConversationMap(
            state.deleted,
            key,
            [...(state.deleted[key] ?? []), next.id].slice(-256),
          ),
        }
      : {};
  }
  const intents = { ...state.intents };
  if (
    next &&
    (messageExpired(next, now) ||
      (next.id &&
        (state.deleted[key]?.includes(next.id) ||
          intent.deletedIds?.includes(next.id))))
  ) {
    delete intents[clientId];
    return {
      intents,
      messages: state.messages[key]
        ? {
            ...state.messages,
            [key]: state.messages[key].filter(
              (message) =>
                message.clientId !== clientId && message.id !== next.id,
            ),
          }
        : state.messages,
    };
  }
  const existing = next?.id
    ? state.messages[key]?.find((message) => message.id === next.id)
    : undefined;
  // A send acknowledgement cannot restore a recalled body or discard an
  // exact event's historical grant. Keep the same projection in the intent.
  if (next && existing?.recalled) {
    delete intents[clientId];
    return {
      intents,
      messages: {
        ...state.messages,
        [key]: state.messages[key].filter(
          (message) => message === existing || message.clientId !== clientId,
        ),
      },
    };
  }
  const resolved = next
    ? {
        ...next,
        deliveryTiming: existing?.deliveryTiming ?? next.deliveryTiming,
        ...(existing?.unlimitedRecall && { unlimitedRecall: true }),
        delivery:
          existing?.delivery === "delivered"
            ? ("delivered" as const)
            : next.delivery,
        deliveryObservation:
          existing?.delivery === "delivered" || next.delivery === "delivered"
            ? undefined
            : (existing?.deliveryObservation ?? next.deliveryObservation),
        ...(next.file && existing?.file && !existing.metadataPending
          ? {
              file: {
                ...existing.file,
                ...(existing.file.fileConv === next.file.fileConv &&
                !existing.file.imageDimensions &&
                next.file.imageDimensions
                  ? { imageDimensions: next.file.imageDimensions }
                  : {}),
              },
              metadataPending: false,
            }
          : {}),
      }
    : null;
  if (resolved)
    intents[clientId] = {
      ...intent,
      message: resolved,
      onAccepted: resolved.id ? undefined : intent.onAccepted,
      payload:
        resolved.id && resolved.protection
          ? intent.payload.kind === "text"
            ? { ...intent.payload, text: "" }
            : intent.payload.kind === "file"
              ? { ...intent.payload, path: "" }
              : intent.payload
          : intent.payload,
    };
  else delete intents[clientId];
  // Completion must not repopulate an evicted conversation's cache.
  const messages = { ...state.messages };
  if (messages[key]) {
    // Replace an already visible history row in place. A late acknowledgement
    // must not move the attachment below newer messages.
    const rows: ChatMessage[] = [];
    let insertion: number | undefined;
    let localPosition: number | undefined;
    for (const message of messages[key]) {
      if (next?.id && message.id === next.id) insertion ??= rows.length;
      else if (message.clientId === clientId) {
        if (message.file) localPosition ??= rows.length;
      } else rows.push(message);
    }
    if (resolved && !(resolved.id && intent.acceptanceHistoryOnly))
      rows.splice(insertion ?? localPosition ?? rows.length, 0, resolved);
    messages[key] = rows;
  }
  return { intents, messages };
}

/** Exact event ID only. Never associate identical content, paths or filenames. */
export function reconcileMessages(
  history: ChatMessage[],
  previous: ChatMessage[],
  intents: SendIntent[],
  deleted: string[],
  now = Date.now(),
): ChatMessage[] {
  const tombstones = new Set(deleted);
  const overlays = intents
    .filter((i) => !i.acceptanceHistoryOnly || !i.message.id)
    .map((i) => i.message);
  const known = [...previous, ...intents.map((i) => i.message)];
  const result: ChatMessage[] = history
    .filter((m) => !messageExpired(m, now) && (!m.id || !tombstones.has(m.id)))
    .map((m) => {
      const old = m.id ? known.find((p) => p.id === m.id) : undefined;
      return {
        ...m,
        // An older history projection may omit dimensions for either sender.
        ...(!m.protection &&
        !m.recalled &&
        m.file?.media &&
        old?.file?.media &&
        !old.protection &&
        !old.recalled &&
        old.fromMe === m.fromMe &&
        m.file.fileConv &&
        m.file.fileConv === old.file.fileConv &&
        !m.file.imageDimensions &&
        old.file.imageDimensions
          ? { file: { ...m.file, imageDimensions: old.file.imageDimensions } }
          : {}),
        // Preserve local arrival timing; history owns reception provenance.
        receivedAt: old?.receivedAt ?? m.receivedAt,
        arrivalKind: old?.arrivalKind ?? m.arrivalKind,
        clientId: old?.clientId,
        delivery: old?.delivery,
        deliveryTiming: old?.deliveryTiming ?? m.deliveryTiming,
        deliveryObservation:
          old?.delivery === "awaiting" ? old.deliveryObservation : undefined,
        peerMailbox: old?.delivery === "awaiting" ? old.peerMailbox : undefined,
        deliveryCustody:
          old?.delivery === "awaiting" ? old.deliveryCustody : undefined,
        pending: false,
        metadataPending: false,
      };
    });
  // When a later send reaches history first, keep the local file before
  // that exact successor. Never reorder the authoritative history itself.
  const before = new Map<string, string>();
  if (overlays.some((m) => m.file && !m.id)) {
    const visible = new Set(result.map((m) => m.id));
    const admitted = new Map(
      result.flatMap((m) =>
        m.clientId && m.id ? [[m.clientId, m.id] as const] : [],
      ),
    );
    let successor: string | undefined;
    for (let i = previous.length - 1; i >= 0; i--) {
      const row = previous[i];
      const id = row.id ?? (row.clientId && admitted.get(row.clientId));
      if (id && visible.has(id)) successor = id;
      else if (successor && row.clientId && row.file && !row.id)
        before.set(row.clientId, successor);
    }
  }
  for (const m of overlays) {
    if (messageExpired(m, now) || (m.id && tombstones.has(m.id))) continue;
    if (m.id && result.some((h) => h.id === m.id)) continue;
    const successor = m.clientId && before.get(m.clientId);
    if (successor)
      result.splice(
        result.findIndex((h) => h.id === successor),
        0,
        m,
      );
    else result.push(m);
  }
  return result;
}

export function applyProjection(
  message: ChatMessage,
  statuses: Map<string, "awaiting" | "delivered">,
  observations = new Map<string, ChatMessage["deliveryObservation"]>(),
  custody = new Map<string, ChatMessage["deliveryCustody"]>(),
  timings = new Map<string, ChatMessage["deliveryTiming"]>(),
  custodyTimes = new Map<string, number>(),
  mailboxes = new Map<string, ChatMessage["peerMailbox"]>(),
): ChatMessage {
  if (!message.fromMe || !message.id) return message;
  const projected = statuses.get(message.id);
  const custodyAt =
    projected === "awaiting" ? custodyTimes.get(message.id) : message.custodyAt;
  const deliveryTiming = message.deliveryTiming ?? timings.get(message.id);
  const delivery = message.delivery === "delivered" ? "delivered" : projected;
  const deliveryObservation =
    message.delivery !== "delivered" &&
    projected === "awaiting" &&
    !message.recalled &&
    !message.pending &&
    !message.failed
      ? observations.get(message.id)
      : undefined;
  const showCustody =
    delivery === "awaiting" &&
    !message.pending &&
    !message.failed &&
    !message.recalled;
  const deliveryCustody = showCustody ? custody.get(message.id) : undefined;
  const peerMailbox =
    showCustody && !message.file ? mailboxes.get(message.id) : undefined;
  if (
    message.custodyAt === custodyAt &&
    message.deliveryTiming === deliveryTiming &&
    message.peerMailbox?.helper === peerMailbox?.helper &&
    message.peerMailbox?.confirmed_at === peerMailbox?.confirmed_at &&
    message.peerMailbox?.grant_until === peerMailbox?.grant_until &&
    message.deliveryCustody === deliveryCustody &&
    message.delivery === delivery &&
    message.deliveryObservation === deliveryObservation
  )
    return message;
  return {
    ...message,
    delivery,
    custodyAt,
    deliveryTiming,
    deliveryObservation,
    deliveryCustody,
    peerMailbox,
  };
}

/** Keep the active Conversation while bounding message and reaction caches. */
function evictCaches(
  messages: Record<string, ChatMessage[]>,
  reactions: Record<string, ReactionInfo[]>,
  order: string[],
  keep: string | null,
) {
  const inactive = order.filter((key) => key !== keep);
  const sizes = new Map(
    inactive.map((key) => [
      key,
      retainedPayloadBytes(messages[key]) +
        retainedPayloadBytes(reactions[key]),
    ]),
  );
  let bytes = [...sizes.values()].reduce((sum, size) => sum + size, 0);
  let count = order.length;
  const evicted = new Set<string>();
  for (const key of inactive) {
    if (count <= CONV_CACHE_LIMIT && bytes <= INACTIVE_CONVERSATION_BYTES)
      break;
    evicted.add(key);
    count--;
    bytes -= sizes.get(key) ?? 0;
  }
  if (!evicted.size) return { messages, reactions, order };
  const nextMessages: Record<string, ChatMessage[]> = {};
  for (const key of Object.keys(messages))
    if (!evicted.has(key)) nextMessages[key] = messages[key];
  const nextReactions: Record<string, ReactionInfo[]> = {};
  for (const key of Object.keys(reactions))
    if (!evicted.has(key)) nextReactions[key] = reactions[key];
  return {
    messages: nextMessages,
    reactions: nextReactions,
    order: order.filter((key) => !evicted.has(key)),
  };
}

export function openConversationState(
  state: ConversationCacheState,
  conversation: Conversation,
  target: SearchTarget | undefined,
  request: number,
) {
  const key = convKey(conversation);
  const order = [...state.cacheOrder.filter((item) => item !== key), key];
  return {
    active: conversation,
    searchTarget: target ? { ...target, key, request } : null,
    historyError: null,
    historyFailure: null,
    activeRequest: request,
    members: [],
    channelOwner: "",
    ...trimConversationCaches(state, order, key),
  };
}

function trimConversationCaches(
  state: ConversationCacheState,
  order: string[],
  activeKey: string | null,
) {
  const trimmed = evictCaches(
    state.messages,
    state.reactions,
    order,
    activeKey,
  );
  if (trimmed.order === state.cacheOrder)
    return {
      messages: trimmed.messages,
      reactions: trimmed.reactions,
      cacheOrder: trimmed.order,
    };
  const retained = new Set(trimmed.order);
  return {
    messages: trimmed.messages,
    reactions: trimmed.reactions,
    cacheOrder: trimmed.order,
    historyLimits: Object.fromEntries(
      Object.entries(state.historyLimits).filter(([key]) => retained.has(key)),
    ),
    historyRequests: Object.fromEntries(
      Object.entries(state.historyRequests).filter(([item]) =>
        retained.has(item),
      ),
    ),
    deleted: Object.fromEntries(
      Object.entries(state.deleted).filter(([item]) => retained.has(item)),
    ),
  };
}

/** Enforce the same retention policy when navigation or asynchronous publication
 * makes a payload inactive. Apply it before notifying store subscribers. */
export function withConversationCacheBudget<
  T extends ConversationCacheState & { active: Conversation | null },
>(createState: StateCreator<T>): StateCreator<T> {
  return (set, get, api) => {
    const write: typeof set = (update, replace) =>
      set((previous) => {
        const patch = typeof update === "function" ? update(previous) : update;
        if (patch === previous) return previous;
        const next = replace ? (patch as T) : { ...previous, ...patch };
        if (
          previous.active === next.active &&
          previous.messages === next.messages &&
          previous.reactions === next.reactions
        )
          return next;
        const activeKey = next.active && convKey(next.active);
        const previousKey = previous.active && convKey(previous.active);
        const changedInactive = next.cacheOrder.some(
          (key) =>
            key !== activeKey &&
            (key === previousKey ||
              previous.messages[key] !== next.messages[key] ||
              previous.reactions[key] !== next.reactions[key]),
        );
        if (!changedInactive) return next;
        const trimmed = trimConversationCaches(
          next,
          next.cacheOrder,
          activeKey,
        );
        return trimmed.cacheOrder === next.cacheOrder
          ? next
          : { ...next, ...trimmed };
      }, true);
    api.setState = write;
    return createState(write, get, api);
  };
}

export function deleteConversationMessage(
  state: ConversationCacheState,
  key: string,
  target: string,
) {
  return {
    deleted: boundedConversationMap(
      state.deleted,
      key,
      [...(state.deleted[key] ?? []), target].slice(-256),
    ),
    historyRequests: boundedConversationMap(
      state.historyRequests,
      key,
      (state.historyRequests[key] ?? 0) + 1,
    ),
    intents: Object.fromEntries(
      Object.entries(state.intents)
        .filter(
          ([, intent]) =>
            convKey(intent.conversation) !== key ||
            intent.message.id !== target,
        )
        .map(([id, intent]) => [
          id,
          convKey(intent.conversation) === key
            ? protectIntentDeletion(intent, target)
            : intent,
        ]),
    ),
    messages: state.messages[key]
      ? {
          ...state.messages,
          [key]: state.messages[key].filter((message) => message.id !== target),
        }
      : state.messages,
  };
}

export function clearConversationMessages(
  state: ConversationCacheState,
  key: string,
) {
  return {
    deleted: boundedConversationMap(
      state.deleted,
      key,
      [
        ...new Set([
          ...(state.deleted[key] ?? []),
          ...(state.messages[key] ?? []).flatMap((message) =>
            message.id ? [message.id] : [],
          ),
        ]),
      ].slice(-256),
    ),
    historyRequests: boundedConversationMap(
      state.historyRequests,
      key,
      (state.historyRequests[key] ?? 0) + 1,
    ),
    intents: Object.fromEntries(
      Object.entries(state.intents).filter(
        ([, intent]) => convKey(intent.conversation) !== key,
      ),
    ),
    messages: state.messages[key]
      ? { ...state.messages, [key]: [] }
      : state.messages,
  };
}

/** Presentation expiry is synchronous; the core independently erases durable data. */
export function messageExpired(message: ChatMessage, now: number): boolean {
  return message.expiresAtMs != null && message.expiresAtMs <= now;
}

export function expireConversationMessages(
  state: ConversationCacheState,
  now: number,
  policy?: HistoryPolicy,
): Partial<ConversationCacheState> {
  let messages = state.messages;
  let reactions = state.reactions;
  for (const [key, rows] of Object.entries(state.messages)) {
    const expired = new Set(
      rows.filter((m) => visibleUntil(m, policy) <= now).map((m) => m.id),
    );
    if (!expired.size) continue;
    if (messages === state.messages) messages = { ...messages };
    messages[key] = rows.filter((m) => visibleUntil(m, policy) > now);
    if (reactions[key]?.some((r) => expired.has(r.target))) {
      if (reactions === state.reactions) reactions = { ...reactions };
      reactions[key] = reactions[key].filter((r) => !expired.has(r.target));
    }
  }
  const expiredIntents = Object.keys(state.intents).filter((id) =>
    messageExpired(state.intents[id].message, now),
  );
  let intents = state.intents;
  if (expiredIntents.length) {
    intents = { ...intents };
    for (const id of expiredIntents) delete intents[id];
  }
  return { messages, reactions, intents };
}
