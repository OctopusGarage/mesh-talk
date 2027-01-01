import { expect, it, vi } from "vitest";
import { createLinkedReadReceiptSync } from "./linkedReadReceipts";
import {
  accountDocuments,
  type AccountDocumentPage,
} from "./api/accountDocuments";
import { RECOVERY_REFRESH_MS } from "./recoveryRefresh";

const accountId = "b".repeat(32);
const key = `account:${accountId}`;
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((yes) => {
    resolve = yes;
  });
  return { promise, resolve };
}
function fixture({ notifyOnApply = false } = {}) {
  let active = true;
  let ledgerChanged!: () => void;
  let seen = { [key]: { local: { seen: true, late: false } } };
  const apply = vi.fn((key: string, ids: string[]) => {
    seen = {
      ...seen,
      [key]: {
        ...seen[key as keyof typeof seen],
        ...Object.fromEntries(
          ids.map((id) => [id, { seen: true, late: false }]),
        ),
      },
    };
    if (notifyOnApply) ledgerChanged();
  });
  const page: AccountDocumentPage = {
    items: [
      {
        key: {
          kind: "read_receipt",
          conversation: { kind: "account", id: accountId },
          message_id: "remote",
        },
        revision: 1,
        writer_device: "device",
        content_hash: [],
        content_len: 0,
        tombstone: false,
      },
    ],
    next: null,
    digest: [],
  };
  const ports = {
    current: () => active,
    ledger: () => seen,
    apply,
    subscribe: (changed: () => void) => {
      ledgerChanged = changed;
      return () => {};
    },
    policy: vi.fn().mockResolvedValue({ history: true }),
    list: vi.fn().mockResolvedValue(page),
    mark: vi.fn().mockResolvedValue(undefined),
  };
  return {
    ports,
    page,
    changed: () => ledgerChanged(),
    stopOwner: () => {
      active = false;
    },
    sync: createLinkedReadReceiptSync(ports),
  };
}
it("applies exact remote reads without echo and publishes only locally seen identities", async () => {
  const { ports, sync } = fixture();
  await sync.poll();
  expect(ports.apply).toHaveBeenCalledWith(key, ["remote"]);
  expect(ports.mark).not.toHaveBeenCalledWith(expect.anything(), "remote");
  expect(ports.mark).toHaveBeenCalledWith(
    { kind: "account", id: accountId },
    "local",
  );
  await sync.poll();
  expect(ports.apply).toHaveBeenCalledTimes(2);
});
it("applies a page once per conversation and deduplicates repeated receipts", async () => {
  const { ports, sync } = fixture();
  const page = await ports.list();
  ports.list.mockClear();
  const original = page.items[0];
  const otherAccount = "c".repeat(32);
  ports.list.mockResolvedValue({
    ...page,
    items: [
      original,
      {
        ...original,
        key: {
          kind: "read_receipt",
          conversation: { kind: "account", id: otherAccount },
          message_id: "other",
        },
      },
      { ...original, key: { ...original.key, message_id: "second" } },
      original,
    ] as AccountDocumentPage["items"],
  });

  await sync.poll();

  expect(ports.apply.mock.calls.slice(0, 2)).toEqual([
    [key, ["remote", "second"]],
    [`account:${otherAccount}`, ["other"]],
  ]);
  expect(ports.mark.mock.calls).toEqual([
    [{ kind: "account", id: accountId }, "local"],
  ]);
  sync.stop();
});

it("applies completed local marks before retrying a failed mark", async () => {
  const { ports, sync } = fixture();
  Object.assign(ports.ledger()[key], {
    second: { seen: true, late: false },
    third: { seen: true, late: false },
  });
  ports.mark
    .mockResolvedValueOnce(undefined)
    .mockResolvedValueOnce(undefined)
    .mockRejectedValueOnce(new Error("write failed"));

  await sync.poll();
  await vi.waitFor(() =>
    expect(ports.apply).toHaveBeenCalledWith(key, ["local", "second"]),
  );
  expect(ports.apply).not.toHaveBeenCalledWith(key, ["third"]);

  await sync.poll();
  await vi.waitFor(() =>
    expect(ports.apply).toHaveBeenCalledWith(key, ["third"]),
  );
  expect(ports.mark.mock.calls.map(([, id]) => id)).toEqual([
    "local",
    "second",
    "third",
    "third",
  ]);
  sync.stop();
});

