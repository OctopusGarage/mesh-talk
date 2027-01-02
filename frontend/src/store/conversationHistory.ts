import { mentionIndex, mentionsName } from "@/lib/mentions";
import { useAuth } from "./auth";
import { chat } from "@/lib/api/chat";
import { errorKind } from "@/lib/error";
import {
  isRefreshVisible,
  scheduleRefreshDeadline,
} from "@/lib/recoveryRefresh";
import { NativeReadUnavailable, readWithDeadline } from "@/lib/readDeadline";
import type { HistoryItem } from "@/lib/types";
import { captureChatOwner, captureOwner } from "./ownership";
import { requestConversationReactions } from "./conversationReactions";
import {
  emptyReception,
  reconcileHistory,
  expireReception,
  receptionPatch,
  type ReceptionState,
} from "./reception";
import {
  type ConversationCacheState,
  emptyConversationCache,
  boundedConversationMap,
  convKey,
  fromHistoryItem,
  reconcileMessages,
  sameSearchReference,
} from "./conversationState";
import type { Conversation, SearchTarget } from "./conversationModel";

export interface ConversationHistoryState
  extends ConversationCacheState, ReceptionState {
  active: Conversation | null;
  searchTarget: (SearchTarget & { key: string; request: number }) | null;
  activeRequest: number;
  historyRevision: number | null;
  historyPresentation: {
    revision: number;
    request: number;
    key: string;
  } | null;
  historyScanBusy: boolean;
  historyScanQueue: Conversation[];
  historyScanRevision: number | null;
  historyBaselines: string[];
  historyFullBaselines: string[];
  loadingRequest: number;
  loading: boolean;
  historyError: string | null;
  historyFailure: "pending" | "busy" | "failed" | null;
  unread: Record<string, number>;
}

/** Runtime validity and delivery refresh are supplied by the session composition. */
export interface ConversationHistoryContext extends ConversationHistoryState {
  expiryNow?: number;
  runEpoch: number;
  identityEpoch: number;
  refreshStatuses: (
    conversation?: Conversation,
    invalidate?: boolean,
  ) => Promise<void>;
  onChannelHistoryLoaded?: (group: string) => void;
  groupOperations?: Record<
    string,
    import("./accountGroupOperations").GroupOperationTicket
  >;
  refreshGroupOperations?: () => Promise<void>;
  myAccountId?: string;
}

type Get = () => ConversationHistoryContext;
type Set = (
  partial:
    | Partial<ConversationHistoryState>
    | ((
        state: ConversationHistoryContext,
      ) => Partial<ConversationHistoryState>),
) => void;

export function emptyConversationHistory(): ConversationHistoryState {
  return {
    ...emptyConversationCache(),
    ...emptyReception(),
    active: null,
    searchTarget: null,
    activeRequest: 0,
    historyRevision: null,
    historyPresentation: null,
    historyScanBusy: false,
    historyScanQueue: [],
    historyScanRevision: null,
    historyBaselines: [],
    historyFullBaselines: [],
    loadingRequest: 0,
    loading: false,
    historyError: null,
    historyFailure: null,
    unread: {},
  };
}

type Snapshot =
  | { kind: "presentation"; discoverChanges: boolean; limit: number }
  | { kind: "coverage"; initialized: boolean };

/** A successful snapshot advances coverage together with its receipt decisions. */
function snapshotPatch(
  state: ConversationHistoryState & { expiryNow?: number },
  key: string,
  rows: HistoryItem[],
  snapshot: Snapshot,
): Partial<ConversationHistoryState> {
  const next =
    snapshot.kind === "coverage"
      ? reconcileSnapshotCoverage(state, key, rows, snapshot.initialized)
      : reconcileHistory(
          state,
          key,
          receptionRows(state, key, rows),
          snapshot.discoverChanges &&
            state.historyBaselines.includes(key) &&
            Object.prototype.hasOwnProperty.call(state.ledger, key),
        );
  return {
    ...receptionPatch(
      state,
      expireReception(next, Math.max(Date.now(), state.expiryNow ?? 0)),
    ),
    historyBaselines: [
      ...state.historyBaselines.filter((k) => k !== key),
      key,
    ].slice(-4096),
    ...(snapshot.kind === "coverage" || snapshot.limit >= 500
      ? {
          historyFullBaselines: [
            ...state.historyFullBaselines.filter((k) => k !== key),
            key,
          ].slice(-4096),
        }
      : {}),
  };
}

