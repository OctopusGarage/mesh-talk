import { afterEach, expect, it, vi } from "vitest";
import { createDraftStore } from "./drafts";

afterEach(() => vi.useRealTimers());

it("offers retry after initial draft loading stalls and ignores late data after retry and editing", async () => {
  const { api, store } = fixture();
  let finish!: (snapshot: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const loading = store.getState().start("alice", 1, "account-one");
  try {
    await vi.advanceTimersByTimeAsync(10_000);
    expect(store.getState().error).toBe("load");
    await loading;
    await store.getState().start("alice", 1, "account-one");
    store.getState().edit("alice", 1, "account:a", "local after retry");
    finish({ session: "old", drafts: { "account:a": "stale" } });
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getState().texts["account:a"]).toBe("local after retry");
    expect(store.getState().loaded).toBe(true);
  } finally {
    finish?.({ session: "old", drafts: {} });
  }
});

it("retains a rejected copy separately when a linked draft replaces the text", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  await store
    .getState()
    .admit("alice", 1, "account:a", "saved", async () => false);
  expect(store.getState().recovery.get("account:a")?.sendFailed).toBe(true);
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "linked" },
  });
  await store.getState().refresh();
  expect(store.getState().texts["account:a"]).toBe("linked");
  expect(store.getState().recovery.get("account:a")).toMatchObject({
    sendFailed: false,
    rejected: [{ text: "saved" }],
  });
});
it("a refreshed protected policy retires an older media admission capture", async () => {
  const { api, store } = fixture();
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "text" },
    protections: { "account:a": "click" },
  });
  await store.getState().start("alice", 1, "account-one");
  const captured = store.getState().captureProtection("alice", 1, "account:a");
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "text" },
    protections: { "account:a": "authenticate" },
  });
  await store.getState().refresh();
  expect(captured.accept()).toBeUndefined();
  expect(store.getState().protections["account:a"]).toBe("authenticate");
});

it("an older refresh reply cannot replace a newer linked draft snapshot", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  let finish!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const older = store.getState().refresh();
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "newer" },
  });
  await store.getState().refresh();
  finish({ session: "1", drafts: { "account:a": "older" } });
  await older;
  expect(store.getState().texts["account:a"]).toBe("newer");
});

it("refreshes linked clean conversations while preserving dirty text and pending admission", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  store.getState().edit("alice", 1, "account:a", "local typing");
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "remote", "channel:b": "other device" },
  });
  await store.getState().refresh();
  expect(store.getState().texts).toEqual({
    "account:a": "local typing",
    "channel:b": "other device",
  });
  expect(api.save).not.toHaveBeenCalled();
});

it("remote refresh and retired account loads cannot republish or cross an account switch", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  let resolve!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((yes) => {
        resolve = yes;
      }),
  );
  const refresh = store.getState().refresh();
  await store.getState().start("alice", 1, "account-two");
  resolve({ session: "1", drafts: { "account:secret": "old account" } });
  await refresh;
  expect(store.getState().texts).toEqual({ "account:a": "saved" });
  await vi.advanceTimersByTimeAsync(10000);
  expect(api.save).not.toHaveBeenCalled();
});