it("history opt-out neither imports nor publishes receipts", async () => {
  const { ports, sync } = fixture();
  ports.policy.mockResolvedValue({ history: false });
  await sync.poll();
  expect(ports.list).not.toHaveBeenCalled();
  expect(ports.mark).not.toHaveBeenCalled();
  expect(ports.apply).not.toHaveBeenCalled();
});
it.each(["policy", "list"] as const)(
  "releases the receipt poll after a stalled %s read",
  async (lane) => {
    vi.useFakeTimers();
    const { ports, sync } = fixture();
    const stalled = deferred<never>();
    ports[lane].mockReturnValueOnce(stalled.promise);
    const completed = vi.fn();
    const polling = sync.poll().then(completed);
    try {
      await vi.advanceTimersByTimeAsync(10_001);
      expect(completed).toHaveBeenCalledOnce();
      await sync.poll();
      expect(ports[lane]).toHaveBeenCalledTimes(2);
      expect(ports.apply).toHaveBeenCalledWith(key, ["remote"]);
    } finally {
      sync.stop();
      stalled.resolve(undefined as never);
      await polling;
      vi.useRealTimers();
    }
  },
);
it("continues observing remote receipts while an original local write is outstanding", async () => {
  const { ports, sync } = fixture();
  const write = deferred<void>();
  ports.mark.mockReturnValueOnce(write.promise);
  const completed = vi.fn();
  const polling = sync.poll().then(completed);
  try {
    for (let i = 0; i < 12; i++) await Promise.resolve();
    expect(completed).toHaveBeenCalledOnce();
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(2);
    expect(ports.mark).toHaveBeenCalledOnce();
  } finally {
    sync.stop();
    write.resolve();
    await polling;
  }
});
it("rejects a delayed account page after runtime retirement", async () => {
  const { ports, sync, stopOwner } = fixture();
  const entered = deferred<void>();
  let resolve!: (page: AccountDocumentPage) => void;
  ports.list.mockImplementationOnce(
    () =>
      new Promise((yes) => {
        resolve = yes;
        entered.resolve();
      }),
  );
  const pending = sync.poll();
  await entered.promise;
  stopOwner();
  resolve({ items: [], next: null, digest: [] });
  await pending;
  expect(ports.apply).not.toHaveBeenCalled();
  expect(ports.mark).not.toHaveBeenCalled();
});

it.each([false, true])(
  "never publishes confirmed local suppression as a read receipt (seen=%s)",
  async (seen) => {
    const { ports, sync } = fixture();
    const ledger = {
      [key]: { removed: { seen, late: false, suppressed: true } },
    };
    ports.ledger = () => ledger as unknown as ReturnType<typeof ports.ledger>;
    await sync.poll();
    expect(ports.mark).not.toHaveBeenCalledWith(expect.anything(), "removed");
  },
);

it("drains ready receipt pages without waiting for the recovery fallback", async () => {
  const { ports, sync } = fixture();
  const cursor = {
    kind: "read_receipt" as const,
    conversation: { kind: "account" as const, id: accountId },
    message_id: "first",
  };
  ports.list.mockResolvedValueOnce({ items: [], next: cursor, digest: [] });
  try {
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(2);
    expect(ports.list).toHaveBeenNthCalledWith(2, cursor);
    expect(ports.apply).toHaveBeenCalledWith(key, ["remote"]);
  } finally {
    sync.stop();
  }
});

it("bounds receipt catchup batches and cancels continuation with its owner", async () => {
  vi.useFakeTimers();
  const { ports, sync } = fixture();
  let page = 0;
  ports.list.mockImplementation(async () => ({
    items: [],
    digest: [],
    next: {
      kind: "read_receipt",
      conversation: { kind: "account", id: accountId },
      message_id: String(++page),
    },
  }));
  try {
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(8);
    expect(vi.getTimerCount()).toBe(1);
    sync.stop();
    await vi.advanceTimersByTimeAsync(1);
    expect(ports.list).toHaveBeenCalledTimes(8);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    sync.stop();
    vi.useRealTimers();
  }
});

it("stops a nonadvancing receipt page instead of spinning", async () => {
  const { ports, sync } = fixture();
  const cursor = {
    kind: "read_receipt",
    conversation: { kind: "account", id: accountId },
    message_id: "same",
  };
  ports.list.mockResolvedValue({ items: [], next: cursor, digest: [] });
  try {
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(2);
  } finally {
    sync.stop();
  }
});

