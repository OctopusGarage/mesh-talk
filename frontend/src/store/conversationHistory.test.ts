import { beforeEach, expect, it, vi } from "vitest";
import { createStore } from "zustand/vanilla";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import {
  refreshDeliveryStatuses,
  type OutgoingIntentContext,
} from "./outgoingIntent";
import type { Conversation } from "./conversationModel";
import { useAuth } from "./auth";
import { withConversationCacheBudget } from "./conversationState";
import {
  emptyConversationHistory,
  type ConversationHistoryContext,
  reloadConversation,
  requestConversationReload,
  requestLiveHistory,
  resumeLiveHistory,
  revealConversationIdentity,
  scanConversationHistory,
} from "./conversationHistory";

const conversation: Conversation = {
  kind: "account",
  id: "friend",
  name: "Friend",
};
const key = "account:friend";
const historyBundleReads = () =>
  invoke.mock.calls.filter(
    ([command]) =>
      command === "owner_account_history" || command === "owner_search_context",
  );
const row = (id: string) => ({
  id,
  from_me: false,
  who: "Friend",
  text: id,
  wall_clock: 1,
});
function session() {
  return createStore<ConversationHistoryContext>(
    withConversationCacheBudget<ConversationHistoryContext>(() => ({
      ...emptyConversationHistory(),
      runEpoch: 0,
      identityEpoch: 0,
      refreshStatuses: vi.fn(async () => {}),
    })),
  );
}

beforeEach(() => {
  invoke.mockReset();
  invoke.mockResolvedValue([]);
  useAuth.setState({
    user: { id: "host", username: "alice", display_name: "Alice" },
    generation: 0,
  });
});

it("projects receipts for an outgoing row first loaded during an older receipt read", async () => {
  const store = createStore<ConversationHistoryContext & OutgoingIntentContext>(
    (set, get) => ({
      ...session().getState(),
      active: conversation,
      cacheOrder: [key],
      statusBusy: false,
      myId: "me",
      myAccountId: "mine",
      setError: vi.fn(),
      reload: () => reloadConversation(set, get),
      refreshStatuses: (c, invalidate) =>
        refreshDeliveryStatuses(set, get, c, invalidate),
    }),
  );
  const items = [{ ...row("text"), from_me: true }];
  const batches: string[][] = [];
  let release!: () => void;
  invoke.mockImplementation(
    async (command: string, args: { ids: string[] }) => {
      if (command === "owner_account_history") return [...items];
      if (command !== "owner_delivery_statuses") return [];
      batches.push(args.ids);
      if (batches.length === 1)
        await new Promise<void>((resolve) => {
          release = resolve;
        });
      return args.ids.map((id) => ({ id, status: "awaiting" }));
    },
  );
  const older = store.getState().reload();
  await vi.waitFor(() => expect(batches).toEqual([["text"]]));
  items.push({ ...row("offline-file"), from_me: true });
  await store.getState().reload();
  await store.getState().reload();
  release();
  await older;
  expect(batches).toEqual([["text"], ["text", "offline-file"]]);
  expect(store.getState().messages[key].map((m) => m.delivery)).toEqual([
    "awaiting",
    "awaiting",
  ]);
});

it("times out a coverage read, scans later conversations and ignores its late response", async () => {
  vi.useFakeTimers();
  let finish!: (rows: unknown[]) => void;
  try {
    const store = session();
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const scanning = scanConversationHistory(
      store.setState,
      store.getState,
      [conversation, { kind: "account", id: "next", name: "Next" }],
      1,
    );
    await vi.advanceTimersByTimeAsync(10_000);
    expect(store.getState().historyScanBusy).toBe(false);
    await scanning;
    expect(store.getState().historyScanQueue).toEqual([conversation]);
    expect(store.getState().historyBaselines).toContain("account:next");
    finish([row("obsolete")]);
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getState().ledger[key]).toBeUndefined();
    await scanConversationHistory(
      store.setState,
      store.getState,
      [conversation],
      1,
    );
    expect(store.getState().historyScanQueue).toEqual([]);
  } finally {
    finish?.([]);
    vi.useRealTimers();
  }
});

it.each(["owner_account_history"])(
  "releases the history spinner when %s stalls and retries without restarting",
  async (stalledCommand) => {
    vi.useFakeTimers();
    const pending: (() => void)[] = [];
    try {
      const store = session();
      store.setState({ active: conversation, cacheOrder: [key] });
      invoke.mockImplementation((command: string) =>
        command === stalledCommand
          ? new Promise((resolve) => pending.push(() => resolve([])))
          : Promise.resolve([]),
      );
      const loading = reloadConversation(store.setState, store.getState);
      expect(store.getState().loading).toBe(true);
      await vi.advanceTimersByTimeAsync(10_000);
      expect(store.getState().loading).toBe(false);
      expect(store.getState().historyError).toBe(key);
      expect(await loading).toBe(false);

      invoke.mockImplementation((command: string) =>
        Promise.resolve(
          command === "owner_account_history" ? [row("fresh")] : [],
        ),
      );
      expect(await reloadConversation(store.setState, store.getState)).toBe(
        true,
      );
      pending.forEach((finish) => finish());
      await vi.advanceTimersByTimeAsync(0);
      expect(store.getState().messages[key]?.[0]?.id).toBe("fresh");
      expect(store.getState().historyError).toBeNull();
    } finally {
      pending.forEach((finish) => finish());
      vi.useRealTimers();
    }
  },
);