it("saves only dirty conversation patches and retains a concurrent conflict for explicit retry", async () => {
  const { api, store } = fixture();
  const one = { revision: 1, writer_device: "other", content_hash: [1] };
  const two = { revision: 2, writer_device: "other", content_hash: [2] };
  api.load.mockResolvedValueOnce({
    session: "1",
    account_id: "account-one",
    drafts: { "account:a": "initial" },
    versions: { "account:a": one },
  });
  await store.getState().start("alice", 1, "account-one");
  store.getState().edit("alice", 1, "account:a", "local dirty");
  api.load.mockResolvedValueOnce({
    session: "1",
    account_id: "account-one",
    drafts: { "account:a": "remote", "channel:b": "independent" },
    versions: { "account:a": two },
  });
  await store.getState().refresh();
  api.save.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "remote" },
    versions: { "account:a": two },
    conflicts: ["account:a"],
  });
  await store.getState().flush();
  expect(api.save.mock.calls[0][5]).toEqual({
    "account:a": { text: "local dirty", expected: one },
  });
  expect(store.getState().texts).toEqual({
    "account:a": "local dirty",
    "channel:b": "independent",
  });
  expect(store.getState().error).toBe("conflict");
  await store.getState().flush();
  expect(api.save).toHaveBeenCalledTimes(1);
  store.getState().edit("alice", 1, "channel:b", "other edit");
  await vi.advanceTimersByTimeAsync(10000);
  expect(api.save.mock.lastCall?.[5]).toEqual({
    "channel:b": { text: "other edit", expected: null },
  });
  expect(store.getState().error).toBe("conflict");
  await store.getState().flush("keep-local");
  expect(api.save.mock.lastCall?.[5]).toEqual({
    "account:a": { text: "local dirty", expected: two },
  });
  expect(store.getState().error).toBeNull();
});
function fixture() {
  vi.useFakeTimers();
  const api = {
    load: vi
      .fn()
      .mockResolvedValue({ session: "1", drafts: { "account:a": "saved" } }),
    save: vi.fn().mockResolvedValue(undefined),
  };
  const store = createDraftStore(api);
  return { api, store };
}
it("saves queued text even if a pasted file invalidates editor callbacks before the write starts", async () => {
  const { store, api } = fixture();
  await store.getState().start("alice", 1, "account-one");
  const draft = store.getState();
  draft.edit("alice", 1, "account:a", "pending text");
  const valid = draft.captureRevision("alice", 1, "account:a");
  const saving = draft.flush();
  draft.touch("alice", 1, "account:a");
  expect(valid()).toBe(false);
  await saving;
  expect(api.save).toHaveBeenCalledOnce();
  expect(api.save.mock.calls[0][5]["account:a"].text).toBe("pending text");
});
it("coalesces typing until ten seconds idle and restores exact text", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1);
  expect(store.getState().texts["account:a"]).toBe("saved");
  store.getState().edit("alice", 1, "account:a", "你\n");
  await vi.advanceTimersByTimeAsync(9000);
  store.getState().edit("alice", 1, "account:a", "你\n好");
  await vi.advanceTimersByTimeAsync(9000);
  expect(api.save).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1000);
  expect(api.save).toHaveBeenCalledExactlyOnceWith(
    "alice",
    "1",
    {
      "account:a": "你\n好",
    },
    {},
  );
});
it("waits for ten seconds of inactivity even during continuous typing", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1);
  for (let i = 0; i < 20; i++) {
    store.getState().edit("alice", 1, "account:a", String(i));
    await vi.advanceTimersByTimeAsync(500);
  }
  expect(api.save).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(9500);
  expect(api.save).toHaveBeenCalledTimes(1);
});
it("flushes clearing and keeps independent conversations", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1);
  store.getState().edit("alice", 1, "channel:b", "group");
  store.getState().edit("alice", 1, "account:a", "");
  await store.getState().flush();
  expect(api.save).toHaveBeenLastCalledWith(
    "alice",
    "1",
    {
      "channel:b": "group",
    },
    {},
  );
  await vi.advanceTimersByTimeAsync(10000);
  expect(api.save).toHaveBeenCalledTimes(1);
});
it("rejects retired composer edits and delayed owner loads", async () => {
  const { api, store } = fixture();
  let resolve!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((yes) => {
        resolve = yes;
      }),
  );
  const old = store.getState().start("alice", 1);
  await store.getState().start("bob", 2);
  resolve({ session: "1", drafts: { "account:secret": "private" } });
  await old;
  store.getState().edit("alice", 1, "account:secret", "stale");
  expect(store.getState().texts).toEqual({ "account:a": "saved" });
  expect(api.save).not.toHaveBeenCalled();
});
it("serializes saves and retains edits made while a write is pending", async () => {
  const { api, store } = fixture();
  let resolve!: () => void;
  api.save.mockImplementationOnce(
    () =>
      new Promise<void>((yes) => {
        resolve = yes;
      }),
  );
  await store.getState().start("alice", 1);
  store.getState().edit("alice", 1, "account:a", "first");
  const first = store.getState().flush();
  await vi.advanceTimersByTimeAsync(0);
  store.getState().edit("alice", 1, "account:a", "second");
  const second = store.getState().flush();
  expect(api.save).toHaveBeenCalledTimes(1);
  resolve();
  await Promise.all([first, second]);
  expect(api.save).toHaveBeenLastCalledWith(
    "alice",
    "1",
    {
      "account:a": "second",
    },
    {},
  );
});
it("keeps text on failed persistence and allows an explicit retry", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1);
  api.save.mockRejectedValueOnce(new Error("disk full"));
  store.getState().edit("alice", 1, "account:a", "keep");
  await store.getState().flush();
  expect(store.getState().error).toBe("save");
  expect(store.getState().texts["account:a"]).toBe("keep");
  await store.getState().flush();
  expect(store.getState().error).toBeNull();
});