it("continues known local receipt work after exhausting a bounded write batch", async () => {
  vi.useFakeTimers();
  const { ports, sync } = fixture();
  ports.list.mockResolvedValue({ items: [], next: null, digest: [] });
  ports.ledger = () => ({
    [key]: {
      local: { seen: true, late: false },
      ...Object.fromEntries(
        Array.from({ length: 64 }, (_, i) => [
          `seen-${i}`,
          { seen: true, late: false },
        ]),
      ),
    },
  });
  try {
    await sync.poll();
    for (let i = 0; i < 200; i++) await Promise.resolve();
    expect(ports.mark).toHaveBeenCalledTimes(64);
    await vi.advanceTimersByTimeAsync(1);
    expect(ports.mark).toHaveBeenCalledTimes(65);
    sync.stop();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    sync.stop();
    vi.useRealTimers();
  }
});

it("retains one receipt invalidation arriving during an active observation", async () => {
  vi.useFakeTimers();
  const { ports, sync } = fixture();
  const first = deferred<AccountDocumentPage>();
  ports.list.mockReturnValueOnce(first.promise);
  const observing = sync.poll();
  try {
    for (let i = 0; i < 10; i++) await Promise.resolve();
    expect(ports.list).toHaveBeenCalledOnce();
    for (let i = 0; i < 5; i++) await sync.poll();
    expect(ports.list).toHaveBeenCalledOnce();
    first.resolve({ items: [], next: null, digest: [] });
    await observing;
    await vi.advanceTimersByTimeAsync(1);
    expect(ports.list).toHaveBeenCalledTimes(2);
    expect(ports.apply).toHaveBeenCalledWith(key, ["remote"]);
  } finally {
    first.resolve({ items: [], next: null, digest: [] });
    await observing;
    sync.stop();
    vi.useRealTimers();
  }
});

it("does not turn receipt observation or write failure into a hot retry", async () => {
  vi.useFakeTimers();
  const { ports, sync } = fixture();
  ports.list.mockRejectedValueOnce(new Error("offline"));
  ports.mark.mockRejectedValue(new Error("read only"));
  try {
    await sync.poll();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(ports.list).toHaveBeenCalledOnce();
    await sync.poll();
    for (let i = 0; i < 10; i++) await Promise.resolve();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(ports.list).toHaveBeenCalledTimes(2);
    expect(ports.mark).toHaveBeenCalledOnce();
  } finally {
    sync.stop();
    vi.useRealTimers();
  }
});

it("ignores roster and delivery pulses but refreshes receipt documents on state", async () => {
  vi.useFakeTimers();
  const { startLinkedReadReceipts } = await import("./linkedReadReceipts");
  const { useAuth } = await import("@/store/auth");
  const { useChat } = await import("@/store/chat");
  const { chat } = await import("./api");
  const { notifySyncInvalidation } = await import("./syncInvalidation");
  const authBefore = useAuth.getState();
  const chatBefore = useChat.getState();
  useAuth.setState({
    user: { id: "receipt-owner", username: "owner", display_name: "Owner" },
  });
  useChat.setState({ ready: true, myAccountId: accountId, ledger: {} });
  const policy = vi
    .spyOn(chat, "getDeviceSyncPolicy")
    .mockResolvedValue({ history: true } as Awaited<
      ReturnType<typeof chat.getDeviceSyncPolicy>
    >);
  const list = vi.spyOn(accountDocuments, "list").mockResolvedValue({
    items: [],
    next: null,
    digest: Array<number>(32).fill(1),
  });
  const stop = startLinkedReadReceipts("receipt-owner");
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(policy).toHaveBeenCalledTimes(1);
    for (let n = 0; n < 10; n++)
      for (const kind of ["roster", "delivery", "files"] as const)
        notifySyncInvalidation({ owner: "receipt-owner", kind });
    await vi.advanceTimersByTimeAsync(0);
    expect(policy).toHaveBeenCalledTimes(1);
    notifySyncInvalidation({ owner: "receipt-owner", kind: "state" });
    await vi.advanceTimersByTimeAsync(0);
    expect(policy).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    notifySyncInvalidation({
      owner: "receipt-owner",
      kind: "state",
      scope: "read_receipts",
    });
    await vi.advanceTimersByTimeAsync(0);
    // Startup and live invalidations keep full pages. Only recovery probes.
    expect(list.mock.calls.map(([, , , , limit = 64]) => limit)).toEqual([
      64, 64, 1, 64,
    ]);
  } finally {
    stop();
    list.mockRestore();
    policy.mockRestore();
    useAuth.setState(authBefore);
    useChat.setState(chatBefore);
    vi.useRealTimers();
  }
});