it("establishes expanded coverage without unread archive, then discovers changed snapshots", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const recent = Array.from({ length: 200 }, (_, index) =>
    row(`recent${index}`),
  );
  let rows = recent;
  invoke.mockImplementation((command: string) =>
    Promise.resolve(command === "owner_account_history" ? rows : []),
  );
  await reloadConversation(store.setState, store.getState);
  rows = [row("archive"), ...recent.slice(1), row("new")];
  await scanConversationHistory(
    store.setState,
    store.getState,
    [conversation],
    1,
  );
  expect(store.getState().unreadIds[key]).toEqual(["new"]);
  expect(store.getState().historyFullBaselines).toContain(key);
  rows = [row("older-import"), ...rows];
  await scanConversationHistory(
    store.setState,
    store.getState,
    [conversation],
    2,
  );
  expect(store.getState().unreadIds[key]).toEqual(["new", "older-import"]);
  expect(store.getState().historyRevision).toBe(2);
});

it("skips unchanged durable history and reconciles a new import revision", async () => {
  const store = session();
  store.setState({ historyRevision: 1 });
  const scan = (revision: number) =>
    scanConversationHistory(
      store.setState,
      store.getState,
      [conversation],
      revision,
      () => true,
      true,
    );

  await scan(1);
  expect(historyBundleReads()).toEqual([]);
  expect(store.getState().historyScanQueue).toEqual([]);

  await scan(2);
  expect(historyBundleReads()).toEqual([
    [
      "owner_account_history",
      expect.objectContaining({ account: "friend", limit: 500 }),
    ],
  ]);
  expect(store.getState().historyRevision).toBe(2);
});

it("rotates failed snapshots behind later work and only advances a completed revision", async () => {
  const store = session();
  const conversations = Array.from(
    { length: 10 },
    (_, index): Conversation => ({
      kind: "account",
      id: `a${index}`,
      name: "",
    }),
  );
  let failed = false;
  invoke.mockImplementation((command: string, args: { account?: string }) => {
    if (
      command === "owner_account_history" &&
      args.account === "a0" &&
      !failed
    ) {
      failed = true;
      return Promise.reject(new Error("busy"));
    }
    return Promise.resolve([]);
  });
  await scanConversationHistory(
    store.setState,
    store.getState,
    conversations,
    7,
  );
  expect(invoke.mock.calls).toHaveLength(8);
  expect(store.getState().historyRevision).toBeNull();
  expect(store.getState().historyScanQueue.map((c) => c.id)).toEqual([
    "a8",
    "a9",
    "a0",
  ]);
  await scanConversationHistory(
    store.setState,
    store.getState,
    conversations,
    7,
  );
  expect(store.getState().historyScanQueue).toEqual([]);
  expect(store.getState().historyRevision).toBe(7);
});

it("rejects a reload completed after its cache is evicted", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  let finish!: (rows: unknown[]) => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : Promise.resolve([]),
  );
  const pending = reloadConversation(store.setState, store.getState);
  store.setState({
    active: { ...conversation, id: "other" },
    cacheOrder: ["account:other"],
  });
  finish([row("evicted")]);
  expect(await pending).toBe(false);
  expect(store.getState().messages[key]).toBeUndefined();
  expect(store.getState().historyBaselines).not.toContain(key);
});

it.each([false, true])(
  "applies the inactive cache budget when a delayed page arrives (oversized: %s)",
  async (oversized) => {
    const store = session();
    store.setState({ active: conversation, cacheOrder: [key] });
    let finish!: (rows: unknown[]) => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const pending = reloadConversation(store.setState, store.getState);
    const active = { ...conversation, id: "other" };
    const activeKey = "account:other";
    store.setState({
      active,
      cacheOrder: [key, activeKey],
      messages: { [activeKey]: [] },
    });
    const text = "x".repeat(oversized ? 48 * 1024 : 10);
    finish(
      Array.from({ length: 100 }, (_, i) => ({ ...row(String(i)), text })),
    );
    expect(await pending).toBe(true);
    const state = store.getState();
    expect(state.active).toEqual(active);
    expect(state.messages[activeKey]).toEqual([]);
    expect(state.cacheOrder.includes(key)).toBe(!oversized);
    if (oversized) {
      expect(state.messages[key]).toBeUndefined();
      expect(state.historyRequests[key]).toBeUndefined();
    } else {
      expect(state.messages[key]).toHaveLength(100);
    }
  },
);