it("does not hold a replacement session behind a retired pending write", async () => {
  const { api, store } = fixture();
  let resolve!: () => void;
  api.save.mockImplementationOnce(
    () =>
      new Promise<void>((yes) => {
        resolve = yes;
      }),
  );
  await store.getState().start("alice", 1);
  store.getState().edit("alice", 1, "account:a", "old");
  const retired = store.getState().flush();
  await vi.advanceTimersByTimeAsync(0);
  await store.getState().start("bob", 2);
  store.getState().edit("bob", 2, "account:a", "new");
  const current = store.getState().flush();
  await vi.advanceTimersByTimeAsync(0);
  expect(api.save).toHaveBeenCalledTimes(2);
  resolve();
  await Promise.all([retired, current]);
  expect(store.getState().texts["account:a"]).toBe("new");
});

it("restores and atomically saves protected draft policy with text", async () => {
  const { api, store } = fixture();
  api.load.mockResolvedValueOnce({
    session: "1",
    drafts: { "account:a": "secret" },
    protections: { "account:a": "authenticate" },
  });
  await store.getState().start("alice", 1);
  expect(store.getState().protections["account:a"]).toBe("authenticate");
  store.getState().edit("alice", 1, "account:a", "next secret");
  await store.getState().flush();
  expect(api.save).toHaveBeenLastCalledWith(
    "alice",
    "1",
    { "account:a": "next secret" },
    { "account:a": "authenticate" },
  );
});
it("holds protected admission across navigation and persists accepted original clearing", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1);
  store.getState().setProtection("alice", 1, "account:a", "click");
  let finish!: (accepted: boolean) => void;
  const pending = store.getState().admit(
    "alice",
    1,
    "account:a",
    "saved",
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  )!;
  expect(store.getState().pending["account:a"]).toBe(true);
  expect(
    store.getState().admit("alice", 1, "account:a", "saved", async () => true),
  ).toBeNull();
  store.getState().edit("alice", 1, "account:b", "other");
  finish(true);
  const result = await pending;
  expect(result.accepted).toBe(true);
  expect(result.applyClear?.()).toBe(true);
  store.getState().touch("alice", 1, "account:a");
  expect(result.applyClear?.()).toBe(false);
  await store.getState().flush();
  expect(store.getState().protections["account:a"]).toBeUndefined();
  expect(api.save).toHaveBeenLastCalledWith(
    "alice",
    "1",
    { "account:b": "other" },
    {},
  );
});
it("retains rejected edits only for their conversation and current admission", async () => {
  const { store, api } = fixture();
  await store.getState().start("alice", 1);
  const key = "account:a";
  const scope = ["alice", 1, key] as const;
  const draft = store.getState();
  let finish!: (ok: boolean) => void;
  const submit = () =>
    new Promise<boolean>((resolve) => {
      finish = resolve;
    });
  draft.setProtection(...scope, "authenticate");
  const first = draft.admit(...scope, "saved", submit)!;
  draft.setProtection(...scope, undefined);
  draft.edit(...scope, "replacement");
  finish(false);
  await first;
  expect(store.getState().recovery.get(key)?.rejected).toEqual([
    { text: "saved", protection: "authenticate" },
  ]);
  expect(store.getState().recovery.has("account:b")).toBe(false);
  await store.getState().flush();
  expect(JSON.stringify(api.save.mock.calls)).not.toContain("saved");
  const old = draft.admit(...scope, "replacement", submit)!;
  const settleOld = finish;
  draft.discard(...scope);
  expect(store.getState().recovery.size).toBe(0);
  draft.edit(...scope, "new");
  const next = draft.admit(...scope, "new", submit)!;
  settleOld(false);
  await old;
  expect(store.getState().pending[key]).toBe(true);
  expect(store.getState().recovery.size).toBe(0);
  draft.edit(...scope, "newer");
  finish(false);
  await next;
  expect(store.getState().recovery.get(key)?.rejected).toEqual([
    { text: "new" },
  ]);
  draft.reset();
  expect(store.getState().recovery.size).toBe(0);
  draft.updateRecovery(...scope, (old) => ({
    ...old,
    rejected: [{ text: "retired" }],
  }));
  expect(store.getState().recovery.size).toBe(0);
});
it("preserves ABA replacement edits, rejected policy and retired session drafts", async () => {
  const { store } = fixture();
  await store.getState().start("alice", 1);
  store.getState().setProtection("alice", 1, "account:a", "authenticate");
  let finish!: (accepted: boolean) => void;
  const submit = () =>
    new Promise<boolean>((resolve) => {
      finish = resolve;
    });
  const pending = store
    .getState()
    .admit("alice", 1, "account:a", "saved", submit)!;
  store.getState().edit("alice", 1, "account:a", "replacement");
  store.getState().edit("alice", 1, "account:a", "saved");
  finish(true);
  expect(await pending).toEqual({ accepted: true });
  expect(store.getState().protections["account:a"]).toBe("authenticate");
  expect(
    await store
      .getState()
      .admit("alice", 1, "account:a", "saved", async () => false),
  ).toEqual({ accepted: false });
  expect(store.getState().recovery.get("account:a")?.sendFailed).toBe(true);
  expect(store.getState().recovery.has("account:b")).toBe(false);
  const retired = store
    .getState()
    .admit("alice", 1, "account:a", "saved", submit)!;
  await store.getState().start("alice", 2);
  store.getState().setProtection("alice", 2, "account:a", "click");
  finish(true);
  expect(await retired).toEqual({ accepted: true });
  expect(store.getState().texts["account:a"]).toBe("saved");
  expect(store.getState().protections["account:a"]).toBe("click");
});