function receiptPages() {
  const { ports, sync } = fixture();
  const next = {
    kind: "read_receipt" as const,
    conversation: { kind: "account" as const, id: accountId },
    message_id: "cursor",
  };
  const page = (byte: number, more = false) => ({
    items: [],
    next: more ? next : null,
    digest: Array<number>(32).fill(byte),
  });
  const batch = (first: number, last = first) => {
    ports.list
      .mockResolvedValueOnce(page(first, true))
      .mockResolvedValueOnce(page(last));
  };
  const recover = () => sync.poll(ports.policy, true);
  return { ports, sync, batch, page, recover };
}

it("probes only the first page of an unchanged completed receipt scan and still flushes local reads", async () => {
  const { ports, sync, batch, page, recover } = receiptPages();
  batch(1);
  await sync.poll();
  Object.assign(ports.ledger()[key], { newLocal: { seen: true, late: false } });
  ports.list.mockResolvedValueOnce(page(1, true));
  await recover();
  expect(ports.list).toHaveBeenCalledTimes(3);
  expect(ports.list).toHaveBeenLastCalledWith(null, 1);
  expect(ports.mark).toHaveBeenCalledWith(expect.anything(), "newLocal");
  batch(2);
  await sync.poll();
  expect(ports.list).toHaveBeenCalledTimes(5);
  sync.stop();
});

it("applies a changed probe and continues from its cursor at normal capacity", async () => {
  const { ports, sync, page, recover } = receiptPages();
  const receipt = (await ports.list()).items[0];
  ports.list.mockClear();
  ports.list.mockResolvedValueOnce(page(1));
  await sync.poll();
  ports.apply.mockClear();
  const head = { ...receipt.key, message_id: "head" };
  ports.list
    .mockResolvedValueOnce({
      ...page(2),
      items: [{ ...receipt, key: head }],
      next: head,
    })
    .mockResolvedValueOnce({ ...page(2), items: [receipt] });
  await recover();
  expect(ports.apply.mock.calls).toEqual([
    [key, ["head"]],
    [key, ["remote"]],
  ]);
  expect(
    ports.list.mock.calls.map(([cursor, limit = 64]) => [cursor, limit]),
  ).toEqual([
    [null, 64],
    [null, 1],
    [head, 64],
  ]);
  sync.stop();
});

it("requires another complete scan after a failed probe, zero digest or opt-out", async () => {
  const { ports, sync, page, recover } = receiptPages();
  ports.list.mockResolvedValue(page(1));
  await recover();
  ports.list.mockRejectedValueOnce(new Error("offline"));
  await recover();
  await recover();
  ports.list.mockResolvedValueOnce(page(0));
  await recover();
  await recover();
  ports.policy.mockResolvedValueOnce({ history: false });
  await recover();
  await recover();
  expect(ports.list.mock.calls.map(([, limit = 64]) => limit)).toEqual([
    64, 1, 64, 1, 64, 64,
  ]);
  sync.stop();
});

it("does not enumerate a drained ledger on idle wakes and observes a missed replacement", async () => {
  const { ports, sync, page } = receiptPages();
  const enumerate = vi.fn(Reflect.ownKeys);
  const entries = { local: { seen: false, late: false } };
  const ledger = {
    [key]: new Proxy<typeof entries>(entries, { ownKeys: enumerate }),
  };
  ports.ledger = () => ledger;
  ports.list.mockResolvedValue(page(1));
  try {
    await sync.poll();
    await sync.poll();
    await sync.poll();
    expect(ports.policy).toHaveBeenCalledTimes(3);
    expect(ports.list).toHaveBeenCalledTimes(3);
    expect(enumerate).toHaveBeenCalledOnce();
    expect(ports.mark).not.toHaveBeenCalled();

    // A missed store notification still leaves a new immutable snapshot.
    const replacement = { [key]: { local: { seen: true, late: false } } };
    ports.ledger = () => replacement;
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledExactlyOnceWith(
      { kind: "account", id: accountId },
      "local",
    );
  } finally {
    sync.stop();
  }
});