const HISTORY_LIMIT = 200;

const RECOVERY_HISTORY_AGE_MS = 10 * 24 * 60 * 60 * 1000;

function historyFor(
  c: Conversation,
  owner: string,
  limit = HISTORY_LIMIT,
  sinceMs?: number,
) {
  return c.kind === "account"
    ? chat.ownerHistory(owner, c.id, limit, sinceMs)
    : chat.channelHistory(c.id, limit, sinceMs);
}

type AutomaticReloadRequest = {
  set: Set;
  unrestricted: boolean;
  liveOnly: boolean;
  current: () => boolean;
  discoverChanges: boolean;
  promise: Promise<boolean>;
  resolve: (loaded: boolean) => void;
  reject: (error: unknown) => void;
  stopWaiting: () => void;
};
type AutomaticReload = { queued: AutomaticReloadRequest | null };
const automaticReloads = new WeakMap<Get, AutomaticReload>();
const deferredLiveHistory = new WeakMap<Get, () => boolean>();

/** Reception has already recorded the event. Retain only the selected
 * conversation's scope until the existing visible activation, never its rows. */
function deferLiveHistory(get: Get) {
  if (isRefreshVisible()) return false;
  const { active, activeRequest, runEpoch, identityEpoch, intents } = get();
  if (!active) return false;
  const key = convKey(active);
  // A push can supply the first authoritative identity for an outstanding send.
  if (
    Object.values(intents).some(
      (intent) =>
        (!intent.message.failed || intent.operationId) &&
        convKey(intent.conversation) === key,
    )
  )
    return false;
  if (!deferredLiveHistory.get(get)?.()) {
    const owner = captureOwner();
    deferredLiveHistory.set(get, () => {
      const state = get();
      return (
        owner.current() &&
        state.runEpoch === runEpoch &&
        state.identityEpoch === identityEpoch &&
        state.activeRequest === activeRequest &&
        !!state.active &&
        convKey(state.active) === key
      );
    });
  }
  return true;
}

export function resumeLiveHistory(set: Set, get: Get) {
  const pending = deferredLiveHistory.get(get);
  if (!pending || !isRefreshVisible()) return;
  deferredLiveHistory.delete(get);
  if (pending()) void requestLiveHistory(set, get);
}

export function requestLiveHistory(set: Set, get: Get) {
  if (deferLiveHistory(get)) return;
  deferredLiveHistory.delete(get);
  return requestConversationReload(set, get, true, undefined, "live");
}

/** Live invalidations retain one running bundle and one shared dirty request.
 * UI deadlines release presentation waiters, but only actual native settlement
 * releases automatic admission. Explicit navigation/retry keeps its own path.
 */