it("reclaims an oversized active page on close before observers see the inactive state", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const text = "x".repeat(48 * 1024);
  invoke.mockResolvedValueOnce(
    Array.from({ length: 100 }, (_, index) => ({
      ...row(String(index)),
      text,
    })),
  );
  expect(await reloadConversation(store.setState, store.getState)).toBe(true);
  expect(store.getState().messages[key]).toHaveLength(100);
  const reception = store.getState().ledger;
  const snapshots: boolean[] = [];
  const unsubscribe = store.subscribe((state) =>
    snapshots.push(!!state.messages[key]),
  );
  store.setState({ active: null });
  unsubscribe();
  expect(snapshots).toEqual([false]);
  expect(store.getState().ledger).toBe(reception);
  expect(store.getState().cacheOrder).toEqual([]);
});

it("retires a superseded roster scan without leaving future scans busy", async () => {
  const store = session();
  let current = true;
  let finish!: (rows: unknown[]) => void;
  invoke.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const pending = scanConversationHistory(
    store.setState,
    store.getState,
    [conversation],
    1,
    () => current,
  );
  current = false;
  finish([row("stale")]);
  await pending;
  expect(store.getState().ledger[key]).toBeUndefined();
  expect(store.getState().historyScanBusy).toBe(false);
  invoke.mockResolvedValue([]);
  await scanConversationHistory(
    store.setState,
    store.getState,
    [conversation],
    1,
  );
  expect(store.getState().historyRevision).toBe(1);
});

it.each(["resolve", "reject"] as const)(
  "retires a superseded active reload's loading slot on %s",
  async (outcome) => {
    const store = session();
    store.setState({ active: conversation, cacheOrder: [key] });
    let current = true;
    let finish!: (rows: unknown[]) => void;
    let fail!: (error: Error) => void;
    let calls = 0;
    invoke.mockImplementation((command: string) => {
      if (command !== "owner_account_history") return Promise.resolve([]);
      if (++calls === 1) return Promise.resolve([]);
      return new Promise((resolve, reject) => {
        finish = resolve;
        fail = reject;
      });
    });
    const pending = scanConversationHistory(
      store.setState,
      store.getState,
      [conversation],
      1,
      () => current,
    );
    await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
    expect(store.getState().loading).toBe(true);
    current = false;
    if (outcome === "resolve") finish([row("stale")]);
    else fail(new Error("stale failure"));
    await pending;
    expect(store.getState().loading).toBe(false);
    expect(store.getState().historyError).toBeNull();
    expect(store.getState().historyRevision).toBeNull();
    expect(store.getState().messages[key]).toBeUndefined();
  },
);

it("starts with independent history snapshots for each session", () => {
  const first = emptyConversationHistory();
  const second = emptyConversationHistory();
  expect(first).toMatchObject({
    active: null,
    loading: false,
    historyRevision: null,
    historyScanQueue: [],
    historyBaselines: [],
    historyFullBaselines: [],
    cacheOrder: [],
    messages: {},
    reactions: {},
    intents: {},
    deleted: {},
    historyRequests: {},
    historyLimits: {},
    unread: {},
    ledger: {},
  });
  first.historyBaselines.push(key);
  first.historyScanQueue.push(conversation);
  first.deleted[key] = ["deleted"];
  expect(second.historyBaselines).toEqual([]);
  expect(second.historyScanQueue).toEqual([]);
  expect(second.deleted).toEqual({});
});

it.each([undefined, "sender"] as const)(
  "commits native source %s over cached messages while preserving arrival metadata",
  async (receivedVia) => {
    const { receiveIdentity, receptionPatch } = await import("./reception");
    const store = session();
    const channel: Conversation = { kind: "channel", id: "team", name: "Team" };
    const channelKey = "channel:team";
    store.setState({
      active: channel,
      cacheOrder: [channelKey],
      historyBaselines: [channelKey],
      messages: {
        [channelKey]: [
          {
            id: "live",
            fromMe: false,
            who: "Friend",
            text: "live",
            wallClock: 1,
            replyTo: null,
            receivedVia: "member",
            receivedAt: 42,
            arrivalKind: "live",
          },
        ],
      },
    });
    store.setState(
      receptionPatch(
        store.getState(),
        receiveIdentity(store.getState(), channelKey, {
          event_id: "live",
          arrival_kind: "live",
          received_at: 42,
          received_via: "member",
        }),
      ),
    );
    const committed: Array<
      Array<{ id: string | null; arrivalKind?: string; receivedAt?: number }>
    > = [];
    const stop = store.subscribe((next, previous) => {
      if (next.messages[channelKey] !== previous.messages[channelKey])
        committed.push(next.messages[channelKey]);
    });
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "channel_history"
          ? [
              { ...row("recovered"), received_via: "post_office" },
              { ...row("live"), received_via: receivedVia },
            ]
          : [],
      ),
    );
    try {
      await reloadConversation(store.setState, store.getState);
      expect(committed).toHaveLength(1);
      expect(committed[0]).toEqual([
        expect.objectContaining({
          id: "recovered",
          arrivalKind: "history_sync",
          receivedVia: "post_office",
        }),
        expect.objectContaining({
          id: "live",
          arrivalKind: "live",
          receivedAt: 42,
          receivedVia,
        }),
      ]);
      expect(store.getState().unreadIds[channelKey]).toEqual([
        "live",
        "recovered",
      ]);
    } finally {
      stop();
    }
  },
);