it("does not treat a failed local mark as a drained snapshot", async () => {
  const { ports, sync, page } = receiptPages();
  const ledger = ports.ledger();
  ports.ledger = () => ledger;
  ports.list.mockResolvedValue(page(1));
  ports.mark.mockRejectedValueOnce(new Error("offline"));
  try {
    await sync.poll();
    await sync.poll();
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledTimes(2);
    expect(ports.apply).toHaveBeenCalledExactlyOnceWith(key, ["local"]);
  } finally {
    sync.stop();
  }
});

it("drains a replacement that arrives during a local mark without repeating the original", async () => {
  vi.useFakeTimers();
  const { ports, sync, changed } = fixture();
  const first = deferred<void>();
  const original = ports.ledger();
  ports.list.mockResolvedValue({ items: [], next: null, digest: [] });
  ports.mark.mockReturnValueOnce(first.promise);
  try {
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledOnce();
    const replacement = {
      [key]: { ...original[key], later: { seen: true, late: false } },
    };
    ports.ledger = () => replacement;
    changed();
    changed();
    first.resolve();
    await vi.runAllTimersAsync();
    expect(ports.mark.mock.calls.map(([, id]) => id)).toEqual([
      "local",
      "later",
    ]);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    first.resolve();
    sync.stop();
    vi.useRealTimers();
  }
});

it("pauses local receipt writes after a failed policy refresh", async () => {
  const { ports, sync, changed } = fixture();
  ports.list.mockResolvedValue({ items: [], next: null, digest: [] });
  ports.ledger = () => ({ [key]: { local: { seen: false, late: false } } });
  try {
    await sync.poll();
    ports.policy.mockRejectedValueOnce(new Error("offline"));
    await sync.poll();
    ports.ledger = () => ({ [key]: { local: { seen: true, late: false } } });
    changed();
    expect(ports.mark).not.toHaveBeenCalled();
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledExactlyOnceWith(
      { kind: "account", id: accountId },
      "local",
    );
  } finally {
    sync.stop();
  }
});

it("applies a receipt only once when its local mark and remote observation overlap", async () => {
  const { ports, sync } = fixture();
  const mark = deferred<void>();
  ports.mark.mockReturnValueOnce(mark.promise);
  const page = await ports.list();
  const record = page.items[0];
  ports.list.mockResolvedValueOnce({ items: [], next: null, digest: [] });
  ports.list.mockResolvedValueOnce({
    ...page,
    items: [{ ...record, key: { ...record.key, message_id: "local" } }],
  });
  try {
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledOnce();
    await sync.poll();
    expect(ports.apply).toHaveBeenCalledWith(key, ["local"]);
    mark.resolve();
    await mark.promise;
    await Promise.resolve();
    expect(ports.apply).toHaveBeenCalledOnce();
  } finally {
    mark.resolve();
    sync.stop();
  }
});

it("never certifies mixed or incomplete receipt scans or carries a hit through opt-out", async () => {
  const { ports, sync, batch } = receiptPages();
  for (const [first, last] of [
    [1, 2],
    [2, 1],
    [0, 0],
    [0, 0],
    [3, 3],
  ]) {
    batch(first, last);
    await sync.poll();
  }
  expect(ports.list).toHaveBeenCalledTimes(10);
  ports.policy.mockResolvedValueOnce({ history: false });
  await sync.poll();
  batch(3);
  await sync.poll();
  expect(ports.list).toHaveBeenCalledTimes(12);
  sync.stop();
});

it("does not certify a receipt scan resumed after a failed page", async () => {
  const { ports, sync, batch, page } = receiptPages();
  ports.list
    .mockResolvedValueOnce(page(1, true))
    .mockRejectedValueOnce(new Error("read failed"))
    .mockResolvedValueOnce(page(1));
  await sync.poll();
  await sync.poll();
  batch(1);
  await sync.poll();
  expect(ports.list).toHaveBeenCalledTimes(5);
  sync.stop();
});