export function requestConversationReload(
  rawSet: Set,
  get: Get,
  discoverChanges = true,
  stillCurrent?: () => boolean,
  source: "live" | "recovery" = "recovery",
): Promise<boolean> {
  const lease = captureChatOwner(get);
  const current = () => lease.current() && (stillCurrent?.() ?? true);
  if (!current() || !get().active) return Promise.resolve(false);
  const running = automaticReloads.get(get);
  if (running?.queued) {
    if (running.queued.current()) {
      // A live invalidation must survive a coalesced roster request retiring.
      if (!running.queued.unrestricted) {
        running.queued.current = current;
        running.queued.set = rawSet;
      }
      running.queued.unrestricted ||= stillCurrent === undefined;
      running.queued.liveOnly &&= source === "live";
      running.queued.discoverChanges ||= discoverChanges;
      return running.queued.promise;
    }
    running.queued.resolve(false);
  }
  let resolve!: AutomaticReloadRequest["resolve"];
  let reject!: AutomaticReloadRequest["reject"];
  let queueDeadline: ReturnType<typeof setTimeout> | undefined;
  const stopWaiting = () => clearTimeout(queueDeadline);
  const promise = new Promise<boolean>((accept, fail) => {
    resolve = (loaded) => {
      stopWaiting();
      accept(loaded);
    };
    reject = (error) => {
      stopWaiting();
      fail(error);
    };
  });
  const request = {
    set: rawSet,
    unrestricted: stillCurrent === undefined,
    liveOnly: source === "live",
    current,
    discoverChanges,
    promise,
    resolve,
    reject,
    stopWaiting,
  };
  if (running) {
    running.queued = request;
    // One shared wait deadline releases roster callers without claiming success
    // or retiring the dirty request/native lane. Bursts add no timers or waiters.
    queueDeadline = setTimeout(() => resolve(false), 10_000);
  } else {
    const reload: AutomaticReload = { queued: null };
    automaticReloads.set(get, reload);
    startAutomaticReload(get, reload, request);
  }
  return promise;
}

function startAutomaticReload(
  get: Get,
  reload: AutomaticReload,
  request: AutomaticReloadRequest,
) {
  request.stopWaiting();
  // A live update can wait behind a native read while the window hides.
  if (request.liveOnly && deferLiveHistory(get)) {
    automaticReloads.delete(get);
    request.resolve(false);
    return;
  }
  // Snapshot submission is synchronous before its first await. Retain only
  // settlement signals, not successful native payloads, while another read waits.
  const nativeReads: Promise<void>[] = [];
  const result = reloadConversationSnapshot(
    request.set,
    get,
    request.discoverChanges,
    request.current,
    nativeReads,
  );
  void result.then(request.resolve, request.reject);
  void Promise.allSettled([...nativeReads, result]).then(() => {
    const queued = reload.queued;
    reload.queued = null;
    if (queued?.current()) startAutomaticReload(get, reload, queued);
    else {
      queued?.resolve(false);
      automaticReloads.delete(get);
    }
  });
}

export function reloadConversation(
  rawSet: Set,
  get: Get,
  discoverChanges = true,
  stillCurrent: () => boolean = () => true,
) {
  // Navigation/retry already reads the latest snapshot. Satisfy older queued
  // invalidations with it instead of starting another spinner after open returns.
  // Preserve the caller's coverage policy: expanding an archive is a baseline,
  // while receipt identities already observed live remain unread independently.
  const automatic = automaticReloads.get(get);
  deferredLiveHistory.delete(get);
  const queued = automatic?.queued;
  if (automatic) automatic.queued = null;
  const validQueued = queued?.current();
  const result = reloadConversationSnapshot(
    rawSet,
    get,
    discoverChanges,
    stillCurrent,
  );
  if (queued) {
    queued.stopWaiting();
    if (validQueued) void result.then(queued.resolve, queued.reject);
    else queued.resolve(false);
  }
  return result;
}

// One deadline and one admission slot cover the entire active history read.
// A changing group checkpoint may become readable without another message.
const historyBackoff = [150, 500, 1500];
async function readActiveChannel(
  load: () => Promise<HistoryItem[]>,
  relevant: () => boolean,
) {
  for (const delay of historyBackoff) {
    try {
      return await load();
    } catch (error) {
      if (errorKind(error) !== "history-pending" || !relevant()) throw error;
      await new Promise<void>((resolve) =>
        scheduleRefreshDeadline(delay, resolve),
      );
      if (!relevant()) throw error;
    }
  }
  return load();
}