it("refreshes exact context independently without replacing recent history or unread coverage", async () => {
  const store = session();
  store.setState({
    active: conversation,
    cacheOrder: [key],
    activeRequest: 1,
    searchTarget: {
      key,
      request: 1,
      reference: { kind: "account", target: "friend", message_id: "archive" },
      context: [],
    },
  });
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_search_context"
        ? {
            status: "found",
            reference: {
              kind: "account",
              target: "friend",
              message_id: "archive",
            },
            messages: [row("archive")],
          }
        : command === "owner_account_history"
          ? [row("recent")]
          : [],
    ),
  );
  await reloadConversation(store.setState, store.getState);
  expect(store.getState().messages[key].map((m) => m.id)).toEqual(["recent"]);
  const target = store.getState().searchTarget;
  expect(
    target && "reference" in target && target.context.map((m) => m.id),
  ).toEqual(["archive"]);
  expect(store.getState().ledger[key]).not.toHaveProperty("archive");
});

it("releases a stalled exact context read without losing recent history or accepting late context", async () => {
  vi.useFakeTimers();
  let finish: ((value: unknown) => void) | undefined;
  try {
    const store = session();
    const reference = {
      kind: "account" as const,
      target: "friend",
      message_id: "archive",
    };
    store.setState({
      active: conversation,
      cacheOrder: [key],
      searchTarget: { key, request: 1, reference, context: [] },
    });
    invoke.mockImplementation((command: string) =>
      command === "owner_search_context"
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : Promise.resolve(
            command === "owner_account_history" ? [row("recent")] : [],
          ),
    );
    const loading = reloadConversation(store.setState, store.getState);
    await vi.advanceTimersByTimeAsync(10_001);
    await loading;
    expect(store.getState().loading).toBe(false);
    expect(store.getState().messages[key].map((message) => message.id)).toEqual(
      ["recent"],
    );
    finish?.({ status: "found", reference, messages: [row("archive")] });
    await vi.advanceTimersByTimeAsync(0);
    const target = store.getState().searchTarget;
    expect(target && "reference" in target && target.context).toEqual([]);
  } finally {
    finish?.({ status: "unavailable" });
    vi.useRealTimers();
  }
});

it("drops context with an identical ID from a different namespace", async () => {
  const store = session();
  store.setState({
    active: conversation,
    cacheOrder: [key],
    searchTarget: {
      key,
      request: 1,
      reference: { kind: "account", target: "friend", message_id: "same-id" },
      context: [],
    },
  });
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_search_context"
        ? {
            status: "found",
            reference: {
              kind: "legacy-device",
              target: "friend",
              message_id: "same-id",
            },
            messages: [row("same-id")],
          }
        : [],
    ),
  );
  await reloadConversation(store.setState, store.getState);
  const target = store.getState().searchTarget;
  expect(target && "reference" in target && target.context).toEqual([]);
});

it.each(["Alice", ""])(
  "classifies channel history mentions with display name %j while preserving unread identities",
  async (displayName) => {
    useAuth.setState({
      user: { id: "host", username: "alice", display_name: displayName },
    });
    const store = session();
    const channel: Conversation = { kind: "channel", id: "team", name: "Team" };
    const channelKey = "channel:team";
    store.setState({
      active: channel,
      cacheOrder: [channelKey],
      ledger: { [channelKey]: { mention: { seen: false, late: true } } },
      unreadIds: { [channelKey]: ["mention"] },
      unread: { [channelKey]: 1 },
    });
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "channel_history"
          ? [
              { ...row("mention"), text: "@Alice please check" },
              { ...row("own"), text: "@Alice", from_me: true },
              { ...row("other"), text: "@Bob" },
              { ...row("archive"), text: "@Alice archived" },
            ]
          : [],
      ),
    );
    expect(await reloadConversation(store.setState, store.getState)).toBe(true);
    expect(store.getState().ledger[channelKey].mention).toMatchObject({
      mentioned: true,
      seen: false,
    });
    expect(store.getState().ledger[channelKey].own.mentioned).not.toBe(true);
    expect(store.getState().ledger[channelKey].other.mentioned).not.toBe(true);
    expect(store.getState().ledger[channelKey].archive.seen).toBe(true);
  },
);