it("keeps one digest across bounded continuations and probes once after 24 stable pages", async () => {
  vi.useFakeTimers();
  const { ports, sync, page } = receiptPages();
  try {
    for (let i = 0; i < 23; i++) {
      const next = page(1, true).next!;
      ports.list.mockResolvedValueOnce({
        ...page(1),
        next: { ...next, message_id: String(i) },
      });
    }
    ports.list.mockResolvedValueOnce(page(1));
    await sync.poll();
    await vi.runAllTimersAsync();
    expect(ports.list).toHaveBeenCalledTimes(24);
    ports.list.mockResolvedValueOnce(page(1, true));
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(25);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    sync.stop();
    vi.useRealTimers();
  }
});

function receiptPageWithId(
  page: AccountDocumentPage,
  message_id: string,
  more = false,
): AccountDocumentPage {
  const item = page.items[0];
  if (item.key.kind !== "read_receipt") throw new Error("expected a receipt");
  const key = { ...item.key, message_id };
  return { ...page, items: [{ ...item, key }], next: more ? key : null };
}

it("does not republish a later receipt when applying the first page replaces the ledger", async () => {
  const { ports, sync, page } = fixture({ notifyOnApply: true });
  const cursor = page.items[0].key;
  ports.list
    .mockResolvedValueOnce({ ...page, next: cursor })
    .mockResolvedValueOnce(receiptPageWithId(page, "local"));
  try {
    await sync.poll();
    expect(ports.list).toHaveBeenCalledTimes(2);
    expect(ports.mark).not.toHaveBeenCalled();
    expect(ports.apply).toHaveBeenCalledTimes(2);
  } finally {
    sync.stop();
  }
});

it("publishes a new local ledger change while a later receipt page is pending", async () => {
  const { ports, sync, changed, page } = fixture({ notifyOnApply: true });
  const started = deferred<void>();
  const later = deferred<AccountDocumentPage>();
  ports.list
    .mockResolvedValueOnce({ ...page, next: page.items[0].key })
    .mockImplementationOnce(() => {
      started.resolve();
      return later.promise;
    });
  try {
    const polling = sync.poll();
    await started.promise;
    expect(ports.mark).not.toHaveBeenCalled();
    const prior = ports.ledger();
    ports.ledger = () => ({
      ...prior,
      [key]: {
        ...prior[key],
        fresh: { seen: true, late: false },
      },
    });
    changed();
    expect(ports.mark).toHaveBeenCalledWith(expect.anything(), "fresh");
    expect(ports.mark).toHaveBeenCalledOnce();
    later.resolve(receiptPageWithId(page, "local"));
    await polling;
    expect(ports.mark).toHaveBeenCalledOnce();
  } finally {
    later.resolve(page);
    sync.stop();
  }
});

it("releases local receipt work after a later page fails without retrying the read", async () => {
  const { ports, sync, page } = fixture({ notifyOnApply: true });
  ports.list
    .mockResolvedValueOnce({ ...page, next: page.items[0].key })
    .mockRejectedValueOnce(new Error("offline"));
  try {
    await sync.poll();
    expect(ports.mark).toHaveBeenCalledWith(expect.anything(), "local");
    expect(ports.mark).toHaveBeenCalledOnce();
    expect(ports.list).toHaveBeenCalledTimes(2);
  } finally {
    sync.stop();
  }
});

it.each(["covered", "failed", "absent", "disabled"] as const)(
  "reconciles after the ninth receipt page without echo or lost work (%s)",
  async (outcome) => {
    vi.useFakeTimers();
    const { ports, sync, page } = fixture({ notifyOnApply: true });
    try {
      for (let i = 0; i < 8; i++) {
        ports.list.mockResolvedValueOnce(
          receiptPageWithId(page, "early" + i, true),
        );
      }
      await sync.poll();
      expect(ports.list).toHaveBeenCalledTimes(8);
      expect(ports.mark).not.toHaveBeenCalled();
      if (outcome === "disabled")
        ports.policy.mockResolvedValueOnce({ history: false });
      if (outcome === "failed")
        ports.list.mockRejectedValueOnce(new Error("offline"));
      if (outcome === "covered")
        ports.list.mockResolvedValueOnce(receiptPageWithId(page, "local"));
      await vi.runAllTimersAsync();
      expect(ports.list).toHaveBeenCalledTimes(outcome === "disabled" ? 8 : 9);
      expect(ports.mark.mock.calls.map(([, id]) => id)).toEqual(
        outcome === "failed" || outcome === "absent" ? ["local"] : [],
      );
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      sync.stop();
      vi.useRealTimers();
    }
  },
);