async function reloadConversationSnapshot(
  rawSet: Set,
  get: Get,
  discoverChanges = true,
  stillCurrent: () => boolean = () => true,
  nativeReads?: Promise<void>[],
) {
  const lease = captureChatOwner(get);
  const current = () => lease.current() && stillCurrent();
  const set: Set = (partial) => {
    if (current()) rawSet(partial);
  };
  if (!current()) return false;
  const c = get().active;
  if (!c) return false;
  const key = convKey(c);
  const loadingRequest = get().loadingRequest + 1;
  const request = loadingRequest;
  set({
    loading: true,
    loadingRequest,
    historyRequests: boundedConversationMap(
      get().historyRequests,
      key,
      request,
    ),
  });
  let reading = true;
  let committed = false;
  try {
    const target = get().searchTarget;
    const exactTarget =
      target?.key === key && "reference" in target ? target : null;
    const read = <T>(operation: () => Promise<T>) =>
      readWithDeadline(() => {
        const native = operation();
        nativeReads?.push(
          native.then(
            () => undefined,
            () => undefined,
          ),
        );
        return native;
      });
    const limit = get().historyLimits[key];
    const load = () => historyFor(c, lease.owner!, limit);
    const ownsRead = () =>
      current() &&
      get().loadingRequest === request &&
      get().historyRequests[key] === request &&
      !!get().active &&
      convKey(get().active!) === key;
    const wasBusy =
      get().historyError === key && get().historyFailure === "busy";
    const [items, context] = await Promise.all([
      read(async () => {
        if (c.kind !== "channel") return load();
        const rows = await readActiveChannel(load, () => reading && ownsRead());
        // A late success only signals availability. Never publish stale rows
        // or chain another replay if the fresh read also times out.
        if (
          !reading &&
          !wasBusy &&
          ownsRead() &&
          get().historyError === key &&
          get().historyFailure === "busy"
        ) {
          void requestConversationReload(
            rawSet,
            get,
            discoverChanges,
            stillCurrent,
          );
        }
        return rows;
      }),
      exactTarget
        ? read(() =>
            chat.searchContext(lease.owner!, exactTarget.reference),
          ).catch(() => null)
        : Promise.resolve(null),
    ]);
    const acceptsSnapshot = () =>
      current() &&
      get().historyRequests[key] === request &&
      (get().cacheOrder.includes(key) ||
        !get().active ||
        convKey(get().active!) === key);
    if (!acceptsSnapshot()) return false;
    // A push can expose the signed event before the submit reply. Ask the
    // existing bounded coordinator only for a new outgoing attachment during
    // an unresolved group send. Its terminal notification may supersede us.
    if (c.kind === "channel" && get().refreshGroupOperations) {
      const state = get();
      const waiting = Object.values(state.intents).some(
        (intent) =>
          intent.operationId &&
          !intent.message.id &&
          intent.payload.kind === "file" &&
          convKey(intent.conversation) === key &&
          !state.groupOperations?.[intent.operationId]?.status?.primary_event,
      );
      if (waiting) {
        const known = new Set(state.messages[key]?.map((row) => row.id));
        if (
          items.some(
            (item) =>
              item.from_me && item.file && item.id && !known.has(item.id),
          )
        ) {
          await state.refreshGroupOperations?.();
          if (!acceptsSnapshot()) return false;
        }
      }
    }
    const previousRows = get().messages[key];
    set((s) => {
      const snapshot = snapshotPatch(s, key, items, {
        kind: "presentation",
        discoverChanges,
        limit: s.historyLimits[key] ?? HISTORY_LIMIT,
      });
      const ledger = snapshot.ledger ?? s.ledger;
      // Give reconciliation a temporary identity before publishing any rows.
      // Settlement below still owns the actual intent and acceptance effects.
      const intents = Object.values(s.intents).filter(
        (i) => convKey(i.conversation) === key,
      );
      const owner = get();
      const outgoing =
        c.kind === "channel" && intents.length
          ? new Set(
              items.flatMap((row) =>
                row.from_me && row.file?.file_conv && row.id ? [row.id] : [],
              ),
            )
          : undefined;
      // A history row can beat both the submit reply and the operation
      // observer. Never infer an identity from a path, filename or timestamp.
      const unclaimed = new Set(outgoing);
      const confirming = new Set<string>();
      if (unclaimed.size) {
        for (const row of s.messages[key] ?? []) {
          if (row.id) unclaimed.delete(row.id);
          if (row.awaitingFileIdentity && row.clientId)
            confirming.add(row.clientId);
        }
      }
      const projected = !outgoing?.size
        ? intents
        : intents.map((intent) => {
            if (
              c.kind !== "channel" ||
              intent.message.id ||
              !intent.operationId ||
              intent.payload.kind !== "file"
            )
              return intent;
            const status = owner.groupOperations?.[intent.operationId]?.status;
            if (
              status?.phase.kind !== "committed" ||
              status.account_id !== owner.myAccountId ||
              status.group !== c.id ||
              status.kind !== "file" ||
              status.id !== intent.operationId ||
              !status.primary_event ||
              !outgoing.has(status.primary_event)
            )
              return intent;
            unclaimed.delete(status.primary_event);
            return {
              ...intent,
              message: { ...intent.message, id: status.primary_event },
            };
          });
      // Only the presentation changes. Keep every unsettled intent until
      // authoritative settlement, even when another device sent the file.
      const visibleIntents =
        !unclaimed.size && !confirming.size
          ? projected
          : projected.map((intent) => {
              const { message, operationId } = intent;
              if (
                !operationId ||
                !message.clientId ||
                message.id ||
                !message.pending ||
                intent.payload.kind !== "file" ||
                owner.groupOperations?.[operationId]?.status?.primary_event ||
                (!unclaimed.size && !confirming.has(message.clientId))
              )
                return intent;
              return {
                ...intent,
                message: { ...message, awaitingFileIdentity: true },
              };
            });
      return {
        ...snapshot,
        ...(exactTarget && s.searchTarget?.request === exactTarget.request
          ? {
              searchTarget: {
                ...exactTarget,
                context:
                  context?.status === "found" &&
                  sameSearchReference(exactTarget.reference, context.reference)
                    ? context.messages.map(fromHistoryItem)
                    : [],
              },
            }
          : {}),
        messages: {
          ...s.messages,
          [key]: reconcileMessages(
            items.map((h) => ({
              ...fromHistoryItem(h),
              receivedAt: ledger[key]?.[h.id ?? ""]?.receivedAt,
              receivedVia:
                ledger[key]?.[h.id ?? ""]?.receivedVia ?? h.received_via,
              arrivalKind: ledger[key]?.[h.id ?? ""]?.arrivalKind,
            })),
            s.messages[key] ?? [],
            visibleIntents,
            s.deleted[key] ?? [],
            Math.max(Date.now(), s.expiryNow ?? 0),
          ),
        },
        intents: Object.fromEntries(
          Object.entries(s.intents).filter(
            ([, intent]) =>
              convKey(intent.conversation) !== key ||
              !intent.message.id ||
              (!intent.acceptanceHistoryOnly &&
                !items.some((h) => h.id === intent.message.id)),
          ),
        ),
        ...(s.loadingRequest === loadingRequest
          ? { loading: false, historyError: null, historyFailure: null }
          : {}),
      };
    });
    committed = true;
    // Automatic invalidations and explicit reloads share this commit point.
    if (
      c.kind === "channel" &&
      current() &&
      get().historyRequests[key] === request
    )
      get().onChannelHistoryLoaded?.(c.id);
    if (current() && get().active && convKey(get().active!) === key) {
      requestConversationReactions(
        rawSet,
        get,
        c,
        items.flatMap((item) => (item.id ? [item.id] : [])),
      );
      // A receipt read already in flight only sampled IDs visible before this
      // commit. Queue one follow-up for newly visible outgoing rows. Repeated
      // reloads of the same IDs must not re-arm the delivery lane.
      const previousOutgoing = new Set(
        previousRows?.filter((row) => row.fromMe).map((row) => row.id),
      );
      const addedOutgoing = get().messages[key]?.some(
        (row) => row.fromMe && row.id && !previousOutgoing.has(row.id),
      );
      await get().refreshStatuses(c, addedOutgoing);
    }
    return current();
  } catch (error) {
    // Delivery, reaction and operation observers cannot invalidate a published snapshot.
    if (committed) return current();
    if (
      get().loadingRequest === loadingRequest &&
      get().active &&
      convKey(get().active!) === key
    )
      set({
        loading: false,
        historyError: key,
        historyFailure:
          errorKind(error) === "history-pending"
            ? "pending"
            : error instanceof NativeReadUnavailable
              ? "busy"
              : "failed",
      });
    return false;
  } finally {
    reading = false;
    // Cancellation retires only this request's loading slot; a newer request owns its own.
    if (
      lease.current() &&
      !stillCurrent() &&
      get().loadingRequest === loadingRequest &&
      get().active &&
      convKey(get().active!) === key
    )
      rawSet({ loading: false });
  }
}