it("coalesces a burst into one running automatic reload and one shared follow-up", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const finishes: Array<(rows: unknown[]) => void> = [];
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => finishes.push(resolve))
      : Promise.resolve([]),
  );
  const first = requestConversationReload(store.setState, store.getState);
  const queued = requestConversationReload(store.setState, store.getState);
  for (let index = 0; index < 1000; index++) {
    expect(requestConversationReload(store.setState, store.getState)).toBe(
      queued,
    );
  }
  expect(finishes).toHaveLength(1);
  expect(historyBundleReads()).toHaveLength(1);
  finishes[0]([row("first")]);
  expect(await first).toBe(true);
  await vi.waitFor(() => expect(finishes).toHaveLength(2));
  finishes[1]([row("latest")]);
  expect(await queued).toBe(true);
  expect(store.getState().messages[key].map((message) => message.id)).toEqual([
    "latest",
  ]);
  expect(historyBundleReads()).toHaveLength(2);
});

it.each(["owner_account_history", "owner_search_context"])(
  "keeps automatic reload admission occupied until timed-out %s settles",
  async (stalledCommand) => {
    vi.useFakeTimers();
    const finishes: Array<(value: unknown) => void> = [];
    try {
      const store = session();
      store.setState({
        active: conversation,
        cacheOrder: [key],
        searchTarget: {
          key,
          request: 1,
          reference: {
            kind: "account",
            target: "friend",
            message_id: "archive",
          },
          context: [],
        },
      });
      invoke.mockImplementation((command: string) =>
        command === stalledCommand
          ? new Promise((resolve) => finishes.push(resolve))
          : Promise.resolve(
              command === "owner_account_history" ? [row("retained")] : [],
            ),
      );
      const running = requestConversationReload(store.setState, store.getState);
      const queued = requestConversationReload(store.setState, store.getState);
      let queuedResult: boolean | undefined;
      void queued.then((loaded) => {
        queuedResult = loaded;
      });
      const timerCount = vi.getTimerCount();
      for (let index = 0; index < 1000; index++)
        expect(requestConversationReload(store.setState, store.getState)).toBe(
          queued,
        );
      expect(vi.getTimerCount()).toBe(timerCount);
      await vi.advanceTimersByTimeAsync(10_001);
      await running;
      expect(queuedResult).toBe(false);
      expect(store.getState().loading).toBe(false);
      if (stalledCommand !== "owner_search_context")
        expect(store.getState().historyError).toBe(key);
      for (let index = 0; index < 1000; index++)
        requestConversationReload(store.setState, store.getState);
      expect(historyBundleReads()).toHaveLength(2);
      expect(vi.getTimerCount()).toBe(0);
      invoke.mockImplementation((command: string) =>
        Promise.resolve(
          command === "owner_account_history" ? [row("fresh")] : [],
        ),
      );
      finishes[0]([]);
      await vi.advanceTimersByTimeAsync(0);
      expect(await queued).toBe(false);
      expect(historyBundleReads()).toHaveLength(4);
      expect(
        store.getState().messages[key].map((message) => message.id),
      ).toEqual(["fresh"]);
      expect(store.getState().historyError).toBeNull();
    } finally {
      finishes.forEach((finish) => finish([]));
      await vi.advanceTimersByTimeAsync(0);
      vi.useRealTimers();
    }
  },
);

it("waits for every automatic bundle read after an early rejection", async () => {
  const store = session();
  store.setState({
    active: conversation,
    cacheOrder: [key],
    searchTarget: {
      key,
      request: 1,
      reference: { kind: "account", target: "friend", message_id: "archive" },
      context: [],
    },
  });
  const finishes: Array<() => void> = [];
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? Promise.reject(new Error("history unavailable"))
      : new Promise((resolve) => finishes.push(() => resolve([]))),
  );
  try {
    const running = requestConversationReload(store.setState, store.getState);
    const queued = requestConversationReload(store.setState, store.getState);
    expect(await running).toBe(false);
    expect(store.getState().historyError).toBe(key);
    expect(historyBundleReads()).toHaveLength(2);
    expect(finishes).toHaveLength(1);
    await Promise.resolve();
    await Promise.resolve();
    expect(historyBundleReads()).toHaveLength(2);
    invoke.mockResolvedValue([]);
    finishes[0]();
    expect(await queued).toBe(true);
    expect(historyBundleReads()).toHaveLength(4);
  } finally {
    finishes.forEach((finish) => finish());
  }
});

it.each(["owner", "run", "identity", "caller"])(
  "drops queued automatic work after its %s lifetime retires",
  async (retirement) => {
    const store = session();
    store.setState({ active: conversation, cacheOrder: [key] });
    const finishes: Array<() => void> = [];
    let callerCurrent = true;
    invoke.mockImplementation((command: string) =>
      command === "owner_account_history"
        ? new Promise((resolve) => finishes.push(() => resolve([row("stale")])))
        : Promise.resolve([]),
    );
    const running = requestConversationReload(
      store.setState,
      store.getState,
      true,
      () => callerCurrent,
    );
    const queued = requestConversationReload(
      store.setState,
      store.getState,
      true,
      () => callerCurrent,
    );
    if (retirement === "owner") useAuth.setState({ generation: 1 });
    else if (retirement === "run") store.setState({ runEpoch: 1 });
    else if (retirement === "identity") store.setState({ identityEpoch: 1 });
    else callerCurrent = false;
    finishes.forEach((finish) => finish());
    expect(await running).toBe(false);
    expect(await queued).toBe(false);
    expect(historyBundleReads()).toHaveLength(1);
    expect(store.getState().messages[key]).toBeUndefined();
  },
);