it("clears accepted text but keeps protection for attachments added during admission", async () => {
  const { store } = fixture();
  const draft = store.getState();
  await draft.start("alice", 1);
  draft.setProtection("alice", 1, "account:a", "click");
  const pending = draft.admit(
    "alice",
    1,
    "account:a",
    "saved",
    async () => true,
  )!;
  draft.touch("alice", 1, "account:a");
  expect((await pending).accepted).toBe(true);
  expect(store.getState().texts["account:a"]).toBeUndefined();
  expect(store.getState().protections["account:a"]).toBe("click");
});
it("retires captured image policy after attachment edits or session replacement", async () => {
  const { store } = fixture();
  await store.getState().start("alice", 1);
  store.getState().setProtection("alice", 1, "account:a", "click");
  const captured = store.getState().captureProtection("alice", 1, "account:a");
  expect(captured.protection).toBe("click");
  store.getState().touch("alice", 1, "account:a");
  expect(captured.accept()).toBeUndefined();
  const retired = store.getState().captureProtection("alice", 1, "account:a");
  await store.getState().start("alice", 2);
  store.getState().setProtection("alice", 2, "account:a", "authenticate");
  const unchanged = store.getState().captureRevision("alice", 2, "account:a");
  retired.stage();
  expect(unchanged()).toBe(true);
  expect(retired.accept()).toBeUndefined();
  expect(store.getState().protections["account:a"]).toBe("authenticate");
  const current = store.getState().captureProtection("alice", 2, "account:a");
  expect(current.accept()).toBeUndefined(); // The saved text still owns the policy.
  store.getState().edit("alice", 2, "account:a", "");
  const attachment = store
    .getState()
    .captureProtection("alice", 2, "account:a");
  const applyClear = attachment.accept();
  expect(applyClear?.()).toBe(true);
  store.getState().edit("alice", 2, "account:a", "next message");
  expect(applyClear?.()).toBe(true);
  expect(store.getState().texts["account:a"]).toBe("next message");
  expect(store.getState().protections["account:a"]).toBeUndefined();
  store.getState().setProtection("alice", 2, "account:a", "authenticate");
  expect(applyClear?.()).toBe(false);
});

it("rejects obsolete composer snapshots and keeps policy edited during admission", async () => {
  const { store } = fixture();
  await store.getState().start("alice", 1);
  const submit = vi.fn().mockResolvedValue(true);
  expect(
    store.getState().admit("alice", 1, "account:a", "obsolete", submit),
  ).toBeNull();
  expect(submit).not.toHaveBeenCalled();
  let finish!: (accepted: boolean) => void;
  const admission = store.getState().admit(
    "alice",
    1,
    "account:a",
    "saved",
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  )!;
  store.getState().setProtection("alice", 1, "account:a", "authenticate");
  finish(true);
  expect(await admission).toEqual({ accepted: true });
  expect(store.getState().texts["account:a"]).toBe("saved");
  expect(store.getState().protections["account:a"]).toBe("authenticate");
});

it("discard prevents a queued draft from restoring a deleted chat and preserves other drafts", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  let finish!: () => void;
  api.save.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve(undefined);
      }),
  );
  store.getState().edit("alice", 1, "account:other", "keep");
  const first = store.getState().flush();
  await Promise.resolve();
  store.getState().edit("alice", 1, "channel:deleted", "must not return");
  const queued = store.getState().flush();
  store.getState().discard("alice", 1, "channel:deleted");
  finish();
  await first;
  await queued;
  expect(
    api.save.mock.calls.every((call) => !call[5]?.["channel:deleted"]),
  ).toBe(true);
  expect(store.getState().texts["channel:deleted"]).toBeUndefined();
  expect(store.getState().texts["account:other"]).toBe("keep");
});