export async function revealConversationIdentity(
  rawSet: Set,
  get: Get,
  key: string,
  id: string,
) {
  const lease = captureChatOwner(get);
  if (!lease.current() || !get().active || convKey(get().active!) !== key)
    return false;
  if (get().messages[key]?.some((row) => row.id === id)) return true;
  const request = get().activeRequest;
  rawSet((state) => ({
    historyLimits: boundedConversationMap(state.historyLimits, key, 500),
  }));
  // Expanding an archive is a baseline operation unless an observed import
  // revision already proves that local history is changing.
  const imported =
    get().historyRevision !== null &&
    get().historyScanRevision !== get().historyRevision;
  const loaded = await reloadConversation(rawSet, get, imported);
  return (
    loaded &&
    lease.current() &&
    get().activeRequest === request &&
    get().active !== null &&
    convKey(get().active!) === key &&
    Boolean(get().messages[key]?.some((row) => row.id === id))
  );
}

/** Scan at most eight discovered conversations; retry failures without blocking later work.
 * A roster request can supply additional freshness checks without owning history policy.
 */
export async function scanConversationHistory(
  rawSet: Set,
  get: Get,
  conversations: Conversation[],
  revision: number,
  stillCurrent: () => boolean = () => true,
  durableReception = false,
) {
  const lease = captureChatOwner(get);
  const current = () =>
    lease.current() &&
    stillCurrent() &&
    (typeof document === "undefined" ||
      (document.visibilityState !== "hidden" &&
        (document.hasFocus?.() ?? true)));
  const set: Set = (partial) => {
    if (current()) rawSet(partial);
  };
  if (!current() || get().historyScanBusy) return;
  const changed = get().historyRevision !== revision;
  const reconcileAtStartup =
    durableReception && !changed && get().historyScanRevision === null;
  // The durable cursor owns normal reception. A new account-history
  // revision still requires reconciliation for imported history. At startup
  // the current runtime revision cannot account for imports across a lock.
  if (
    durableReception &&
    !changed &&
    !reconcileAtStartup &&
    !get().historyScanQueue.length
  )
    return;
  let loaded = true;
  // Keep a bounded rotating work queue: later conversations receive a turn,
  // and an individual failure cannot force earlier snapshots to repeat.
  if (get().historyScanRevision !== revision) {
    const { historyScanQueue, historyBaselines, historyScanRevision } = get();
    const queue = [...historyScanQueue];
    const queued = new Set(queue.map(convKey));
    const baselines = new Set(historyBaselines);
    for (const conversation of conversations) {
      if (queue.length >= 4096) break;
      const key = convKey(conversation);
      if (queued.has(key)) continue;
      const eligible = reconcileAtStartup
        ? baselines.has(key)
        : historyScanRevision === null || changed || !baselines.has(key);
      if (eligible) {
        queue.push(conversation);
        queued.add(key);
      }
    }
    set({ historyScanRevision: revision, historyScanQueue: queue });
  } else if (!get().historyScanQueue.length && !changed) {
    const baselines = new Set(get().historyBaselines);
    const missing = conversations.filter((c) => !baselines.has(convKey(c)));
    if (missing.length) set({ historyScanQueue: missing.slice(0, 4096) });
  }
  // Establish the active chat's wider coverage before presentation, so
  // older imported rows cannot be mistaken for newly unread messages.
  const queue = get().historyScanQueue;
  const { active, activeRequest: request, historyPresentation: seen } = get();
  const key = active && convKey(active);
  const present =
    changed &&
    key !== null &&
    (seen?.revision !== revision ||
      seen.request !== request ||
      seen.key !== key);
  if (queue.length || present) {
    const cover = async (conversation: Conversation) => {
      if (!current()) return;
      const key = convKey(conversation);
      const initialized = Object.prototype.hasOwnProperty.call(
        get().ledger,
        key,
      );
      try {
        const rows = await readWithDeadline(() =>
          historyFor(
            conversation,
            lease.owner!,
            500,
            Math.max(0, Date.now() - RECOVERY_HISTORY_AGE_MS),
          ),
        );
        if (!current()) return;
        set((state) => ({
          ...snapshotPatch(state, key, rows, {
            kind: "coverage",
            initialized,
          }),
          historyScanQueue: state.historyScanQueue.filter(
            (c) => convKey(c) !== key,
          ),
        }));
      } catch {
        if (!current()) return;
        loaded = false;
        set((state) => ({
          historyScanQueue: [
            ...state.historyScanQueue.filter((c) => convKey(c) !== key),
            conversation,
          ],
        }));
      }
    };
    set({ historyScanBusy: true });
    try {
      const priority = present
        ? queue.find((c) => convKey(c) === key)
        : undefined;
      if (priority) await cover(priority);
      if (!current()) return;
      if (present && loaded && get().activeRequest === request) {
        loaded = await requestConversationReload(rawSet, get, true, current);
        if (!current()) return;
        if (
          loaded &&
          get().activeRequest === request &&
          get().active &&
          convKey(get().active!) === key
        ) {
          set({ historyPresentation: { revision, request, key } });
        }
      }
      let remaining = priority ? 7 : 8;
      for (const conversation of queue) {
        if (!current() || !remaining) break;
        if (conversation === priority) continue;
        remaining--;
        await cover(conversation);
      }
    } finally {
      // This scan owns the busy slot even when its roster request is superseded.
      if (lease.current()) rawSet({ historyScanBusy: false });
    }
  }
  if (!current()) return;
  if (loaded && !get().historyScanQueue.length)
    set({ historyRevision: get().historyScanRevision ?? revision });
}