it("admits the replacement session only after old automatic native work settles", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const finishes: Array<() => void> = [];
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => finishes.push(() => resolve([row("stale")])))
      : Promise.resolve([]),
  );
  try {
    const originalGeneration = useAuth.getState().generation;
    const oldSet: Parameters<typeof requestConversationReload>[0] = (
      partial,
    ) => {
      if (useAuth.getState().generation === originalGeneration)
        store.setState(partial);
    };
    const running = requestConversationReload(oldSet, store.getState);
    const oldQueued = requestConversationReload(oldSet, store.getState);
    useAuth.setState({ generation: 1 });
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "owner_account_history" ? [row("replacement")] : [],
      ),
    );
    const replacement = requestConversationReload(
      store.setState,
      store.getState,
    );
    expect(await oldQueued).toBe(false);
    expect(historyBundleReads()).toHaveLength(1);
    finishes[0]();
    expect(await running).toBe(false);
    expect(await replacement).toBe(true);
    expect(store.getState().messages[key].map((message) => message.id)).toEqual(
      ["replacement"],
    );
    expect(historyBundleReads()).toHaveLength(2);
  } finally {
    finishes.forEach((finish) => finish());
  }
});

it("lets explicit reloads satisfy already queued automatic invalidations", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  let finish!: () => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => {
          finish = () => resolve([row("stale")]);
        })
      : Promise.resolve([]),
  );
  const running = requestConversationReload(store.setState, store.getState);
  const queued = requestConversationReload(store.setState, store.getState);
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_account_history" ? [row("explicit")] : [],
    ),
  );
  expect(await reloadConversation(store.setState, store.getState)).toBe(true);
  expect(store.getState().loading).toBe(false);
  finish();
  expect(await running).toBe(false);
  expect(await queued).toBe(true);
  expect(historyBundleReads()).toHaveLength(2);
  expect(store.getState().messages[key][0].id).toBe("explicit");
});

it("runs queued automatic history against the latest selected conversation", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  let finish!: () => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => {
          finish = () => resolve([row("previous")]);
        })
      : Promise.resolve([]),
  );
  const running = requestConversationReload(store.setState, store.getState);
  const queued = requestConversationReload(store.setState, store.getState);
  const latestKey = "account:latest";
  store.setState({
    active: { ...conversation, id: "latest" },
    activeRequest: 1,
    cacheOrder: [latestKey],
  });
  invoke.mockImplementation((command: string) =>
    Promise.resolve(command === "owner_account_history" ? [row("latest")] : []),
  );
  finish();
  expect(await running).toBe(false);
  expect(await queued).toBe(true);
  expect(
    invoke.mock.calls
      .filter(([command]) => command === "owner_account_history")
      .map(([, args]) => args.account),
  ).toEqual(["friend", "latest"]);
  expect(store.getState().messages[key]).toBeUndefined();
  expect(store.getState().messages[latestKey][0].id).toBe("latest");
});