it("discard retires an initial load that was captured before imported deletion", async () => {
  const { api, store } = fixture();
  let finish!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const loading = store.getState().start("alice", 1, "account-one");
  store.getState().discard("alice", 1, "channel:gone");
  finish({
    session: "1",
    drafts: { "channel:gone": "old", "account:keep": "keep" },
  });
  await loading;
  expect(store.getState().texts).toEqual({ "account:keep": "keep" });
});

it("discard retires a refresh captured before imported deletion", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  let finish!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const refreshing = store.getState().refresh();
  store.getState().discard("alice", 1, "account:a");
  finish({ session: "1", drafts: { "account:a": "old" } });
  await refreshing;
  expect(store.getState().texts["account:a"]).toBeUndefined();
});

it("does not admit text or protection edits before initial draft loading completes", async () => {
  const { api, store } = fixture();
  let finish!: (value: {
    session: string;
    drafts: Record<string, string>;
  }) => void;
  api.load.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const loading = store.getState().start("alice", 1, "account-one");
  store.getState().edit("alice", 1, "account:a", "unsupported early edit");
  store.getState().setProtection("alice", 1, "account:a", "click");
  expect(store.getState().texts).toEqual({});
  expect(store.getState().protections).toEqual({});
  finish({ session: "1", drafts: { "account:a": "saved" } });
  await loading;
  expect(store.getState().texts["account:a"]).toBe("saved");
  expect(store.getState().protections).toEqual({});
});

it.each(["sync_status", "read_receipts"] as const)(
  "does not reload draft documents for %s invalidations",
  async (qualifiedScope) => {
    const {
      notifySyncInvalidation,
      subscribeDocumentInvalidation,
      subscribeSyncInvalidation,
    } = await import("@/lib/syncInvalidation");
    const { api, store } = fixture();
    const legacy = vi.fn();
    const stopLegacy = subscribeSyncInvalidation(legacy);
    await store.getState().start("alice", 1, "account-one");
    const stop = subscribeDocumentInvalidation("alice", () => {
      void store.getState().refresh();
    });
    try {
      api.load.mockClear();
      notifySyncInvalidation({
        owner: "alice",
        kind: "state",
        scope: qualifiedScope,
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(api.load).not.toHaveBeenCalled();
      expect(legacy).toHaveBeenCalledOnce();
      expect(legacy).toHaveBeenCalledWith({
        owner: "alice",
        kind: "state",
        scope: qualifiedScope,
      });
      for (const scope of ["documents", "future-unknown", undefined]) {
        api.load.mockClear();
        notifySyncInvalidation({
          owner: "alice",
          kind: "state",
          scope,
        } as never);
        await vi.advanceTimersByTimeAsync(0);
        expect(api.load).toHaveBeenCalledOnce();
      }
    } finally {
      stop();
      stopLegacy();
      store.getState().reset();
    }
  },
);

it("keeps deferred voice restoration scoped to the exact conversation revision", async () => {
  const { store } = fixture();
  await store.getState().start("alice", 1);
  const scope = ["alice", 1, "account:a"] as const;
  const drafts = store.getState();
  drafts.edit(...scope, "saved speech");
  const unchanged = drafts.captureRevision(...scope);
  drafts.edit("alice", 1, "account:b", "other");
  expect(unchanged()).toBe(true);
  drafts.edit(...scope, "independent");
  drafts.edit(...scope, "saved speech");
  expect(unchanged()).toBe(false);
  const previous = drafts.captureRevision(...scope);
  drafts.reset();
  expect(previous()).toBe(false);
});

it("preserves a dirty draft flushed while an older refresh is pending", async () => {
  const { api, store } = fixture();
  await store.getState().start("alice", 1, "account-one");
  store.getState().edit("alice", 1, "account:a", "local");
  let finish!: (value: unknown) => void;
  api.load.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const pending = store.getState().refresh();
  await store.getState().flush();
  expect(api.save).toHaveBeenCalledOnce();
  finish({
    session: "1",
    drafts: { "account:a": "old", "account:b": "other" },
  });
  await pending;
  expect(store.getState().texts).toEqual({
    "account:a": "local",
    "account:b": "other",
  });
});