/** Expanded archive coverage is distinct from the latest presentation window. */
function reconcileSnapshotCoverage(
  state: ConversationHistoryState,
  key: string,
  rows: import("@/lib/types").HistoryItem[],
  initialized: boolean,
): ReceptionState {
  const messages = receptionRows(state, key, rows);
  const known = initialized && state.historyBaselines.includes(key);
  if (known && !state.historyFullBaselines.includes(key)) {
    // Only the comparable latest window has a baseline. Older expansion rows are
    // preexisting archive until a full snapshot establishes local coverage.
    const recent = reconcileHistory(state, key, messages.slice(-200), true);
    return reconcileHistory(recent, key, messages, false);
  }
  return reconcileHistory(state, key, messages, known);
}

/** Classify mentions at the history boundary; never retain message text in receipts. */
function receptionRows(
  state: ConversationHistoryState & { members?: readonly { name: string }[] },
  key: string,
  rows: HistoryItem[],
) {
  const user = useAuth.getState().user;
  const name = user?.display_name || user?.username || "";
  const roster =
    state.active?.kind === "channel" &&
    convKey(state.active) === key &&
    state.members?.length &&
    rows.some((row) => row.text?.includes("@"))
      ? mentionIndex([...state.members.map((m) => m.name), name])
      : undefined;
  return rows.map((row) => ({
    id: row.id,
    fileMessageAliases: row.file_message_aliases,
    wallClock: row.wall_clock,
    expiresAtMs: row.expires_at_ms,
    suppressed: row.recalled,
    fromMe: row.from_me,
    receivedVia: row.received_via,
    mentioned:
      key.startsWith("channel:") &&
      !row.from_me &&
      !row.protection &&
      mentionsName(row.text, name, roster),
  }));
}