it("parks a queued live refresh if the window hides before native settlement", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const page = { visibilityState: "visible" };
  vi.stubGlobal("document", page);
  vi.useFakeTimers();
  let finish!: () => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve([]);
      }),
  );
  try {
    requestLiveHistory(store.setState, store.getState);
    requestLiveHistory(store.setState, store.getState);
    page.visibilityState = "hidden";
    finish();
    await vi.advanceTimersByTimeAsync(0);
    expect(historyBundleReads()).toHaveLength(1);
    expect(store.getState().loading).toBe(false);
    page.visibilityState = "visible";
    resumeLiveHistory(store.setState, store.getState);
    resumeLiveHistory(store.setState, store.getState);
    await vi.advanceTimersByTimeAsync(0);
    expect(historyBundleReads()).toHaveLength(2);
  } finally {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it.each(["navigation", "identity", "runtime", "login", "explicit"])(
  "retires hidden live history after %s replacement",
  async (change) => {
    const store = session();
    store.setState({ active: conversation, cacheOrder: [key] });
    const page = { visibilityState: "hidden" };
    vi.stubGlobal("document", page);
    try {
      requestLiveHistory(store.setState, store.getState);
      expect(historyBundleReads()).toHaveLength(0);
      if (change === "navigation") store.setState({ activeRequest: 1 });
      if (change === "identity") store.setState({ identityEpoch: 1 });
      if (change === "runtime") store.setState({ runEpoch: 1 });
      if (change === "login") useAuth.setState({ generation: 1 });
      if (change === "explicit") {
        await reloadConversation(store.setState, store.getState);
        expect(historyBundleReads()).toHaveLength(1);
      }
      page.visibilityState = "visible";
      resumeLiveHistory(store.setState, store.getState);
      expect(historyBundleReads()).toHaveLength(change === "explicit" ? 1 : 0);
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

it("keeps a queued live invalidation when a coalesced roster request retires", async () => {
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  let finish!: () => void;
  let rosterCurrent = true;
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => {
          finish = () => resolve([]);
        })
      : Promise.resolve([]),
  );
  const running = requestConversationReload(store.setState, store.getState);
  const live = requestConversationReload(store.setState, store.getState);
  const roster = requestConversationReload(
    store.setState,
    store.getState,
    true,
    () => rosterCurrent,
  );
  expect(roster).toBe(live);
  rosterCurrent = false;
  invoke.mockResolvedValue([]);
  finish();
  await running;
  expect(await live).toBe(true);
  expect(historyBundleReads()).toHaveLength(2);
});

it("preserves archive expansion baselines while satisfying a live reload burst", async () => {
  const { receiveIdentity, receptionPatch } = await import("./reception");
  const store = session();
  store.setState({ active: conversation, cacheOrder: [key] });
  const recent = Array.from({ length: 200 }, (_, index) =>
    row(`recent-${index}`),
  );
  invoke.mockImplementation((command: string) =>
    Promise.resolve(command === "owner_account_history" ? recent : []),
  );
  await reloadConversation(store.setState, store.getState);
  store.setState(
    receptionPatch(
      store.getState(),
      receiveIdentity(store.getState(), key, {
        event_id: "live",
        arrival_kind: "live",
        received_at: 42,
      }),
    ),
  );
  let finish!: () => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_account_history"
      ? new Promise((resolve) => {
          finish = () => resolve(recent);
        })
      : Promise.resolve([]),
  );
  const running = requestConversationReload(store.setState, store.getState);
  const queued = requestConversationReload(store.setState, store.getState);
  for (let index = 0; index < 100; index++)
    requestConversationReload(store.setState, store.getState);
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_account_history"
        ? [row("archive"), ...recent, row("live")]
        : [],
    ),
  );
  try {
    expect(
      await revealConversationIdentity(
        store.setState,
        store.getState,
        key,
        "archive",
      ),
    ).toBe(true);
    expect(await queued).toBe(true);
    expect(store.getState().historyLimits[key]).toBe(500);
    expect(store.getState().ledger[key].archive.seen).toBe(true);
    expect(store.getState().unreadIds[key]).toEqual(["live"]);
    expect(store.getState().ledger[key].live).toMatchObject({
      seen: false,
      arrivalKind: "live",
      receivedAt: 42,
    });
    expect(store.getState().loading).toBe(false);
  } finally {
    finish();
    await running;
  }
});

it("reconciles late file identity bindings in both history display and unread reception", async () => {
  const store = session();
  store.setState({
    active: conversation,
    cacheOrder: [key],
    ledger: {
      [key]: {
        first: { seen: false, late: false },
        second: { seen: false, late: true },
      },
    },
    unreadIds: { [key]: ["first", "second"] },
    unread: { [key]: 2 },
  });
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_account_history"
        ? [
            {
              ...row("canonical"),
              file_message_aliases: ["canonical", "first", "second"],
            },
          ]
        : [],
    ),
  );
  await reloadConversation(store.setState, store.getState);
  expect(store.getState().unreadIds[key]).toEqual(["canonical"]);
  expect(store.getState().unread[key]).toBe(1);
  expect(store.getState().messages[key][0].fileMessageAliases).toEqual([
    "canonical",
    "first",
    "second",
  ]);
});

it("removes confirmed expiry and recall from unread while retaining identities absent from a bounded history page", async () => {
  const { emptyReception } = await import("./reception");
  const store = session();
  store.setState({
    ...emptyReception({
      [key]: {
        expired: { seen: false, late: false },
        recalled: { seen: false, late: false },
        outside: { seen: false, late: true },
      },
    }),
    active: conversation,
    cacheOrder: [key],
    unread: { [key]: 3 },
  });
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_account_history"
        ? [
            { ...row("expired"), expires_at_ms: Date.now() - 1 },
            { ...row("recalled"), recalled: true },
          ]
        : [],
    ),
  );
  await reloadConversation(store.setState, store.getState);
  expect(store.getState().unreadIds[key]).toEqual(["outside"]);
  expect(store.getState().unread[key]).toBe(1);
  expect(store.getState().ledger[key].expired.seen).toBe(false);
  expect(store.getState().ledger[key].recalled.seen).toBe(false);
});

const pendingHistory = { kind: "history-pending", message: "Updating" };
function activeGroup() {
  const store = session();
  store.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    cacheOrder: ["channel:team"],
  });
  return store;
}

it("retries only the active group checkpoint, keeping rows without an error flash", async () => {
  vi.useFakeTimers();
  try {
    const store = activeGroup();
    let reads = 0;
    invoke.mockImplementation(async (cmd) => {
      if (cmd !== "channel_history") return [];
      if (++reads === 1) return [row("kept")];
      if (reads < 5) throw pendingHistory;
      return [row("kept"), row("new")];
    });
    await reloadConversation(store.setState, store.getState);
    const errors: string[] = [];
    store.subscribe((s) => {
      if (s.historyError) errors.push(s.historyError);
    });
    const refresh = requestConversationReload(store.setState, store.getState);
    await vi.advanceTimersByTimeAsync(2149);
    expect(reads).toBe(4);
    expect(store.getState().messages["channel:team"][0].id).toBe("kept");
    await vi.advanceTimersByTimeAsync(1);
    expect(await refresh).toBe(true);
    expect(errors).toEqual([]);
    expect(store.getState().messages["channel:team"].map((m) => m.id)).toEqual([
      "kept",
      "new",
    ]);
  } finally {
    vi.useRealTimers();
  }
});
it("bounds pending group retries and lets manual recovery clear the notice", async () => {
  vi.useFakeTimers();
  try {
    const store = activeGroup();
    invoke.mockRejectedValue(pendingHistory);
    const first = reloadConversation(store.setState, store.getState);
    await vi.advanceTimersByTimeAsync(30000);
    expect(await first).toBe(false);
    expect(invoke).toHaveBeenCalledTimes(4);
    expect(store.getState()).toMatchObject({
      loading: false,
      historyError: "channel:team",
      historyFailure: "pending",
    });
    invoke.mockResolvedValue([]);
    expect(await reloadConversation(store.setState, store.getState)).toBe(true);
    expect(store.getState().historyError).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});
it.each(["navigation", "session", "newer read"])(
  "retires pending group retries on %s",
  async (change) => {
    vi.useFakeTimers();
    try {
      const store = activeGroup();
      invoke.mockRejectedValueOnce(pendingHistory);
      const first = requestConversationReload(store.setState, store.getState);
      await vi.advanceTimersByTimeAsync(10);
      if (change === "session") store.setState({ runEpoch: 1 });
      else if (change === "navigation")
        store.setState({ active: conversation });
      else await reloadConversation(store.setState, store.getState);
      await vi.advanceTimersByTimeAsync(3000);
      expect(await first).toBe(false);
      expect(
        invoke.mock.calls.filter(([c]) => c === "channel_history"),
      ).toHaveLength(change === "newer read" ? 2 : 1);
      expect(store.getState().historyError).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  },
);
it("keeps real group read errors actionable and never retries a failed observer as history", async () => {
  const store = activeGroup();
  invoke.mockRejectedValueOnce({ kind: "io", message: "Unavailable" });
  expect(await reloadConversation(store.setState, store.getState)).toBe(false);
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(store.getState().historyFailure).toBe("failed");
  store.setState({
    refreshStatuses: async () => {
      throw new Error("receipt failure");
    },
  });
  expect(await reloadConversation(store.setState, store.getState)).toBe(true);
  expect(store.getState().historyError).toBeNull();
});
it("does not restart a native history read after its deadline", async () => {
  vi.useFakeTimers();
  try {
    const store = activeGroup();
    let fail!: (e: unknown) => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          fail = reject;
        }),
    );
    const first = requestConversationReload(store.setState, store.getState);
    await vi.advanceTimersByTimeAsync(10001);
    expect(await first).toBe(false);
    expect(store.getState().historyFailure).toBe("busy");
    fail(pendingHistory);
    await vi.advanceTimersByTimeAsync(3000);
    expect(invoke).toHaveBeenCalledTimes(1);
  } finally {
    vi.useRealTimers();
  }
});

it.each([true, false])(
  "uses a late group success for only one fresh read (fresh succeeds: %s)",
  async (succeeds) => {
    vi.useFakeTimers();
    try {
      const store = activeGroup();
      const finishes: ((rows: ReturnType<typeof row>[]) => void)[] = [];
      invoke.mockImplementation((cmd) =>
        cmd === "channel_history"
          ? new Promise((resolve) => finishes.push(resolve))
          : Promise.resolve([]),
      );
      const first = requestConversationReload(store.setState, store.getState);
      await vi.advanceTimersByTimeAsync(10001);
      expect(await first).toBe(false);
      finishes[0]([row("late")]);
      await vi.advanceTimersByTimeAsync(0);
      expect(finishes).toHaveLength(2);
      expect(store.getState().messages["channel:team"]).toBeUndefined();
      if (!succeeds) await vi.advanceTimersByTimeAsync(10001);
      finishes[1]([row("fresh")]);
      await vi.advanceTimersByTimeAsync(30000);
      expect(finishes).toHaveLength(2);
      expect(store.getState().messages["channel:team"]?.[0]?.id).toBe(
        succeeds ? "fresh" : undefined,
      );
      expect(store.getState().historyFailure).toBe(succeeds ? null : "busy");
    } finally {
      vi.useRealTimers();
    }
  },
);
