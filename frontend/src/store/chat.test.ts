import {
  CLIENT_COMPATIBILITY_TTL_MS,
  clientCompatibilityIssue,
} from "@/lib/clientCompatibility";
import { usePresence } from "./presence";
import { describe, it, expect, vi, beforeEach, onTestFinished } from "vitest";

// Exercise the delivery controller against a deterministic replacement for the
// native snapshot commands. Individual tests inject disk failures in this map.
vi.mock("@/lib/receptionSnapshot", () => {
  const key = (s: { owner: string; account_id: string; device_id: string }) =>
    `mesh-talk-reception-commit-v1:${s.owner}:${s.account_id}:${s.device_id}`;
  return {
    restoreReceptionSnapshot: async (scope: Parameters<typeof key>[0]) =>
      JSON.parse(localStorage.getItem(key(scope)) ?? "null"),
    saveReceptionSnapshot: async (
      scope: Parameters<typeof key>[0],
      data: unknown,
    ) => localStorage.setItem(key(scope), JSON.stringify(data)),
  };
});
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

// Capture the event handlers start() registers, so we can drive inbound events.
const { captured } = vi.hoisted(() => ({
  captured: { current: null as null | Record<string, (e: unknown) => void> },
}));
vi.mock("@/lib/events", () => ({
  subscribeNodeEvents: (h: Record<string, (e: unknown) => void>) => {
    captured.current = h;
    return () => {};
  },
}));

import { useChat, convKey, reactionFromMe } from "./chat";
import {
  requestConversationReload,
  requestLiveHistory,
} from "./conversationHistory";
import { emptyReception } from "./reception";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import type { AccountGroupOperationStatus, PeerInfo } from "@/lib/types";
import { SEND_INTENT_CAP } from "./outgoingIntent";
import { useAuth } from "./auth";
import { useTransfers } from "./transfers";
import { useAvatars } from "./avatars";
import { useDrafts } from "./drafts";
import type { PersonalConversationState } from "@/lib/types";

const outdatedInvite = clientCompatibilityIssue({
  kind: "compatibility",
  message: "account invitation compatibility: unsupported invitation version",
})!;

it("expires compatibility observations without new roster events and preserves a newer retry", async () => {
  vi.useFakeTimers();
  mockContactRoster(() => []);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(2000);
    const { setCompatibilityIssues } = useChat.getState();
    setCompatibilityIssues(["one", "two"], outdatedInvite);
    await vi.advanceTimersByTimeAsync(1000);
    setCompatibilityIssues(["two"], outdatedInvite);
    await vi.advanceTimersByTimeAsync(CLIENT_COMPATIBILITY_TTL_MS - 1000);
    expect(Object.keys(useChat.getState().compatibilityByAccount)).toEqual([
      "one",
      "two",
    ]);
    await vi.advanceTimersByTimeAsync(1);
    expect(Object.keys(useChat.getState().compatibilityByAccount)).toEqual([
      "two",
    ]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(useChat.getState().compatibilityByAccount).toEqual({});
    const now = useChat.getState().expiryNow;
    await vi.advanceTimersByTimeAsync(30000);
    expect(useChat.getState().expiryNow).toBe(now);
  } finally {
    stop();
    useChat.getState().resetForLock();
    vi.useRealTimers();
  }
});

it("promotes compatibility errors passed through the shared chat error channel", () => {
  useChat.setState({ compatibilityNotice: null });
  useChat.getState().setError({
    kind: "compatibility",
    message: "account invitation compatibility: unsupported invitation version",
  });
  expect(useChat.getState().compatibilityNotice).toMatchObject({
    reason: "outdated",
  });
  useChat.setState({ compatibilityNotice: null, error: null });
});

function committedGroupMessage(
  id: string,
  group: string,
  eventId: string,
  kind: AccountGroupOperationStatus["kind"] = "text",
): AccountGroupOperationStatus {
  return {
    id,
    account_id: "myacct",
    group,
    kind,
    phase: { kind: "committed" },
    primary_event: eventId,
    committed_events: [eventId],
    executions: [
      {
        device_id: "source-device",
        phase: { kind: "committed" },
        committed_events: [eventId],
      },
    ],
  };
}

function controlCommands(
  extra: (command: string) => unknown = () => undefined,
) {
  invoke.mockImplementation(
    (
      command: string,
      args: {
        operationId?: string;
        channelId?: string;
        operation?: { kind: string };
      },
    ) => {
      if (command === "owner_new_account_group_operation_id")
        return Promise.resolve("control-op");
      if (command === "owner_submit_account_group_control") {
        const kind =
          args.operation!.kind === "react"
            ? "reaction"
            : args.operation!.kind === "set_history_policy"
              ? "history_policy"
              : args.operation!.kind;
        return Promise.resolve(
          committedGroupMessage(
            args.operationId!,
            args.channelId!,
            "control-event",
            kind as AccountGroupOperationStatus["kind"],
          ),
        );
      }
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      return Promise.resolve(extra(command) ?? []);
    },
  );
}

it("pulls bounded native receipts through the existing unread owner and commits before ACK", async () => {
  vi.useFakeTimers();
  const values = new Map<string, string>();
  const committedSnapshots: Array<Record<string, unknown>> = [];
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
      if (key.startsWith("mesh-talk-reception-commit-v1:"))
        committedSnapshots.push(JSON.parse(value));
    },
  });
  const scope = {
    owner: "host",
    account_id: "myacct",
    device_id: "me",
    runtime_id: "installed",
  };
  const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "1" };
  let pulls = 0;
  let stop: (() => void) | undefined;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({ ...scope, supports_bounded_delivery: true });
    if (command === "owner_startup_identity")
      return Promise.resolve({
        ...scope,
        startup_id: "installed",
        phase: "ready",
      });
    if (command === "owner_reception_page") {
      pulls++;
      return Promise.resolve({
        scope,
        token: "page",
        after: { ...cursor, sequence: "0" },
        next: cursor,
        through: cursor,
        complete: true,
        receipts: [
          {
            kind: "dm",
            event: {
              message_id: "durable-message",
              from_account: "friend",
              from: "peer-device",
              from_name: "Friend",
              text: "hello",
            },
          },
        ],
      });
    }
    if (command === "owner_reception_ack") {
      const encoded = values.get(
        "mesh-talk-reception-commit-v1:host:myacct:me",
      );
      expect(encoded).toBeDefined();
      const snapshot = JSON.parse(encoded!);
      expect(snapshot.cursor).toEqual(cursor);
      expect(snapshot.unread["account:friend"]).toBe(1);
      return Promise.resolve(false);
    }
    return Promise.resolve([]);
  });
  try {
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().unread["account:friend"]).toBe(1);
    expect(pulls).toBe(1);
    await vi.advanceTimersByTimeAsync(100);
    expect(
      [...values.keys()].some((key) => key.startsWith("mesh-talk-unread-v1:")),
    ).toBe(false);
    expect(committedSnapshots[0].cursor).toEqual({ ...cursor, sequence: "0" });
    expect(committedSnapshots[0].unread).toEqual({});
    expect(
      invoke.mock.calls.some(([command]) => command === "peer_profile_avatar"),
    ).toBe(false);
    expect(
      invoke.mock.calls.filter(
        ([command]) => command === "owner_reception_ack",
      ),
    ).toHaveLength(1);
    captured.current?.onReceptionWake({ ...scope, runtime_id: "retired" });
    await vi.advanceTimersByTimeAsync(0);
    expect(pulls).toBe(1);
  } finally {
    stop?.();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it.each(["recover", "repeated", "superseded", "denied", "logout"])(
  "handles snapshot runtime admission before ACK (%s)",
  async (scenario) => {
    vi.useFakeTimers();
    const scope = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      runtime_id: "installed",
    };
    const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "1" };
    let attempts = 0;
    let acks = 0;
    let saved = false;
    vi.stubGlobal("localStorage", {
      getItem: () => null,
      setItem(key: string, value: string) {
        if (
          !key.startsWith("mesh-talk-reception-commit-v1:") ||
          JSON.parse(value).cursor.sequence !== "1"
        )
          return;
        attempts++;
        if (
          attempts === 1 ||
          (attempts === 2 &&
            ["repeated", "superseded", "logout"].includes(scenario))
        )
          throw {
            kind: scenario === "denied" ? "authorization" : "internal",
            message: "runtime admission timed out",
          };
        saved = true;
      },
    });
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({ ...scope, supports_bounded_delivery: true });
      if (command === "owner_reception_page")
        return Promise.resolve({
          scope,
          token: "page",
          after: { ...cursor, sequence: "0" },
          next: cursor,
          through: cursor,
          complete: true,
          receipts: [
            {
              kind: "dm",
              event: {
                message_id: "pending-message",
                from_account: "friend",
                from: "peer",
                from_name: "Friend",
                text: "hello",
              },
            },
          ],
        });
      if (command === "owner_reception_ack") {
        expect(saved).toBe(true);
        acks++;
        return Promise.resolve(false);
      }
      return Promise.resolve([]);
    });
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().unread["account:friend"]).toBe(1);
      if (scenario === "denied") {
        expect(attempts).toBe(1);
        expect(acks).toBe(0);
        expect(useChat.getState().error).toContain(
          "runtime admission timed out",
        );
        return;
      }
      expect(attempts).toBe(2);
      if (scenario !== "recover") {
        expect(acks).toBe(0);
        expect(useChat.getState().error).toContain("retrying");
        if (scenario === "logout") {
          stop();
          await vi.advanceTimersByTimeAsync(4000);
          expect(attempts).toBe(2);
          expect(acks).toBe(0);
          return;
        }
        if (scenario === "superseded")
          useChat.setState({ error: "another issue" });
        await vi.advanceTimersByTimeAsync(1000);
        expect(attempts).toBe(3);
      }
      expect(acks).toBe(1);
      expect(useChat.getState().unread["account:friend"]).toBe(1);
      expect(useChat.getState().error).toBe(
        scenario === "superseded" ? "another issue" : null,
      );
    } finally {
      if (scenario !== "logout") stop();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  },
);

it("keeps recovery observations and unchanged empty pages out of durable receipt writes", async () => {
  vi.useFakeTimers();
  const values = new Map<string, string>();
  const commits: string[] = [];
  let rejectCommit = false;
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      if (key.startsWith("mesh-talk-reception-commit-v1:")) {
        if (rejectCommit) throw new Error("quota exceeded");
        commits.push(value);
      }
      values.set(key, value);
    },
  });
  const scope = {
    owner: "host",
    account_id: "myacct",
    device_id: "me",
    runtime_id: "installed",
  };
  let cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "0" };
  let acknowledgements = 0;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({ ...scope, supports_bounded_delivery: true });
    if (command === "owner_roster_observation")
      return Promise.resolve({ identity: scope, peers: [], people: {} });
    if (command === "owner_reception_page")
      return Promise.resolve({
        scope,
        token: "page",
        after: cursor,
        next: cursor,
        through: cursor,
        complete: true,
        receipts: [],
      });
    if (command === "owner_reception_ack") {
      acknowledgements++;
      expect(JSON.parse(commits[commits.length - 1]).cursor).toEqual(cursor);
      return Promise.resolve(false);
    }
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const baseline = commits.length;
    expect(baseline).toBe(1);
    for (let n = 0; n < 5; n++) {
      useChat.setState({
        reception: {
          "channel:team": {
            phase: n % 2 ? "waiting" : "idle",
            received: 0,
            checkedAt: n,
          },
        },
      });
      captured.current?.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
    }
    expect(useChat.getState().reception["channel:team"].checkedAt).toBe(4);
    expect(acknowledgements).toBe(6);
    expect(commits).toHaveLength(baseline);

    // Batch progress remains durable even without another message identity.
    useChat.setState({
      reception: {
        "channel:team": {
          phase: "catching_up",
          received: 1,
          batchId: "batch",
          processing: true,
        },
      },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(commits).toHaveLength(baseline + 1);
    rejectCommit = true;
    useChat.setState({ unread: { "account:friend": 1 } });
    expect(commits).toHaveLength(baseline + 1);
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().error).toContain("quota exceeded");
    // A failed native write schedules its own recovery without another message.
    await vi.advanceTimersByTimeAsync(0);
    expect(acknowledgements).toBe(6);
    rejectCommit = false;
    await vi.advanceTimersByTimeAsync(1000);
    expect(acknowledgements).toBe(7);
    expect(
      JSON.parse(commits[commits.length - 1]).unread["account:friend"],
    ).toBe(1);
    // A new epoch must commit even at the same sequence with no payload.
    cursor = { ...cursor, epoch: "fedcba9876543210fedcba9876543210" };
    const beforeEpoch = commits.length;
    captured.current?.onReceptionWake(scope);
    await vi.advanceTimersByTimeAsync(1);

    expect(commits).toHaveLength(beforeEpoch + 1);
    expect(acknowledgements).toBe(8);
    // A new delivery owner cannot assume the live store still equals its
    // persisted cursor's snapshot (for example a read during unavailable IPC).
    useChat.setState({ ready: false });
    useChat.setState({ unread: { "account:friend": 2 } });
    const beforeResume = commits.length;
    useChat.setState({ ready: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(commits).toHaveLength(beforeResume + 1);
    expect(
      JSON.parse(commits[commits.length - 1]).unread["account:friend"],
    ).toBe(2);
  } finally {
    stop();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it.each([true, false])(
  "retries a failed native receipt write without double counting (baseline failure: %s)",
  async (atBaseline) => {
    vi.useFakeTimers();
    const values = new Map<string, string>();
    let writes = 0;
    let failing = true;
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => {
        if (key.startsWith("mesh-talk-reception-commit-v1:")) {
          writes++;
          if ((atBaseline || writes > 1) && failing)
            throw new Error("quota exceeded");
        }
        values.set(key, value);
      },
    });
    const scope = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      runtime_id: "installed",
    };
    const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "1" };
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({ ...scope, supports_bounded_delivery: true });
      if (command === "owner_reception_page")
        return Promise.resolve({
          scope,
          token: "page",
          after: { ...cursor, sequence: "0" },
          next: cursor,
          through: cursor,
          complete: true,
          receipts: [
            {
              kind: "dm",
              event: {
                message_id: "durable-message",
                from_account: "friend",
                from: "peer-device",
                from_name: "Friend",
                text: "hello",
              },
            },
          ],
        });
      if (command === "owner_reception_ack") return Promise.resolve(false);
      return Promise.resolve([]);
    });
    const stop = useChat.getState().start();
    const count = (command: string) =>
      invoke.mock.calls.filter(([name]) => name === command).length;
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().unread["account:friend"] ?? 0).toBe(
        atBaseline ? 0 : 1,
      );
      expect(count("owner_reception_ack")).toBe(0);
      const prior = values.get("mesh-talk-reception-commit-v1:host:myacct:me");
      if (atBaseline) expect(prior).toBeUndefined();
      else expect(JSON.parse(prior!).cursor.sequence).toBe("0");
      failing = false;
      await vi.advanceTimersByTimeAsync(1000);
      expect(count("owner_reception_ack")).toBe(1);
      expect(count("owner_reception_page")).toBe(1);
      expect(useChat.getState().unread["account:friend"]).toBe(1);
      const saved = JSON.parse(
        values.get("mesh-talk-reception-commit-v1:host:myacct:me")!,
      );
      expect(saved.cursor).toEqual(cursor);
      expect(saved.unread["account:friend"]).toBe(1);
    } finally {
      stop();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  },
);

it("keeps repeated roster pages out of document and full group refreshes", async () => {
  vi.useFakeTimers();
  const values = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  });
  const scope = {
    owner: "host",
    account_id: "myacct",
    device_id: "me",
    runtime_id: "installed",
  };
  const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "0" };
  let kinds: unknown = ["roster"];
  const changes: string[] = [];
  const unsubscribe = subscribeSyncInvalidation((change) =>
    changes.push(change.kind),
  );
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({ ...scope, supports_bounded_delivery: true });
    if (command === "owner_reception_page")
      return Promise.resolve({
        scope,
        token: "page",
        after: cursor,
        next: cursor,
        through: cursor,
        complete: true,
        receipts: [{ kind: "state", event: kinds ? { kinds } : undefined }],
      });
    if (command === "owner_reception_ack") return Promise.resolve(false);
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    invoke.mockClear();
    changes.length = 0;
    for (let n = 0; n < 3; n++) {
      captured.current?.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
    }
    const commands = invoke.mock.calls.map(([command]) => command);
    expect(
      commands.filter((command) => command === "owner_reception_page"),
    ).toHaveLength(3);
    expect(commands).not.toContain("list_channels");
    expect(commands).not.toContain("get_account_documents");
    expect(commands).not.toContain("owner_personal_conversation_states");
    expect(commands).toContain("owner_roster_observation");
    expect(commands).not.toContain("list_accounts");
    expect(changes).toEqual(["roster", "roster", "roster"]);
    for (const broadHint of [
      undefined,
      ["state"],
      "roster",
      ["unknown"],
      { roster: true },
      Array(9).fill("roster"),
    ]) {
      kinds = broadHint;
      invoke.mockClear();
      captured.current?.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke.mock.calls.map(([command]) => command)).not.toContain(
        "list_channels",
      );
      expect(changes[changes.length - 1]).toBe("state");
    }
  } finally {
    stop();
    unsubscribe();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

const contactRow = { account_id: "friend", names: ["Friend"], device_count: 1 };
function mockContactRoster(list: () => unknown, extraPeers: PeerInfo[] = []) {
  const device = {
    user_id: "device",
    account_id: "friend",
    name: "Friend",
    post_office: false,
    addr: "127.0.0.1:1",
  };
  const identity = {
    owner: "host",
    device_id: "me",
    account_id: "myacct",
    supports_push_state: true,
  };
  invoke.mockImplementation(async (cmd: string) => {
    if (cmd === "owner_node_identity") return identity;
    if (cmd === "list_peers") return [device, ...extraPeers];
    if (cmd === "owner_roster_observation")
      return { identity, peers: [device, ...extraPeers], people: {} };
    if (cmd === "list_accounts") return list();
    if (cmd === "owner_enqueue_text") return "first-text";
    if (cmd === "owner_enqueue_file")
      return { id: "first-file", fileConv: "file" };
    return [];
  });
  return identity;
}

it("rechecks the earliest contact deadline without a heartbeat and keeps a concurrently chatted contact", async () => {
  vi.useFakeTimers();
  const second = { account_id: "other", names: [], device_count: 1 };
  const now = Date.now();
  const list = vi.fn(() =>
    Date.now() >= now + 900
      ? [contactRow]
      : [
          Date.now() >= now + 400
            ? contactRow
            : { ...contactRow, contact_expires_at_ms: now + 400 },
          { ...second, contact_expires_at_ms: now + 900 },
        ],
  );
  mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const baseline = list.mock.calls.length;
    await vi.advanceTimersByTimeAsync(399);
    expect(list).toHaveBeenCalledTimes(baseline);
    await vi.advanceTimersByTimeAsync(1);
    expect(list).toHaveBeenCalledTimes(baseline + 1);
    expect(useChat.getState().accounts[0]).toEqual(contactRow);
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState().accounts).toEqual([contactRow]);
    expect(list).toHaveBeenCalledTimes(baseline + 2);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(list).toHaveBeenCalledTimes(baseline + 2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("rearms a contact deadline after a clock rollback and rechecks on foreground activation", async () => {
  vi.useFakeTimers();
  const host = new EventTarget();
  vi.stubGlobal("window", host);
  const now = Date.now();
  const expiring = { ...contactRow, contact_expires_at_ms: now + 100 };
  const list = vi.fn(() => (Date.now() < now + 100 ? [expiring] : []));
  mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    list.mockClear();
    vi.setSystemTime(now - 1000);
    await vi.advanceTimersByTimeAsync(100);
    expect(list).not.toHaveBeenCalled();
    expect(useChat.getState().accounts).toEqual([expiring]);
    vi.setSystemTime(now + 200);
    host.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(list).toHaveBeenCalledTimes(1);
    expect(useChat.getState().accounts).toEqual([]);
  } finally {
    stop();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it.each(["onDm", "onFile", "onIntegrationMessageAccepted", "send", "sendFile"])(
  "restores an absent contact on its first committed %s without waiting for discovery",
  async (source) => {
    vi.useFakeTimers();
    let committed = false;
    const list = vi.fn(() => (committed ? [contactRow] : []));
    const identity = mockContactRoster(list);
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      const baseline = list.mock.calls.length;
      committed = true;
      const outbound = source === "send" || source === "sendFile";
      const submit = async () => {
        if (outbound) {
          useChat.setState({
            active: { kind: "account", id: "friend", name: "Friend" },
          });
          if (source === "send") await useChat.getState().send("hello", null);
          else await useChat.getState().sendFile("/tmp/file", false);
        } else {
          captured.current![source]({
            ...identity,
            destination: { kind: "account", id: "friend" },
            from: "device",
            from_account: "friend",
            from_name: "Friend",
            message_id: "committed",
            event_id: "file",
            file_conv: "file-conv",
            text: "hey",
          });
        }
      };
      await submit();
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().accounts).toEqual([contactRow]);
      await submit();
      await vi.advanceTimersByTimeAsync(0);
      expect(list).toHaveBeenCalledTimes(baseline + 1);
      if (!outbound)
        expect(
          invoke.mock.calls.some(([cmd]) => cmd === "owner_account_history"),
        ).toBe(false);
    } finally {
      stop();
      vi.useRealTimers();
    }
  },
);

it.each([
  ["file", false],
  ["file", true],
  ["dm", false],
] as const)(
  "coalesces the first %s from two undiscovered devices, receipt-only %s",
  async (kind, receiptOnly) => {
    vi.useFakeTimers();
    const list = vi.fn<() => unknown>().mockReturnValue([]);
    const extraPeers: PeerInfo[] = [];
    const identity = mockContactRoster(list, extraPeers);
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      invoke.mockClear();
      list.mockClear();
      let finishFirst!: (rows: unknown[]) => void;
      let finishSecond!: (rows: unknown[]) => void;
      list
        .mockReturnValueOnce(
          new Promise((resolve) => {
            finishFirst = resolve;
          }),
        )
        .mockReturnValueOnce(
          new Promise((resolve) => {
            finishSecond = resolve;
          }),
        );
      const offer = (sender: string, receiptOnly: boolean) =>
        captured.current![kind === "file" ? "onFile" : "onDm"]({
          from: sender,
          conv: "dm-" + sender,
          is_channel: false,
          event_id: "event-" + sender,
          file_conv: "file-" + sender,
          name: "photo.png",
          size: 32,
          mime: "image/png",
          media: true,
          reception_only: receiptOnly,
        });
      offer("undiscovered-device-a", false);
      await vi.advanceTimersByTimeAsync(0);
      expect(list).toHaveBeenCalledTimes(1);
      offer("undiscovered-device-b", receiptOnly);
      await vi.advanceTimersByTimeAsync(1);
      expect(list).toHaveBeenCalledTimes(1);
      finishFirst([contactRow]);
      await vi.advanceTimersByTimeAsync(0);
      expect(list).toHaveBeenCalledTimes(2);
      expect(useChat.getState().accounts).toEqual([]);
      const secondContact = {
        account_id: "second-account",
        names: ["Second"],
        device_count: 0,
      };
      finishSecond([contactRow, secondContact]);
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().accounts).toEqual([contactRow, secondContact]);
      expect(
        invoke.mock.calls.filter(([cmd]) => cmd === "list_peers"),
      ).toHaveLength(1);
      for (const [device, account] of [
        ["undiscovered-device-a", "friend"],
        ["undiscovered-device-b", "second-account"],
      ])
        extraPeers.push({
          user_id: device,
          account_id: account,
          name: account,
          addr: "127.0.0.1:1",
          post_office: false,
        });
      list.mockReturnValue([contactRow, secondContact]);
      captured.current!.onStateChanged({ ...identity, kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().unread["account:friend"]).toBe(1);
      expect(useChat.getState().unread["account:second-account"] ?? 0).toBe(
        receiptOnly ? 0 : 1,
      );
      expect(useChat.getState().pendingUnknownUnread).toEqual({});
      expect(invoke.mock.calls.map(([cmd]) => cmd)).not.toContain(
        "owner_account_history",
      );
    } finally {
      stop();
      vi.useRealTimers();
    }
  },
);

function offerFromUndiscoveredDevice(device: string, sequence: number) {
  captured.current!.onFile({
    from: device,
    conv: "dm",
    is_channel: false,
    event_id: `offer-${sequence}`,
    file_conv: `file-${sequence}`,
    name: "photo.png",
    size: 32,
    mime: "image/png",
    media: true,
  });
}

it("bounds settled contact reads for repeated backfill from one undiscovered device", async () => {
  vi.useFakeTimers();
  const list = vi.fn<() => unknown>().mockReturnValue([]);
  mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    // Complete the initial recovery installed before native push support is known.
    await vi.advanceTimersByTimeAsync(2_000);
    list.mockClear();
    for (let i = 0; i < 10; i++) {
      offerFromUndiscoveredDevice("unmapped", i);
      await vi.advanceTimersByTimeAsync(100);
    }
    expect(list).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(list).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(8000);
    expect(list).toHaveBeenCalledTimes(2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("retires unknown sender hints on identity replacement while a stale stop preserves a new run", async () => {
  vi.useFakeTimers();
  const list = vi.fn<() => unknown>().mockReturnValue([]);
  mockContactRoster(list);
  const oldStop = useChat.getState().start();
  let stop = oldStop;
  try {
    // Complete the initial recovery installed before native push support is known.
    await vi.advanceTimersByTimeAsync(2_000);
    offerFromUndiscoveredDevice("same-device", 1);
    await vi.advanceTimersByTimeAsync(0);
    offerFromUndiscoveredDevice("same-device", 2);
    useChat.setState((state) => ({ identityEpoch: state.identityEpoch + 1 }));
    await vi.advanceTimersByTimeAsync(2000);
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    list.mockClear();
    offerFromUndiscoveredDevice("same-device", 3);
    await vi.advanceTimersByTimeAsync(0);
    offerFromUndiscoveredDevice("same-device", 4);
    oldStop();
    await vi.advanceTimersByTimeAsync(2000);
    expect(list).toHaveBeenCalledTimes(2);
    offerFromUndiscoveredDevice("same-device", 5);
    useChat.getState().resetForLock();
    await vi.advanceTimersByTimeAsync(2000);
    expect(list).toHaveBeenCalledTimes(2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it.each(["unmapped device", "known expiring account"])(
  "publishes a held contact read during continuous receipts from a %s before its trailing recheck",
  async (source) => {
    vi.useFakeTimers();
    const known = source === "known expiring account";
    const initial = known
      ? [{ ...contactRow, contact_expires_at_ms: Date.now() + 60_000 }]
      : [];
    const list = vi.fn<() => unknown>().mockReturnValue(initial);
    mockContactRoster(list);
    const stop = useChat.getState().start();
    try {
      // Complete the initial recovery installed before native push support is known.
      await vi.advanceTimersByTimeAsync(2_000);
      let first!: (rows: unknown[]) => void;
      let last!: (rows: unknown[]) => void;
      list
        .mockClear()
        .mockReturnValueOnce(
          new Promise((resolve) => {
            first = resolve;
          }),
        )
        .mockReturnValueOnce(
          new Promise((resolve) => {
            last = resolve;
          }),
        );
      expect(useChat.getState().accounts).toEqual(initial);
      const receive = (i: number) => {
        if (known)
          captured.current!.onDm({
            from: "device",
            from_account: contactRow.account_id,
            message_id: `durable-${i}`,
            text: "hello",
          });
        else offerFromUndiscoveredDevice("unmapped", i);
      };
      for (let i = 0; i < 6; i++) {
        receive(i);
        await vi.advanceTimersByTimeAsync(400);
      }
      expect(list).toHaveBeenCalledTimes(1);
      first([contactRow]);
      await vi.advanceTimersByTimeAsync(1);
      expect(useChat.getState().accounts).toEqual([contactRow]);
      expect(list).toHaveBeenCalledTimes(2);
      const second = { ...contactRow, names: ["Latest"] };
      last([second]);
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().accounts).toEqual([second]);
      if (known) {
        receive(7);
        await vi.advanceTimersByTimeAsync(2000);
        expect(list).toHaveBeenCalledTimes(2);
      }
    } finally {
      stop();
      vi.useRealTimers();
    }
  },
);

it("rejects an older empty account list after a first DM with identical discovery", async () => {
  vi.useFakeTimers();
  let resolveOld!: (rows: unknown[]) => void;
  const list = vi.fn<() => unknown>().mockReturnValue([]);
  const identity = mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    list.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveOld = resolve;
      }),
    );
    const stale = useChat.getState().refreshRoster();
    await vi.advanceTimersByTimeAsync(0);
    list.mockReturnValue([contactRow]);
    captured.current!.onDm({
      from: "device",
      from_account: "friend",
      message_id: "first",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts).toEqual([contactRow]);
    resolveOld([]);
    await stale;
    captured.current!.onStateChanged({ ...identity, kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts).toEqual([contactRow]);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("keeps a successful due contact read when a concurrent full roster fails", async () => {
  vi.useFakeTimers();
  const expiring = { ...contactRow, contact_expires_at_ms: Date.now() + 100 };
  const list = vi.fn<() => unknown>().mockReturnValue([expiring]);
  mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    let finish!: (rows: unknown[]) => void;
    list.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    await vi.advanceTimersByTimeAsync(100);
    list.mockRejectedValueOnce(new Error("roster temporarily unavailable"));
    await useChat.getState().refreshRoster();
    finish([]);
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts).toEqual([]);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("parks a failed contact deadline until recovery and ignores a stopped owner's delayed list", async () => {
  vi.useFakeTimers();
  const expiring = { ...contactRow, contact_expires_at_ms: Date.now() + 100 };
  const list = vi.fn<() => unknown>().mockReturnValue([expiring]);
  const identity = mockContactRoster(list);
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    list.mockClear().mockRejectedValueOnce(new Error("disk unavailable"));
    await vi.advanceTimersByTimeAsync(100);
    expect(list).toHaveBeenCalledTimes(1);
    expect(useChat.getState().accounts).toEqual([expiring]);
    captured.current!.onStateChanged({ ...identity, kind: "roster" });
    await vi.advanceTimersByTimeAsync(5000);
    expect(list).toHaveBeenCalledTimes(1);
    let finish!: (rows: unknown[]) => void;
    list.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    captured.current!.onDm({
      from: "device",
      from_account: "friend",
      message_id: "first",
    });
    await vi.advanceTimersByTimeAsync(0);
    stop();
    useChat.setState({ accounts: [] });
    finish([contactRow]);
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts).toEqual([]);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("reuses account reads for unchanged heartbeat facts and retries failed changes", async () => {
  vi.useFakeTimers();
  let peers = [
    {
      user_id: "a",
      account_id: "friend",
      name: "Friend",
      post_office: false,
      addr: "old",
    },
    {
      user_id: "b",
      account_id: "friend",
      name: "Other",
      post_office: false,
      addr: "other",
    },
  ];
  let fail = false;
  let names = ["Initial"];
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve(peers.map((peer) => ({ ...peer }))).then(
        (peers) =>
          command === "owner_roster_observation"
            ? {
                peers,
                people: {},
                identity: {
                  owner: "host",
                  device_id: "me",
                  account_id: "myacct",
                  ...(useChat.getState().deliveryRuntime
                    ? { runtime_id: useChat.getState().deliveryRuntime }
                    : {}),
                },
              }
            : peers,
      );
    if (command === "list_accounts")
      return fail
        ? Promise.reject(new Error("read failed"))
        : Promise.resolve([{ account_id: "friend", names, device_count: 2 }]);
    return Promise.resolve([]);
  });
  const count = () =>
    invoke.mock.calls.filter(([command]) => command === "list_accounts").length;
  const heartbeat = async () => {
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
  };
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    let before = count();
    const unchangedAccounts = useChat.getState().accounts;
    peers = peers.reverse().map((peer) => ({ ...peer, addr: "new" }));
    await heartbeat();
    await heartbeat();
    expect(count()).toBe(before);
    expect(useChat.getState().peers[0].addr).toBe("new");
    expect(useChat.getState().accounts).toBe(unchangedAccounts);
    for (const patch of [
      { name: "Renamed" },
      { user_id: "replacement" },
      { account_id: "rebound" },
      { online: true },
      { online: false },
      { post_office: true },
    ]) {
      peers = peers.map((peer, index) =>
        index === 0 ? { ...peer, ...patch } : peer,
      );
      await heartbeat();
      expect(count()).toBe(++before);
    }
    peers = peers.slice(1);
    fail = true;
    await heartbeat();
    expect(count()).toBe(++before);
    fail = false;
    names = ["Recovered"];
    await heartbeat();
    expect(count()).toBe(++before);
    expect(useChat.getState().accounts[0].names).toEqual(names);
    await heartbeat();
    expect(count()).toBe(before);
    names = ["Offline profile update"];
    await useChat.getState().refreshRoster();
    expect(count()).toBe(++before);
    expect(useChat.getState().accounts[0].names).toEqual(names);
    useChat.setState((state) => ({ identityEpoch: state.identityEpoch + 1 }));
    await heartbeat();
    expect(count()).toBe(++before);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("restores expired contacts on online transitions without reloading unchanged heartbeats", async () => {
  vi.useFakeTimers();
  let online = false;
  let reads = 0;
  let offlineDeadline = 0;
  invoke.mockImplementation((command: string) => {
    const identity = { owner: "host", device_id: "me", account_id: "myacct" };
    const peers = [
      {
        user_id: "peer",
        account_id: "friend",
        name: "Friend",
        post_office: false,
        addr: "same",
        online,
      },
    ];
    if (command === "owner_node_identity") return Promise.resolve(identity);
    if (command === "list_peers") return Promise.resolve(peers);
    if (command === "owner_roster_observation")
      return Promise.resolve({ identity, peers, people: {} });
    if (command === "list_accounts") {
      reads++;
      return Promise.resolve(
        online || Date.now() < offlineDeadline
          ? [
              {
                account_id: "friend",
                names: ["Friend"],
                device_count: 1,
                contact_expires_at_ms: online ? null : offlineDeadline,
              },
            ]
          : [],
      );
    }
    return Promise.resolve([]);
  });
  const heartbeat = async () => {
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
  };
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts).toEqual([]);
    const initialReads = reads;
    online = true;
    await heartbeat();
    expect(useChat.getState().accounts.map((row) => row.account_id)).toEqual([
      "friend",
    ]);
    expect(reads).toBe(initialReads + 1);
    await heartbeat();
    expect(reads).toBe(initialReads + 1);
    online = false;
    offlineDeadline = Date.now() + 400;
    await heartbeat();
    expect(useChat.getState().accounts[0].contact_expires_at_ms).toBe(
      offlineDeadline,
    );
    expect(reads).toBe(initialReads + 2);
    await vi.advanceTimersByTimeAsync(400);
    expect(useChat.getState().accounts).toEqual([]);
    expect(reads).toBe(initialReads + 3);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("ignores held account reads after runtime replacement without qualifying the replacement baseline", async () => {
  vi.useFakeTimers();
  let hold = false;
  let finish!: (rows: unknown) => void;
  let name = "Initial";
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve([
        { user_id: "peer", account_id: "friend", name, post_office: false },
      ]).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    if (command === "list_accounts") {
      if (hold) {
        hold = false;
        return new Promise((resolve) => {
          finish = resolve;
        });
      }
      return Promise.resolve([
        { account_id: "friend", names: [name], device_count: 1 },
      ]);
    }
    return Promise.resolve([]);
  });
  const heartbeat = async () => {
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
  };
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    hold = true;
    name = "Retired";
    await heartbeat();
    expect(finish).toBeDefined();
    useChat.setState((state) => ({ identityEpoch: state.identityEpoch + 1 }));
    name = "Replacement";
    await heartbeat();
    expect(useChat.getState().accounts[0].names).toEqual(["Replacement"]);
    finish([{ account_id: "friend", names: ["Retired"], device_count: 1 }]);
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().accounts[0].names).toEqual(["Replacement"]);
    const reads = invoke.mock.calls.filter(
      ([command]) => command === "list_accounts",
    ).length;
    await heartbeat();
    expect(
      invoke.mock.calls.filter(([command]) => command === "list_accounts"),
    ).toHaveLength(reads);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("publishes held full account metadata after a newer heartbeat reuses the account roster", async () => {
  vi.useFakeTimers();
  let hold = false;
  let addr = "old-route";
  let finish!: (rows: unknown) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve([
        {
          user_id: "peer",
          account_id: "friend",
          name: "Friend",
          post_office: false,
          addr,
        },
      ]).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    if (command === "list_accounts") {
      if (hold)
        return new Promise((resolve) => {
          finish = resolve;
        });
      return Promise.resolve([
        { account_id: "friend", names: ["Old profile"], device_count: 1 },
      ]);
    }
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    hold = true;
    const full = useChat.getState().refreshRoster();
    await vi.advanceTimersByTimeAsync(0);
    expect(finish).toBeDefined();
    addr = "new-route";
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().peers[0].addr).toBe("new-route");
    finish([{ account_id: "friend", names: ["New profile"], device_count: 1 }]);
    await full;
    expect(useChat.getState().accounts[0].names).toEqual(["New profile"]);
    expect(useChat.getState().peers[0].addr).toBe("new-route");
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("preserves fresh presence while a held full refresh still applies personal and history state", async () => {
  vi.useFakeTimers();
  let held = false;
  let fresh = false;
  let resolvePersonal!: (rows: PersonalConversationState[]) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: held ? 2 : 1,
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve([
        { user_id: fresh ? "fresh" : "old", name: fresh ? "Fresh" : "Old" },
      ]).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    if (command === "list_accounts")
      return Promise.resolve([
        {
          account_id: "friend",
          device_count: fresh ? 2 : 1,
          names: [fresh ? "Fresh" : "Old"],
        },
      ]);
    if (command === "owner_personal_conversation_states" && held)
      return new Promise((resolve) => {
        resolvePersonal = resolve;
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    held = true;
    const full = useChat.getState().refreshRoster();
    await vi.advanceTimersByTimeAsync(0);
    expect(resolvePersonal).toBeDefined();
    fresh = true;
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().peers[0].user_id).toBe("fresh");
    resolvePersonal([
      {
        conversation: { kind: "account", id: "personal" },
        hidden: true,
        history_floor: "floor",
        local_cleanup_complete: true,
      },
    ]);
    await full;
    expect(useChat.getState().peers[0].user_id).toBe("fresh");
    expect(useChat.getState().accounts[0].names).toEqual(["Fresh"]);
    expect(
      useChat.getState().personalConversationStates["account:personal"].hidden,
    ).toBe(true);
    expect(useChat.getState().historyBaselines).toContain("account:myacct");
    expect(useChat.getState().historyRevision).toBe(2);
    const accountReads = invoke.mock.calls.filter(
      ([command]) => command === "list_accounts",
    ).length;
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(
      invoke.mock.calls.filter(([command]) => command === "list_accounts"),
    ).toHaveLength(accountReads);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("does not let a held full identity overwrite a newer presence display name", async () => {
  vi.useFakeTimers();
  let holdNext = false;
  let name = "Alice";
  let resolveOld!: (value: unknown) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity") {
      if (holdNext) {
        holdNext = false;
        return new Promise((resolve) => {
          resolveOld = resolve;
        });
      }
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        display_name: name,
      });
    }
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    holdNext = true;
    const full = useChat.getState().refreshRoster();
    await vi.advanceTimersByTimeAsync(0);
    expect(resolveOld).toBeDefined();
    name = "Newer";
    captured.current?.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "roster",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useAuth.getState().user?.display_name).toBe("Newer");
    resolveOld({
      owner: "host",
      device_id: "me",
      account_id: "myacct",
      display_name: "Older",
      history_revision: 2,
    });
    await full;
    expect(useAuth.getState().user?.display_name).toBe("Newer");
    expect(useChat.getState().historyRevision).toBe(2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("preserves auth user identity for unchanged roster display names", async () => {
  vi.useFakeTimers();
  let name = "Alice";
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          account_id: "myacct",
          device_id: "me",
          display_name: name,
        })
      : Promise.resolve([]),
  );
  const user = useAuth.getState().user;
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useAuth.getState().user).toBe(user);
    await useChat.getState().refreshRoster();
    expect(useAuth.getState().user).toBe(user);
    name = "Renamed";
    await useChat.getState().refreshRoster();
    expect(useAuth.getState().user?.display_name).toBe("Renamed");
    expect(useAuth.getState().user).not.toBe(user);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("replaces a reserved native page after losing a later pull response", async () => {
  vi.useFakeTimers();
  const values = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => values.set(key, value),
  });
  const scope = {
    owner: "host",
    account_id: "myacct",
    device_id: "me",
    runtime_id: "installed",
  };
  const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "0" };
  const resets: boolean[] = [];
  invoke.mockImplementation(
    (command: string, input: Record<string, unknown>) => {
      if (command === "owner_node_identity")
        return Promise.resolve({ ...scope, supports_bounded_delivery: true });
      if (command === "owner_startup_identity")
        return Promise.resolve({
          ...scope,
          startup_id: "installed",
          phase: "ready",
        });
      if (command === "owner_reception_page") {
        resets.push(input.reset as boolean);
        if (resets.length === 2)
          return Promise.reject(
            new Error("reply lost after native reservation"),
          );
        return Promise.resolve({
          scope,
          token: `page-${resets.length}`,
          after: cursor,
          next: cursor,
          through: cursor,
          complete: true,
          receipts: [],
        });
      }
      if (command === "owner_reception_ack") return Promise.resolve(false);
      return Promise.resolve([]);
    },
  );
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    captured.current?.onReceptionWake(scope);
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(1000);
    expect(resets).toEqual([true, false, true]);
  } finally {
    stop();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("finishes identity boot while a background coverage read remains pending", async () => {
  vi.useFakeTimers();
  let finish!: (rows: unknown[]) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "owner_account_history")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(true);
    expect(useChat.getState().historyScanBusy).toBe(true);
    expect(useChat.getState().bootBusy).toBe(false);
  } finally {
    stop();
    finish?.([]);
    vi.useRealTimers();
  }
});

it("coalesces roster invalidations and preserves readiness after an older failure", async () => {
  let reject!: (e: Error) => void;
  let count = 0;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity") {
      if (++count === 1)
        return new Promise((_, r) => {
          reject = r;
        });
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    }
    return Promise.resolve([]);
  });
  const old = useChat.getState().refreshRoster();
  const next = useChat.getState().refreshRoster();
  reject(new Error("late identity failure"));
  await Promise.all([old, next]);
  expect(useChat.getState().ready).toBe(true);
});

it.each(["generation", "pending"] as const)(
  "rejects a held roster snapshot after %s invalidation",
  async (kind) => {
    let entered!: () => void;
    const firstRead = new Promise<void>((resolve) => {
      entered = resolve;
    });
    let release!: (rows: unknown[]) => void;
    const held = new Promise<unknown[]>((resolve) => {
      release = resolve;
    });
    let reads = 0;
    controlCommands((command) => {
      if (command !== "list_peers") return undefined;
      if (++reads === 1) {
        entered();
        return held;
      }
      return [{ user_id: "peer", name: "Fresh" }];
    });
    const observed: string[] = [];
    const stop = useChat.subscribe((state) => {
      observed.push(...state.peers.map((peer) => peer.name));
    });
    try {
      const first = useChat.getState().refreshRoster();
      await firstRead;
      if (kind === "generation") {
        useChat.setState((state) => ({
          rosterRequest: state.rosterRequest + 1,
        }));
      } else {
        void useChat.getState().refreshRoster();
      }
      release([{ user_id: "peer", name: "Stale" }]);
      await first;
      expect(observed).not.toContain("Stale");
      expect(reads).toBe(kind === "pending" ? 2 : 1);
      if (kind === "pending")
        expect(useChat.getState().peers[0].name).toBe("Fresh");
    } finally {
      stop();
    }
  },
);

it("refreshes imported history when the runtime projection changes", async () => {
  let revision = 1;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
      });
    if (command === "owner_account_history")
      return Promise.resolve([
        {
          id: "synced",
          from_me: true,
          text: "from my other device",
          who: "me",
          wall_clock: 1,
        },
      ]);
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "account", id: "friend", name: "Friend" },
  });
  await useChat.getState().refreshRoster();
  revision = 2;
  await useChat.getState().refreshRoster();
  expect(useChat.getState().messages["account:friend"]?.[0]?.id).toBe("synced");
  const calls = invoke.mock.calls.filter(
    ([name]) => name === "owner_account_history",
  ).length;
  await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.filter(([name]) => name === "owner_account_history"),
  ).toHaveLength(calls);
});

it("retries an imported-history refresh after history is temporarily unavailable", async () => {
  let historyCalls = 0;
  invoke.mockImplementation((command: string, args?: { account?: string }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 7,
      });
    if (command === "owner_account_history" && args?.account === "friend") {
      if (++historyCalls === 1)
        return Promise.reject(new Error("temporarily unavailable"));
      return Promise.resolve([
        { id: "synced", from_me: true, text: "note", who: "me", wall_clock: 1 },
      ]);
    }
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "account", id: "friend", name: "Friend" },
  });
  await useChat.getState().refreshRoster();
  await useChat.getState().refreshRoster();
  expect(useChat.getState().messages["account:friend"]?.[0]?.id).toBe("synced");
  expect(historyCalls).toBe(2);
});

it("ignores an old owner's history revision response", async () => {
  let finish!: (value: unknown) => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : Promise.resolve([]),
  );
  useChat.setState({
    active: { kind: "account", id: "friend", name: "Friend" },
  });
  const refreshing = useChat.getState().refreshRoster();
  useAuth.setState((state) => ({ generation: state.generation + 1 }));
  finish({
    owner: "host",
    device_id: "me",
    account_id: "myacct",
    history_revision: 9,
  });
  await refreshing;
  expect(useChat.getState().historyRevision).toBeNull();
  expect(
    invoke.mock.calls.some(([command]) => command === "owner_account_history"),
  ).toBe(false);
});

it("keeps unchanged discovery snapshots referentially stable", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve([
        {
          user_id: "peer",
          account_id: "account",
          name: "Alice",
          addr: "192.168.1.2:47474",
          post_office: false,
        },
      ]).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    if (command === "list_accounts")
      return Promise.resolve([
        { account_id: "account", device_count: 1, names: ["Alice"] },
      ]);
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  const first = useChat.getState();
  await useChat.getState().refreshRoster();
  const second = useChat.getState();
  expect(second.peers).toBe(first.peers);
  expect(second.accounts).toBe(first.accounts);
  expect(second.channels).toBe(first.channels);
});

it("refreshes channel member snapshots for group avatars", async () => {
  const members = [{ user_id: "peer", name: "Alice", account_id: "account" }];
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_channels")
      return Promise.resolve([
        { channel_id: "team", name: "Team", owner: "me", member_count: 1 },
      ]);
    if (command === "channel_members")
      return Promise.resolve({ owner: "me", members });
    return Promise.resolve([]);
  });

  await useChat.getState().refreshRoster();
  expect(useChat.getState().channelMembersById.team).toEqual(members);
  const first = useChat.getState().channelMembersById;
  await useChat.getState().refreshRoster();
  expect(useChat.getState().channelMembersById).toBe(first);
});

it("defers hidden roster repair of group members while preserving explicit refresh", async () => {
  vi.stubGlobal("document", { visibilityState: "hidden" });
  invoke.mockImplementation(async (command: string) => {
    if (command === "owner_node_identity")
      return { owner: "host", device_id: "me", account_id: "myacct" };
    if (command === "list_channels")
      return [
        { channel_id: "team", name: "Team", owner: "me", member_count: 1 },
      ];
    if (command === "channel_members")
      return { owner: "me", members: [{ user_id: "peer", name: "Alice" }] };
    return [];
  });
  try {
    await useChat.getState().refreshRoster();
    expect(
      invoke.mock.calls.some(([command]) => command === "list_accounts"),
    ).toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "channel_members"),
    ).toBe(false);
    await useChat.getState().refreshChannels("team");
    expect(useChat.getState().channelMembersById.team).toEqual([
      { user_id: "peer", name: "Alice" },
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("reports a failed member removal to the dialog", async () => {
  invoke.mockImplementation((command: string) =>
    command === "owner_new_account_group_operation_id"
      ? Promise.resolve("control-op")
      : Promise.reject({ kind: "authorization", message: "not permitted" }),
  );
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    members: [{ user_id: "peer", account_id: "peer-account", name: "Alice" }],
  });
  const outcome = await useChat.getState().removeMember("peer");
  expect(outcome.kind).toBe("not_admitted");
  expect("error" in outcome && outcome.error).toMatchObject({
    message: "not permitted",
  });
});

it("updates the open channel owner after transfer", async () => {
  controlCommands((command) =>
    command === "channel_members"
      ? {
          owner: "peer",
          members: [
            { user_id: "peer", account_id: "peer-account", name: "Alice" },
          ],
        }
      : undefined,
  );
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    channelOwner: "me",
    members: [{ user_id: "peer", account_id: "peer-account", name: "Alice" }],
  });
  expect(
    (await useChat.getState().transferChannelOwner("peer-account")).kind,
  ).toBe("committed");
  expect(useChat.getState().channelOwner).toBe("peer");
  expect(invoke).toHaveBeenCalledWith("owner_submit_account_group_control", {
    owner: "host",
    expectedAccount: "myacct",
    operationId: "control-op",
    channelId: "team",
    operation: {
      kind: "transfer_ownership",
      target_account_id: "peer-account",
    },
  });
});

it("closes the active channel after a successful leave", async () => {
  controlCommands();
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    unread: { "channel:team": 2 },
  });
  expect((await useChat.getState().leaveChannel()).kind).toBe("committed");
  expect(useChat.getState().active).toBeNull();
  expect(useChat.getState().unread["channel:team"]).toBeUndefined();
});

it("does not clear another channel's members when a leave finishes late", async () => {
  let finish!: (value: AccountGroupOperationStatus) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_new_account_group_operation_id")
      return Promise.resolve("leave-op");
    if (command === "owner_submit_account_group_control")
      return new Promise((resolve) => {
        finish = resolve;
      });
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "channel", id: "first", name: "First" },
    members: [{ user_id: "first-member", name: "First member" }],
    channelOwner: "first-owner",
    unread: { "channel:first": 2 },
  });
  const leaving = useChat.getState().leaveChannel();
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  useChat.setState({
    active: { kind: "channel", id: "second", name: "Second" },
    members: [{ user_id: "second-member", name: "Second member" }],
    channelOwner: "second-owner",
  });
  finish(
    committedGroupMessage(
      "leave-op",
      "first",
      "control-event",
      "leave_account",
    ),
  );
  expect((await leaving).kind).toBe("committed");
  expect(useChat.getState().active?.id).toBe("second");
  expect(useChat.getState().members[0]?.user_id).toBe("second-member");
  expect(useChat.getState().channelOwner).toBe("second-owner");
  expect(useChat.getState().unread["channel:first"]).toBeUndefined();
});

it("refreshes a pending invitation after acceptance", async () => {
  controlCommands((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_channels")
      return Promise.resolve([
        {
          channel_id: "team",
          name: "Team",
          member_count: 2,
          owner: "peer",
          pending_invite: false,
        },
      ]);
    if (command === "channel_members")
      return Promise.resolve({
        owner: "peer",
        members: [{ user_id: "me", name: "tester", pending: false }],
      });
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    channels: [
      {
        channel_id: "team",
        name: "Team",
        member_count: 2,
        owner: "peer",
        pending_invite: true,
      },
    ],
    members: [{ user_id: "me", name: "tester", pending: true }],
    channelOwner: "peer",
  });
  expect((await useChat.getState().acceptChannelInvite()).kind).toBe(
    "committed",
  );
  expect(invoke).toHaveBeenCalledWith(
    "owner_submit_account_group_control",
    expect.objectContaining({
      channelId: "team",
      operation: { kind: "accept_invitation" },
    }),
  );
  expect(useChat.getState().channels[0]?.pending_invite).toBe(false);
  expect(useChat.getState().members[0]?.pending).toBe(false);
});

it("shows a newly discovered peer on the next two-second roster poll", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  try {
    let discovered = false;
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (command === "list_peers" || command === "owner_roster_observation")
        return Promise.resolve(
          discovered
            ? [
                {
                  user_id: "peer",
                  account_id: "account",
                  name: "Alice",
                  addr: "192.168.1.2:47474",
                  post_office: false,
                },
              ]
            : [],
        ).then((peers) =>
          command === "owner_roster_observation"
            ? {
                peers,
                people: {},
                identity: {
                  owner: "host",
                  device_id: "me",
                  account_id: "myacct",
                  ...(useChat.getState().deliveryRuntime
                    ? { runtime_id: useChat.getState().deliveryRuntime }
                    : {}),
                },
              }
            : peers,
        );
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().peers).toEqual([]);
    discovered = true;
    await vi.advanceTimersByTimeAsync(2000);
    expect(useChat.getState().peers).toHaveLength(1);
  } finally {
    stop?.();
    vi.useRealTimers();
  }
});

it("bounds stalled startup reads to thirty seconds and allows retry without restart", async () => {
  vi.useFakeTimers();
  const pending: (() => void)[] = [];
  let stop: (() => void) | undefined;
  try {
    let available = false;
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity") {
        const identity = {
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        };
        return available
          ? Promise.resolve(identity)
          : new Promise((resolve) => pending.push(() => resolve(identity)));
      }
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(useChat.getState().bootFailed).toBe(true);
    expect(useChat.getState().bootBusy).toBe(false);
    available = true;
    pending.forEach((finish) => finish());
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(false);
    useChat.getState().retryBoot();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(true);
    expect(useChat.getState().bootFailed).toBe(false);
  } finally {
    stop?.();
    pending.forEach((finish) => finish());
    vi.useRealTimers();
  }
});

it("recovers a failed startup automatically without restart or a false starting state", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  let available = false;
  try {
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return available
          ? Promise.resolve({
              owner: "host",
              device_id: "me",
              account_id: "myacct",
            })
          : Promise.reject(new Error("node unavailable"));
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(30_100);
    expect(useChat.getState().bootFailed).toBe(true);
    const attempts = () =>
      invoke.mock.calls.filter(([command]) => command === "owner_node_identity")
        .length;
    const failedAttempts = attempts();
    await vi.advanceTimersByTimeAsync(12_000);
    expect(attempts()).toBeGreaterThan(failedAttempts);
    expect(attempts() - failedAttempts).toBeLessThanOrEqual(2);
    expect(useChat.getState().bootFailed).toBe(true);
    expect(useChat.getState().ready).toBe(false);
    available = true;
    await vi.advanceTimersByTimeAsync(12_000);
    expect(useChat.getState().ready).toBe(true);
    expect(useChat.getState().bootFailed).toBe(false);
  } finally {
    stop?.();
    vi.useRealTimers();
  }
});

it.each(["deadline", "admission", "persistent", "logout", "denied"] as const)(
  "bounds running identity recovery without dropping a verified session on one miss (%s)",
  async (scenario) => {
    vi.useFakeTimers();
    const identity = {
      owner: "host",
      device_id: "me",
      account_id: "myacct",
      supports_push_state: true,
    };
    let reads = 0;
    let testing = false;
    let finish: (() => void) | undefined;
    invoke.mockImplementation(async (command: string) => {
      if (command !== "owner_node_identity") return [];
      if (!testing) return identity;
      reads++;
      if (scenario === "denied")
        throw { kind: "authorization", message: "runtime admission timed out" };
      if (reads === 1 && scenario === "deadline")
        return new Promise((resolve) => {
          finish = () => resolve({ ...identity, device_id: "obsolete" });
        });
      if (reads === 1 || scenario === "persistent")
        throw { kind: "internal", message: "runtime admission timed out" };
      return identity;
    });
    const stop = useChat.getState().start();
    let lostReady = false;
    const unsubscribe = useChat.subscribe((state) => {
      if (!state.ready) lostReady = true;
    });
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().ready).toBe(true);
      lostReady = false;
      testing = true;
      const refresh = useChat.getState().refreshRoster();
      await vi.advanceTimersByTimeAsync(scenario === "deadline" ? 10_000 : 0);
      expect(lostReady).toBe(scenario === "denied");
      if (scenario === "logout") stop();
      await vi.advanceTimersByTimeAsync(500);
      await refresh;
      finish?.();
      await vi.advanceTimersByTimeAsync(0);
      expect(reads).toBe(["denied", "logout"].includes(scenario) ? 1 : 2);
      const healthy = ["deadline", "admission"].includes(scenario);
      expect(lostReady).toBe(!healthy);
      expect(useChat.getState().ready).toBe(healthy);
      if (healthy) expect(useChat.getState().myId).toBe("me");
    } finally {
      unsubscribe();
      if (scenario !== "logout") stop();
      finish?.();
      vi.useRealTimers();
    }
  },
);

it.each(["deadline", "wake", "focus"])(
  "repairs failed boot despite group churn via %s",
  async (trigger) => {
    vi.useFakeTimers();
    const host = new EventTarget();
    if (trigger === "focus") vi.stubGlobal("window", host);
    let available = false;
    let successfulReads = 0;
    const scope = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      runtime_id: "one",
    };
    invoke.mockImplementation(async (command: string) => {
      if (command === "owner_node_identity") {
        if (!available) throw new Error("unavailable");
        if (++successfulReads > 3) throw new Error("repeated boot");
        return { ...scope, supports_bounded_delivery: false };
      }
      return [];
    });
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(30_100);
      expect(useChat.getState().bootFailed).toBe(true);
      available = true;
      if (trigger === "focus") {
        host.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(0);
      } else if (trigger === "wake") {
        captured.current!.onReceptionWake({ ...scope, owner: "other" });
        await vi.advanceTimersByTimeAsync(0);
        expect(useChat.getState().ready).toBe(false);
        captured.current!.onReceptionWake(scope);
        await vi.advanceTimersByTimeAsync(0);
      } else {
        for (let i = 0; i < 10; i++) {
          await vi.advanceTimersByTimeAsync(1000);
          useChat.setState({ groupOperations: {} });
        }
      }
      expect(successfulReads).toBe(2);
      expect(useChat.getState().ready).toBe(true);
      expect(useChat.getState().installedRuntime).toBe("one");
      expect(useChat.getState().deliveryRuntime).toBeNull();
    } finally {
      stop();
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  },
);

it("recovers after a running node becomes unavailable for longer than the boot window", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  let available = true;
  try {
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return available
          ? Promise.resolve({
              owner: "host",
              device_id: "me",
              account_id: "myacct",
            })
          : Promise.reject(new Error("identity temporarily unavailable"));
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(true);
    available = false;
    await useChat.getState().refreshRoster();
    expect(useChat.getState().ready).toBe(false);
    await vi.advanceTimersByTimeAsync(34_000);
    expect(useChat.getState().bootFailed).toBe(true);
    available = true;
    await vi.advanceTimersByTimeAsync(12_000);
    expect(useChat.getState().ready).toBe(true);
    expect(useChat.getState().bootFailed).toBe(false);
    expect(useChat.getState().myAccountId).toBe("myacct");
  } finally {
    stop?.();
    vi.useRealTimers();
  }
});

it("ignores background recovery results and stops probing after logout", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  let finish: ((value: unknown) => void) | undefined;
  let recovering = false;
  try {
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return recovering
          ? new Promise((resolve) => {
              finish = resolve;
            })
          : Promise.reject(new Error("unavailable"));
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(30_100);
    recovering = true;
    await vi.advanceTimersByTimeAsync(12_000);
    expect(finish).toBeDefined();
    stop();
    const calls = invoke.mock.calls.length;
    finish!({ owner: "host", device_id: "old", account_id: "old-account" });
    await vi.advanceTimersByTimeAsync(30_000);
    expect(useChat.getState().ready).toBe(false);
    expect(useChat.getState().myId).not.toBe("old");
    expect(invoke.mock.calls).toHaveLength(calls);
  } finally {
    stop?.();
    vi.useRealTimers();
  }
});

it.each(["text", "sticker", "file"] as const)(
  "deleted early history ID cannot return through delayed %s enqueue completion",
  async (kind) => {
    let finish!: (id: unknown) => void;
    let historyCalls = 0;
    invoke.mockImplementation((command: string) => {
      if (command === `owner_enqueue_${kind}`)
        return new Promise((r) => {
          finish = r;
        });
      if (command === "owner_account_history") {
        if (++historyCalls === 1)
          return Promise.resolve([
            { id: "E", from_me: true, text: "same", who: "me", wall_clock: 1 },
          ]);
        return Promise.reject(new Error("hydration unavailable"));
      }
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending =
      kind === "text"
        ? useChat.getState().send("same", null)
        : kind === "sticker"
          ? useChat.getState().sendSticker("sticker", "same")
          : useChat.getState().sendFile("/tmp/same", false);
    await useChat.getState().reload();
    await useChat.getState().deleteMessage("E");
    finish(kind === "file" ? { id: "E", fileConv: "file" } : "E");
    await sending;
    expect(
      useChat.getState().messages["account:target"].some((m) => m.id === "E"),
    ).toBe(false);
    expect(useChat.getState().intents).toEqual({});
  },
);

const reset = () =>
  useChat.setState({
    ...emptyReception(),
    historyScanBusy: false,
    historyScanQueue: [],
    historyScanRevision: null,
    historyBaselines: [],
    historyFullBaselines: [],
    runEpoch: useChat.getState().runEpoch + 1,
    identityEpoch: 0,
    historyRevision: null,
    bootBusy: false,
    bootRequest: 0,
    startupId: null,
    installedRuntime: null,
    deliveryRuntime: null,
    intents: {},
    groupOperations: {},
    groupOperationIssue: undefined,
    deleted: {},
    statusBusy: false,
    historyRequests: {},
    historyLimits: {},
    activeRequest: 0,
    rosterRequest: 0,
    favoritesRequest: 0,
    loadingRequest: 0,
    loading: false,
    error: null,
    ready: true,
    myId: "me",
    myAccountId: "myacct",
    peers: [],
    accounts: [],
    channels: [],
    channelMembersById: {},
    channelOwner: "",
    active: null,
    messages: {},
    reactions: {},
    reactionRemainder: {},
    unread: {},
    members: [],
    incomingFiles: [],
    cacheOrder: [],
  });

for (const kind of ["text", "sticker", "file"] as const) {
  for (const pressure of ["cache", "scopes", "ids"] as const) {
    it(`keeps ${kind} deletion protection across ${pressure} capacity pressure`, async () => {
      const finishes: Array<(id: unknown) => void> = [];
      const histories: Record<string, unknown[]> = {};
      invoke.mockImplementation(
        (command: string, args: { account?: string; target?: string }) => {
          if (command === `owner_enqueue_${kind}`)
            return new Promise((resolve) => {
              finishes.push(resolve);
            });
          if (command === "owner_account_history")
            return Promise.resolve(histories[args.account!] ?? []);
          return Promise.resolve([]);
        },
      );
      const pending: Promise<void>[] = [];
      const scopes = pressure === "scopes" ? 51 : 1;
      for (let i = 0; i < scopes; i++) {
        const account = `protected-${i}`;
        await useChat
          .getState()
          .open({ kind: "account", id: account, name: account });
        pending.push(
          kind === "text"
            ? useChat.getState().send("same", null)
            : kind === "sticker"
              ? useChat.getState().sendSticker("sticker", "same")
              : useChat.getState().sendFile("/tmp/same", false),
        );
        histories[account] = [
          {
            id: `E-${i}`,
            from_me: true,
            text: "same",
            who: "me",
            wall_clock: 1,
          },
        ];
        await useChat.getState().reload();
        histories[account] = [];
        await useChat.getState().deleteMessage(`E-${i}`);
      }
      if (pressure === "cache")
        for (let i = 0; i < 51; i++)
          await useChat
            .getState()
            .open({ kind: "account", id: `other-${i}`, name: "Other" });
      if (pressure === "ids")
        for (let i = 0; i < 257; i++)
          await useChat.getState().deleteMessage(`other-${i}`);
      expect(
        Object.keys(useChat.getState().messages).length,
      ).toBeLessThanOrEqual(50);
      finishes.forEach((finish, i) =>
        finish(kind === "file" ? { id: `E-${i}`, fileConv: "file" } : `E-${i}`),
      );
      await Promise.all(pending);
      for (let i = 0; i < scopes; i++) {
        await useChat
          .getState()
          .open({ kind: "account", id: `protected-${i}`, name: "Protected" });
        expect(
          useChat
            .getState()
            .messages[`account:protected-${i}`].some((m) => m.id === `E-${i}`),
        ).toBe(false);
      }
      expect(useChat.getState().intents).toEqual({});
    });
  }
}

it("capacity fallback retains accepted ID through failed history and recovers on the owned ticker without reenqueue", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  try {
    let finish!: (id: string) => void;
    let history: unknown[] = [];
    let unavailable = false;
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (command === "owner_enqueue_text")
        return new Promise((resolve) => {
          finish = resolve;
        });
      if (command === "owner_account_history")
        return unavailable
          ? Promise.reject(new Error("history temporarily unavailable"))
          : Promise.resolve(history);
      return Promise.resolve([]);
    });
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(true);
    await useChat
      .getState()
      .open({ kind: "account", id: "target", name: "Target" });
    const sending = useChat.getState().send("legitimate", null);
    const clientId = Object.keys(useChat.getState().intents)[0];
    for (let i = 0; i < 257; i++)
      await useChat.getState().deleteMessage(`unrelated-${i}`);
    unavailable = true;
    finish("accepted");
    await sending;
    expect(useChat.getState().intents[clientId].message.id).toBe("accepted");
    expect(useChat.getState().intents[clientId].deletedIds).toHaveLength(256);
    expect(useChat.getState().messages["account:target"]).toEqual([]);
    await useChat.getState().retry(clientId);
    expect(
      invoke.mock.calls.filter(([command]) => command === "owner_enqueue_text"),
    ).toHaveLength(1);
    unavailable = false;
    history = [
      {
        id: "accepted",
        from_me: true,
        text: "legitimate",
        who: "me",
        wall_clock: 1,
      },
    ];
    await vi.advanceTimersByTimeAsync(4000);
    expect(useChat.getState().messages["account:target"][0]).toMatchObject({
      id: "accepted",
      clientId,
    });
    expect(useChat.getState().intents).toEqual({});
    expect(
      invoke.mock.calls.filter(([command]) => command === "owner_enqueue_text"),
    ).toHaveLength(1);
  } finally {
    stop?.();
    vi.useRealTimers();
  }
});

it("deletion after protection overflow settles only after successful empty owner history", async () => {
  let finish!: (id: string) => void;
  let unavailable = false;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_enqueue_text")
      return new Promise((resolve) => {
        finish = resolve;
      });
    if (command === "owner_account_history" && unavailable)
      return Promise.reject(new Error("history unavailable"));
    return Promise.resolve([]);
  });
  await useChat
    .getState()
    .open({ kind: "account", id: "target", name: "Target" });
  const sending = useChat.getState().send("same", null);
  const clientId = Object.keys(useChat.getState().intents)[0];
  for (let i = 0; i < 257; i++)
    await useChat.getState().deleteMessage(`other-${i}`);
  await useChat.getState().deleteMessage("E");
  expect(useChat.getState().intents[clientId].deletedIds?.includes("E")).toBe(
    false,
  );
  // Evict the ordinary scope tombstone; the capacity fallback must stand alone.
  for (let i = 0; i < 51; i++)
    await useChat
      .getState()
      .open({ kind: "account", id: `other-scope-${i}`, name: "Other" });
  unavailable = true;
  finish("E");
  await sending;
  await useChat
    .getState()
    .open({ kind: "account", id: "target", name: "Target" });
  expect(useChat.getState().intents[clientId].message.id).toBe("E");
  expect(useChat.getState().messages["account:target"] ?? []).toEqual([]);
  unavailable = false;
  await useChat.getState().refreshStatuses();
  expect(useChat.getState().intents).toEqual({});
  expect(useChat.getState().messages["account:target"]).toEqual([]);
  expect(
    invoke.mock.calls.filter(([command]) => command === "owner_enqueue_text"),
  ).toHaveLength(1);
});

it("preacceptance failure and retry retain exact deletion protection outside the LRU", async () => {
  let reject!: (e: Error) => void;
  let attempts = 0;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_enqueue_text")
      return ++attempts === 1
        ? new Promise((_, r) => {
            reject = r;
          })
        : Promise.resolve("E");
    return Promise.resolve([]);
  });
  await useChat
    .getState()
    .open({ kind: "account", id: "target", name: "Target" });
  const sending = useChat.getState().send("same", null);
  const clientId = Object.keys(useChat.getState().intents)[0];
  await useChat.getState().deleteMessage("E");
  reject(new Error("not accepted"));
  await sending;
  expect(useChat.getState().intents[clientId].message.failed).toBe(true);
  expect(useChat.getState().intents[clientId].deletedIds).toEqual(["E"]);
  for (let i = 0; i < 51; i++)
    await useChat
      .getState()
      .open({ kind: "account", id: `other-${i}`, name: "Other" });
  await useChat
    .getState()
    .open({ kind: "account", id: "target", name: "Target" });
  await useChat.getState().retry(clientId);
  expect(useChat.getState().messages["account:target"]).toEqual([]);
  expect(useChat.getState().intents).toEqual({});
  expect(attempts).toBe(2);
});

beforeEach(() => {
  invoke.mockReset();
  useAvatars.getState().setOwner(null);
  useAvatars.getState().setOwner("host");
  useTransfers.getState().reset();
  useAuth.setState({
    user: { id: "host", username: "alice", display_name: "Alice" },
    generation: 0,
    operation: 0,
    loading: false,
    error: null,
  });
  reset();
});

it("dissolves only the selected channel and refreshes its roster", async () => {
  useChat.setState({
    channels: [
      { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
      { channel_id: "other", name: "Other", owner: "me", member_count: 2 },
    ],
  });
  controlCommands((command: string) => {
    if (command === "list_channels")
      return Promise.resolve([
        {
          channel_id: "team",
          name: "Team",
          owner: "me",
          member_count: 2,
          dissolved: true,
        },
        { channel_id: "other", name: "Other", owner: "me", member_count: 2 },
      ]);
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    return Promise.resolve([]);
  });

  expect((await useChat.getState().dissolveChannel("team")).kind).toBe(
    "committed",
  );
  expect(invoke).toHaveBeenCalledWith(
    "owner_submit_account_group_control",
    expect.objectContaining({
      channelId: "team",
      operation: { kind: "dissolve" },
    }),
  );
  expect(
    useChat.getState().channels.map((channel) => channel.dissolved),
  ).toEqual([true, undefined]);
  expect(invoke).toHaveBeenCalledWith("list_channels");
});

it("keeps a channel writable when dissolution is rejected", async () => {
  useChat.setState({
    channels: [
      { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
    ],
  });
  invoke.mockRejectedValue(new Error("owner only"));

  const outcome = await useChat.getState().dissolveChannel("team");
  expect(outcome.kind).toBe("not_admitted");
  expect(useChat.getState().channels[0].dissolved).toBeUndefined();
  expect("error" in outcome && outcome.error).toMatchObject({
    message: "owner only",
  });
});

it("does not send dissolution without a signed-in owner", async () => {
  useAuth.setState({ user: null });

  expect((await useChat.getState().dissolveChannel("team")).kind).toBe("stale");
  expect(invoke).not.toHaveBeenCalled();
});

it("does not update a replacement account after dissolution completes", async () => {
  let finish!: (value: AccountGroupOperationStatus) => void;
  invoke.mockImplementation((command: string) =>
    command === "owner_new_account_group_operation_id"
      ? Promise.resolve("dissolve-op")
      : command === "owner_submit_account_group_control"
        ? new Promise<AccountGroupOperationStatus>((resolve) => {
            finish = resolve;
          })
        : Promise.resolve([]),
  );
  useChat.setState({
    channels: [
      { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
    ],
  });

  const pending = useChat.getState().dissolveChannel("team");
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  useAuth.setState({
    user: { id: "replacement", username: "bob", display_name: "Bob" },
  });
  finish(
    committedGroupMessage("dissolve-op", "team", "control-event", "dissolve"),
  );

  expect((await pending).kind).toBe("stale");
  expect(useChat.getState().channels[0].dissolved).toBeUndefined();
  expect(invoke).not.toHaveBeenCalledWith("list_channels");
});

it("persists contact pins and aliases under the signed-in owner", async () => {
  invoke.mockImplementation((command: string) =>
    command === "get_favorites" ? Promise.resolve([]) : Promise.resolve(),
  );
  await useChat.getState().togglePinned("peer", true);
  expect(invoke).toHaveBeenCalledWith("set_favorite", {
    owner: "host",
    id: "peer",
    pinned: true,
  });
  await useChat.getState().setAlias("peer", " Friend ");
  expect(invoke).toHaveBeenCalledWith("set_alias", {
    owner: "host",
    id: "peer",
    alias: "Friend",
  });
  await useChat.getState().setChannelHidden("team", true);
  expect(invoke).toHaveBeenCalledWith("set_channel_hidden", {
    owner: "host",
    id: "team",
    hidden: true,
  });
});

it("projects recipient-confirmed upload progress onto only the matching outgoing file", async () => {
  let delivered = false;
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "owner_delivery_statuses")
      return Promise.resolve([
        {
          id: "file-id",
          status: delivered ? "delivered" : "awaiting",
          file_progress: { done: 3, total: 8, delivered },
        },
      ]);
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
    messages: {
      "account:target": [
        {
          id: "file-id",
          fromMe: true,
          who: "me",
          text: "",
          replyTo: null,
          wallClock: 1,
          file: {
            name: "large.bin",
            fileConv: "fc",
            size: 8,
            mime: "application/octet-stream",
            media: false,
          },
        },
        {
          id: "other-id",
          fromMe: true,
          who: "me",
          text: "",
          replyTo: null,
          wallClock: 2,
        },
      ],
    },
  });
  await useChat.getState().refreshStatuses();
  expect(useTransfers.getState().transfers["file-id"]).toMatchObject({
    direction: "send",
    done: 3,
    total: 8,
  });
  expect(useTransfers.getState().transfers["other-id"]).toBeUndefined();
  delivered = true;
  await useChat.getState().refreshStatuses();
  expect(useTransfers.getState().transfers["file-id"]?.delivered).toBe(true);
});

it("projects channel custody without treating member copies as delivery", async () => {
  invoke.mockImplementation((cmd: string, args: unknown) => {
    if (cmd === "channel_custody_statuses") {
      expect(args).toEqual({ channelId: "team", ids: ["own-id"] });
      return Promise.resolve([{ id: "own-id", replicas: 2 }]);
    }
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    messages: {
      "channel:team": [
        {
          id: "own-id",
          fromMe: true,
          who: "me",
          text: "hello",
          replyTo: null,
          wallClock: 1,
        },
        {
          id: "other-id",
          fromMe: false,
          who: "peer",
          text: "hi",
          replyTo: null,
          wallClock: 2,
        },
      ],
    },
  });
  await useChat.getState().refreshStatuses();
  const [own, incoming] = useChat.getState().messages["channel:team"];
  expect(own.replicas).toBe(2);
  expect(own.delivery).toBeUndefined();
  expect(incoming.replicas).toBeUndefined();
});

describe("convKey", () => {
  it("namespaces by kind + id", () => {
    expect(convKey({ kind: "account", id: "a1", name: "x" })).toBe(
      "account:a1",
    );
    expect(convKey({ kind: "channel", id: "c1", name: "y" })).toBe(
      "channel:c1",
    );
  });
});

describe("open", () => {
  it("latest channel navigation owns member results", async () => {
    const finish: Record<string, (info: unknown) => void> = {};
    invoke.mockImplementation((cmd: string, args: unknown) =>
      cmd === "channel_members"
        ? new Promise((resolve) => {
            finish[(args as { channelId: string }).channelId] = resolve;
          })
        : Promise.resolve([]),
    );
    const first = useChat
      .getState()
      .open({ kind: "channel", id: "first", name: "First" });
    await vi.waitFor(() => expect(finish.first).toBeDefined());
    const second = useChat
      .getState()
      .open({ kind: "channel", id: "second", name: "Second" });
    await vi.waitFor(() => expect(finish.second).toBeDefined());
    finish.second({
      owner: "second-owner",
      members: [{ user_id: "second-member", name: "Second" }],
    });
    await second;
    finish.first({
      owner: "first-owner",
      members: [{ user_id: "first-member", name: "First" }],
    });
    await first;
    expect(useChat.getState().channelOwner).toBe("second-owner");
    expect(useChat.getState().members[0].user_id).toBe("second-member");
  });

  it("does not apply an earlier history response over a later reload", async () => {
    const finishes: Array<(items: unknown[]) => void> = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_account_history" || cmd === "owner_account_history")
        return new Promise((resolve) => {
          finishes.push(resolve);
        });
      return Promise.resolve([]);
    });
    useChat.setState({ active: { kind: "account", id: "a1", name: "A" } });
    const first = useChat.getState().reload();
    const second = useChat.getState().reload();
    finishes[1]([
      { id: "new", from_me: false, text: "new", who: "peer", wall_clock: 2 },
    ]);
    await second;
    finishes[0]([
      { id: "old", from_me: false, text: "old", who: "peer", wall_clock: 1 },
    ]);
    await first;
    expect(useChat.getState().messages["account:a1"][0].id).toBe("new");
  });

  it("loads history + reactions, clears unread, sets active", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_account_history")
        return Promise.resolve([
          {
            id: "e1",
            from_me: false,
            who: "alice",
            text: "hello",
            wall_clock: 1000,
            reply_to: null,
          },
        ]);
      if (cmd === "account_reactions") return Promise.resolve([]);
      return Promise.resolve(undefined);
    });
    useChat.setState({ unread: { "account:a1": 3 } });
    vi.stubGlobal("document", {
      visibilityState: "visible",
      hasFocus: () => true,
    });
    try {
      await useChat.getState().open({ kind: "account", id: "a1", name: "A" });
      const s = useChat.getState();
      expect(s.active).toEqual({ kind: "account", id: "a1", name: "A" });
      expect(s.messages["account:a1"]).toHaveLength(1);
      expect(s.messages["account:a1"][0].text).toBe("hello");
      expect(s.unread["account:a1"]).toBe(0);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("conversation cache LRU", () => {
  it("evicts the least-recently-opened caches beyond the cap, never the active one", async () => {
    // Every open() resolves empty history/reactions; the cache entry is the (empty) array.
    invoke.mockResolvedValue([]);
    // Open 60 distinct conversations (cap is 50).
    for (let i = 0; i < 60; i++) {
      await useChat
        .getState()
        .open({ kind: "account", id: `a${i}`, name: "x" });
    }
    const s = useChat.getState();
    // At most 50 cached message arrays remain.
    expect(Object.keys(s.messages).length).toBeLessThanOrEqual(50);
    expect(Object.keys(s.reactions).length).toBeLessThanOrEqual(50);
    expect(s.cacheOrder.length).toBeLessThanOrEqual(50);
    // The most-recently-opened (active) is retained; the oldest are evicted.
    expect(s.messages["account:a59"]).toBeDefined();
    expect(s.messages["account:a0"]).toBeUndefined();
    expect(s.messages["account:a9"]).toBeUndefined();
    // The active conversation key matches the last opened.
    expect(convKey(s.active!)).toBe("account:a59");
  });

  it("repopulates an evicted conversation when reopened", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_account_history")
        return Promise.resolve([
          {
            id: "e1",
            from_me: false,
            who: "alice",
            text: "back",
            wall_clock: 1,
            reply_to: null,
          },
        ]);
      return Promise.resolve([]);
    });
    for (let i = 0; i < 60; i++) {
      await useChat
        .getState()
        .open({ kind: "account", id: `a${i}`, name: "x" });
    }
    expect(useChat.getState().messages["account:a0"]).toBeUndefined();
    await useChat.getState().open({ kind: "account", id: "a0", name: "x" });
    expect(useChat.getState().messages["account:a0"]).toHaveLength(1);
    expect(useChat.getState().messages["account:a0"][0].text).toBe("back");
  });

  it("evicts inactive message payloads before reaching the conversation count limit", async () => {
    const text = "x".repeat(3 * 1024 * 1024);
    invoke.mockImplementation((cmd: string) =>
      Promise.resolve(
        cmd === "owner_account_history"
          ? [
              {
                id: "retained-message",
                from_me: false,
                who: "alice",
                text,
                wall_clock: 1,
                reply_to: null,
              },
            ]
          : [],
      ),
    );
    for (const id of ["first", "second", "active"]) {
      await useChat.getState().open({ kind: "account", id, name: id });
    }
    const { messages, cacheOrder } = useChat.getState();
    expect(cacheOrder).toEqual(["account:second", "account:active"]);
    expect(messages["account:first"]).toBeUndefined();
    expect(messages["account:second"][0].text).toBe(text);
    expect(messages["account:active"][0].text).toBe(text);
  });

  it("keeps unread counts while evicting cached conversation state", async () => {
    invoke.mockResolvedValue([]);
    await useChat.getState().open({ kind: "account", id: "a0", name: "x" });
    useChat.setState({ unread: { "account:a0": 4 } });
    for (let i = 1; i < 60; i++) {
      await useChat
        .getState()
        .open({ kind: "account", id: `a${i}`, name: "x" });
    }
    const state = useChat.getState();
    expect(state.messages["account:a0"]).toBeUndefined();
    expect(state.unread["account:a0"]).toBe(4);
  });
});

describe("send", () => {
  it("refuses a full optimistic queue synchronously so the composer can retain its draft", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? new Promise(() => {})
        : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      ready: true,
    });
    expect(useChat.getState().admitText("first", null)).toBe(true);
    const existing = Object.values(useChat.getState().intents)[0];
    const full = Object.fromEntries(
      Array.from({ length: SEND_INTENT_CAP }, (_, i) => [
        `full-${i}`,
        existing,
      ]),
    );
    useChat.setState({ intents: full });
    await expect(
      useChat
        .getState()
        .sendFile("/tmp/clip.mov", true, undefined, undefined, undefined, {}),
    ).rejects.toThrow("Attachment was not queued");
    await useChat.getState().sendFile("/tmp/clip.mov", true);
    expect(
      invoke.mock.calls.some(([cmd]) => cmd === "owner_enqueue_file"),
    ).toBe(false);
    expect(useChat.getState().admitText("keep this draft", null)).toBe(false);
    expect(useChat.getState().messages["account:target"]).toHaveLength(1);
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "owner_enqueue_text"),
    ).toHaveLength(1);
  });

  it("file retry uses its captured path and navigation cannot retarget completion", async () => {
    let failed = true;
    let finish!: (result: { id: string; fileConv: string }) => void;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_file")
        return failed
          ? Promise.reject("disk full")
          : new Promise((resolve) => {
              finish = resolve;
            });
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "original", name: "Original" },
    });
    await useChat.getState().sendFile("C:\\files\\original.bin", false);
    const client = useChat.getState().messages["account:original"][0].clientId!;
    failed = false;
    const retry = useChat.getState().retry(client);
    useChat.getState().dismissFailedSend(client);
    expect(useChat.getState().intents[client]).toBeDefined();
    await useChat
      .getState()
      .open({ kind: "account", id: "other", name: "Other" });
    finish({ id: "file-original", fileConv: "file-conv" });
    await retry;
    expect(useChat.getState().messages["account:other"]).toEqual([]);
    expect(useChat.getState().messages["account:original"][0]).toMatchObject({
      id: "file-original",
      clientId: client,
      file: { name: "original.bin", fileConv: "file-conv" },
    });
    expect(
      invoke.mock.calls
        .filter(([cmd]) => cmd === "owner_enqueue_file")
        .every(
          ([, args]) =>
            (args as { account: string; path: string }).account ===
              "original" &&
            (args as { path: string }).path === "C:\\files\\original.bin",
        ),
    ).toBe(true);
  });

  it("old status finally cannot clear a new run's serial poll ownership", async () => {
    const finishes: Array<(rows: unknown[]) => void> = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (cmd === "owner_delivery_statuses")
        return new Promise((resolve) => {
          finishes.push(resolve);
        });
      return Promise.resolve([]);
    });
    const row = {
      id: "event",
      fromMe: true,
      who: "me",
      text: "text",
      wallClock: 1,
      replyTo: null,
    };
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      messages: { "account:target": [row] },
    });
    const old = useChat.getState().refreshStatuses();
    useAuth.setState((s) => ({ generation: s.generation + 1 }));
    const stop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      messages: { "account:target": [row] },
    });
    const current = useChat.getState().refreshStatuses();
    finishes[0]([{ id: "event", status: "delivered" }]);
    await old;
    expect(useChat.getState().statusBusy).toBe(true);
    expect(
      useChat.getState().messages["account:target"][0].delivery,
    ).toBeUndefined();
    finishes[1]([{ id: "event", status: "awaiting" }]);
    await current;
    expect(useChat.getState().statusBusy).toBe(false);
    expect(useChat.getState().messages["account:target"][0].delivery).toBe(
      "awaiting",
    );
    stop();
  });

  it("channel acceptance settles only the exact matching local placeholder", async () => {
    const finish: Array<(eventId: string) => void> = [];
    let minted = 0;
    invoke.mockImplementation((cmd: string, args: { operationId?: string }) => {
      if (cmd === "owner_new_account_group_operation_id")
        return Promise.resolve(`operation-${++minted}`);
      if (cmd === "owner_submit_account_group_text")
        return new Promise<AccountGroupOperationStatus>((resolve) => {
          finish.push((eventId) =>
            resolve(committedGroupMessage(args.operationId!, "group", eventId)),
          );
        });
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    const first = useChat.getState().send("same", null);
    const second = useChat.getState().send("same", null);
    const remaining = useChat.getState().messages["channel:group"][1].clientId;
    await vi.waitFor(() => expect(finish).toHaveLength(2));
    finish[0]("event-a");
    await first;
    expect(useChat.getState().messages["channel:group"]).toHaveLength(2);
    expect(useChat.getState().messages["channel:group"][0]).toMatchObject({
      id: "event-a",
      pending: false,
    });
    expect(useChat.getState().messages["channel:group"][1]).toMatchObject({
      clientId: remaining,
      pending: true,
    });
    finish[1]("event-b");
    await second;
    expect(
      useChat.getState().messages["channel:group"].map((m) => m.id),
    ).toEqual(["event-a", "event-b"]);
    expect(
      useChat.getState().messages["channel:group"].every((m) => !m.pending),
    ).toBe(true);
  });

  it("sticker retry retains its typed payload and local identity before acceptance only", async () => {
    let reject = true;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_sticker")
        return reject
          ? Promise.reject({
              kind: "invalid-input",
              message: "transport frame too large",
            })
          : Promise.resolve("sticker-id");
      if (cmd === "owner_delivery_statuses")
        return Promise.resolve([{ id: "sticker-id", status: "awaiting" }]);
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    await useChat.getState().sendSticker("sticker-pack:item", "🙂");
    const failed = useChat.getState().messages["account:target"][0];
    expect(failed.failReason).toBe("invalid-input"); // Not keyword transport -> relay.
    reject = false;
    await useChat.getState().retry(failed.clientId!);
    expect(useChat.getState().messages["account:target"][0]).toMatchObject({
      clientId: failed.clientId,
      id: "sticker-id",
      sticker: "sticker-pack:item",
      delivery: "awaiting",
    });
    expect(
      invoke.mock.calls
        .filter(([cmd]) => cmd === "owner_enqueue_sticker")
        .every(
          ([, args]) =>
            (args as { stickerId: string }).stickerId === "sticker-pack:item",
        ),
    ).toBe(true);
  });

  it("clear prevents a later accepted-ID completion from resurrecting its placeholder", async () => {
    let finish!: (id: string) => void;
    let history: unknown[] = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text")
        return new Promise((resolve) => {
          finish = resolve;
        });
      if (cmd === "owner_account_history") return Promise.resolve(history);
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending = useChat.getState().send("cleared", null);
    await useChat.getState().clearConversation();
    history = [
      {
        id: "late-id",
        from_me: true,
        who: "me",
        text: "cleared",
        wall_clock: 1,
      },
    ];
    finish("late-id");
    await sending;
    await useChat.getState().reload();
    expect(useChat.getState().messages["account:target"]).toEqual([]);
    expect(useChat.getState().intents).toEqual({});
  });

  it("reports a failed clear so its confirmation remains open", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "clear_conversation"
        ? Promise.reject(new Error("disk full"))
        : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    expect(await useChat.getState().clearConversation()).toBe(false);
    expect(useChat.getState().error).toContain("disk full");
  });

  it("own-account sparse absence never invents a clock and channel acceptance retains its exact ID", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? Promise.resolve("own-id")
        : cmd === "owner_new_account_group_operation_id"
          ? Promise.resolve("sticker-operation")
          : cmd === "owner_submit_account_group_sticker"
            ? Promise.resolve(
                committedGroupMessage(
                  "sticker-operation",
                  "group",
                  "channel-sticker",
                  "sticker",
                ),
              )
            : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "account", id: "myacct", name: "Own" },
    });
    await useChat.getState().send("self copy", null);
    expect(
      useChat.getState().messages["account:myacct"][0].delivery,
    ).toBeUndefined();
    await useChat
      .getState()
      .open({ kind: "channel", id: "group", name: "Group" });
    await useChat.getState().sendSticker("sticker", "🙂");
    expect(useChat.getState().messages["channel:group"][0]).toMatchObject({
      id: "channel-sticker",
      pending: false,
    });
    expect(Object.values(useChat.getState().intents)).toHaveLength(2);
  });

  it("keeps two same-content sends distinct across early history and reversed ID completions", async () => {
    const finishes: Array<(id: string) => void> = [];
    let history: unknown[] = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text")
        return new Promise((resolve) => {
          finishes.push(resolve);
        });
      if (cmd === "owner_account_history") return Promise.resolve(history);
      if (cmd === "owner_delivery_statuses")
        return Promise.resolve([
          { id: "second", status: "delivered" },
          { id: "first", status: "awaiting" },
        ]);
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const first = useChat.getState().send("same", null);
    const second = useChat.getState().send("same", null);
    const clients = useChat
      .getState()
      .messages["account:target"].map((m) => m.clientId);
    history = [
      { id: "second", from_me: true, text: "same", who: "me", wall_clock: 2 },
      { id: "first", from_me: true, text: "same", who: "me", wall_clock: 1 },
    ];
    await useChat.getState().reload();
    expect(useChat.getState().messages["account:target"]).toHaveLength(4); // Unknown IDs cannot be guessed by content.
    finishes[1]("second");
    await second;
    finishes[0]("first");
    await first;
    const rows = useChat.getState().messages["account:target"];
    expect(rows).toHaveLength(2);
    expect(rows.find((m) => m.id === "first")?.clientId).toBe(clients[0]);
    expect(rows.find((m) => m.id === "second")?.clientId).toBe(clients[1]);
    expect(rows.find((m) => m.id === "second")?.delivery).toBe("delivered");
  });

  it("returns staged ownership immediately on handoff and rejects a detached composer", async () => {
    const send = () =>
      useChat
        .getState()
        .sendFile("/tmp/clip.mp4", true, undefined, undefined, undefined, {});
    useChat.setState({ active: null });
    await expect(send()).rejects.toThrow("Attachment was not queued");
    await expect(
      useChat.getState().sendFile("/tmp/clip.mp4", true),
    ).resolves.toBeUndefined();
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_file"
        ? new Promise(() => {})
        : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    await send();
    expect(useChat.getState().messages["account:target"][0]).toMatchObject({
      pending: true,
      file: { media: true },
    });
  });

  it("sends a video without waiting for an image header read", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_file"
        ? new Promise(() => {})
        : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    void useChat.getState().sendFile("/tmp/clip.MP4", true);
    await vi.waitFor(() =>
      expect(
        invoke.mock.calls.some(([cmd]) => cmd === "owner_enqueue_file"),
      ).toBe(true),
    );
    expect(
      invoke.mock.calls.some(([cmd]) => cmd === "local_image_dimensions"),
    ).toBe(false);
    expect(useChat.getState().messages["account:target"][0].file?.media).toBe(
      true,
    );
  });

  it("reads source dimensions before publishing the first optimistic image row", async () => {
    let resolveDimensions!: (value: number[]) => void;
    const observed: unknown[] = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "local_image_dimensions")
        return new Promise((resolve) => {
          resolveDimensions = resolve;
        });
      if (cmd === "owner_enqueue_file") return new Promise(() => {});
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const unsubscribe = useChat.subscribe((state) => {
      const row = state.messages["account:target"]?.[0];
      if (row) observed.push(row.file?.imageDimensions);
    });
    void useChat.getState().sendFile("/tmp/photo.jpg", true);
    expect(observed).toEqual([]);
    resolveDimensions([10, 20]);
    await vi.waitFor(() => expect(observed.length).toBeGreaterThan(0));
    expect(
      observed.every((dimensions) => JSON.stringify(dimensions) === "[10,20]"),
    ).toBe(true);
    unsubscribe();
  });

  it("retires image preparation when its session is replaced", async () => {
    let resolveDimensions!: (value: number[]) => void;
    invoke.mockImplementation((cmd: string) =>
      cmd === "local_image_dimensions"
        ? new Promise((resolve) => {
            resolveDimensions = resolve;
          })
        : Promise.resolve([]),
    );
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending = useChat.getState().sendFile("/tmp/photo.jpg", true);
    useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 });
    resolveDimensions([10, 20]);
    await sending;
    expect(useChat.getState().messages["account:target"] ?? []).toEqual([]);
    expect(
      invoke.mock.calls.some(([cmd]) => cmd === "owner_enqueue_file"),
    ).toBe(false);
  });

  it.each([
    ["plainTcp", "visible"],
    ["encrypted", "visible"],
    ["encrypted", "hidden"],
  ] as const)(
    "retires the %s group file placeholder when automatic history wins the reload race (%s)",
    async (mode, visibilityState) => {
      const active = { kind: "channel", id: "group", name: "Group" } as const;
      useChat.setState({ active });
      const history: unknown[] = [];
      invoke.mockImplementation(async (cmd: string) => {
        if (cmd === "owner_new_account_group_operation_id") return "upload";
        if (cmd === "owner_submit_account_group_file")
          return committedGroupMessage("upload", active.id, "sent", "file");
        if (cmd === "channel_history") return history.slice();
        return [];
      });
      await useChat
        .getState()
        .sendFile("/tmp/example.mov", false, undefined, undefined, mode);
      const key = convKey(active);
      const clientId = useChat.getState().messages[key][0].clientId;
      expect(clientId).toBeTruthy();
      const card = (id: string) => ({
        id,
        from_me: true,
        who: "me",
        text: "",
        wall_clock: 1,
        file: {
          name: "example.mov",
          size: 123,
          mime: "video/quicktime",
          file_conv: id,
          transfer_mode: mode,
          media: false,
        },
      });
      if (visibilityState === "hidden") {
        vi.stubGlobal("document", { visibilityState });
        onTestFinished(() => {
          vi.unstubAllGlobals();
        });
      }
      const refresh = () =>
        visibilityState === "hidden"
          ? requestLiveHistory(useChat.setState, useChat.getState)
          : requestConversationReload(useChat.setState, useChat.getState);
      history.push(card("different"));
      await refresh();
      expect(useChat.getState().messages[key]).toHaveLength(2);
      history.push(card("sent"), card("later"));
      await refresh();
      const rows = useChat.getState().messages[key];
      expect(rows.map((row) => row.id)).toEqual(["different", "sent", "later"]);
      expect(rows[1]).toMatchObject({
        id: "sent",
        clientId,
        pending: false,
        metadataPending: false,
        file: { fileConv: "sent" },
      });
      expect(useChat.getState().intents[clientId!].message.id).toBe("sent");
      expect(
        invoke.mock.calls.filter(
          ([cmd]) => cmd === "owner_submit_account_group_file",
        ),
      ).toHaveLength(1);
    },
  );

  it("keeps one canonical group photo per send when the same image is sent twice", async () => {
    const active = { kind: "channel", id: "group", name: "Group" } as const;
    useChat.setState({ active });
    const key = convKey(active);
    const history: unknown[] = [];
    let count = 0;
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "local_image_dimensions") return [594, 556];
      if (cmd === "owner_new_account_group_operation_id") return "op" + ++count;
      if (cmd === "owner_submit_account_group_file")
        return committedGroupMessage(
          "op" + count,
          active.id,
          "event" + count,
          "file",
        );
      if (cmd === "channel_history") return history.slice();
      return [];
    });
    const send = () => useChat.getState().sendFile("/tmp/screenshot.png", true);
    await send();
    await send();
    const rows = () => useChat.getState().messages[key];
    const clients = rows().map((row) => row.clientId);
    expect(new Set(clients).size).toBe(2);
    const photo = (n: number) => ({
      id: "event" + n,
      from_me: true,
      who: "me",
      wall_clock: n,
      text: "",
      file: {
        file_conv: "content" + n,
        name: "screenshot.png",
        mime: "image/png",
        media: true,
        size: 54542,
      },
    });
    const refresh = () =>
      requestConversationReload(useChat.setState, useChat.getState);
    const visible: number[] = [];
    const stop = useChat.subscribe((state) =>
      visible.push(state.messages[key].length),
    );
    history.push(photo(2));
    await refresh();
    expect(rows().map((row) => row.clientId)).toEqual(clients);
    expect(rows()).toHaveLength(2);
    expect(rows().find((row) => row.id === "event2")?.clientId).toBe(
      clients[1],
    );
    history.unshift(photo(1));
    await refresh();
    await refresh();
    stop();
    expect(Math.max(...visible)).toBe(2);
    expect(rows()).toHaveLength(2);
    for (const n of [1, 2])
      expect(rows()[n - 1]).toMatchObject({
        id: "event" + n,
        clientId: clients[n - 1],
        pending: false,
        metadataPending: false,
        file: { media: true, fileConv: "content" + n },
      });
    expect(
      invoke.mock.calls.filter(
        ([cmd]) => cmd === "owner_submit_account_group_file",
      ),
    ).toHaveLength(2);
  });

  it("keeps the unconfirmed group upload distinct across repeated history reads until its event is known", async () => {
    const active = { kind: "channel", id: "group", name: "Group" } as const;
    const key = convKey(active);
    useChat.setState({ active });
    const status = committedGroupMessage("upload", active.id, "photo", "file");
    let release!: (value: typeof status) => void;
    const reply = new Promise<typeof status>((resolve) => {
      release = resolve;
    });
    let submitted!: () => void;
    const started = new Promise<void>((resolve) => {
      submitted = resolve;
    });
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "owner_new_account_group_operation_id") return "upload";
      if (cmd === "owner_submit_account_group_file") {
        submitted();
        return reply;
      }
      if (cmd === "owner_account_group_operation_status")
        throw new Error("status offline");
      if (cmd === "channel_history")
        return [
          {
            id: "photo",
            from_me: true,
            who: "me",
            text: "",
            wall_clock: 1,
            file: {
              name: "clip.mov",
              size: 123,
              mime: "video/quicktime",
              file_conv: "content",
            },
          },
        ];
      return [];
    });
    const sending = useChat.getState().sendFile("/tmp/clip.mov", false);
    await started;
    const clientId = useChat.getState().messages[key][0].clientId!;
    try {
      for (let i = 0; i < 2; i++) {
        await requestConversationReload(useChat.setState, useChat.getState);
        const rows = useChat.getState().messages[key];
        expect(rows.filter((row) => row.id === "photo")).toHaveLength(1);
        expect(rows.find((row) => row.clientId === clientId)).toMatchObject({
          pending: true,
          awaitingFileIdentity: true,
        });
        expect(useChat.getState().intents[clientId].message.id).toBeFalsy();
      }
    } finally {
      release(status);
      await sending;
    }
    await useChat.getState().reload();
    expect(useChat.getState().messages[key].map((row) => row.id)).toEqual([
      "photo",
    ]);
  });

  it("resolves a group photo from a committed ticket while the submit reply is outstanding", async () => {
    const active = { kind: "channel", id: "group", name: "Group" } as const;
    const key = convKey(active);
    useChat.setState({ active });
    const status = committedGroupMessage("upload", active.id, "photo", "file");
    let release!: (value: typeof status) => void;
    const reply = new Promise<typeof status>((resolve) => {
      release = resolve;
    });
    let submitted!: () => void;
    const started = new Promise<void>((resolve) => {
      submitted = resolve;
    });
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "local_image_dimensions") return [594, 556];
      if (cmd === "owner_new_account_group_operation_id") return "upload";
      if (cmd === "owner_submit_account_group_file") {
        submitted();
        return reply;
      }
      if (cmd === "owner_account_group_operation_status") return status;
      if (cmd === "channel_history")
        return [
          {
            id: "photo",
            from_me: true,
            who: "me",
            text: "",
            wall_clock: 1,
            file: {
              name: "screenshot.png",
              size: 54542,
              media: true,
              mime: "image/png",
              file_conv: "content",
            },
          },
        ];
      return [];
    });
    const sending = useChat.getState().sendFile("/tmp/screenshot.png", true);
    await started;
    const clientId = useChat.getState().messages[key][0].clientId;
    const visible: number[] = [];
    const stop = useChat.subscribe((state) =>
      visible.push(state.messages[key].length),
    );
    try {
      await useChat.getState().reload();
      await vi.waitFor(() =>
        expect(useChat.getState().messages[key][0]).toMatchObject({
          id: "photo",
          clientId,
          pending: false,
        }),
      );
    } finally {
      release(status);
      await sending;
      stop();
    }
    expect(Math.max(...visible)).toBe(1);
    expect(useChat.getState().messages[key]).toHaveLength(1);
    expect(
      invoke.mock.calls.filter(
        ([cmd]) => cmd === "owner_submit_account_group_file",
      ),
    ).toHaveLength(1);
  });

  it("accepted file metadata is unknown until exact-ID history, and accepted sends cannot retry", async () => {
    let history: unknown[] = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_file")
        return Promise.resolve({ id: "file-id", fileConv: "fc" });
      if (cmd === "owner_account_history") return Promise.resolve(history);
      if (cmd === "owner_delivery_statuses")
        return Promise.resolve([{ id: "file-id", status: "delivered" }]);
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    await useChat.getState().sendFile("/tmp/photo.png", true);
    const pendingMetadata = useChat.getState().messages["account:target"][0];
    expect(pendingMetadata).toMatchObject({
      id: "file-id",
      metadataPending: true,
      pending: false,
      delivery: "delivered",
      file: { name: "photo.png", fileConv: "fc", size: 0, mime: "" },
    });
    await useChat.getState().retry(pendingMetadata.clientId!);
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "owner_enqueue_file"),
    ).toHaveLength(1);
    history = [
      {
        id: "file-id",
        from_me: true,
        who: "me",
        text: "",
        wall_clock: 1,
        file: {
          name: "authoritative.png",
          size: 1234,
          mime: "image/png",
          file_conv: "fc",
          media: true,
        },
      },
    ];
    await useChat.getState().reload();
    expect(useChat.getState().messages["account:target"][0]).toMatchObject({
      clientId: pendingMetadata.clientId,
      metadataPending: false,
      file: { size: 1234, name: "authoritative.png" },
    });
  });

  it("keeps exact-ID file metadata when history arrives before enqueue completion", async () => {
    let accept!: (result: { id: string; fileConv: string }) => void;
    let historyAvailable = true;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "local_image_dimensions") return Promise.resolve([30, 15]);
      if (cmd === "owner_enqueue_file")
        return new Promise((resolve) => {
          accept = resolve;
        });
      if (cmd === "owner_account_history")
        return historyAvailable
          ? Promise.resolve([
              {
                id: "file-id",
                from_me: true,
                who: "me",
                text: "",
                wall_clock: 1,
                file: {
                  name: "authoritative.png",
                  size: 1234,
                  mime: "image/png",
                  file_conv: "fc",
                  media: true,
                },
              },
            ])
          : Promise.reject(new Error("history unavailable"));
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending = useChat.getState().sendFile("/tmp/photo.png", true);
    await useChat.getState().reload();
    historyAvailable = false;
    accept({ id: "file-id", fileConv: "fc" });
    await sending;
    expect(
      useChat.getState().messages["account:target"][0].file?.imageDimensions,
    ).toEqual([30, 15]);
    expect(useChat.getState().messages["account:target"]).toEqual([
      expect.objectContaining({
        id: "file-id",
        metadataPending: false,
        file: expect.objectContaining({
          name: "authoritative.png",
          size: 1234,
        }),
      }),
    ]);
  });

  it("preserves failed intents through LRU eviction without late completion growing the cache", async () => {
    let rejectSend!: (error: unknown) => void;
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? new Promise((_, reject) => {
            rejectSend = reject;
          })
        : Promise.resolve([]),
    );
    const original = {
      kind: "account" as const,
      id: "original",
      name: "Original",
    };
    await useChat.getState().open(original);
    const sending = useChat.getState().send("pending", null);
    for (let i = 0; i < 60; i++)
      await useChat
        .getState()
        .open({ kind: "account", id: `other-${i}`, name: "Other" });
    rejectSend("offline");
    await sending;
    expect(useChat.getState().messages["account:original"]).toBeUndefined();
    expect(Object.keys(useChat.getState().messages)).toHaveLength(50);
    await useChat.getState().open(original);
    expect(useChat.getState().messages["account:original"][0]).toMatchObject({
      failed: true,
      text: "pending",
    });
  });

  it("keeps a late accepted send in its intent after cache eviction and restores it on reopen", async () => {
    let accept!: (id: string) => void;
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? new Promise((resolve) => {
            accept = resolve;
          })
        : Promise.resolve([]),
    );
    const original = {
      kind: "account" as const,
      id: "original",
      name: "Original",
    };
    await useChat.getState().open(original);
    const sending = useChat.getState().send("pending", null);
    const clientId = Object.keys(useChat.getState().intents)[0];
    for (let i = 0; i < 60; i++)
      await useChat
        .getState()
        .open({ kind: "account", id: `other-${i}`, name: "Other" });
    accept("accepted-id");
    await sending;
    expect(useChat.getState().messages["account:original"]).toBeUndefined();
    expect(Object.keys(useChat.getState().messages)).toHaveLength(50);
    expect(useChat.getState().intents[clientId].message).toMatchObject({
      id: "accepted-id",
      pending: false,
    });
    await useChat.getState().open(original);
    expect(useChat.getState().messages["account:original"][0]).toMatchObject({
      id: "accepted-id",
      clientId,
      text: "pending",
    });
  });

  it("hydrates serial <=256 batches and keeps Delivered monotonic against old/missing projection", async () => {
    const batches: string[][] = [];
    let delivered = true;
    invoke.mockImplementation((cmd: string, args: unknown) => {
      if (cmd === "owner_delivery_statuses") {
        const ids = (args as { ids: string[] }).ids;
        batches.push(ids);
        return Promise.resolve(
          delivered ? ids.map((id) => ({ id, status: "delivered" })) : [],
        );
      }
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      messages: {
        "account:target": Array.from({ length: 500 }, (_, n) => ({
          id: `e-${n}`,
          fromMe: true,
          who: "me",
          text: "",
          replyTo: null,
          wallClock: n,
        })),
      },
    });
    await useChat.getState().refreshStatuses();
    expect(batches.map((b) => b.length)).toEqual([256, 244]);
    delivered = false;
    await useChat.getState().refreshStatuses();
    expect(
      useChat
        .getState()
        .messages["account:target"].every((m) => m.delivery === "delivered"),
    ).toBe(true);
  });

  it("keeps client identity and stable accepted event ID, then trusts only exact authoritative status", async () => {
    let finishSend!: (id: string) => void;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text" || cmd === "owner_enqueue_text")
        return new Promise((resolve) => {
          finishSend = resolve;
        });
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending = useChat.getState().send("same content", null);
    const clientId = useChat.getState().messages["account:target"][0].clientId;
    finishSend("accepted-id");
    await sending;
    const accepted = useChat.getState().messages["account:target"][0];
    expect(accepted.id).toBe("accepted-id");
    expect(accepted.clientId).toBe(clientId);
    expect(accepted.pending).toBe(false);
    expect(accepted.delivery).toBeUndefined(); // Sparse absent projection is untracked, not an invented clock.
    expect(
      invoke.mock.calls.some(([cmd]) => cmd === "owner_enqueue_text"),
    ).toBe(true);
  });

  it("cannot resurrect an old-owner failed send after a different owner takes over", async () => {
    let rejectSend!: (error: unknown) => void;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text" || cmd === "owner_enqueue_text")
        return new Promise((_, reject) => {
          rejectSend = reject;
        });
      return Promise.resolve([]);
    });
    useAuth.setState({
      user: { id: "a", username: "alice", display_name: "Alice" },
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    const sending = useChat.getState().send("old owner", null);
    useAuth.setState({
      user: { id: "b", username: "bob", display_name: "Bob" },
    });
    useChat.setState({ messages: {}, active: null });
    rejectSend("transport failed");
    await sending;
    expect(useChat.getState().messages).toEqual({});
    expect(useChat.getState().error).toBeNull();
  });

  it("sends then reloads so the message gets its real id", async () => {
    let history: unknown[] = [];
    invoke.mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "owner_enqueue_text") {
        const a = args as { text: string };
        history = [
          {
            id: "e1",
            from_me: true,
            who: "me",
            text: a.text,
            wall_clock: 1,
            reply_to: null,
          },
        ];
        return Promise.resolve("e1");
      }
      if (cmd === "owner_account_history") return Promise.resolve(history);
      if (cmd === "account_reactions") return Promise.resolve([]);
      return Promise.resolve(undefined);
    });
    useChat.setState({ active: { kind: "account", id: "a1", name: "A" } });
    await useChat.getState().send("hi", null);

    expect(invoke).toHaveBeenCalledWith("owner_enqueue_text", {
      owner: "host",
      account: "a1",
      text: "hi",
      replyTo: null,
    });
    const msgs = useChat.getState().messages["account:a1"];
    expect(msgs).toHaveLength(1);
    expect(msgs[0]).toMatchObject({ id: "e1", text: "hi", fromMe: true });
    expect(msgs[0].pending).toBeFalsy();
  });

  it("ignores an empty message", async () => {
    useChat.setState({ active: { kind: "account", id: "a1", name: "A" } });
    await useChat.getState().send("   ", null);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("toggleReaction", () => {
  // Certified account ownership is supplied with each selected summary.
  beforeEach(() => {
    invoke.mockResolvedValue([]);
    useChat.setState({
      active: { kind: "account", id: "a1", name: "A" },
      reactions: {
        "account:a1": [{ target: "t1", emoji: "👍", count: 1, from_me: true }],
      },
    });
  });
  it("removes my own account reaction from the certified summary", async () => {
    await useChat.getState().toggleReaction("t1", "👍");
    expect(invoke).toHaveBeenCalledWith("react_account", {
      account: "a1",
      target: "t1",
      emoji: "👍",
      remove: true,
    });
  });
  it("returns a rejected reaction to its open summary without changing counts", async () => {
    invoke.mockRejectedValueOnce(new Error("Reaction unavailable"));
    const before = useChat.getState().reactions;
    expect(await useChat.getState().toggleReaction("t1", "👍", true)).toBe(
      "Reaction unavailable",
    );
    expect(useChat.getState().reactions).toEqual(before);
  });
  it("adds a reaction I have not made", async () => {
    await useChat.getState().toggleReaction("t1", "🎉");
    expect(invoke).toHaveBeenCalledWith("react_account", {
      account: "a1",
      target: "t1",
      emoji: "🎉",
      remove: false,
    });
  });
  it.each([
    { from_me: true, count: 1, remove: true },
    { from_me: false, count: 1, remove: false },
    { from_me: true, count: 100000, remove: true },
  ])(
    "submits channel reaction ownership through durable account control: %j",
    async ({ remove, ...reaction }) => {
      controlCommands();
      const reload = vi
        .spyOn(useChat.getState(), "reload")
        .mockResolvedValue(true);
      useChat.setState({
        active: { kind: "channel", id: "c1", name: "C" },
        reactions: {
          "channel:c1": [{ target: "t1", emoji: "👍", ...reaction }],
        },
      });
      await useChat.getState().toggleReaction("t1", "👍");
      expect(invoke).toHaveBeenCalledWith(
        "owner_submit_account_group_control",
        {
          owner: "host",
          expectedAccount: "myacct",
          operationId: "control-op",
          channelId: "c1",
          operation: { kind: "react", target: "t1", emoji: "👍", remove },
        },
      );
      expect(
        invoke.mock.calls.some(([command]) => command === "react_channel"),
      ).toBe(false);
      reload.mockRestore();
    },
  );
});

describe("incoming events", () => {
  it("atomic owner readiness precedes every legacy roster/profile read", async () => {
    let finish!: (identity: unknown) => void;
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_node_identity"
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : Promise.resolve([]),
    );
    const stop = useChat.getState().start();
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      "owner_node_identity",
    ]);
    useAuth.setState({
      user: { id: "new-owner", username: "bob", display_name: "Bob" },
      generation: 1,
    });
    finish({
      owner: "host",
      device_id: "old-device",
      account_id: "old-account",
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(useChat.getState().ready).toBe(false);
    expect(
      invoke.mock.calls.some(
        ([cmd]) =>
          cmd === "list_peers" ||
          cmd === "peer_profile_avatar" ||
          cmd === "get_favorites",
      ),
    ).toBe(false);
    stop();
  });

  it("same-host runtime account replacement resets cached receipt state and stale work", async () => {
    let account = "myacct";
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_node_identity"
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: account,
          })
        : Promise.resolve([]),
    );
    const stop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    useChat.setState({
      active: { kind: "account", id: "target", name: "Previous peer" },
      unread: { "account:target": 3 },
      messages: {
        "account:target": [
          {
            id: "old",
            fromMe: true,
            who: "me",
            text: "old",
            wallClock: 1,
            replyTo: null,
            delivery: "delivered",
          },
        ],
      },
    });
    account = "replacement-account";
    await useChat.getState().refreshRoster();
    await vi.waitFor(() =>
      expect(useChat.getState().myAccountId).toBe(account),
    );
    expect(useChat.getState().messages).toEqual({});
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().unread).toEqual({});
    expect(useChat.getState().identityEpoch).toBe(1);
    expect(useChat.getState().intents).toEqual({});
    stop();
  });

  it("does not carry unread state through a failed identity lookup into another account", async () => {
    let account = "myacct";
    let failNext = false;
    invoke.mockImplementation((cmd: string) => {
      if (cmd !== "owner_node_identity") return Promise.resolve([]);
      if (failNext) {
        failNext = false;
        return Promise.reject(new Error("node restarting"));
      }
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: account,
      });
    });
    const stop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    useChat.setState({
      active: { kind: "account", id: "old-peer", name: "Old peer" },
      unread: { "account:old-peer": 3 },
    });
    failNext = true;
    await useChat.getState().refreshRoster();
    expect(useChat.getState().ready).toBe(false);
    account = "replacement-account";
    useChat.getState().retryBoot();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    expect(useChat.getState().unread).toEqual({});
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().identityEpoch).toBe(1);
    stop();
  });

  it("drops captured old-run events and old cleanup cannot stop a newer run", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_node_identity"
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          })
        : Promise.resolve([]),
    );
    const oldStop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    const oldEvents = captured.current!;
    useAuth.setState((s) => ({ generation: s.generation + 1 })); // Same UUID, new session.
    const newStop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    const run = useChat.getState().runEpoch;
    const previews = await import("./outgoingMediaPreviews");
    previews.retainOutgoingMediaPreview(
      "new-run",
      new Blob(["image"], { type: "image/png" }),
      () => true,
    );
    expect(previews.getOutgoingMediaPreview("new-run")).toBeDefined();
    oldEvents.onFile({
      from: "stranger",
      is_channel: false,
      file_conv: "old",
      name: "old",
      size: 1,
      conv: "old",
      media: false,
    });
    oldStop();
    expect(useChat.getState().incomingFiles).toEqual([]);
    expect(useChat.getState().runEpoch).toBe(run);
    expect(useChat.getState().ready).toBe(true);
    expect(previews.getOutgoingMediaPreview("new-run")).toBeDefined();
    newStop();
    expect(previews.getOutgoingMediaPreview("new-run")).toBeUndefined();
  });

  const peer = {
    user_id: "dev1",
    account_id: "acctA",
    name: "Alice",
    addr: "1.2.3.4:7000",
    post_office: false,
  };

  async function boot() {
    invoke.mockImplementation((cmd: string) => {
      switch (cmd) {
        case "owner_node_identity":
          return Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          });
        case "list_peers":
          return Promise.resolve([peer]);
        default:
          return Promise.resolve([]);
      }
    });
    const stop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    return stop;
  }

  it("re-publishes our persisted own avatar on boot (so peers pull it after restart)", async () => {
    invoke.mockImplementation((cmd: string) => {
      switch (cmd) {
        case "owner_node_identity":
          return Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          });
        case "get_avatars":
          // a previously-set own avatar, persisted across the restart
          return Promise.resolve({ myacct: "data:image/png;base64,AAAA" });
        default:
          return Promise.resolve([]);
      }
    });
    const stop = useChat.getState().start();
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("publish_avatar", {
        avatar: "data:image/png;base64,AAAA",
        owner: "host",
        expectedAccount: "myacct",
      }),
    );
    stop();
  });

  it("routes a DM to the sender's ACCOUNT conversation and bumps unread", async () => {
    const stop = await boot();
    captured.current!.onDm({
      from: "dev1",
      from_name: "Alice",
      text: "hi",
      reply_to: null,
    });
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    stop();
  });

  it("keeps the first DM ingress category across duplicate callbacks", async () => {
    const stop = await boot();
    try {
      const event = {
        from: "dev1",
        from_name: "Alice",
        text: "one message",
        reply_to: null,
        message_id: "logical-source",
        from_account: "acctA",
      };
      captured.current!.onDm({ ...event, received_via: "post_office" });
      captured.current!.onDm({ ...event, received_via: "sender" });
      expect(
        useChat.getState().ledger["account:acctA"]["logical-source"]
          .receivedVia,
      ).toBe("post_office");
      expect(
        useChat.getState().ledger["account:acctA"]["logical-source"].receivedAt,
      ).toEqual(expect.any(Number));
      expect(useChat.getState().unread["account:acctA"]).toBe(1);
    } finally {
      stop();
    }
  });

  it("counts one logical DM once when duplicate delivery callbacks arrive", async () => {
    const stop = await boot();
    const event = {
      from: "dev1",
      from_name: "Alice",
      text: "one message",
      reply_to: null,
      message_id: "logical-dm",
      from_account: "acctA",
    };
    captured.current!.onDm(event);
    captured.current!.onDm(event);
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    stop();
  });

  it("records each hidden DM and reloads its selected conversation once on restore", async () => {
    const page = Object.assign(new EventTarget(), {
      visibilityState: "hidden",
      hasFocus: () => false,
    });
    vi.stubGlobal("document", page);
    vi.stubGlobal("window", new EventTarget());
    vi.useFakeTimers();
    let stop: (() => void) | undefined;
    try {
      stop = await boot();
      const key = "account:acctA";
      useChat.setState({
        active: { kind: "account", id: "acctA", name: "Alice" },
        cacheOrder: [key],
      });
      invoke.mockClear();
      const reads = () =>
        invoke.mock.calls.filter(([cmd]) => cmd === "owner_account_history");
      for (let i = 0; i < 5; i++) {
        captured.current!.onDm({
          from: peer.user_id,
          from_account: peer.account_id,
          from_name: peer.name,
          text: "message",
          message_id: `arrival-${i}`,
        });
        await vi.advanceTimersByTimeAsync(0);
      }
      expect(useChat.getState().unread[key]).toBe(5);
      expect(reads()).toHaveLength(0);
      page.visibilityState = "visible";
      page.dispatchEvent(new Event("visibilitychange"));
      window.dispatchEvent(new Event("focus"));
      await vi.advanceTimersByTimeAsync(0);
      expect(reads()).toHaveLength(1);
      expect(useChat.getState().unread[key]).toBe(5);
      window.dispatchEvent(new Event("focus"));
      await vi.advanceTimersByTimeAsync(0);
      expect(reads()).toHaveLength(1);

      page.visibilityState = "hidden";
      page.dispatchEvent(new Event("visibilitychange"));
      captured.current!.onDm({
        from: peer.user_id,
        from_account: peer.account_id,
        message_id: "before-reconnect",
      });
      // Keep the reconnect in progress across activation. Otherwise the
      // mock identity responds immediately to the foreground boot hint.
      useChat.setState({ ready: false, bootBusy: true });
      page.visibilityState = "visible";
      page.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(0);
      expect(reads()).toHaveLength(1);
      useChat.setState({ ready: true, bootBusy: false });
      await vi.advanceTimersByTimeAsync(0);
      expect(reads()).toHaveLength(2);
    } finally {
      stop?.();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("does not count a live DM again when the same logical history row is scanned", async () => {
    const stop = await boot();
    useChat.setState({
      ledger: { "account:acctA": {} },
      historyBaselines: ["account:acctA"],
      historyFullBaselines: ["account:acctA"],
    });
    captured.current!.onDm({
      from: "dev1",
      from_name: "Alice",
      text: "one message",
      reply_to: null,
      message_id: "logical-dm",
      from_account: "acctA",
    });
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
          history_revision: 2,
        });
      if (command === "list_peers" || command === "owner_roster_observation")
        return Promise.resolve([peer]).then((peers) =>
          command === "owner_roster_observation"
            ? {
                peers,
                people: {},
                identity: {
                  owner: "host",
                  device_id: "me",
                  account_id: "myacct",
                  ...(useChat.getState().deliveryRuntime
                    ? { runtime_id: useChat.getState().deliveryRuntime }
                    : {}),
                },
              }
            : peers,
        );
      if (command === "list_accounts")
        return Promise.resolve([
          { account_id: "acctA", name: "Alice", devices: ["dev1"] },
        ]);
      if (command === "owner_account_history")
        return Promise.resolve([
          {
            id: "logical-dm",
            from_me: false,
            text: "one message",
            who: "acctA",
            wall_clock: 1,
          },
        ]);
      return Promise.resolve([]);
    });
    await useChat.getState().refreshRoster();
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    stop();
  });

  it("counts two distinct logical messages even when their text is identical", async () => {
    const stop = await boot();
    for (const id of ["first-message", "second-message"])
      captured.current!.onDm({
        from: "dev1",
        from_name: "Alice",
        text: "same text",
        reply_to: null,
        message_id: id,
        from_account: "acctA",
      });
    expect(useChat.getState().unread["account:acctA"]).toBe(2);
    stop();
  });

  it("indexes an identified DM before discovery without adding a second pending unread count", async () => {
    const stop = await boot();
    const event = {
      from: "not-yet-discovered",
      from_name: "Alice",
      text: "one message",
      reply_to: null,
      message_id: "early-message",
      from_account: "acctA",
    };
    captured.current!.onDm(event);
    captured.current!.onDm(event);
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    expect(useChat.getState().pendingUnknownUnread).toEqual({});
    stop();
  });

  it("does not count existing unread messages again when the same node recovers", async () => {
    const stop = await boot();
    useChat.setState({
      unread: { "account:acctA": 2 },
      ready: false,
      bootBusy: false,
    });
    useChat.getState().retryBoot();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    expect(useChat.getState().unread["account:acctA"]).toBe(2);
    stop();
  });

  it("keeps messages and files in the open chat unread while unfocused", async () => {
    const stop = await boot();
    const view = { visibilityState: "visible", hasFocus: () => false };
    vi.stubGlobal("document", view);
    try {
      useChat.setState({
        active: { kind: "account", id: "acctA", name: "Alice" },
      });
      captured.current!.onDm({
        from: "dev1",
        from_name: "Alice",
        text: "hi",
        reply_to: null,
      });
      captured.current!.onFile({
        conv: "acctA",
        is_channel: false,
        from: "dev1",
        name: "a.pdf",
        size: 10,
        mime: "application/pdf",
        file_conv: "fc-background",
      });
      expect(useChat.getState().unread["account:acctA"]).toBe(2);
      await useChat.getState().open({
        kind: "account",
        id: "acctA",
        name: "Alice",
      });
      expect(useChat.getState().unread["account:acctA"]).toBe(2);
      useChat.getState().markActiveRead();
      expect(useChat.getState().unread["account:acctA"]).toBe(2);
      view.hasFocus = () => true;
      useChat.getState().markActiveRead();
      expect(useChat.getState().unread["account:acctA"]).toBe(0);
    } finally {
      vi.unstubAllGlobals();
      stop();
    }
  });

  it("counts a DM after its sender appears in the peer roster", async () => {
    const stop = await boot();
    captured.current!.onDm({
      from: "ghost",
      from_name: "?",
      text: "hi",
      reply_to: null,
    });
    expect(useChat.getState().unread["account:ghost"]).toBeUndefined();
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (cmd === "list_peers")
        return Promise.resolve([
          peer,
          {
            user_id: "ghost",
            account_id: "new-account",
            name: "New contact",
            addr: "1.2.3.4:7001",
            post_office: false,
          },
        ]);
      return Promise.resolve([]);
    });
    await useChat.getState().refreshRoster();
    expect(useChat.getState().unread["account:new-account"]).toBe(1);
    stop();
  });

  it("counts a DM file after its sender appears in the peer roster", async () => {
    const stop = await boot();
    captured.current!.onFile({
      conv: "new-account",
      is_channel: false,
      from: "ghost-file",
      name: "report.pdf",
      size: 10,
      mime: "application/pdf",
      file_conv: "fc-early-file",
      media: false,
    });
    expect(useChat.getState().pendingUnknownUnread["ghost-file"]).toBe(1);
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (cmd === "list_peers")
        return Promise.resolve([
          peer,
          {
            user_id: "ghost-file",
            account_id: "new-account",
            name: "New contact",
            addr: "1.2.3.4:7001",
            post_office: false,
          },
        ]);
      return Promise.resolve([]);
    });
    await useChat.getState().refreshRoster();
    expect(useChat.getState().unread["account:new-account"]).toBe(1);
    stop();
  });

  it("routes a channel message to its channel conversation", async () => {
    const stop = await boot();
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "list_channels"
          ? [{ channel_id: "c1", name: "general", member_count: 1 }]
          : [],
      ),
    );
    captured.current!.onChannelMessage({
      channel_id: "c1",
      channel_name: "general",
      from: "dev1",
      text: "yo",
      reply_to: null,
    });
    expect(useChat.getState().unread["channel:c1"]).toBe(1);
    await vi.waitFor(() =>
      expect(
        useChat.getState().channels.some((c) => c.channel_id === "c1"),
      ).toBe(true),
    );
    stop();
  });

  it("routes a new channel file by its explicit scope before roster refresh", async () => {
    const stop = await boot();
    captured.current!.onFile({
      conv: "new-channel",
      is_channel: true,
      from: "dev1",
      name: "notes.pdf",
      size: 10,
      mime: "application/pdf",
      file_conv: "fc-new-channel",
      media: false,
    });
    expect(useChat.getState().unread["channel:new-channel"]).toBe(1);
    expect(useChat.getState().unread["account:acctA"]).toBeUndefined();
    stop();
  });

  it("de-dupes received files by file_conv", async () => {
    const stop = await boot();
    const f = {
      conv: "x",
      is_channel: false,
      from: "dev1",
      name: "a.pdf",
      size: 10,
      mime: "application/pdf",
      file_conv: "fc1",
    };
    captured.current!.onFile(f);
    captured.current!.onFile(f);
    expect(useChat.getState().incomingFiles).toHaveLength(1);
    expect(useChat.getState().unread["account:acctA"]).toBe(1);
    expect(useChat.getState().incomingFiles[0].fromName).toBe("Alice");
    stop();
  });

  it("discards a file callback arriving after its deadline", async () => {
    const stop = await boot();
    try {
      captured.current!.onFile({
        conv: "x",
        is_channel: false,
        from: "dev1",
        name: "late.pdf",
        size: 10,
        mime: "application/pdf",
        file_conv: "late-file",
        expires_at_ms: Date.now() - 1,
      });
      expect(useChat.getState().incomingFiles).toEqual([]);
    } finally {
      stop();
    }
  });
});

describe("send/action failures", () => {
  const acct = { kind: "account" as const, id: "a1", name: "A" };

  it("keeps the optimistic bubble (marked failed) when the send rejects", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text")
        return Promise.reject({ kind: "service", message: "node down" });
      return Promise.resolve([]);
    });
    useChat.setState({ active: acct });
    await useChat.getState().send("hi", null);

    const msgs = useChat.getState().messages[convKey(acct)] ?? [];
    expect(msgs).toHaveLength(1);
    expect(msgs[0].text).toBe("hi");
    expect(msgs[0].failed).toBe(true);
    expect(msgs[0].pending).toBe(false);
    // "node down" maps to the relay-unreachable coarse reason.
    expect(msgs[0].failReason).toBe("relay-unreachable");
  });

  it("dismisses only the selected unaccepted send in the active conversation", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_file"
        ? Promise.reject({
            kind: "invalid-input",
            message:
              "invalid input: file too large: 9830400001 bytes (max 9830400000)",
          })
        : Promise.resolve([]),
    );
    useChat.setState({ active: acct });
    await useChat.getState().sendFile("/tmp/duplicate.iso", false);
    await useChat.getState().sendFile("/tmp/duplicate.iso", false);
    const [first, second] = useChat.getState().messages[convKey(acct)];
    const clientId = first.clientId!;
    expect(first.failReason).toBe("file-too-large");
    const attempts = () =>
      invoke.mock.calls.filter(([cmd]) => cmd === "owner_enqueue_file").length;
    expect(attempts()).toBe(2);
    await useChat.getState().retry(clientId);
    expect(attempts()).toBe(2);
    useChat.setState({ active: null });
    useChat.getState().dismissFailedSend(clientId);
    expect(useChat.getState().intents[clientId]).toBeDefined();
    useChat.setState({ active: acct });
    useChat.getState().dismissFailedSend(clientId);
    expect(useChat.getState().intents[clientId]).toBeUndefined();
    expect(useChat.getState().messages[convKey(acct)]).toEqual([second]);
    await useChat.getState().retry(clientId);
    expect(useChat.getState().messages[convKey(acct)]).toEqual([second]);
  });

  it("retry re-sends a failed bubble and clears the failed state on success", async () => {
    let history: unknown[] = [];
    let fail = true;
    invoke.mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "owner_enqueue_text") {
        if (fail)
          return Promise.reject({ kind: "service", message: "no peer" });
        const a = args as { text: string };
        history = [
          {
            id: "e1",
            from_me: true,
            who: "me",
            text: a.text,
            wall_clock: 1,
            reply_to: null,
          },
        ];
        return Promise.resolve("e1");
      }
      if (cmd === "owner_account_history") return Promise.resolve(history);
      if (cmd === "account_reactions") return Promise.resolve([]);
      return Promise.resolve([]);
    });
    useChat.setState({ active: acct });
    await useChat.getState().send("hi", null);

    const failed = useChat.getState().messages[convKey(acct)][0];
    expect(failed.failed).toBe(true);
    expect(failed.failReason).toBe("peer-unknown");
    const clientId = failed.clientId!;
    expect(clientId).toBeTruthy();

    // The send now succeeds; retry should re-dispatch and reconcile from the log.
    fail = false;
    await useChat.getState().retry(clientId);

    const msgs = useChat.getState().messages[convKey(acct)];
    expect(msgs).toHaveLength(1);
    expect(msgs[0]).toMatchObject({ id: "e1", text: "hi", fromMe: true });
    expect(msgs[0].failed).toBeFalsy();
    expect(msgs[0].pending).toBeFalsy();
  });

  it("retry keeps the bubble failed (new reason) when the resend also fails", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text")
        return Promise.reject({ kind: "service", message: "decrypt error" });
      return Promise.resolve([]);
    });
    useChat.setState({ active: acct });
    await useChat.getState().send("hi", null);
    const clientId = useChat.getState().messages[convKey(acct)][0].clientId!;
    await useChat.getState().retry(clientId);

    const msgs = useChat.getState().messages[convKey(acct)];
    expect(msgs).toHaveLength(1);
    expect(msgs[0].failed).toBe(true);
    expect(msgs[0].failReason).toBe("crypto");
  });

  it("sets a structured error message when sendFile rejects", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_file")
        return Promise.reject({ kind: "service", message: "disk full" });
      return Promise.resolve([]);
    });
    useChat.setState({ active: acct, error: null });
    await useChat.getState().sendFile("/tmp/x", false);
    expect(useChat.getState().error).toContain("disk full");
  });

  it("sets a structured error message when toggleReaction rejects", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "react_account")
        return Promise.reject({ kind: "service", message: "no peer" });
      return Promise.resolve([]);
    });
    useChat.setState({ active: acct, error: null });
    await useChat.getState().toggleReaction("e1", "👍");
    expect(useChat.getState().error).toContain("no peer");
  });
});

describe("contact deletion", () => {
  beforeEach(() => {
    useChat.setState({
      ready: true,
      accounts: [{ account_id: "contact", device_count: 0, names: [] }],
      active: { kind: "account", id: "contact", name: "Contact" },
      unread: { "account:contact": 3, "account:other": 2 },
      messages: {
        "account:contact": [
          {
            id: "old",
            fromMe: true,
            who: "me",
            text: "private history",
            wallClock: 1,
            replyTo: null,
          },
        ],
      },
      error: null,
    });
    invoke.mockResolvedValue({ owner: "host", contacts: [] });
  });
  it("removes the contact and closes its conversation after persistence", async () => {
    expect(await useChat.getState().deleteContact("contact", true)).toBe(true);
    expect(invoke).toHaveBeenCalledWith("delete_contact", {
      owner: "host",
      expectedAccount: "myacct",
      account: "contact",
      clearHistory: true,
    });
    expect(useChat.getState().accounts).toEqual([]);
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().unread["account:contact"]).toBeUndefined();
    expect(useChat.getState().unread["account:other"]).toBe(2);
    expect(useChat.getState().messages["account:contact"]).toEqual([]);
  });
  it("keeps cached history when removing a contact without clearing", async () => {
    expect(await useChat.getState().deleteContact("contact")).toBe(true);
    expect(invoke).toHaveBeenCalledWith("delete_contact", {
      owner: "host",
      expectedAccount: "myacct",
      account: "contact",
      clearHistory: false,
    });
    expect(useChat.getState().accounts).toEqual([]);
    expect(useChat.getState().messages["account:contact"]?.[0].text).toBe(
      "private history",
    );
  });
  it("keeps the contact when persistence fails", async () => {
    invoke.mockRejectedValue(new Error("storage unavailable"));
    expect(await useChat.getState().deleteContact("contact")).toBe(false);
    expect(useChat.getState().accounts).toHaveLength(1);
    expect(useChat.getState().active?.id).toBe("contact");
  });
  it.each(["", "   "])(
    "does not delete a contact when its own full account is blank (%j)",
    async (myAccountId) => {
      useChat.setState({ myAccountId });
      expect(await useChat.getState().deleteContact("contact")).toBe(false);
      expect(invoke).not.toHaveBeenCalled();
      expect(useChat.getState().accounts).toHaveLength(1);
    },
  );
  it("does not apply deletion to a replacement full account with the same session", async () => {
    let complete!: (value: unknown) => void;
    invoke.mockImplementation(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
    const request = useChat.getState().deleteContact("contact");
    useChat.setState({ myAccountId: "replacement-account" });
    complete({ owner: "host", contacts: [] });
    expect(await request).toBe(false);
    expect(useChat.getState().accounts).toHaveLength(1);
    expect(useChat.getState().active?.id).toBe("contact");
    expect(useChat.getState().messages["account:contact"]?.[0].text).toBe(
      "private history",
    );
    expect(invoke).toHaveBeenCalledWith("delete_contact", {
      owner: "host",
      expectedAccount: "myacct",
      account: "contact",
      clearHistory: false,
    });
  });
  it("does not apply a deletion completion to a later session", async () => {
    let complete!: (value: unknown) => void;
    invoke.mockImplementation(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
    const request = useChat.getState().deleteContact("contact");
    useAuth.setState({ generation: useAuth.getState().generation + 1 });
    complete({ owner: "host", contacts: [] });
    expect(await request).toBe(false);
    expect(useChat.getState().accounts).toHaveLength(1);
  });
});

describe("externally accepted messages", () => {
  for (const kind of ["account", "channel"] as const) {
    it(`reloads the active ${kind} history without unread changes`, async () => {
      const history = [
        {
          id: "external-1",
          from_me: true,
          who: "you",
          text: "Alert from agent",
          wall_clock: 1,
          reply_to: null,
        },
      ];
      invoke.mockImplementation((command: string) => {
        if (command === "owner_node_identity")
          return Promise.resolve({
            owner: "host",
            account_id: "myacct",
            device_id: "me",
          });
        if (
          command ===
          (kind === "account" ? "owner_account_history" : "channel_history")
        )
          return Promise.resolve(history);
        return Promise.resolve([]);
      });
      const stop = useChat.getState().start();
      try {
        await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
        useChat.setState({
          active: { kind, id: "target", name: "Target" },
          unread: { "account:other": 3 },
        });
        captured.current!.onIntegrationMessageAccepted({
          owner: "host",
          account_id: "myacct",
          destination: { kind, id: "target" },
        });
        await vi.waitFor(() =>
          expect(useChat.getState().messages[`${kind}:target`]?.[0]?.text).toBe(
            "Alert from agent",
          ),
        );
        expect(useChat.getState().unread).toEqual({
          "account:other": 3,
          [`${kind}:target`]: 0,
        });
      } finally {
        stop();
      }
    });
  }

  it("ignores unrelated, unready, and retired-session integration events", async () => {
    invoke.mockImplementation((command: string) =>
      command === "owner_node_identity"
        ? Promise.resolve({
            owner: "host",
            account_id: "myacct",
            device_id: "me",
          })
        : Promise.resolve([]),
    );
    const stop = useChat.getState().start();
    try {
      await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
      useChat.setState({
        active: { kind: "account", id: "target", name: "Target" },
        accounts: [{ account_id: "other", device_count: 1, names: ["Other"] }],
      });
      invoke.mockClear();
      const accepted = {
        owner: "host",
        account_id: "myacct",
        destination: { kind: "account", id: "target" },
      };
      const handler = captured.current!.onIntegrationMessageAccepted;
      handler({ ...accepted, owner: "other-owner" });
      handler({ ...accepted, account_id: "other-account" });
      handler({ ...accepted, destination: { kind: "account", id: "other" } });
      handler({ ...accepted, destination: { kind: "channel", id: "target" } });
      useChat.setState({ ready: false });
      handler(accepted);
      useChat.setState({ ready: true });
      useAuth.setState({ generation: useAuth.getState().generation + 1 });
      handler(accepted);
      useAuth.setState({ user: null });
      handler(accepted);
      expect(invoke).not.toHaveBeenCalled();
    } finally {
      stop();
    }
  });
});

describe("durable text admission", () => {
  beforeEach(() =>
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      ready: true,
    }),
  );
  it("returns false when final authorization rejects after preflight", async () => {
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? Promise.reject(new Error("authorization changed"))
        : Promise.resolve([]),
    );
    expect(
      await useChat.getState().admitTextAndWait("Keep this draft.", null),
    ).toBe(false);
    const messages = useChat.getState().messages["account:target"];
    expect(messages).toHaveLength(1);
    expect(messages[0]).toMatchObject({
      pending: false,
      failed: true,
      text: "Keep this draft.",
    });
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "owner_enqueue_text"),
    ).toHaveLength(1);
  });
  it("returns true once an ID is accepted even when history hydration fails", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "owner_enqueue_text") return Promise.resolve("durable-id");
      if (cmd === "owner_account_history")
        return Promise.reject(new Error("history unavailable"));
      return Promise.resolve([]);
    });
    expect(
      await useChat.getState().admitTextAndWait("Accepted message.", null),
    ).toBe(true);
    expect(useChat.getState().messages["account:target"][0]).toMatchObject({
      id: "durable-id",
      pending: false,
    });
  });
  it("does not report admission to a replacement owner", async () => {
    let finish!: (id: string) => void;
    invoke.mockImplementation((cmd: string) =>
      cmd === "owner_enqueue_text"
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : Promise.resolve([]),
    );
    const admission = useChat.getState().admitTextAndWait("Owned draft.", null);
    useAuth.setState({ generation: useAuth.getState().generation + 1 });
    finish("old-owner-id");
    expect(await admission).toBe(false);
  });
});

it("durable text admission settles before optional history hydration", async () => {
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
    ready: true,
  });
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "owner_enqueue_text")
      return Promise.resolve("accepted-immediately");
    if (cmd === "owner_account_history") return new Promise(() => {});
    return Promise.resolve([]);
  });
  let admitted: boolean | undefined;
  void useChat
    .getState()
    .admitTextAndWait("Accepted without waiting for history.", null)
    .then((value) => {
      admitted = value;
    });
  await vi.waitFor(() => expect(admitted).toBe(true), { timeout: 100 });
});

it("deduplicates identified group arrivals and only marks actually viewed rows read", async () => {
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        })
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  const event = {
    channel_id: "team",
    channel_name: "Team",
    from: "peer",
    text: "late",
    reply_to: null,
    event_id: "old",
    arrival_kind: "catch_up",
  };
  captured.current!.onChannelMessage(event);
  captured.current!.onChannelMessage(event);
  expect(useChat.getState().unread["channel:team"]).toBe(1);
  await useChat.getState().open({ kind: "channel", id: "team", name: "Team" });
  expect(useChat.getState().unread["channel:team"]).toBe(1);
  useChat.getState().markMessagesViewed("channel:team", ["other"]);
  expect(useChat.getState().unread["channel:team"]).toBe(1);
  useChat.setState({
    messages: {
      "channel:team": [
        {
          id: "old",
          fromMe: false,
          who: "peer",
          text: "late",
          wallClock: 1,
          replyTo: null,
        },
      ],
    },
  });
  useChat.getState().markMessagesViewed("channel:team", ["old"]);
  expect(useChat.getState().unread["channel:team"]).toBe(0);
  captured.current!.onChannelMessage(event);
  expect(useChat.getState().unread["channel:team"]).toBe(0);
  vi.unstubAllGlobals();
  stop();
});

it("baselines inactive history then discovers only new external sibling imports", async () => {
  let revision = 1;
  let imported = false;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
      });
    if (command === "list_channels")
      return Promise.resolve([
        { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
      ]);
    if (command === "channel_members")
      return Promise.resolve({ owner: "me", members: [] });
    if (command === "channel_history")
      return Promise.resolve([
        {
          id: "existing",
          from_me: false,
          who: "peer",
          text: "old",
          wall_clock: 100,
        },
        ...(imported
          ? [
              {
                id: "late",
                from_me: false,
                who: "peer",
                text: "older",
                wall_clock: 1,
              },
              {
                id: "mine",
                from_me: true,
                who: "me",
                text: "mine",
                wall_clock: 2,
              },
            ]
          : []),
      ]);
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  expect(useChat.getState().unread["channel:team"] ?? 0).toBe(0);
  revision++;
  imported = true;
  await useChat.getState().refreshRoster();
  expect(useChat.getState().unreadIds["channel:team"]).toEqual(["late"]);
  expect(useChat.getState().lateUnreadIds["channel:team"]).toEqual(["late"]);
  await useChat.getState().refreshRoster();
  expect(useChat.getState().unread["channel:team"]).toBe(1);
});

it("parks fallback history on blur and bounds resumed reads to ten days", async () => {
  let focused = false;
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => focused,
  });
  const reads: number[] = [];
  invoke.mockImplementation((command: string, args?: { sinceMs?: number }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_accounts")
      return Promise.resolve([
        { account_id: "peer", names: [], device_count: 1 },
      ]);
    if (command === "owner_account_history") {
      reads.push(args!.sinceMs!);
      if (reads.length === 1) focused = false;
    }
    return Promise.resolve([]);
  });
  const before = Date.now() - 10 * 86400000;
  await useChat.getState().refreshRoster();
  expect(reads).toEqual([]);
  focused = true;
  await useChat.getState().refreshRoster();
  expect(reads).toHaveLength(1);
  expect(useChat.getState().historyScanBusy).toBe(false);
  focused = true;
  await useChat.getState().refreshRoster();
  expect(useChat.getState().historyRevision).toBe(1);
  expect(reads.length).toBeGreaterThan(1);
  for (const since of reads) {
    expect(since).toBeGreaterThanOrEqual(before);
    expect(since).toBeLessThanOrEqual(Date.now() - 10 * 86400000);
  }
});

it("presents an imported revision before coverage and only once across background pages", async () => {
  let revision = 42;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
      });
    if (command === "list_accounts")
      return Promise.resolve(
        Array.from({ length: 20 }, (_, i) => ({
          account_id: "a" + i,
          names: [],
          device_count: 1,
        })),
      );
    return Promise.resolve([]);
  });
  useChat.setState({ active: { kind: "account", id: "a19", name: "Last" } });
  const reads = () =>
    invoke.mock.calls.filter(
      ([command]) => command === "owner_account_history",
    );
  const visible = () =>
    reads().filter(
      ([, args]) => args.account === "a19" && args.sinceMs === undefined,
    );
  for (let i = 0; i < 4; i++) await useChat.getState().refreshRoster();
  expect(reads()[0][1]).toMatchObject({ account: "a19" });
  expect(visible()).toHaveLength(1);
  expect(useChat.getState().historyRevision).toBe(42);
  revision++;
  await useChat.getState().refreshRoster();
  expect(visible()).toHaveLength(2);
});

it("bounds import scan work per poll and visits later conversations", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_accounts")
      return Promise.resolve(
        Array.from({ length: 20 }, (_, i) => ({
          account_id: `a${i}`,
          names: [],
          device_count: 1,
        })),
      );
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.filter(
      ([command]) => command === "owner_account_history",
    ),
  ).toHaveLength(8);
  await useChat.getState().refreshRoster();
  await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.filter(
      ([command]) => command === "owner_account_history",
    ),
  ).toHaveLength(21);
  await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.filter(
      ([command]) => command === "owner_account_history",
    ),
  ).toHaveLength(21);
});

it("continues later import scans after a failed snapshot and retries the failure", async () => {
  let failed = false;
  invoke.mockImplementation((command: string, args?: { account?: string }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_accounts")
      return Promise.resolve(
        Array.from({ length: 10 }, (_, i) => ({
          account_id: `a${i}`,
          names: [],
          device_count: 1,
        })),
      );
    if (
      command === "owner_account_history" &&
      args?.account === "a0" &&
      !failed
    ) {
      failed = true;
      return Promise.reject(new Error("busy"));
    }
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  expect(useChat.getState().historyRevision).toBeNull();
  await useChat.getState().refreshRoster();
  expect(useChat.getState().historyRevision).toBe(1);
  expect(useChat.getState().historyScanQueue).toEqual([]);
  expect(
    invoke.mock.calls.filter(
      ([command, args]) =>
        command === "owner_account_history" && args.account === "a0",
    ),
  ).toHaveLength(2);
});

it("does not restart initial baselines after the bounded identity ledger evicts conversations", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_accounts")
      return Promise.resolve(
        Array.from({ length: 70 }, (_, i) => ({
          account_id: `a${i}`,
          names: [],
          device_count: 1,
        })),
      );
    return Promise.resolve([]);
  });
  for (let round = 0; round < 10; round++)
    await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.filter(
      ([command]) => command === "owner_account_history",
    ),
  ).toHaveLength(71);
  expect(useChat.getState().historyBaselines).toHaveLength(71);
  expect(Object.keys(useChat.getState().ledger)).toHaveLength(64);
});

it("rejects a snapshot completed after the account owner changed", async () => {
  let finish!: (rows: unknown[]) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_accounts")
      return Promise.resolve([
        { account_id: "friend", names: [], device_count: 1 },
      ]);
    if (command === "owner_account_history")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return Promise.resolve([]);
  });
  const pending = useChat.getState().refreshRoster();
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  useAuth.setState((state) => ({ generation: state.generation + 1 }));
  finish([{ id: "stale", from_me: false }]);
  await pending;
  expect(useChat.getState().ledger["account:friend"]).toBeUndefined();
});

it("reveals an unread identity outside the normal 200-row history and reports pruned IDs", async () => {
  invoke.mockImplementation((command: string, args?: { limit?: number }) =>
    command === "owner_account_history"
      ? Promise.resolve(
          Array.from({ length: args?.limit ?? 200 }, (_, i) => ({
            id: `row-${i}`,
            from_me: false,
            who: "peer",
            text: "line",
            wall_clock: i,
          })),
        )
      : Promise.resolve([]),
  );
  await useChat
    .getState()
    .open({ kind: "account", id: "friend", name: "Friend" });
  expect(useChat.getState().messages["account:friend"]).toHaveLength(200);
  expect(
    await useChat.getState().revealUnread("account:friend", "row-300"),
  ).toBe(true);
  expect(useChat.getState().messages["account:friend"]).toHaveLength(500);
  await useChat.getState().reload();
  expect(useChat.getState().messages["account:friend"]).toHaveLength(500);
  expect(
    await useChat.getState().revealUnread("account:friend", "pruned"),
  ).toBe(false);
});

it("clears only legacy unread on focus while retaining identified late unread", () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    unread: { "channel:team": 2 },
    ledger: { "channel:team": { late: { seen: false, late: true } } },
    unreadIds: { "channel:team": ["late"] },
    lateUnreadIds: { "channel:team": ["late"] },
  });
  useChat.getState().markLegacyActiveRead();
  expect(useChat.getState().unread["channel:team"]).toBe(1);
  expect(useChat.getState().unreadIds["channel:team"]).toEqual(["late"]);
  vi.unstubAllGlobals();
});

it("tracks identified recovered group file cards without replaying unread or own-device trays", async () => {
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        })
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
  const event = {
    conv: "team",
    is_channel: true,
    from: "peer",
    name: "file.pdf",
    size: 10,
    mime: "application/pdf",
    file_conv: "file1",
    media: false,
    event_id: "file-event",
    received_at: 42,
    arrival_kind: "catch_up",
    batch_id: "file:b",
    batch_complete: false,
  };
  captured.current!.onFile(event);
  captured.current!.onFile({ ...event, batch_complete: true });
  expect(useChat.getState().unreadIds["channel:team"]).toEqual(["file-event"]);
  expect(useChat.getState().lateUnreadIds["channel:team"]).toEqual([
    "file-event",
  ]);
  expect(useChat.getState().reception["channel:team"]).toMatchObject({
    phase: "idle",
    received: 1,
  });
  expect(useChat.getState().incomingFiles).toHaveLength(1);
  captured.current!.onFile({
    ...event,
    event_id: "own-file",
    file_conv: "file2",
    own_device: true,
  });
  expect(useChat.getState().unread["channel:team"]).toBe(1);
  expect(useChat.getState().incomingFiles).toHaveLength(1);
  stop();
});

it("discovers imported offscreen rows when reopening a baselined conversation before its queued scan", async () => {
  let imported = false;
  invoke.mockImplementation((command: string) =>
    command === "channel_history"
      ? Promise.resolve([
          {
            id: "known",
            from_me: false,
            who: "peer",
            text: "known",
            wall_clock: 100,
          },
          ...(imported
            ? [
                {
                  id: "late-import",
                  from_me: false,
                  who: "peer",
                  text: "older",
                  wall_clock: 1,
                },
              ]
            : []),
        ])
      : Promise.resolve([]),
  );
  const conversation = { kind: "channel" as const, id: "team", name: "Team" };
  await useChat.getState().open(conversation);
  expect(useChat.getState().unread["channel:team"] ?? 0).toBe(0);
  imported = true;
  await useChat.getState().open(conversation);
  expect(useChat.getState().unreadIds["channel:team"]).toEqual(["late-import"]);
  expect(useChat.getState().lateUnreadIds["channel:team"]).toEqual([
    "late-import",
  ]);
});

it("does not let a permanently failing history snapshot block a newer revision in another conversation", async () => {
  let revision = 1;
  let imported = false;
  invoke.mockImplementation((command: string, args?: { account?: string }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
      });
    if (command === "list_accounts")
      return Promise.resolve(
        ["a", "b"].map((account_id) => ({
          account_id,
          names: [],
          device_count: 1,
        })),
      );
    if (command === "owner_account_history")
      return args?.account === "a"
        ? Promise.reject(new Error("offline"))
        : Promise.resolve(imported ? [{ id: "late-b", from_me: false }] : []);
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  revision++;
  imported = true;
  await useChat.getState().refreshRoster();
  expect(useChat.getState().unreadIds["account:b"]).toEqual(["late-b"]);
});

it("rechecks a deferred active group once when recovery settles without another message", async () => {
  let reads = 0;
  invoke.mockImplementation(async (command: string) => {
    if (command === "list_channels")
      return [
        {
          channel_id: "team",
          name: "Team",
          owner: "me",
          member_count: 1,
          recovery: null,
        },
      ];
    if (command === "channel_history") reads++;
    if (command === "owner_node_identity")
      return { owner: "host", device_id: "me", account_id: "myacct" };
    return [];
  });
  await useChat.getState().refreshRoster();
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    loading: false,
    historyError: "channel:team",
    historyFailure: "pending",
    reception: { "channel:team": { phase: "catching_up", received: 1 } },
  });
  await useChat.getState().refreshChannels("team");
  await vi.waitFor(() => expect(useChat.getState().historyError).toBeNull());
  await useChat.getState().refreshChannels("team");
  expect(reads).toBe(1);
});

it("clears withdrawn host recovery evidence and retains checked-peer time", async () => {
  let recovery: { phase: string; checked_at?: number } | null = {
    phase: "waiting_for_peer",
  };
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_channels")
      return Promise.resolve([
        {
          channel_id: "team",
          name: "Team",
          owner: "me",
          member_count: 1,
          recovery,
        },
      ]);
    if (command === "channel_members")
      return Promise.resolve({ owner: "me", members: [] });
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  expect(useChat.getState().reception["channel:team"].phase).toBe("waiting");
  recovery = null;
  await useChat.getState().refreshChannels("team");
  await useChat.getState().refreshRoster();
  expect(useChat.getState().reception["channel:team"].phase).toBe("idle");
  recovery = { phase: "peer_checked", checked_at: 42 };
  await useChat.getState().refreshChannels("team");
  await useChat.getState().refreshRoster();
  expect(useChat.getState().reception["channel:team"].checkedAt).toBe(42);
});

it("preserves overflow unread during automatic legacy focus clearing and clears it only explicitly", () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    unread: { "channel:team": 1026 },
    overflowUnread: { "channel:team": 1025 },
  });
  useChat.getState().markLegacyActiveRead();
  expect(useChat.getState().unread["channel:team"]).toBe(1025);
  expect(useChat.getState().overflowUnread["channel:team"]).toBe(1025);
  useChat.getState().markActiveRead();
  expect(useChat.getState().unread["channel:team"]).toBe(0);
  expect(useChat.getState().overflowUnread["channel:team"] ?? 0).toBe(0);
  vi.unstubAllGlobals();
});

it.each([false, true])(
  "discovers messages accepted while locked from its persisted identity baseline (durable: %s)",
  async (durable) => {
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    });
    let imported = false;
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
          history_revision: 1,
          ...(durable
            ? { supports_bounded_delivery: true, runtime_id: "ready-runtime" }
            : {}),
        });
      if (command === "list_channels")
        return Promise.resolve([
          { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
        ]);
      if (command === "channel_members")
        return Promise.resolve({ owner: "me", members: [] });
      if (command === "channel_history")
        return Promise.resolve([
          { id: "before-lock", from_me: false },
          ...(imported ? [{ id: "while-locked", from_me: false }] : []),
        ]);
      return Promise.resolve([]);
    });
    useChat.setState({ unreadOwner: "host" });
    await useChat
      .getState()
      .open({ kind: "channel", id: "team", name: "Team" });
    useChat.getState().resetForLock();
    imported = true;
    const stop = useChat.getState().start();
    onTestFinished(() => {
      stop();
      vi.unstubAllGlobals();
    });
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    await vi.waitFor(() =>
      expect(useChat.getState().unreadIds["channel:team"]).toEqual([
        "while-locked",
      ]),
    );
    if (durable) {
      const historyCalls = () =>
        invoke.mock.calls.filter(([command]) => command === "channel_history")
          .length;
      const reconciledCalls = historyCalls();
      await useChat.getState().refreshRoster();
      expect(historyCalls()).toBe(reconciledCalls);
    }
  },
);

it("quietly establishes full history coverage after opening a partial presentation snapshot", async () => {
  const archive = Array.from({ length: 320 }, (_, i) => ({
    id: `old-${i}`,
    from_me: false,
    who: "peer",
    text: "old",
    wall_clock: i,
  }));
  invoke.mockImplementation((command: string, args?: { limit?: number }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      });
    if (command === "list_channels")
      return Promise.resolve([
        { channel_id: "team", name: "Team", owner: "me", member_count: 2 },
      ]);
    if (command === "channel_members")
      return Promise.resolve({ owner: "me", members: [] });
    if (command === "channel_history")
      return Promise.resolve(archive.slice(-(args?.limit ?? 200)));
    return Promise.resolve([]);
  });
  await useChat.getState().open({ kind: "channel", id: "team", name: "Team" });
  expect(useChat.getState().messages["channel:team"]).toHaveLength(200);
  await useChat.getState().refreshRoster();
  expect(useChat.getState().unread["channel:team"] ?? 0).toBe(0);
  expect(useChat.getState().unreadIds["channel:team"]).toEqual([]);
});

it("does not reload or resurrect a cleared conversation from terminal-only reception metadata", async () => {
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        })
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    reception: {
      "channel:team": {
        phase: "catching_up",
        received: 3,
        batchId: "b",
        processing: true,
      },
    },
  });
  await useChat.getState().clearConversation();
  const calls = invoke.mock.calls.length;
  captured.current!.onChannelMessage({
    channel_id: "team",
    channel_name: "Team",
    from: "me",
    text: "",
    reply_to: null,
    event_id: "erased",
    own_device: true,
    arrival_kind: "catch_up",
    batch_id: "b",
    batch_complete: true,
    reception_only: true,
  });
  expect(invoke.mock.calls).toHaveLength(calls);
  expect(useChat.getState().ledger["channel:team"]?.erased).toBeUndefined();
  expect(useChat.getState().unreadIds["channel:team"] ?? []).toEqual([]);
  expect(useChat.getState().reception["channel:team"]).toMatchObject({
    phase: "idle",
    received: 3,
  });
  const oldHandler = captured.current!.onChannelMessage;
  stop();
  useChat.getState().resetForLock();
  oldHandler({
    channel_id: "team",
    event_id: "old-owner",
    batch_id: "b",
    batch_complete: true,
    reception_only: true,
  });
  expect(useChat.getState().ledger).toEqual({});
  expect(useChat.getState().reception).toEqual({});
});

for (const kind of ["channel", "file"] as const)
  for (const persisted of [false, true]) {
    it(`preserves ${kind} identities ${persisted ? "with a disk baseline" : "on first initialization"} received during deferred boot through baseline, focus and reopen`, async () => {
      const storage = new Map<string, string>();
      vi.stubGlobal("localStorage", {
        getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value),
      });
      vi.stubGlobal("document", {
        visibilityState: "visible",
        hasFocus: () => true,
      });
      const { saveReceptionLedger, loadReceptionLedger, saveUnread } =
        await import("@/lib/unreadStorage");
      const key = "channel:team";
      if (persisted) {
        saveReceptionLedger("host", "myacct", {
          [key]: {
            "disk-read": { seen: true, late: false },
            "disk-unread": { seen: false, late: true },
          },
        });
        saveUnread("host", "myacct", { [key]: 3 });
      }
      let finish!: (value: unknown) => void;
      let identityCalls = 0;
      const identity = {
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: 1,
      };
      const ids = [
        ...(persisted ? ["disk-read", "disk-unread"] : []),
        "during-boot",
        "own-device",
        "own-history",
      ];
      const expected = persisted
        ? ["disk-unread", "during-boot"]
        : ["during-boot"];
      invoke.mockImplementation((command: string) => {
        if (command === "owner_node_identity")
          return ++identityCalls === 1
            ? new Promise((resolve) => {
                finish = resolve;
              })
            : Promise.resolve(identity);
        if (command === "list_channels")
          return Promise.resolve([
            {
              channel_id: "team",
              name: "Team",
              owner: "peer",
              member_count: 2,
            },
          ]);
        if (command === "channel_history")
          return Promise.resolve(
            ids.map((id) => ({
              id,
              from_me: id.startsWith("own-"),
              who: "peer",
              text: id,
              wall_clock: 1,
            })),
          );
        if (command === "channel_members")
          return Promise.resolve({ owner: "peer", members: [] });
        return Promise.resolve([]);
      });
      let stop = useChat.getState().start();
      try {
        expect(useChat.getState().ready).toBe(false);
        for (const id of ids) {
          const event = {
            from: id === "own-history" ? "me" : "peer",
            event_id: id,
            own_device: id === "own-device",
            arrival_kind: "catch_up",
            channel_id: "team",
            channel_name: "Team",
            is_channel: true,
            conv: "team",
            file_conv: `file-${id}`,
            name: id,
            size: 1,
            mime: "text/plain",
            media: false,
            text: id,
          };
          captured.current![kind === "channel" ? "onChannelMessage" : "onFile"](
            event,
          );
        }
        finish(identity);
        await vi.waitFor(() =>
          expect(useChat.getState().historyFullBaselines).toContain(key),
        );
        expect(new Set(useChat.getState().unreadIds[key])).toEqual(
          new Set(expected),
        );
        expect(useChat.getState().unread[key]).toBe(persisted ? 4 : 1);
        await useChat
          .getState()
          .open({ kind: "channel", id: "team", name: "Team" });
        useChat.getState().markLegacyActiveRead();
        useChat.getState().markMessagesViewed(key, ["disk-read"]);
        expect(useChat.getState().unread[key]).toBe(expected.length);
        expect(
          loadReceptionLedger("host", "myacct")[key]["during-boot"].seen,
        ).toBe(false);
        expect(loadReceptionLedger("other", "myacct")).toEqual({});
        stop();
        useChat.getState().resetForLock();
        stop = useChat.getState().start();
        await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
        expect(new Set(useChat.getState().unreadIds[key])).toEqual(
          new Set(expected),
        );
      } finally {
        stop();
        vi.unstubAllGlobals();
      }
    });
  }

for (const replacementOwner of ["other", "host"]) {
  it(`does not hydrate deferred boot events across ${replacementOwner === "host" ? "a new generation" : "an owner change"}`, async () => {
    let finish!: (value: unknown) => void;
    let calls = 0;
    invoke.mockImplementation((command: string, args?: { owner?: string }) =>
      command === "owner_node_identity"
        ? ++calls === 1
          ? new Promise((resolve) => {
              finish = resolve;
            })
          : Promise.resolve({
              owner: args?.owner,
              device_id: "new-device",
              account_id: "new-account",
            })
        : Promise.resolve([]),
    );
    const stopOld = useChat.getState().start();
    const oldHandler = captured.current!.onChannelMessage;
    oldHandler({
      channel_id: "team",
      event_id: "old-boot",
      from: "peer",
      text: "old",
    });
    stopOld();
    useAuth.setState({
      user: { id: replacementOwner, username: "new", display_name: "New" },
      generation: 1,
    });
    const stopNew = useChat.getState().start();
    try {
      finish({ owner: "host", device_id: "me", account_id: "myacct" });
      oldHandler({
        channel_id: "team",
        event_id: "late-old-boot",
        from: "peer",
        text: "old",
      });
      await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
      expect(useChat.getState().unreadOwner).toBe(replacementOwner);
      expect(useChat.getState().myAccountId).toBe("new-account");
      expect(useChat.getState().ledger).toEqual({});
      expect(useChat.getState().unread).toEqual({});
    } finally {
      stopNew();
    }
  });
}

for (const kind of ["channel", "file"] as const) {
  it(`preserves ${kind} identities received during the replacement account's second identity lookup`, async () => {
    let replacement = false;
    let replacementCalls = 0;
    let finish!: (value: unknown) => void;
    const oldIdentity = {
      owner: "host",
      device_id: "me",
      account_id: "myacct",
    };
    const newIdentity = {
      ...oldIdentity,
      device_id: "new-device",
      account_id: "new-account",
    };
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity") {
        if (!replacement) return Promise.resolve(oldIdentity);
        return ++replacementCalls === 2
          ? new Promise((resolve) => {
              finish = resolve;
            })
          : Promise.resolve(newIdentity);
      }
      if (command === "list_channels")
        return Promise.resolve([
          { channel_id: "team", name: "Team", owner: "peer", member_count: 2 },
        ]);
      if (command === "channel_history")
        return Promise.resolve(
          replacement
            ? [
                {
                  id: "new-arrival",
                  from_me: false,
                  who: "peer",
                  text: "new",
                  wall_clock: 1,
                },
              ]
            : [],
        );
      if (command === "channel_members")
        return Promise.resolve({ owner: "peer", members: [] });
      return Promise.resolve([]);
    });
    const stop = useChat.getState().start();
    try {
      await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
      captured.current!.onChannelMessage({
        channel_id: "team",
        event_id: "old-account-arrival",
        from: "peer",
        text: "old",
      });
      replacement = true;
      await useChat.getState().refreshRoster();
      expect(replacementCalls).toBe(2);
      expect(useChat.getState().ready).toBe(false);
      captured.current![kind === "channel" ? "onChannelMessage" : "onFile"]({
        channel_id: "team",
        event_id: "new-arrival",
        from: "peer",
        text: "new",
        is_channel: true,
        conv: "team",
        file_conv: "new-file",
        name: "new.txt",
        size: 1,
        mime: "text/plain",
        media: false,
      });
      finish(newIdentity);
      await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
      await useChat
        .getState()
        .open({ kind: "channel", id: "team", name: "Team" });
      useChat.getState().markLegacyActiveRead();
      expect(useChat.getState().unreadIds["channel:team"]).toEqual([
        "new-arrival",
      ]);
      expect(useChat.getState().unread["channel:team"]).toBe(1);
      expect(
        useChat.getState().ledger["channel:team"]?.["old-account-arrival"],
      ).toBeUndefined();
      expect(useChat.getState().myAccountId).toBe("new-account");
      expect(useChat.getState().identityEpoch).toBe(1);
    } finally {
      stop();
    }
  });
}

it("removes expired sender and recipient bubbles from cached conversations while idle", async () => {
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  try {
    const now = Date.now();
    const message = {
      id: "expiring",
      fromMe: true,
      who: "me",
      text: "secret",
      wallClock: now,
      replyTo: null,
      expiresAtMs: now + 1000,
    };
    useChat.setState({
      incomingFiles: [
        {
          fromName: "Friend",
          name: "permanent.txt",
          size: 1,
          mime: "text/plain",
          fileConv: "permanent",
          media: false,
        },
        {
          fromName: "Friend",
          name: "future.txt",
          size: 1,
          mime: "text/plain",
          fileConv: "future",
          media: false,
          expiresAtMs: now + 60_000,
        },
        {
          fromName: "Friend",
          name: "temporary.txt",
          size: 1,
          mime: "text/plain",
          fileConv: "file",
          media: false,
          expiresAtMs: now + 1000,
        },
      ],
      messages: {
        "account:friend": [
          message,
          { ...message, id: "retained", expiresAtMs: null },
        ],
        "channel:group": [{ ...message, id: "incoming", fromMe: false }],
      },
      reactions: {
        "account:friend": [
          { target: "expiring", emoji: "👍", count: 1, from_me: false },
          { target: "retained", emoji: "👍", count: 1, from_me: false },
        ],
      },
    });
    await vi.advanceTimersByTimeAsync(1001);
    expect(
      useChat.getState().messages["account:friend"].map((m) => m.id),
    ).toEqual(["retained"]);
    expect(useChat.getState().messages["channel:group"]).toEqual([]);
    expect(
      useChat.getState().incomingFiles.map((file) => file.fileConv),
    ).toEqual(["permanent", "future"]);
    expect(
      useChat
        .getState()
        .reactions["account:friend"].map((reaction) => reaction.target),
    ).toEqual(["retained"]);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("expires idle cached content after elapsed time even if the wall clock rolls backward", async () => {
  vi.useFakeTimers();
  const wall = Date.now();
  let elapsed = 0;
  const monotonic = vi
    .spyOn(performance, "now")
    .mockImplementation(() => elapsed);
  const stop = useChat.getState().start();
  try {
    useChat.setState({
      messages: {
        "account:friend": [
          {
            id: "rollback",
            fromMe: false,
            who: "peer",
            text: "temporary",
            wallClock: wall,
            replyTo: null,
            expiresAtMs: wall + 1000,
          },
        ],
      },
    });
    vi.setSystemTime(wall - 60_000);
    elapsed = 1001;
    await vi.advanceTimersByTimeAsync(1001);
    expect(useChat.getState().messages["account:friend"]).toEqual([]);
    expect(useChat.getState().expiryNow).toBeGreaterThanOrEqual(wall + 1000);
  } finally {
    stop();
    monotonic.mockRestore();
    vi.useRealTimers();
  }
});

it("expires cached plaintext on focus and removes lifecycle listeners on stop", () => {
  const browser = new EventTarget();
  const page = new EventTarget();
  const removeFocus = vi.spyOn(browser, "removeEventListener");
  const removeVisibility = vi.spyOn(page, "removeEventListener");
  vi.stubGlobal("window", browser);
  vi.stubGlobal("document", page);
  const stop = useChat.getState().start();
  try {
    useChat.setState({
      messages: {
        "account:friend": [
          {
            id: "suspended",
            fromMe: false,
            who: "Friend",
            text: "temporary",
            wallClock: 1,
            replyTo: null,
            expiresAtMs: Date.now() - 1,
          },
        ],
      },
    });
    browser.dispatchEvent(new Event("focus"));
    expect(useChat.getState().messages["account:friend"]).toEqual([]);
    page.dispatchEvent(new Event("visibilitychange"));
  } finally {
    stop();
    expect(removeFocus).toHaveBeenCalledWith("focus", expect.any(Function));
    expect(removeVisibility).toHaveBeenCalledWith(
      "visibilitychange",
      expect.any(Function),
    );
    vi.unstubAllGlobals();
  }
});

it("pushes group metadata into the open view and ignores foreign runtime identities", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_channels")
      return Promise.resolve([
        {
          channel_id: "team",
          name: "Renamed",
          owner: "new-owner",
          member_count: 1,
        },
      ]);
    if (command === "channel_members")
      return Promise.resolve({
        owner: "new-owner",
        members: [
          { user_id: "new-owner", name: "New", replica_enabled: false },
        ],
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    await useChat.getState().refreshRoster();
    useChat.setState({
      active: { kind: "channel", id: "team", name: "Old" },
      members: [],
      channelOwner: "old",
    });
    invoke.mockClear();
    const event = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      channel_id: "team",
    };
    captured.current!.onChannelChanged({ ...event, device_id: "retired" });
    await Promise.resolve();
    expect(invoke).not.toHaveBeenCalled();
    captured.current!.onChannelChanged(event);
    await vi.waitFor(() =>
      expect(useChat.getState().channelOwner).toBe("new-owner"),
    );
    expect(useChat.getState().active?.name).toBe("Renamed");
    expect(useChat.getState().members[0]?.replica_enabled).toBe(false);
    expect(invoke.mock.calls.some(([name]) => name === "list_peers")).toBe(
      false,
    );
  } finally {
    stop();
  }
});

it("does not refetch group members on each unchanged roster tick", async () => {
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_channels")
      return Promise.resolve([
        { channel_id: "team", name: "Team", owner: "me", member_count: 1 },
      ]);
    if (command === "channel_members")
      return Promise.resolve({ owner: "me", members: [] });
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  invoke.mockClear();
  await useChat.getState().refreshRoster();
  expect(
    invoke.mock.calls.some(
      ([name]) => name === "channel_members" || name === "list_channels",
    ),
  ).toBe(false);
});
it.each(["favorites", "members"] as const)(
  "releases %s projection reads after their deadline",
  async (lane) => {
    vi.useFakeTimers();
    let finish!: (value: unknown) => void;
    invoke.mockImplementation((command: string) =>
      command === (lane === "favorites" ? "get_favorites" : "channel_members")
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : Promise.resolve([]),
    );
    const completed = vi.fn();
    const pending = (
      lane === "favorites"
        ? useChat.getState().loadFavorites()
        : useChat.getState().open({ kind: "channel", id: "team", name: "Team" })
    ).then(completed);
    try {
      await vi.advanceTimersByTimeAsync(10_001);
      expect(completed).toHaveBeenCalledOnce();
      const favorites = useChat.getState().favorites;
      finish(
        lane === "favorites"
          ? [{ id: "late", pinned: true, custom_alias: null }]
          : { owner: "late", members: [] },
      );
      await pending;
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().favorites).toBe(favorites);
      expect(useChat.getState().channelOwner).not.toBe("late");
    } finally {
      finish([]);
      await pending;
      vi.useRealTimers();
    }
  },
);

it.each([false, true])(
  "does not replace pushed member details with an older open request (unchanged members: %s)",
  async (unchangedMembers) => {
    let finish!: (value: unknown) => void;
    let first = true;
    const members = [{ user_id: "new", name: "New" }];
    if (unchangedMembers)
      useChat.setState({
        channelOwner: "old",
        channelMembersById: { team: members },
      });
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (command === "list_channels")
        return Promise.resolve([
          { channel_id: "team", name: "Team", owner: "new", member_count: 1 },
        ]);
      if (command === "channel_members") {
        if (first) {
          first = false;
          return new Promise((resolve) => {
            finish = resolve;
          });
        }
        return Promise.resolve({
          owner: "new",
          members: [{ user_id: "new", name: "New" }],
        });
      }
      return Promise.resolve([]);
    });
    const opening = useChat
      .getState()
      .open({ kind: "channel", id: "team", name: "Team" });
    await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
    await useChat.getState().refreshChannels("team");
    finish({
      owner: "old",
      members: unchangedMembers ? members : [{ user_id: "old", name: "Old" }],
    });
    await opening;
    expect(useChat.getState().channelOwner).toBe("new");
    expect(useChat.getState().members).toEqual([
      { user_id: "new", name: "New" },
    ]);
  },
);

it("keeps newly opened member details when an earlier fallback only updates the avatar cache", async () => {
  const finishes: Array<(value: unknown) => void> = [];
  invoke.mockImplementation((command: string) => {
    if (command === "list_channels")
      return Promise.resolve([
        { channel_id: "team", name: "Team", owner: "new", member_count: 1 },
      ]);
    if (command === "channel_members")
      return new Promise((resolve) => {
        finishes.push(resolve);
      });
    return Promise.resolve([]);
  });
  const fallback = useChat.getState().refreshChannels();
  await vi.waitFor(() => expect(finishes).toHaveLength(1));
  const opening = useChat
    .getState()
    .open({ kind: "channel", id: "team", name: "Team" });
  await vi.waitFor(() => expect(finishes).toHaveLength(2));
  finishes[0]({
    owner: "older",
    members: [{ user_id: "older", name: "Older" }],
  });
  await fallback;
  finishes[1]({ owner: "new", members: [{ user_id: "new", name: "New" }] });
  await opening;
  expect(useChat.getState().channelOwner).toBe("new");
  expect(useChat.getState().members).toEqual([{ user_id: "new", name: "New" }]);
});

it("publishes slow roster snapshots without overlapping periodic identity requests", async () => {
  vi.useFakeTimers();
  let slow = false;
  const identity = { owner: "host", device_id: "me", account_id: "myacct" };
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return slow
        ? new Promise((resolve) => setTimeout(() => resolve(identity), 3000))
        : Promise.resolve(identity);
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve(
        slow ? [{ user_id: "fresh", name: "Fresh" }] : [],
      ).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    invoke.mockClear();
    slow = true;
    await vi.advanceTimersByTimeAsync(6000);
    expect(
      useChat.getState().peers.some((peer) => peer.user_id === "fresh"),
    ).toBe(true);
    expect(
      invoke.mock.calls.filter(
        ([command]) => command === "owner_node_identity",
      ),
    ).toHaveLength(2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("accepts scoped native state invalidations and ignores replaced devices", async () => {
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        })
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  try {
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    await useChat.getState().refreshRoster();
    invoke.mockClear();
    const event = {
      owner: "host",
      account_id: "myacct",
      device_id: "old",
      kind: "roster",
    };
    captured.current!.onStateChanged(event);
    await Promise.resolve();
    expect(invoke).not.toHaveBeenCalled();
    captured.current!.onStateChanged({ ...event, device_id: "me" });
    await vi.waitFor(() =>
      expect(
        invoke.mock.calls.some(
          ([command]) => command === "owner_roster_observation",
        ),
      ).toBe(true),
    );
  } finally {
    stop();
  }
});

it("ignores an old roster response before negotiating push capability", async () => {
  const { setPushStateSupport, supportsPushState } =
    await import("@/lib/syncInvalidation");
  let finish!: (value: unknown[]) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "list_peers")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return Promise.resolve([]);
  });
  const refreshing = useChat.getState().refreshRoster();
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  useAuth.setState((state) => ({ generation: state.generation + 1 }));
  setPushStateSupport("replacement");
  try {
    finish([]);
    await refreshing;
    expect(supportsPushState("replacement")).toBe(true);
  } finally {
    setPushStateSupport(null);
  }
});

it.each(["Alice", ""])(
  "tracks external channel mentions with display name %j independently of navigation",
  async (displayName) => {
    useAuth.setState({
      user: { id: "host", username: "alice", display_name: displayName },
    });
    invoke.mockImplementation((command: string) =>
      command === "owner_node_identity"
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          })
        : Promise.resolve([]),
    );
    const stop = useChat.getState().start();
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    const event = {
      channel_id: "team",
      channel_name: "Team",
      from: "peer",
      text: "@Alice hello",
      reply_to: null,
      event_id: "mention",
    };
    try {
      captured.current!.onChannelMessage(event);
      captured.current!.onChannelMessage({
        ...event,
        event_id: "ordinary",
        text: "latest message",
      });
      captured.current!.onChannelMessage({
        ...event,
        event_id: "other",
        text: "@Bob hello",
      });
      captured.current!.onChannelMessage({
        ...event,
        event_id: "own",
        own_device: true,
      });
      const entries = useChat.getState().ledger["channel:team"];
      expect(entries.mention).toMatchObject({ mentioned: true, seen: false });
      expect(entries.ordinary.mentioned).not.toBe(true);
      expect(entries.other.mentioned).not.toBe(true);
      expect(entries.own.mentioned).not.toBe(true);
      await useChat
        .getState()
        .open({ kind: "channel", id: "team", name: "Team" });
      expect(useChat.getState().ledger["channel:team"].mention.seen).toBe(
        false,
      );
    } finally {
      stop();
    }
  },
);
it("conceals pending protected messages, preserves failed retry payload, and scrubs accepted plaintext", async () => {
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
    ready: true,
  });
  let finish!: (id: string) => void;
  invoke.mockImplementation((cmd: string) =>
    cmd === "owner_enqueue_text"
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : Promise.resolve([]),
  );
  const admission = useChat
    .getState()
    .admitTextAndWait("private body", "parent", null, "authenticate");
  const pending = useChat.getState().messages["account:target"][0];
  expect(pending).toMatchObject({
    text: "",
    protection: "authenticate",
    pending: true,
    replyTo: "parent",
  });
  expect(useChat.getState().intents[pending.clientId!].payload).toMatchObject({
    text: "private body",
    protection: "authenticate",
  });
  finish("accepted-protected");
  expect(await admission).toBe(true);
  expect(JSON.stringify(useChat.getState().messages)).not.toContain(
    "private body",
  );
  expect(JSON.stringify(useChat.getState().intents)).not.toContain(
    "private body",
  );
});

it("retains bubble retry ownership for immediate protected text admission with its original protection and reply", async () => {
  useChat.setState({
    active: { kind: "channel", id: "channel", name: "Channel" },
    ready: true,
  });
  let attempts = 0;
  invoke.mockImplementation((cmd: string) =>
    cmd === "owner_new_account_group_operation_id"
      ? Promise.resolve("protected-operation")
      : cmd === "owner_submit_account_group_text"
        ? ++attempts === 1
          ? Promise.reject({
              kind: "invalid-input",
              message: "transport frame too large",
            })
          : Promise.resolve(
              committedGroupMessage(
                "protected-operation",
                "channel",
                "protected-retry",
              ),
            )
        : Promise.resolve([]),
  );
  expect(
    useChat.getState().admitText("retry secret", "parent", null, "click"),
  ).toBe(true);
  await vi.waitFor(() =>
    expect(useChat.getState().messages["channel:channel"][0].failed).toBe(true),
  );
  const failed = useChat.getState().messages["channel:channel"][0];
  expect(failed).toMatchObject({ text: "", failed: true, protection: "click" });
  expect(useChat.getState().intents[failed.clientId!].payload).toMatchObject({
    text: "retry secret",
    replyTo: "parent",
    protection: "click",
  });
  await useChat.getState().retry(failed.clientId!);
  expect(
    invoke.mock.calls
      .filter(([command]) => command === "owner_submit_account_group_text")
      .map(([, args]) => args),
  ).toEqual([
    expect.objectContaining({
      text: "retry secret",
      replyTo: "parent",
      protection: "click",
    }),
    expect.objectContaining({
      text: "retry secret",
      replyTo: "parent",
      protection: "click",
    }),
  ]);
  expect(JSON.stringify(useChat.getState().messages)).not.toContain(
    "retry secret",
  );
  expect(JSON.stringify(useChat.getState().intents)).not.toContain(
    "retry secret",
  );
});

it("keeps image protection on failed admission and retry without falling back to ordinary files", async () => {
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
    ready: true,
  });
  let attempts = 0;
  invoke.mockImplementation((command: string) =>
    command === "owner_enqueue_file"
      ? ++attempts === 1
        ? Promise.reject(new Error("offline"))
        : Promise.resolve({ id: "protected-image", fileConv: "image-conv" })
      : Promise.resolve([]),
  );
  expect(
    await useChat.getState().admitImage("/tmp/private.png", "authenticate"),
  ).toBe("failed");
  const failed = useChat.getState().messages["account:target"][0];
  expect(failed).toMatchObject({
    text: "",
    protection: "authenticate",
    failed: true,
  });
  await useChat.getState().retry(failed.clientId!);
  expect(
    invoke.mock.calls
      .filter(([command]) => command === "owner_enqueue_file")
      .map(([, args]) => args),
  ).toEqual([
    expect.objectContaining({ protection: "authenticate", media: true }),
    expect.objectContaining({ protection: "authenticate", media: true }),
  ]);
});

it("refuses protected image admission before transfer when the intent queue is full", async () => {
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
    ready: true,
  });
  invoke.mockImplementation((command: string) =>
    command === "owner_enqueue_text"
      ? new Promise(() => {})
      : Promise.resolve([]),
  );
  useChat.getState().admitText("pending", null);
  const existing = Object.values(useChat.getState().intents)[0];
  useChat.setState({
    intents: Object.fromEntries(
      Array.from({ length: SEND_INTENT_CAP }, (_, index) => [
        String(index),
        existing,
      ]),
    ),
  });
  expect(
    await useChat.getState().admitImage("/tmp/private.png", "authenticate"),
  ).toBe("refused");
  expect(Object.keys(useChat.getState().intents)).toHaveLength(SEND_INTENT_CAP);
  expect(
    invoke.mock.calls.filter(([command]) => command === "owner_enqueue_file"),
  ).toHaveLength(0);
  expect(useChat.getState().messages["account:target"]).toHaveLength(1);
});

it("projects a shared account nickname into auth and rejects retired profile events", async () => {
  const stop = useChat.getState().start();
  const user = {
    id: "host",
    username: "local-login",
    display_name: "Shared nickname",
  };
  useChat.setState({ myAccountId: "myacct", myId: "me" });
  useAuth.setState({ savedSession: "saved" });
  captured.current?.onAccountProfile({
    user,
    account_id: "myacct",
    device_id: "me",
    saved_session: "failed",
  });
  expect(useAuth.getState().user?.display_name).toBe("Shared nickname");
  expect(useAuth.getState().user?.username).toBe("local-login");
  expect(useAuth.getState().savedSession).toBe("failed");
  useAuth.setState((state) => ({ generation: state.generation + 1 }));
  captured.current?.onAccountProfile({
    user: { ...user, display_name: "Retired name" },
    account_id: "myacct",
    device_id: "me",
    saved_session: "saved",
  });
  expect(useAuth.getState().user?.display_name).toBe("Shared nickname");
  expect(useAuth.getState().savedSession).toBe("failed");
  stop();
});

it("repairs a missed nickname event through the canonical runtime identity", async () => {
  invoke.mockImplementation((command: string) =>
    Promise.resolve(
      command === "owner_node_identity"
        ? {
            owner: "host",
            device_id: "me",
            account_id: "myacct",
            display_name: "Account nickname",
          }
        : [],
    ),
  );
  await useChat.getState().refreshRoster();
  expect(useAuth.getState().user?.display_name).toBe("Account nickname");
});

it("reconciles Saved Messages imports when the own account is absent from the contact directory", async () => {
  let revision = 1;
  let imported = false;
  invoke.mockImplementation((command: string, args?: { account?: string }) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
      });
    if (command === "owner_account_history")
      return Promise.resolve(
        args?.account === "myacct" && imported
          ? [
              {
                id: "saved-on-sibling",
                from_me: true,
                who: "you",
                text: "Saved on my laptop",
                wall_clock: 1,
              },
            ]
          : [],
      );
    return Promise.resolve([]);
  });
  await useChat.getState().refreshRoster();
  expect(useChat.getState().historyBaselines).toContain("account:myacct");
  imported = true;
  revision++;
  await useChat.getState().refreshRoster();
  expect(
    useChat.getState().ledger["account:myacct"]?.["saved-on-sibling"],
  ).toBeDefined();
  expect(useChat.getState().unread["account:myacct"] ?? 0).toBe(0);
  useChat.setState({
    active: { kind: "account", id: "myacct", name: "Saved Messages" },
  });
  revision++;
  await useChat.getState().refreshRoster();
  expect(
    useChat.getState().messages["account:myacct"]?.map((row) => row.id),
  ).toEqual(["saved-on-sibling"]);
  expect(useChat.getState().messages["account:myacct"][0].fromMe).toBe(true);
});
it("linked read receipts reject another owner or account and clear on app lock", () => {
  useChat.setState({
    ...emptyReception(),
    ready: true,
    unreadOwner: "reader",
    myAccountId: "account-one",
  });
  const apply = useChat.getState().applyAccountReadReceipts;
  apply("other-owner", "account-one", "account:peer", ["wrong-owner"]);
  apply("reader", "account-two", "account:peer", ["wrong-account"]);
  expect(useChat.getState().ledger["account:peer"]).toBeUndefined();
  apply("reader", "account-one", "account:peer", ["future"]);
  expect(useChat.getState().accountSeen?.["account:peer"]).toEqual(["future"]);
  expect(useChat.getState().ledger["account:peer"].future.seen).toBe(true);
  useChat.getState().resetForLock();
  expect(useChat.getState().accountSeen).toBeUndefined();
});

it("hydrates verified startup identity and persisted reception before full runtime readiness", async () => {
  vi.useFakeTimers();
  const storage = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value),
  });
  const { saveUnread, saveReceptionLedger } =
    await import("@/lib/unreadStorage");
  saveUnread("host", "myacct", { "account:friend": 2 });
  saveReceptionLedger("host", "myacct", {
    "account:friend": { saved: { seen: false, late: false } },
  });
  let available = false;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return available
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          })
        : Promise.reject(new Error("node not started"));
    if (command === "owner_startup_identity")
      return Promise.resolve({
        owner: "host",
        startup_id: "first",
        phase: available ? "ready" : "identity",
        device_id: "me",
        account_id: "myacct",
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState()).toMatchObject({
      ready: false,
      myAccountId: "myacct",
      unreadOwner: "host",
      unread: { "account:friend": 2 },
      ledger: { "account:friend": { saved: { seen: false } } },
    });
    expect(invoke).toHaveBeenCalledWith("owner_startup_identity", {
      owner: "host",
    });
    const ledger = useChat.getState().ledger;
    available = true;
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState().ready).toBe(true);
    expect(useChat.getState().ledger).toBe(ledger);
    expect(useChat.getState().unread["account:friend"]).toBe(2);
  } finally {
    stop();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("observes installed runtime readiness on a matching reception wake before the repair timer", async () => {
  vi.useFakeTimers();
  let available = false;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return available
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          })
        : Promise.reject(new Error("node not started"));
    if (command === "owner_startup_identity") return Promise.resolve(null);
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  const hint = {
    owner: "host",
    account_id: "myacct",
    device_id: "me",
    runtime_id: "one",
  };
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(false);
    available = true;
    captured.current!.onReceptionWake({ ...hint, owner: "other-host" });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(false);

    captured.current!.onReceptionWake(hint);
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().ready).toBe(true);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("revokes staged appearance identity on a new pending or failed startup ticket", async () => {
  vi.useFakeTimers();
  let snapshot = {
    owner: "host",
    startup_id: "first",
    phase: "identity",
    device_id: "me",
    account_id: "myacct",
  };
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.reject(new Error("node not started"));
    if (command === "owner_startup_identity") return Promise.resolve(snapshot);
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().myAccountId).toBe("myacct");
    const epoch = useChat.getState().identityEpoch;
    snapshot = { ...snapshot, startup_id: "second", phase: "pending" };
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState()).toMatchObject({
      myAccountId: "",
      unreadOwner: "",
      ready: false,
    });
    expect(useChat.getState().identityEpoch).toBeGreaterThan(epoch);
    snapshot = { ...snapshot, phase: "identity" };
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState().myAccountId).toBe("myacct");
    snapshot = { ...snapshot, phase: "failed" };
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState().myAccountId).toBe("");
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("ignores a staged identity response released after logout", async () => {
  vi.useFakeTimers();
  let finish!: (value: unknown) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.reject(new Error("node not started"));
    if (command === "owner_startup_identity")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(finish).toBeDefined();
    useAuth.setState((state) => ({
      user: null,
      generation: state.generation + 1,
    }));
    finish({
      owner: "host",
      startup_id: "first",
      phase: "identity",
      device_id: "me",
      account_id: "myacct",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().myAccountId).toBe("");
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("ignores a staged identity response after a newer account identity was adopted", async () => {
  vi.useFakeTimers();
  let finish!: (value: unknown) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.reject(new Error("node not started"));
    if (command === "owner_startup_identity")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    useChat.setState((state) => ({
      myAccountId: "adopted",
      identityEpoch: state.identityEpoch + 1,
    }));
    finish({
      owner: "host",
      startup_id: "retired",
      phase: "identity",
      device_id: "me",
      account_id: "old",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().myAccountId).toBe("adopted");
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("revokes an old staged identity when a full reply races a newer pending startup", async () => {
  vi.useFakeTimers();
  let available = false;
  let observations = 0;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return available
        ? Promise.resolve({
            owner: "host",
            device_id: "me",
            account_id: "myacct",
          })
        : Promise.reject(new Error("not started"));
    if (command === "owner_startup_identity") {
      observations++;
      if (observations === 1)
        return Promise.resolve({
          owner: "host",
          startup_id: "first",
          phase: "identity",
          device_id: "me",
          account_id: "myacct",
        });
      if (observations === 2)
        return Promise.resolve({
          owner: "host",
          startup_id: "replacement",
          phase: "pending",
        });
      return Promise.reject(new Error("observation unavailable"));
    }
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().myAccountId).toBe("myacct");
    available = true;
    await vi.advanceTimersByTimeAsync(500);
    expect(useChat.getState()).toMatchObject({
      myAccountId: "",
      unreadOwner: "",
      ready: false,
      startupId: "replacement",
    });
    expect(observations).toBe(2);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it.each([
  ["https://third.example.org/catalog.json", null, true],
  ["https://third.example.org/catalog.json", 12345678900000, false],
  ["https://third.example.org/catalog.json?private=1", null, false],
] as const)(
  "stages sticker source %s with expiry %s only when eligible",
  async (url, expiry, shared) => {
    const { usePacks } = await import("./packs");
    const { splitOrigin } = await import("@/lib/stickerOrigin");
    const previous = usePacks.getState();
    const pack: import("@/lib/pack").StickerPack = {
      kind: "sticker",
      id: "cats",
      name: "Cats",
      format: 1,
      version: "1.0.0",
      stickers: [
        {
          id: "wave",
          label: "Wave",
          fallback: "👋",
          url: "data:image/jpeg;base64,/9j/2Q==",
        },
      ],
    };
    const origin = { url, sha256: "a".repeat(64) };
    usePacks.setState({
      packs: [pack],
      readPack: async () => pack,
      marketplaceOrigin: () => origin,
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    let staged: number[] = [];
    invoke.mockImplementation(
      async (cmd: string, args: { bytes: number[] }) => {
        if (cmd === "write_temp_file") {
          staged = args.bytes;
          throw new Error("stop after staging");
        }
        return [];
      },
    );
    try {
      await useChat.getState().sendSticker("pack:cats:wave", "👋", expiry);
      const { art, origin: reference } = splitOrigin(
        Uint8Array.from(staged),
        "image/jpeg",
      );
      expect([...art]).toEqual([255, 216, 255, 217]);
      expect(reference).toEqual(
        shared ? { ...origin, version: pack.version } : undefined,
      );
    } finally {
      usePacks.setState(previous, true);
    }
  },
);

// Hybrid sticker delivery keeps the chosen bytes in the ordinary retryable file intent.
it("sends installed sticker bytes as media and retries that snapshot after pack removal", async () => {
  const { usePacks } = await import("./packs");
  const { decodeStickerMedia } = await import("@/lib/stickerMedia");
  const previews = await import("./outgoingMediaPreviews");
  const create = vi.spyOn(URL, "createObjectURL");
  const fullPacks: import("@/lib/pack").CustomizationPack[] = [
    {
      kind: "sticker",
      id: "cats",
      name: "Cats",
      format: 1,
      version: "1",
      stickers: [
        {
          id: "wave",
          label: "Wave",
          fallback: "👋",
          url: "data:image/png;base64,AQID",
        },
      ],
    },
  ];
  usePacks.setState({
    packs: fullPacks,
    readPack: async (id) => fullPacks.find((pack) => pack.id === id),
  });
  let fail = true;
  invoke.mockImplementation((cmd: string) => {
    if (cmd === "write_temp_file")
      return Promise.resolve("/tmp/mt-sticker.png");
    if (cmd === "owner_enqueue_file")
      return fail
        ? Promise.reject(new Error("offline"))
        : Promise.resolve({ id: "file-event", fileConv: "file-conv" });
    return Promise.resolve([]);
  });
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
  });
  await useChat.getState().sendSticker("pack:cats:wave", "👋", 12345678900000);
  expect(
    invoke.mock.calls.find(([cmd]) => cmd === "write_temp_file")?.[1],
  ).toMatchObject({ bytes: [1, 2, 3], ext: "png" });
  const failed = useChat.getState().messages["account:target"][0];
  expect(failed.failed).toBe(true);
  const exactBlob = create.mock.calls[create.mock.calls.length - 1][0] as Blob;
  expect(Array.from(new Uint8Array(await exactBlob.arrayBuffer()))).toEqual([
    1, 2, 3,
  ]);
  expect(previews.getOutgoingMediaPreview(failed.clientId)).toBeDefined();
  create.mockRestore();
  previews.resetOutgoingMediaPreviews();
  expect(decodeStickerMedia(failed.file!)).toEqual({
    id: "pack:cats:wave",
    fallback: "👋",
    label: "Wave",
  });
  expect(
    invoke.mock.calls.some(([cmd]) => cmd === "owner_enqueue_sticker"),
  ).toBe(false);
  usePacks.setState({ packs: [] });
  fail = false;
  await useChat.getState().retry(failed.clientId!);
  const fileCalls = invoke.mock.calls.filter(
    ([cmd]) => cmd === "owner_enqueue_file",
  );
  expect(fileCalls).toHaveLength(2);
  expect(fileCalls[1][1]).toMatchObject({
    path: "/tmp/mt-sticker.png",
    media: true,
    expiresAtMs: 12345678900000,
  });
});
it("reports corrupt installed artwork without sending an id-only fallback", async () => {
  const { usePacks } = await import("./packs");
  const fullPacks: import("@/lib/pack").CustomizationPack[] = [
    {
      kind: "sticker",
      id: "cats",
      name: "Cats",
      format: 1,
      version: "1",
      stickers: [
        {
          id: "wave",
          label: "Wave",
          fallback: "👋",
          url: "data:image/png;base64,",
        },
      ],
    },
  ];
  usePacks.setState({
    packs: fullPacks,
    readPack: async (id) => fullPacks.find((pack) => pack.id === id),
  });
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
  });
  await useChat.getState().sendSticker("pack:cats:wave", "👋");
  expect(useChat.getState().error).toMatch(/sticker/i);
  expect(invoke).not.toHaveBeenCalled();
  usePacks.setState({ packs: [] });
});
it("discards staged sticker bytes after the account owner changes", async () => {
  const { usePacks } = await import("./packs");
  const fullPacks: import("@/lib/pack").CustomizationPack[] = [
    {
      kind: "sticker",
      id: "cats",
      format: 1,
      version: "1",
      name: "Cats",
      stickers: [
        {
          id: "wave",
          label: "Wave",
          fallback: "👋",
          url: "data:image/png;base64,AQID",
        },
      ],
    },
  ];
  usePacks.setState({
    packs: fullPacks,
    readPack: async (id) => fullPacks.find((pack) => pack.id === id),
  });
  let finish!: (path: string) => void;
  invoke.mockImplementation((cmd: string) =>
    cmd === "write_temp_file"
      ? new Promise<string>((resolve) => {
          finish = resolve;
        })
      : Promise.resolve(),
  );
  useChat.setState({
    active: { kind: "account", id: "target", name: "Target" },
  });
  const sending = useChat.getState().sendSticker("pack:cats:wave", "👋");
  await vi.waitFor(() => expect(finish).toBeDefined());
  useAuth.setState({ generation: 1 });
  finish("/tmp/stale-sticker.png");
  await sending;
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
    "write_temp_file",
    "delete_temp_file",
  ]);
  expect(useChat.getState().intents).toEqual({});
  usePacks.setState({ packs: [] });
});

it.each(["onDm", "onChannelMessage", "onFile", "onIntegrationMessageAccepted"])(
  "coalesces automatic history reloads from %s bursts",
  async (eventName) => {
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "owner_node_identity"
          ? { owner: "host", device_id: "me", account_id: "myacct" }
          : [],
      ),
    );
    const stop = useChat.getState().start();
    const finishes: Array<(rows: unknown[]) => void> = [];
    try {
      await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
      const kind = eventName === "onChannelMessage" ? "channel" : "account";
      const key = `${kind}:target`;
      const historyCommand =
        kind === "account" ? "owner_account_history" : "channel_history";
      const reactionCommand = "owner_reaction_summaries";
      useChat.setState({
        active: { kind, id: "target", name: "Target" },
        cacheOrder: [key],
        peers: [
          {
            user_id: "peer",
            account_id: "target",
            name: "Friend",
            addr: "127.0.0.1:1",
            post_office: false,
          },
        ],
      });
      invoke.mockImplementation((command: string) =>
        command === historyCommand
          ? new Promise((resolve) => finishes.push(resolve))
          : Promise.resolve([]),
      );
      invoke.mockClear();
      for (let index = 0; index < 100; index++) {
        captured.current![eventName]({
          owner: "host",
          account_id: "myacct",
          destination: { kind, id: "target" },
          from: "peer",
          from_name: "Friend",
          text: `event ${index}`,
          message_id: `message-${index}`,
          event_id: `message-${index}`,
          channel_id: "target",
          channel_name: "Target",
          conv: "target",
          file_conv: `file-${index}`,
          name: "file.txt",
          size: 1,
          mime: "text/plain",
          media: false,
          is_channel: false,
        });
      }
      expect(finishes).toHaveLength(1);
      expect(
        invoke.mock.calls.filter(([command]) => command === reactionCommand),
      ).toHaveLength(0);
      finishes[0]([]);
      await vi.waitFor(() => expect(finishes).toHaveLength(2));
      finishes[1]([
        {
          id: "latest",
          from_me: false,
          who: "Friend",
          text: "latest",
          wall_clock: 1,
        },
      ]);
      await vi.waitFor(() =>
        expect(useChat.getState().messages[key]?.[0]?.id).toBe("latest"),
      );
      expect(finishes).toHaveLength(2);
      expect(
        invoke.mock.calls.filter(([command]) => command === reactionCommand),
      ).toHaveLength(1);
    } finally {
      stop();
      finishes.forEach((finish) => finish([]));
    }
  },
);

it("keeps history and roster progressing while a reaction read remains physically stalled", async () => {
  vi.useFakeTimers();
  let stop: (() => void) | undefined;
  let finishReaction: (() => void) | undefined;
  let revision = 1;
  let peerName = "Before";
  let stallReactions = false;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        history_revision: revision,
        supports_push_state: true,
      });
    if (command === "list_peers" || command === "owner_roster_observation")
      return Promise.resolve([
        {
          user_id: "peer",
          account_id: "friend",
          name: peerName,
          addr: "127.0.0.1:1",
          post_office: false,
        },
      ]).then((peers) =>
        command === "owner_roster_observation"
          ? {
              peers,
              people: {},
              identity: {
                owner: "host",
                device_id: "me",
                account_id: "myacct",
                ...(useChat.getState().deliveryRuntime
                  ? { runtime_id: useChat.getState().deliveryRuntime }
                  : {}),
              },
            }
          : peers,
      );
    if (command === "list_accounts")
      return Promise.resolve([
        { account_id: "friend", device_count: 1, names: [peerName] },
      ]);
    if (command === "owner_account_history")
      return Promise.resolve([
        {
          id: "01".repeat(32),
          from_me: false,
          who: "peer",
          text: "Visible",
          wall_clock: 1,
        },
      ]);
    if (command === "owner_reaction_summaries" && stallReactions)
      return new Promise((resolve) => {
        finishReaction = () =>
          resolve({ items: [], next: null, pending: false });
      });
    return Promise.resolve([]);
  });
  try {
    stop = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    expect(useChat.getState().historyRevision).toBe(1);
    useChat.setState({
      active: { kind: "account", id: "friend", name: "Friend" },
      cacheOrder: ["account:friend"],
    });
    stallReactions = true;
    captured.current!.onIntegrationMessageAccepted({
      owner: "host",
      account_id: "myacct",
      destination: { kind: "account", id: "friend" },
    });
    await vi.advanceTimersByTimeAsync(10_001);
    expect(useChat.getState().loading).toBe(false);
    expect(useChat.getState().historyError).toBe(null);
    expect(useChat.getState().messages["account:friend"][0].text).toBe(
      "Visible",
    );
    revision = 2;
    let firstSettled = false;
    void useChat
      .getState()
      .refreshRoster()
      .then(() => {
        firstSettled = true;
      });
    await vi.advanceTimersByTimeAsync(0);
    const identityCalls = invoke.mock.calls.filter(
      ([command]) => command === "owner_node_identity",
    ).length;
    peerName = "After";
    let nextSettled = false;
    void useChat
      .getState()
      .refreshRoster()
      .then(() => {
        nextSettled = true;
      });
    await vi.advanceTimersByTimeAsync(10_001);
    expect(useChat.getState().peers[0].name).toBe("After");
    expect(useChat.getState().accounts[0].names).toEqual(["After"]);
    expect(
      invoke.mock.calls.filter(
        ([command]) => command === "owner_node_identity",
      ),
    ).toHaveLength(identityCalls + 1);
    await vi.advanceTimersByTimeAsync(10_001);
    expect(firstSettled).toBe(true);
    expect(nextSettled).toBe(true);
    expect(useChat.getState().historyRevision).toBe(2);
    expect(
      invoke.mock.calls.filter(
        ([command]) => command === "owner_reaction_summaries",
      ),
    ).toHaveLength(1);
  } finally {
    stop?.();
    stallReactions = false;
    finishReaction?.();
    await vi.advanceTimersByTimeAsync(0);
    vi.useRealTimers();
  }
});

describe("account group operation runtime", () => {
  const operationId = "ab".repeat(32);
  const conversation = { kind: "channel", id: "team", name: "Team" } as const;
  function status(
    phase: AccountGroupOperationStatus["phase"],
  ): AccountGroupOperationStatus {
    return {
      id: operationId,
      account_id: "myacct",
      group: "team",
      kind: "text",
      phase,
      primary_event: phase.kind === "committed" ? "public-event" : null,
      committed_events: phase.kind === "committed" ? ["public-event"] : [],
      executions:
        phase.kind === "committed"
          ? [
              {
                device_id: "source-device",
                phase,
                committed_events: ["public-event"],
              },
            ]
          : [],
    };
  }
  function fixture() {
    let account = "myacct";
    let observed: AccountGroupOperationStatus | null = status({
      kind: "accepted",
    });
    let readStatus = () => Promise.resolve(observed);
    let readHistory = () => Promise.resolve<unknown[]>([]);
    invoke.mockImplementation(async (command: string) => {
      if (command === "owner_node_identity")
        return {
          owner: "host",
          device_id: "me",
          account_id: account,
          supports_push_state: true,
        };
      if (command === "owner_new_account_group_operation_id")
        return operationId;
      if (command === "owner_submit_account_group_text")
        return status({ kind: "accepted" });
      if (command === "owner_account_group_operation_status")
        return readStatus();
      if (command === "owner_list_account_group_operations") return [];
      if (command === "owner_cancel_account_group_operation")
        return status({ kind: "cancelled" });
      if (command === "channel_history") return readHistory();
      if (command === "channel_members")
        return { owner: "source-device", members: [] };
      return [];
    });
    return {
      observed: (next: AccountGroupOperationStatus | null) => {
        observed = next;
      },
      readStatus: (next: typeof readStatus) => {
        readStatus = next;
      },
      readHistory: (next: typeof readHistory) => {
        readHistory = next;
      },
      account: (next: string) => {
        account = next;
      },
      push: () =>
        captured.current!.onStateChanged({
          owner: "host",
          account_id: account,
          device_id: "me",
          kind: "state",
        }),
    };
  }
  it("settles accepted work through the existing ticker only after the source commits its public event", async () => {
    vi.useFakeTimers();
    const f = fixture();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      expect(useChat.getState().messages["channel:team"][0]).toMatchObject({
        id: null,
        pending: true,
      });
      f.observed(status({ kind: "committed" }));
      await vi.advanceTimersByTimeAsync(2000);
      expect(useChat.getState().messages["channel:team"]).toEqual([
        expect.objectContaining({
          id: "public-event",
          who: "source-device",
          pending: false,
        }),
      ]);
      expect(
        useChat.getState().messages["channel:team"][0].delivery,
      ).toBeUndefined();
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("reloads and re-settles an exact canonical public event when terminal metadata lacks its source", async () => {
    vi.useFakeTimers();
    const f = fixture();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      let finish!: (rows: unknown[]) => void;
      f.readHistory(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      );
      f.observed({ ...status({ kind: "committed" }), executions: [] });
      f.push();
      await vi.advanceTimersByTimeAsync(0);
      expect(finish).toBeTypeOf("function");
      expect(useChat.getState().messages["channel:team"][0].id).toBeNull();
      finish([
        {
          id: "public-event",
          who: "canonical-source",
          from_me: true,
          text: "canonical",
          wall_clock: Date.now(),
          reply_to: null,
        },
      ]);
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().messages["channel:team"]).toEqual([
        expect.objectContaining({
          id: "public-event",
          who: "canonical-source",
          text: "canonical",
          pending: false,
        }),
      ]);
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("coalesces repeated validated pushes and ignores a deferred old-account terminal after restart", async () => {
    vi.useFakeTimers();
    const f = fixture();
    let stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("old account body", null);
      let finish!: (value: AccountGroupOperationStatus) => void;
      f.readStatus(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      );
      for (let i = 0; i < 100; i++) f.push();
      await vi.advanceTimersByTimeAsync(0);
      expect(
        invoke.mock.calls.filter(
          ([command]) => command === "owner_account_group_operation_status",
        ),
      ).toHaveLength(1);
      stop();
      f.account("new-account");
      stop = useChat.getState().start();
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().myAccountId).toBe("new-account");
      expect(useChat.getState().groupOperations).toEqual({});
      finish(status({ kind: "committed" }));
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().groupOperations).toEqual({});
      expect(useChat.getState().intents).toEqual({});
      expect(useChat.getState().messages).toEqual({});
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("re-settles an inactive terminal message when canonical history becomes available on reopening", async () => {
    vi.useFakeTimers();
    const f = fixture();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      useChat.setState({
        active: { kind: "account", id: "friend", name: "Friend" },
      });
      f.observed({ ...status({ kind: "committed" }), executions: [] });
      await vi.advanceTimersByTimeAsync(2000);
      expect(
        Object.values(useChat.getState().intents)[0].message.id,
      ).toBeNull();
      f.readHistory(async () => [
        {
          id: "public-event",
          who: "canonical-source",
          from_me: true,
          text: "canonical",
          wall_clock: Date.now(),
          reply_to: null,
        },
      ]);
      await useChat.getState().open(conversation);
      expect(useChat.getState().messages["channel:team"]).toEqual([
        expect.objectContaining({
          id: "public-event",
          who: "canonical-source",
          text: "canonical",
          pending: false,
        }),
      ]);
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("retires group metadata when the same runtime adopts a different account", async () => {
    vi.useFakeTimers();
    const f = fixture();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      useChat.setState({ groupOperationIssue: "capacity" });
      useChat.getState().setCompatibilityIssues(["one"], outdatedInvite);
      useChat.getState().setCompatibilityNotice(outdatedInvite);
      f.account("replacement-account");
      await useChat.getState().refreshRoster();
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().myAccountId).toBe("replacement-account");
      expect(useChat.getState().compatibilityByAccount).toEqual({});
      expect(useChat.getState().compatibilityNotice).toBeNull();
      expect(useChat.getState().groupOperations).toEqual({});
      expect(useChat.getState().groupOperationIssue).toBeUndefined();
      expect(useChat.getState().intents).toEqual({});
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("ignores a canonical recovery reload released after its account retires", async () => {
    vi.useFakeTimers();
    const f = fixture();
    let stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      let finish!: (rows: unknown[]) => void;
      f.readHistory(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      );
      f.observed({ ...status({ kind: "committed" }), executions: [] });
      f.push();
      await vi.advanceTimersByTimeAsync(0);
      expect(finish).toBeTypeOf("function");
      stop();
      f.account("replacement-account");
      stop = useChat.getState().start();
      await vi.advanceTimersByTimeAsync(0);
      finish([
        {
          id: "public-event",
          who: "old-source",
          from_me: true,
          text: "old body",
          wall_clock: Date.now(),
        },
      ]);
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().messages).toEqual({});
      expect(useChat.getState().intents).toEqual({});
      expect(useChat.getState().groupOperations).toEqual({});
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("drops operation tickets and issues when locking or retiring a run", async () => {
    vi.useFakeTimers();
    fixture();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      useChat.setState({ active: conversation });
      await useChat.getState().send("hello", null);
      useChat.setState({ groupOperationIssue: "observation_failed" });
      stop();
      expect(useChat.getState().groupOperations).toEqual({});
      expect(useChat.getState().groupOperationIssue).toBeUndefined();
      useChat.setState({
        groupOperations: {
          [operationId]: {
            id: operationId,
            account_id: "myacct",
            group: "team",
            kind: "text",
            stage: "unconfirmed",
            observation: 0,
          },
        },
        groupOperationIssue: "capacity",
      });
      useChat.getState().resetForLock();
      expect(useChat.getState().groupOperations).toEqual({});
      expect(useChat.getState().groupOperationIssue).toBeUndefined();
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
  it("exposes cancellation through the same coordinator and removes only the matching pending bubble", async () => {
    fixture();
    useChat.setState({ active: conversation });
    await useChat.getState().send("hello", null);
    expect(
      (await useChat.getState().cancelGroupOperation(operationId)).kind,
    ).toBe("cancelled");
    expect(useChat.getState().intents).toEqual({});
    expect(useChat.getState().messages["channel:team"]).toEqual([]);
  });
});

describe("account group message controls", () => {
  it.each(["reaction", "recall"] as const)(
    "keeps accepted %s pending until commitment",
    async (kind) => {
      const reload = vi
        .spyOn(useChat.getState(), "reload")
        .mockResolvedValue(true);
      const accepted: AccountGroupOperationStatus = {
        ...committedGroupMessage("original-control", "group", "event", kind),
        phase: { kind: "accepted" },
        primary_event: null,
        committed_events: [],
        executions: [],
      };
      invoke.mockImplementation((command: string) =>
        Promise.resolve(
          command === "owner_new_account_group_operation_id"
            ? "original-control"
            : accepted,
        ),
      );
      useChat.setState({
        active: { kind: "channel", id: "group", name: "Group" },
      });
      if (kind === "reaction")
        await useChat.getState().toggleReaction("original-target", "👍");
      else {
        expect(await useChat.getState().recallMessage("original-target")).toBe(
          true,
        );
        expect(
          useChat.getState().groupOperations?.["original-control"]
            ?.recallTarget,
        ).toBe("original-target");
      }
      expect(
        useChat.getState().groupOperations?.["original-control"]?.status?.phase
          .kind,
      ).toBe("accepted");
      expect(reload).not.toHaveBeenCalled();
      expect(invoke).toHaveBeenCalledWith(
        "owner_submit_account_group_control",
        expect.objectContaining({
          owner: "host",
          expectedAccount: "myacct",
          operationId: "original-control",
          operation:
            kind === "recall"
              ? { kind: "recall", target: "original-target" }
              : {
                  kind: "react",
                  target: "original-target",
                  emoji: "👍",
                  remove: false,
                },
        }),
      );
      useChat.getState().onGroupOperationTerminal?.({
        ...accepted,
        phase: { kind: "committed" },
      });
      expect(reload).toHaveBeenCalledOnce();
      reload.mockRestore();
    },
  );
  it("uses certified ownership independently of the physical device identifier", () => {
    expect(
      reactionFromMe(
        { target: "t", emoji: "👍", count: 2, from_me: true },
        "me",
      ),
    ).toBe(true);
    expect(
      reactionFromMe(
        { target: "t", emoji: "👍", count: 2, from_me: false },
        "me",
      ),
    ).toBe(false);
    expect(
      reactionFromMe(
        { target: "t", emoji: "👍", count: 100000, from_me: true },
        "me",
      ),
    ).toBe(true);
  });
});

it.each(["switch_group", "change_account", "retire_session"] as const)(
  "suppresses terminal message refresh after %s",
  (change) => {
    const reload = vi
      .spyOn(useChat.getState(), "reload")
      .mockResolvedValue(true);
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    const status = committedGroupMessage(
      "original",
      "group",
      "event",
      "recall",
    );
    if (change === "switch_group")
      useChat.setState({
        active: { kind: "channel", id: "other", name: "Other" },
      });
    else if (change === "change_account")
      useChat.setState({ myAccountId: "other-account" });
    else useAuth.setState({ user: null });
    useChat.getState().onGroupOperationTerminal?.(status);
    expect(reload).not.toHaveBeenCalled();
    reload.mockRestore();
  },
);

it.each(["rejected", "cancelled"] as const)(
  "does not report a %s group recall as submitted",
  async (kind) => {
    const status = {
      ...committedGroupMessage("original-control", "group", "event", "recall"),
      phase:
        kind === "rejected" ? { kind, reason: "not_authorized" } : { kind },
      primary_event: null,
      committed_events: [],
      executions: [],
    };
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "owner_new_account_group_operation_id"
          ? "original-control"
          : status,
      ),
    );
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    expect(await useChat.getState().recallMessage("original-target")).toBe(
      false,
    );
    expect(
      useChat.getState().groupOperations?.["original-control"]?.status?.phase
        .kind,
    ).toBe(kind);
  },
);
it("preserves the account DM recall command", async () => {
  invoke.mockResolvedValue(undefined);
  useChat.setState({
    active: { kind: "account", id: "friend", name: "Friend" },
  });
  const reload = vi.spyOn(useChat.getState(), "reload").mockResolvedValue(true);
  await useChat.getState().recallMessage("original-target");
  expect(invoke).toHaveBeenCalledWith("recall_message", {
    convId: "friend",
    target: "original-target",
    isChannel: false,
  });
  expect(
    invoke.mock.calls.some(
      ([command]) => command === "owner_submit_account_group_control",
    ),
  ).toBe(false);
  reload.mockRestore();
});

it.each(["react", "recall"] as const)(
  "does not submit %s after its session retires while minting",
  async (kind) => {
    let finish!: (id: string) => void;
    invoke.mockImplementation(
      () =>
        new Promise<string>((resolve) => {
          finish = resolve;
        }),
    );
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    const pending =
      kind === "react"
        ? useChat.getState().toggleReaction("target", "👍")
        : useChat.getState().recallMessage("target");
    useChat.getState().resetForLock();
    finish("original");
    await pending;
    expect(invoke).toHaveBeenCalledOnce();
    expect(useChat.getState().groupOperations).toEqual({});
  },
);

it.each(["react", "recall"] as const)(
  "retains uncertain %s acceptance under its original ticket",
  async (kind) => {
    const reload = vi
      .spyOn(useChat.getState(), "reload")
      .mockResolvedValue(true);
    invoke.mockImplementation((command: string) =>
      command === "owner_new_account_group_operation_id"
        ? Promise.resolve("original")
        : Promise.reject(new Error("lost response")),
    );
    useChat.setState({
      active: { kind: "channel", id: "group", name: "Group" },
    });
    if (kind === "react")
      await useChat.getState().toggleReaction("target", "👍");
    else await useChat.getState().recallMessage("target");
    expect(useChat.getState().groupOperations?.original).toMatchObject({
      id: "original",
      stage: "unconfirmed",
    });
    expect(reload).not.toHaveBeenCalled();
    expect(useChat.getState().error).toBeNull();
    reload.mockRestore();
  },
);

describe("delete left channel", () => {
  beforeEach(() => {
    useChat.setState({
      ready: true,
      active: { kind: "channel", id: "left", name: "Left" },
      channels: [
        {
          channel_id: "left",
          name: "Left",
          member_count: 0,
          owner: "other",
          left: true,
        },
      ],
      unread: { "channel:left": 3, "account:other": 2 },
      messages: {
        "channel:left": [
          {
            id: "old",
            fromMe: true,
            who: "me",
            text: "old group history",
            wallClock: 1,
            replyTo: null,
          },
        ],
      },
      unreadIds: { "channel:left": ["old"] },
      ledger: { "channel:left": { old: { seen: false, late: false } } },
      error: null,
    });
    invoke.mockResolvedValue(undefined);
  });
  it("removes the named chat only after persisted account-scoped deletion", async () => {
    expect(await useChat.getState().deleteLeftChannel("left")).toBe(true);
    expect(invoke).toHaveBeenCalledWith("owner_delete_left_channel", {
      owner: "host",
      expectedAccount: "myacct",
      channelId: "left",
    });
    expect(useChat.getState().channels).toEqual([]);
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().unread["channel:left"]).toBeUndefined();
    expect(useChat.getState().messages["channel:left"]).toEqual([]);
    expect(useChat.getState().unreadIds["channel:left"]).toBeUndefined();
    expect(useChat.getState().ledger["channel:left"]).toBeUndefined();
  });
  it("keeps the row and history after a failed deletion", async () => {
    invoke.mockRejectedValue(new Error("write failed"));
    expect(await useChat.getState().deleteLeftChannel("left")).toBe(false);
    expect(useChat.getState().channels).toHaveLength(1);
    expect(useChat.getState().messages["channel:left"]).toHaveLength(1);
  });
  it("does not close another conversation opened while deletion is pending", async () => {
    let finish!: () => void;
    invoke.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    const deleting = useChat.getState().deleteLeftChannel("left");
    useChat.setState({
      active: { kind: "account", id: "other", name: "Other" },
    });
    finish();
    expect(await deleting).toBe(true);
    expect(useChat.getState().active?.id).toBe("other");
  });
  it("does not apply deletion to a replacement account session", async () => {
    let finish!: () => void;
    invoke.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    const deleting = useChat.getState().deleteLeftChannel("left");
    useAuth.setState({ generation: useAuth.getState().generation + 1 });
    finish();
    expect(await deleting).toBe(false);
    expect(useChat.getState().channels).toHaveLength(1);
  });
});

describe("imported account-personal deletion", () => {
  let personal: PersonalConversationState[];
  beforeEach(() => {
    personal = [];
    useDrafts.getState().reset();
    useDrafts.setState({
      owner: "host",
      generation: 0,
      loaded: true,
      texts: { "channel:gone": "old draft", "account:friend": "friend draft" },
    });
    useChat.setState({
      ready: true,
      personalConversationStates: {},
      personalHistoryFloors: {},
      historyScanBusy: false,
      active: { kind: "channel", id: "gone", name: "Gone" },
      channels: [
        { channel_id: "gone", name: "Gone", member_count: 1, owner: "me" },
      ],
      accounts: [{ account_id: "friend", device_count: 1, names: ["Friend"] }],
      messages: {
        "channel:gone": [
          {
            id: "old",
            fromMe: false,
            who: "other",
            text: "cached history",
            wallClock: 1,
            replyTo: null,
          },
        ],
      },
    });
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
        });
      if (command === "owner_personal_conversation_states")
        return Promise.resolve(personal);
      if (command === "list_accounts")
        return Promise.resolve([
          { account_id: "friend", device_count: 1, names: ["Friend"] },
        ]);
      if (command === "list_channels")
        return Promise.resolve([
          { channel_id: "gone", name: "Gone", member_count: 1, owner: "me" },
        ]);
      if (command === "channel_members")
        return Promise.resolve({
          members: [],
          owner: "me",
          history_policy: "off",
        });
      return Promise.resolve([]);
    });
  });
  it("purges an imported completed floor, closes its chat and suppresses an older listed row", async () => {
    personal = [
      {
        conversation: { kind: "channel", id: "gone" },
        hidden: true,
        history_floor: "floor-one",
        local_cleanup_complete: true,
      },
    ];
    await useChat.getState().refreshRoster();
    expect(invoke).toHaveBeenCalledWith("owner_personal_conversation_states", {
      owner: "host",
      expectedAccount: "myacct",
    });
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().channels).toEqual([]);
    expect(useChat.getState().messages["channel:gone"]).toEqual([]);
    expect(useDrafts.getState().texts["channel:gone"]).toBeUndefined();
    expect(useDrafts.getState().texts["account:friend"]).toBe("friend draft");
  });
  it("invalidates a history response captured before sibling cleanup", async () => {
    let finish!: (rows: unknown[]) => void;
    const fallback = invoke.getMockImplementation()!;
    invoke.mockImplementation((command: string, ...args: unknown[]) =>
      command === "channel_history"
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : fallback(command, ...args),
    );
    const loading = useChat.getState().reload();
    await vi.waitFor(() => expect(finish).toBeDefined());
    personal = [
      {
        conversation: { kind: "channel", id: "gone" },
        hidden: true,
        history_floor: "floor-late",
        local_cleanup_complete: true,
      },
    ];
    await useChat.getState().refreshRoster();
    finish([
      {
        id: "old",
        who: "other",
        text: "must not return",
        from_me: false,
        wall_clock: 1,
      },
    ]);
    await loading;
    expect(useChat.getState().active).toBeNull();
    expect(useChat.getState().messages["channel:gone"]).toEqual([]);
  });
  it("does not purge an incomplete imported floor or infer deletion from row absence", async () => {
    personal = [
      {
        conversation: { kind: "channel", id: "gone" },
        hidden: true,
        history_floor: "floor-one",
        local_cleanup_complete: false,
      },
    ];
    await useChat.getState().refreshRoster();
    expect(useChat.getState().active?.id).toBe("gone");
    expect(useChat.getState().messages["channel:gone"]).toHaveLength(1);
    expect(useDrafts.getState().texts["channel:gone"]).toBe("old draft");
  });
  it("hides a removed contact without erasing kept history and clears a floor only once after reopen", async () => {
    useChat.setState({
      active: { kind: "account", id: "friend", name: "Friend" },
      messages: {
        "account:friend": [
          {
            id: "dm",
            fromMe: false,
            who: "friend",
            text: "keep",
            wallClock: 1,
            replyTo: null,
          },
        ],
      },
    });
    personal = [
      {
        conversation: { kind: "account", id: "friend" },
        hidden: true,
        history_floor: null,
        local_cleanup_complete: true,
      },
    ];
    await useChat.getState().refreshRoster();
    expect(useChat.getState().accounts).toEqual([]);
    expect(useChat.getState().messages["account:friend"]).toHaveLength(1);
    personal = [
      {
        conversation: { kind: "account", id: "friend" },
        hidden: false,
        history_floor: "floor-one",
        local_cleanup_complete: true,
      },
    ];
    await useChat.getState().refreshRoster();
    expect(useChat.getState().messages["account:friend"]).toEqual([]);
    useDrafts
      .getState()
      .edit("host", 0, "account:friend", "new draft after reopen");
    await useChat.getState().refreshRoster();
    expect(useDrafts.getState().texts["account:friend"]).toBe(
      "new draft after reopen",
    );
  });
});

it("marks all unread sources read, persists the result, and preserves later arrivals", async () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  const values = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => values.get(k) ?? null,
    setItem: (k: string, v: string) => values.set(k, v),
  });
  try {
    useChat.setState({
      ...emptyReception(
        { "channel:hidden": { old: { seen: false, late: true } } },
        { "channel:hidden": 8 },
      ),
      unreadOwner: "host",
      myAccountId: "myacct",
      ready: true,
      unread: { "channel:hidden": 9, "account:orphan": 3 },
      pendingUnknownUnread: { ghost: 2 },
      active: null,
    });
    useChat.getState().markAllRead();
    expect(
      Object.values(useChat.getState().unread).reduce((a, b) => a + b, 0),
    ).toBe(0);
    expect(useChat.getState().pendingUnknownUnread).toEqual({});
    const { loadUnread, loadPendingUnread } =
      await import("@/lib/unreadStorage");
    expect(loadUnread("host", "myacct")).toEqual({});
    expect(loadPendingUnread("host", "myacct")).toEqual({});
    expect(useChat.getState().ledger["channel:hidden"].old.seen).toBe(true);
    useChat.setState((state) => ({
      ...emptyReception({
        ...state.ledger,
        "channel:hidden": {
          ...state.ledger["channel:hidden"],
          newer: { seen: false, late: false },
        },
      }),
      unread: { "channel:hidden": 1 },
    }));
    expect(useChat.getState().unreadIds["channel:hidden"]).toEqual(["newer"]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("clears one unavailable source during history failure while preserving other unread", () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  try {
    useChat.setState({
      ready: true,
      unreadOwner: "host",
      myAccountId: "myacct",
      loading: true,
      historyError: "account:gone",
      unread: { "account:gone": 3, "channel:other": 2 },
      pendingUnknownUnread: { ghost: 4, other: 1 },
    });
    useChat.getState().markConversationRead("account:gone");
    useChat.getState().dismissPendingUnread("ghost");
    expect(useChat.getState().unread).toMatchObject({
      "account:gone": 0,
      "channel:other": 2,
    });
    expect(useChat.getState().pendingUnknownUnread).toEqual({ other: 1 });
  } finally {
    vi.unstubAllGlobals();
  }
});

it("does not clear unread through a stale or unfocused owner action", () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  try {
    useChat.setState({
      ready: true,
      unreadOwner: "retired",
      unread: { "account:a": 2 },
      pendingUnknownUnread: { ghost: 1 },
    });
    useChat.getState().markAllRead();
    expect(useChat.getState().unread["account:a"]).toBe(2);
    useChat.setState({ unreadOwner: "host" });
    vi.stubGlobal("document", {
      visibilityState: "hidden",
      hasFocus: () => false,
    });
    useChat.getState().markAllRead();
    expect(useChat.getState().pendingUnknownUnread).toEqual({ ghost: 1 });
  } finally {
    vi.unstubAllGlobals();
  }
});

it("confirmed local deletion clears only that message's unread without a read receipt", async () => {
  invoke.mockResolvedValue([]);
  useChat.setState({
    ...emptyReception({
      "account:a": {
        gone: { seen: false, late: false },
        keep: { seen: false, late: false },
      },
    }),
    active: { kind: "account", id: "a", name: "A" },
    unread: { "account:a": 2 },
  });
  await useChat.getState().deleteMessage("gone");
  expect(useChat.getState().unreadIds["account:a"]).toEqual(["keep"]);
  expect(useChat.getState().unread["account:a"]).toBe(1);
  expect(useChat.getState().ledger["account:a"].gone.seen).toBe(false);
});

it("conversation clearing preserves an unread arrival admitted while the clear request is pending", async () => {
  let finish!: () => void;
  invoke.mockImplementation((command: string) =>
    command === "clear_conversation"
      ? new Promise<void>((resolve) => {
          finish = resolve;
        })
      : Promise.resolve([]),
  );
  useChat.setState({
    ...emptyReception({ "account:a": { old: { seen: false, late: false } } }),
    active: { kind: "account", id: "a", name: "A" },
    unread: { "account:a": 1 },
  });
  const clearing = useChat.getState().clearConversation();
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  useChat.setState((state) => ({
    ...emptyReception({
      ...state.ledger,
      "account:a": {
        ...state.ledger["account:a"],
        newer: { seen: false, late: false },
      },
    }),
    unread: { "account:a": 2 },
  }));
  finish();
  await clearing;
  expect(useChat.getState().unreadIds["account:a"]).toEqual(["newer"]);
  expect(useChat.getState().unread["account:a"]).toBe(1);
});

it("allows explicit clearing during a node outage after account ownership was verified", () => {
  vi.stubGlobal("document", {
    visibilityState: "visible",
    hasFocus: () => true,
  });
  try {
    useChat.setState({
      ready: false,
      unreadOwner: "host",
      myAccountId: "myacct",
      unread: { "account:orphan": 2 },
      pendingUnknownUnread: { ghost: 1 },
    });
    useChat.getState().markAllRead();
    expect(useChat.getState().unread["account:orphan"]).toBe(0);
    expect(useChat.getState().pendingUnknownUnread).toEqual({});
  } finally {
    vi.unstubAllGlobals();
  }
});

it("requests reaction summaries only for the bounded displayed message targets", async () => {
  const ids = Array.from({ length: 130 }, (_, index) =>
    index.toString(16).padStart(64, "0"),
  );
  invoke.mockImplementation((command: string) => {
    if (command === "owner_account_history")
      return Promise.resolve(
        ids.map((id) => ({
          id,
          from_me: false,
          who: "peer",
          text: "visible",
          wall_clock: 1,
          reply_to: null,
        })),
      );
    if (command === "owner_reaction_summaries")
      return Promise.resolve({ items: [], next: null, pending: false });
    return Promise.resolve([]);
  });
  await useChat.getState().open({ kind: "account", id: "a1", name: "A" });
  await vi.waitFor(() => {
    const requests = invoke.mock.calls.filter(
      ([command]) => command === "owner_reaction_summaries",
    );
    expect(requests.length).toBe(3);
    expect(requests.flatMap(([, args]) => args.targets).sort()).toEqual(ids);
    expect(
      requests.every(
        ([, args]) => args.targets.length <= 64 && args.owner === "host",
      ),
    ).toBe(true);
  });
  expect(
    invoke.mock.calls.some(([command]) => command === "account_reactions"),
  ).toBe(false);
});

it("does not hold visible history behind a pending reaction projection", async () => {
  let release!: (value: unknown) => void;
  const pending = new Promise((resolve) => {
    release = resolve;
  });
  invoke.mockImplementation((command: string) => {
    if (command === "owner_account_history")
      return Promise.resolve([
        {
          id: "01".repeat(32),
          from_me: false,
          who: "peer",
          text: "visible",
          wall_clock: 1,
          reply_to: null,
        },
      ]);
    if (
      command === "owner_reaction_summaries" ||
      command === "account_reactions"
    )
      return pending;
    return Promise.resolve([]);
  });
  const opening = useChat
    .getState()
    .open({ kind: "account", id: "a1", name: "A" });
  try {
    await vi.waitFor(() => {
      expect(useChat.getState().messages["account:a1"]?.[0]?.text).toBe(
        "visible",
      );
      expect(useChat.getState().loading).toBe(false);
    });
  } finally {
    release({ items: [], next: null, pending: false });
    await opening;
  }
});

it("does not advance the presentation clock when no content expires", async () => {
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const now = useChat.getState().expiryNow;
    await vi.advanceTimersByTimeAsync(30_000);
    expect(useChat.getState().expiryNow).toBe(now);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("hides retained history and unread entries on the local deadline without a wire expiry", async () => {
  const { useSettings } = await import("./settings");
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  const local = useSettings.getState().local;
  try {
    const wallClock = Date.now();
    const row = {
      id: "short",
      fromMe: false,
      who: "Friend",
      text: "private",
      wallClock,
      replyTo: null,
    };
    useChat.setState({
      messages: { "account:a": [row] },
      searchTarget: {
        key: "account:a",
        request: 1,
        reference: { kind: "account", target: "a", message_id: "short" },
        context: [row, { ...row, id: "later", wallClock: wallClock + 10000 }],
      },
      ledger: {
        "account:a": { short: { wallClock, seen: false, late: false } },
      },
    });
    useSettings.getState().installLocal({ retention_seconds: 2 });
    await vi.advanceTimersByTimeAsync(1999);
    expect(useChat.getState().messages["account:a"]).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(useChat.getState().messages["account:a"]).toEqual([]);
    expect(useChat.getState().ledger["account:a"].short.suppressed).toBe(true);
    expect(useChat.getState().searchTarget).toMatchObject({
      context: [{ id: "later" }],
    });
    useSettings.getState().installLocal({ hidden_through_ms: wallClock });
    useChat.setState({ messages: { "account:a": [row] } });
    await Promise.resolve();
    expect(useChat.getState().messages["account:a"]).toEqual([]);
  } finally {
    stop();
    useSettings.setState({ local });
    vi.useRealTimers();
  }
});

it("expires content at its exact deadline between former polling ticks", async () => {
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  try {
    const now = Date.now();
    useChat.setState({
      messages: {
        "account:friend": [
          {
            id: "exact-deadline",
            fromMe: false,
            who: "Friend",
            text: "temporary",
            wallClock: now,
            replyTo: null,
            expiresAtMs: now + 10500,
          },
        ],
      },
    });
    await vi.advanceTimersByTimeAsync(10499);
    expect(useChat.getState().messages["account:friend"]).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(useChat.getState().messages["account:friend"]).toEqual([]);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("retires an already-due expiry after state publication without another timer tick", async () => {
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  try {
    const now = Date.now();
    const message = {
      id: "due-before-publication",
      fromMe: false,
      who: "Friend",
      text: "temporary",
      wallClock: now,
      replyTo: null,
      expiresAtMs: now + 1000,
    };
    useChat.setState({ messages: { "account:friend": [message] } });
    // Move the wall clock without dispatching the original deadline timer.
    // Another state publication must not replace that due work with a timer
    // that requires an additional clock tick to retire the same message.
    vi.setSystemTime(now + 1001);
    useChat.setState({ messages: { "account:friend": [message] } });
    await Promise.resolve();
    expect(useChat.getState().messages["account:friend"]).toEqual([]);
    expect(useChat.getState().expiryNow).toBeGreaterThanOrEqual(now + 1001);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("does not apply a queued due expiry after its chat owner stops", async () => {
  vi.useFakeTimers();
  const stop = useChat.getState().start();
  try {
    const now = Date.now();
    const message = {
      id: "replacement-content",
      fromMe: false,
      who: "Friend",
      text: "retained by replacement",
      wallClock: now,
      replyTo: null,
      expiresAtMs: now - 1,
    };
    useChat.setState({ messages: { "account:friend": [message] } });
    stop();
    const expiryNow = useChat.getState().expiryNow;
    await Promise.resolve();
    expect(useChat.getState().messages["account:friend"]).toEqual([message]);
    expect(useChat.getState().expiryNow).toBe(expiryNow);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("keeps roster reconciliation quiet with native push after startup", async () => {
  vi.useFakeTimers();
  const { setPushStateSupport } = await import("@/lib/syncInvalidation");
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve({
          owner: "host",
          device_id: "me",
          account_id: "myacct",
          supports_push_state: true,
        })
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(2100);
    setPushStateSupport("host");
    const reads = () =>
      invoke.mock.calls.filter(([command]) => command === "list_peers").length;
    const before = reads();
    expect(before).toBeGreaterThan(0);
    expect(useChat.getState().ready).toBe(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(reads()).toBe(before);
  } finally {
    stop();
    setPushStateSupport(null);
    vi.useRealTimers();
  }
});

it.each(["documents", "sync_status", "read_receipts"])(
  "keeps qualified %s reception changes out of settled group and personal queries",
  async (domain) => {
    vi.useFakeTimers();
    const values = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
    });
    const scope = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      runtime_id: "installed",
    };
    const cursor = { epoch: "0123456789abcdef0123456789abcdef", sequence: "0" };
    let kinds: unknown = ["state"];
    const changes: string[] = [];
    const scopes: unknown[] = [];
    const unsubscribe = subscribeSyncInvalidation((change) => {
      changes.push(change.kind);
      scopes.push(change.scope);
    });
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return Promise.resolve({
          ...scope,
          supports_bounded_delivery: true,
          supports_push_state: true,
        });
      if (command === "list_channels")
        return Promise.resolve(
          ["first", "second"].map((channel_id) => ({
            channel_id,
            name: channel_id,
            owner: "me",
            member_count: 1,
          })),
        );
      if (command === "channel_members")
        return Promise.resolve({
          owner: "me",
          members: [{ user_id: "me", name: "Owner" }],
          history_policy: "off",
        });
      if (command === "owner_reception_page")
        return Promise.resolve({
          scope,
          token: "page",
          after: cursor,
          next: cursor,
          through: cursor,
          complete: true,
          receipts: [{ kind: "state", event: { kinds } }],
        });
      if (command === "owner_reception_ack") return Promise.resolve(false);
      return Promise.resolve([]);
    });
    const stop = useChat.getState().start();
    const groupCalls = () => ({
      groups: invoke.mock.calls.filter(([name]) => name === "list_channels")
        .length,
      members: invoke.mock.calls.filter(([name]) => name === "channel_members")
        .length,
      personal: invoke.mock.calls.filter(
        ([name]) => name === "owner_personal_conversation_states",
      ).length,
    });
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(Object.keys(useChat.getState().channelMembersById).sort()).toEqual(
        ["first", "second"],
      );
      invoke.mockClear();
      changes.length = 0;
      scopes.length = 0;
      kinds = [domain];
      captured.current!.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(groupCalls()).toEqual({ groups: 0, members: 0, personal: 0 });
      expect(changes).toEqual(["state"]);
      expect(scopes).toEqual([domain]);
      // Broad events still read current personal authority. Group repair joins
      // the existing roster lane and can reuse the recent group projection.
      invoke.mockClear();
      kinds = [domain, "state"];
      captured.current!.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(groupCalls()).toEqual({ groups: 0, members: 0, personal: 1 });
      // Future direct-event domains also retain conservative legacy recovery.
      invoke.mockClear();
      captured.current!.onStateChanged({
        ...scope,
        kind: "unknown-future-domain",
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(groupCalls()).toEqual({ groups: 0, members: 0, personal: 1 });
    } finally {
      stop();
      unsubscribe();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  },
);

it("keeps retained terminal group tickets off the fast observation timer", async () => {
  vi.useFakeTimers();
  controlCommands();
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    useChat.setState({
      groupOperations: {
        done: {
          id: "done",
          account_id: "myacct",
          group: "team",
          kind: "text",
          stage: "observed",
          observation: 1,
          status: committedGroupMessage("done", "team", "event"),
        },
      },
    });
    await useChat.getState().refreshGroupOperations();
    const calls = () =>
      invoke.mock.calls.filter(
        ([cmd]) => cmd === "owner_list_account_group_operations",
      ).length;
    const baseline = calls();
    await vi.advanceTimersByTimeAsync(8000);
    expect(calls()).toBe(baseline);
    captured.current!.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "state",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(calls()).toBeGreaterThan(baseline);
    const afterEvent = calls();
    await vi.advanceTimersByTimeAsync(8000);
    expect(calls()).toBe(afterEvent);
    await vi.advanceTimersByTimeAsync(300_000);
    expect(calls()).toBeGreaterThan(afterEvent);
  } finally {
    stop();
    vi.useRealTimers();
  }
});

it("coalesces group checks on restore without losing an independent invalidation", async () => {
  vi.useFakeTimers();
  const host = new EventTarget();
  const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
  vi.stubGlobal("window", host);
  vi.stubGlobal("document", page);
  const list = "owner_list_account_group_operations";
  const calls = () => invoke.mock.calls.filter(([cmd]) => cmd === list).length;
  let hold = false;
  let release!: () => void;
  controlCommands((command) => {
    if (hold && command === list)
      return new Promise((resolve) => {
        release = () => resolve([]);
      });
  });
  const stop = useChat.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    invoke.mockClear();
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    host.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(calls()).toBe(0);
    page.visibilityState = "visible";
    page.dispatchEvent(new Event("visibilitychange"));
    host.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(calls()).toBe(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls()).toBe(1);

    hold = true;
    host.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(calls()).toBe(2);
    captured.current!.onStateChanged({
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      kind: "state",
    });
    hold = false;
    release();
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls()).toBe(3);
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls()).toBe(3);
  } finally {
    stop();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("keeps unknown group admission on fast observation and activation prompt", async () => {
  vi.useFakeTimers();
  const target = new EventTarget();
  vi.stubGlobal("window", target);
  controlCommands();
  const stop = useChat.getState().start();
  const calls = () =>
    invoke.mock.calls.filter(
      ([cmd]) => cmd === "owner_list_account_group_operations",
    ).length;
  try {
    await vi.advanceTimersByTimeAsync(0);
    useChat.setState({
      groupOperations: {
        waiting: {
          id: "waiting",
          account_id: "myacct",
          group: "team",
          kind: "text",
          stage: "unconfirmed",
          observation: 1,
        },
      },
    });
    const before = calls();
    await vi.advanceTimersByTimeAsync(2000);
    expect(calls()).toBeGreaterThan(before);
    useChat.setState({ groupOperations: {} });
    const quiet = calls();
    await vi.advanceTimersByTimeAsync(8000);
    expect(calls()).toBe(quiet);
    target.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(calls()).toBeGreaterThan(quiet);
  } finally {
    stop();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it.each(["held", "failed", "unfocused"])(
  "shares one ordinary roster observation while %s group work cannot block chat",
  async (mode) => {
    vi.useFakeTimers();
    const storage = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
    });
    const page = Object.assign(new EventTarget(), {
      visibilityState: "visible",
      hasFocus: () => mode !== "unfocused",
    });
    vi.stubGlobal("document", page);
    const host = new EventTarget();
    vi.stubGlobal("window", host);
    const scope = {
      owner: "host",
      account_id: "myacct",
      device_id: "me",
      runtime_id: "installed",
    };
    const identity = { ...scope, supports_bounded_delivery: true };
    const peer = {
      user_id: "friend-device",
      account_id: "friend",
      name: "Friend",
      addr: "new",
      post_office: false,
    };
    let release!: (value: { unchanged: true }) => void;
    let rejectGroup!: (error: Error) => void;
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity") return Promise.resolve(identity);
      if (command === "owner_startup_identity")
        return Promise.resolve({
          ...scope,
          startup_id: scope.runtime_id,
          phase: "ready",
        });
      if (command === "owner_reception_page") {
        const cursor = {
          epoch: "0123456789abcdef0123456789abcdef",
          sequence: "0",
        };
        return Promise.resolve({
          scope,
          token: "initial",
          after: cursor,
          next: cursor,
          through: cursor,
          complete: true,
          receipts: [],
        });
      }
      if (command === "owner_reception_ack") return Promise.resolve(false);
      if (command === "get_presence")
        return Promise.resolve({
          people: {},
          groups: {},
          groups_revision: "a".repeat(64),
        });
      if (command === "owner_roster_observation")
        return Promise.resolve({
          identity,
          peers: [peer],
          people: {
            friend: {
              online: true,
              last_seen_secs: 0,
              online_expires_in_secs: 15,
            },
          },
        });
      if (command === "owner_presence_if_groups_changed")
        return new Promise((resolve, reject) => {
          release = resolve;
          rejectGroup = reject;
        });
      return Promise.resolve([]);
    });
    const stopChat = useChat.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    const stopPresence = usePresence.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState()).toMatchObject({
        ready: true,
        installedRuntime: scope.runtime_id,
        deliveryRuntime: scope.runtime_id,
      });
      invoke.mockClear();
      captured.current?.onPhoneRemarksChanged?.({
        ...scope,
        runtime_id: "retired",
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).not.toHaveBeenCalled();
      captured.current?.onPhoneRemarksChanged?.(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).toHaveBeenCalledWith("get_favorites", {
        owner: scope.owner,
      });
      invoke.mockClear();
      captured.current?.onRosterChanged({ ...scope, runtime_id: "retired" });
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).not.toHaveBeenCalled();
      page.visibilityState = "hidden";
      page.dispatchEvent(new Event("visibilitychange"));
      for (let i = 0; i < 10; i++) captured.current?.onRosterChanged(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).not.toHaveBeenCalled();
      captured.current?.onReceptionWake(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke.mock.calls.map(([command]) => command)).toEqual([
        "owner_reception_page",
        "owner_reception_ack",
      ]);
      invoke.mockClear();
      page.visibilityState = "visible";
      captured.current?.onRosterChanged(scope);
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().peers).toEqual([peer]);
      expect(
        invoke.mock.calls.filter(([cmd]) => cmd === "owner_roster_observation"),
      ).toHaveLength(1);
      expect(
        invoke.mock.calls.filter(
          ([cmd]) => cmd === "owner_presence_if_groups_changed",
        ),
      ).toHaveLength(1);
      expect(
        invoke.mock.calls.filter(
          ([cmd]) =>
            cmd === "get_presence" ||
            cmd === "list_peers" ||
            cmd === "owner_node_identity" ||
            cmd === "owner_reception_page" ||
            cmd === "owner_reception_ack",
        ),
      ).toHaveLength(0);
      if (mode === "unfocused") {
        release({ unchanged: true });
        await vi.advanceTimersByTimeAsync(0);
        const count = (name: string) =>
          invoke.mock.calls.filter(([cmd]) => cmd === name).length;
        const roster = "owner_roster_observation";
        const groups = "owner_presence_if_groups_changed";
        for (let i = 0; i < 2; i++) {
          await vi.advanceTimersByTimeAsync(1000);
          captured.current?.onRosterChanged(scope);
          await vi.advanceTimersByTimeAsync(0);
        }
        expect([count(roster), count(groups)]).toEqual([1, 1]);
        const pages = count("owner_reception_page");
        captured.current?.onReceptionWake(scope);
        await vi.advanceTimersByTimeAsync(0);
        expect(count("owner_reception_page")).toBe(pages + 1);
        await vi.advanceTimersByTimeAsync(1000);
        expect([count(roster), count(groups)]).toEqual([2, 2]);
        // Thirty renewals, one per second, including the first three above.
        for (let second = 3; second < 30; second++) {
          if (second % 3 === 0) release({ unchanged: true });
          captured.current?.onRosterChanged(scope);
          await vi.advanceTimersByTimeAsync(1000);
        }
        expect([count(roster), count(groups)]).toEqual([11, 11]);
        release({ unchanged: true });
        await vi.advanceTimersByTimeAsync(0);
        captured.current?.onRosterChanged(scope);
        page.visibilityState = "hidden";
        page.dispatchEvent(new Event("visibilitychange"));
        await vi.advanceTimersByTimeAsync(3000);
        expect([count(roster), count(groups)]).toEqual([11, 11]);
        invoke.mockClear();
        page.visibilityState = "visible";
        page.dispatchEvent(new Event("visibilitychange"));
        host.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(10);
        expect(count("list_peers")).toBeGreaterThan(0);
        expect(count("owner_reception_page")).toBe(1);
        expect(count("owner_reception_ack")).toBe(1);
        return;
      }
      if (mode === "failed") rejectGroup(new Error("group storage failed"));
      else release({ unchanged: true });
      await vi.advanceTimersByTimeAsync(0);
      if (mode === "failed")
        expect(usePresence.getState().unavailable).toBe(true);
      else expect(usePresence.getState().map.friend.online).toBe(true);
      invoke.mockClear();
      page.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke.mock.calls.map(([command]) => command)).toContain(
        "get_presence",
      );
      expect(invoke.mock.calls.map(([command]) => command)).toContain(
        "list_peers",
      );
    } finally {
      stopPresence();
      stopChat();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  },
);

it.each(["identity", "peers"])(
  "retains distinct %s failure behavior on a qualified roster event",
  async (phase) => {
    vi.useFakeTimers();
    let fail = false;
    const identity = { owner: "host", device_id: "me", account_id: "myacct" };
    invoke.mockImplementation((command: string) => {
      if (command === "owner_node_identity")
        return fail && phase === "identity"
          ? Promise.reject(new Error("identity unavailable"))
          : Promise.resolve(identity);
      if (command === "owner_roster_observation")
        return Promise.reject(new Error("peer storage failed"));
      return Promise.resolve([]);
    });
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().ready).toBe(true);
      invoke.mockClear();
      fail = true;
      captured.current?.onStateChanged({ ...identity, kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().ready).toBe(phase !== "identity");
      expect(
        invoke.mock.calls.filter(([cmd]) => cmd === "owner_roster_observation"),
      ).toHaveLength(1);
      expect(
        invoke.mock.calls.filter(([cmd]) => cmd === "owner_node_identity"),
      ).toHaveLength(1);
    } finally {
      stop();
      vi.useRealTimers();
    }
  },
);

it("retires the event ticket when the same account runtime generation changes before demand", async () => {
  vi.useFakeTimers();
  const identity = { owner: "host", device_id: "me", account_id: "myacct" };
  invoke.mockImplementation((command: string) =>
    command === "owner_node_identity"
      ? Promise.resolve(identity)
      : Promise.resolve([]),
  );
  const stop = useChat.getState().start();
  let ticket: import("@/lib/syncInvalidation").RosterTicket | undefined;
  const unsubscribe = subscribeSyncInvalidation((change) => {
    if (change.kind === "roster") ticket = change.rosterObservation;
  });
  try {
    await vi.advanceTimersByTimeAsync(0);
    invoke.mockClear();
    captured.current?.onStateChanged({ ...identity, kind: "roster" });
    useChat.setState((state) => ({ identityEpoch: state.identityEpoch + 1 }));
    await expect(ticket!.read("host")).rejects.toThrow("retired");
    await vi.advanceTimersByTimeAsync(0);
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "owner_roster_observation"),
    ).toHaveLength(0);
  } finally {
    unsubscribe();
    stop();
    vi.useRealTimers();
  }
});

it.each(["document", "native"])(
  "restores group custody once for the current channel after hidden delivery and recovery hints (%s)",
  async (mode) => {
    const native = await import("@/lib/nativeWindowVisibility");
    vi.useFakeTimers();
    let notify!: () => void;
    const minimized = vi
      .spyOn(native, "isNativeWindowMinimized")
      .mockReturnValue(mode === "native");
    const subscription = vi
      .spyOn(native, "subscribeNativeWindowMinimized")
      .mockImplementation((changed) => {
        notify = changed;
        return () => {};
      });
    const page = Object.assign(new EventTarget(), {
      visibilityState: mode === "document" ? "hidden" : "visible",
    });
    vi.stubGlobal("document", page);
    vi.stubGlobal("window", new EventTarget());
    const identity = mockContactRoster(() => []);
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(useChat.getState().ready).toBe(true);
      const own = {
        id: "old",
        fromMe: true,
        who: "me",
        text: "sample",
        replyTo: null,
        wallClock: 1,
        replicas: 1,
      };
      useChat.setState({
        active: { kind: "channel", id: "old", name: "Old" },
        messages: {
          "channel:old": [own],
          "account:peer": [{ ...own, id: "private", delivery: "awaiting" }],
          "channel:new": Array.from({ length: 257 }, (_, i) => ({
            ...own,
            id: String(i),
          })),
        },
      });
      const calls = () =>
        invoke.mock.calls.filter(([cmd]) => cmd === "channel_custody_statuses");
      for (let i = 0; i < 10; i++)
        captured.current!.onStateChanged({ ...identity, kind: "delivery" });
      await vi.advanceTimersByTimeAsync(5 * 60_000);
      expect(calls()).toHaveLength(0);
      useChat.setState({ active: { kind: "channel", id: "new", name: "New" } });
      if (mode === "native") {
        // A native restore must survive a private receipt using the same reader.
        let release!: (rows: unknown[]) => void;
        invoke.mockImplementationOnce(
          () => new Promise((resolve) => (release = resolve)),
        );
        const delivery = useChat
          .getState()
          .refreshStatuses({ kind: "account", id: "peer", name: "Peer" });
        minimized.mockReturnValue(false);
        notify();
        await vi.advanceTimersByTimeAsync(0);
        expect(calls()).toHaveLength(0);
        release([{ id: "private", status: "delivered" }]);
        await delivery;
        expect(useChat.getState().messages["account:peer"][0].delivery).toBe(
          "delivered",
        );
      } else {
        page.visibilityState = "visible";
        page.dispatchEvent(new Event("visibilitychange"));
        window.dispatchEvent(new Event("focus"));
      }
      await vi.advanceTimersByTimeAsync(0);
      expect(
        calls().map(([, args]) => [args.channelId, args.ids.length]),
      ).toEqual([
        ["new", 256],
        ["new", 1],
      ]);
      expect(useChat.getState().messages["channel:old"][0]).toBe(own);
    } finally {
      stop();
      minimized.mockRestore();
      subscription.mockRestore();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  },
);

it("updates an existing one-copy group row to two on a native delivery invalidation", async () => {
  let replicas = 1;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
      });
    if (command === "owner_delivery_statuses")
      return Promise.resolve([{ id: "dm-one", status: "delivered" }]);
    if (command === "channel_custody_statuses")
      return Promise.resolve([
        { id: "confirmed-group-message", replicas, post_offices: 1 },
      ]);
    return Promise.resolve([]);
  });
  const stop = useChat.getState().start();
  try {
    await vi.waitFor(() => expect(useChat.getState().ready).toBe(true));
    useChat.setState({
      active: { kind: "channel", id: "team", name: "Team" },
      messages: {
        "channel:team": [
          {
            id: "confirmed-group-message",
            fromMe: true,
            who: "me",
            text: "hello",
            replyTo: null,
            wallClock: 1,
            replicas: 1,
            postOfficeCopies: 1,
          },
        ],
      },
    });
    const before = useChat.getState().messages["channel:team"][0];
    invoke.mockClear();
    for (const kind of ["files", "private_delivery"] as const) {
      captured.current!.onStateChanged({
        owner: "host",
        device_id: "me",
        account_id: "myacct",
        kind,
      });
      await Promise.resolve();
    }
    expect(
      invoke.mock.calls.some(([cmd]) => cmd === "channel_custody_statuses"),
    ).toBe(false);
    expect(useChat.getState().messages["channel:team"][0]).toBe(before);
    replicas = 2;
    captured.current!.onStateChanged({
      owner: "host",
      device_id: "me",
      account_id: "myacct",
      kind: "delivery",
    });
    await vi.waitFor(() =>
      expect(useChat.getState().messages["channel:team"][0].replicas).toBe(2),
    );
    expect(useChat.getState().messages["channel:team"][0]).not.toBe(before);
    expect(
      useChat.getState().messages["channel:team"][0].postOfficeCopies,
    ).toBe(1);
    await vi.waitFor(() => expect(useChat.getState().statusBusy).toBe(false));
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
      messages: {
        "account:target": [
          {
            id: "dm-one",
            fromMe: true,
            who: "me",
            text: "hello",
            replyTo: null,
            wallClock: 1,
            delivery: "awaiting",
          },
        ],
      },
    });
    captured.current!.onStateChanged({
      owner: "host",
      device_id: "me",
      account_id: "myacct",
      kind: "private_delivery",
    });
    await vi.waitFor(() =>
      expect(useChat.getState().messages["account:target"][0].delivery).toBe(
        "delivered",
      ),
    );
  } finally {
    stop();
  }
});

it("resends saved bytes after pack removal and records recents only on acceptance", async () => {
  const { usePacks } = await import("./packs");
  const { personal } = await import("@/lib/personalStickers");
  const { encodeStickerMediaName } = await import("@/lib/stickerMedia");
  const previous = usePacks.getState();
  const readPack = vi.fn();
  usePacks.setState({
    packs: [],
    scope: { owner: "local", account: "me" },
    readPack,
  });
  try {
    const lib = personal()!;
    const id = "pack:cats:wave";
    const name = encodeStickerMediaName(id, "👋", "png", "Wave");
    const row = {
      hash: "a".repeat(64),
      name,
      mime: "image/png",
      size: 3,
      rank: 1,
      recent: null,
      version: null,
      pending: false,
    };
    const asset = {
      id,
      label: "Wave",
      emoji: "👋",
      url: "data:image/png;base64,AQID",
    };
    vi.spyOn(lib, "read").mockResolvedValue(asset);
    const recent = vi.spyOn(lib, "add").mockResolvedValue(true);
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "write_temp_file")
        return Promise.resolve("/tmp/saved-sticker.png");
      if (cmd === "owner_enqueue_file")
        return Promise.resolve({ id: "file-event", fileConv: "file-conv" });
      return Promise.resolve([]);
    });
    useChat.setState({
      active: { kind: "account", id: "target", name: "Target" },
    });
    await useChat.getState().sendSticker(id, "👋", null, row);
    expect(readPack).not.toHaveBeenCalled();
    expect(
      invoke.mock.calls.find(([cmd]) => cmd === "write_temp_file")?.[1],
    ).toMatchObject({ bytes: [1, 2, 3], ext: "png", name });
    expect(recent).toHaveBeenCalledExactlyOnceWith(asset, true);
  } finally {
    usePacks.setState(previous, true);
  }
});

it("gates action sounds by owner, profile, visibility, call state and explicit choices", async () => {
  const { useSettings } = await import("./settings");
  const tones = await import("@/lib/ringtones");
  const effects = await import("./chatRuntimeEffects");
  const busy = vi.spyOn(effects, "chatAudioBusy").mockReturnValue(false);
  const bind = vi.spyOn(tones, "bindActionSounds");
  const previous = useSettings.getState();
  const stop = useChat.getState().start();
  try {
    const allowed = bind.mock.calls[0][0];
    const page = { hidden: false };
    vi.stubGlobal("document", page);
    useSettings.setState({ owner: "host", notificationsEnabled: true });
    const setProfile = useSettings.getState().installLocal;
    setProfile({ sound_profile: "original" });
    expect(allowed("send")).toBe(false);
    expect(allowed("ready")).toBe(false);
    expect(allowed("linked")).toBe(true);
    setProfile({
      sound_profile: "original",
      send_sound: true,
      save_sound: true,
    });
    expect(allowed("send")).toBe(true);
    expect(allowed("ready")).toBe(true);
    page.hidden = true;
    expect(allowed("ready")).toBe(false);
    page.hidden = false;
    busy.mockReturnValue(true);
    expect(allowed("retry")).toBe(false);
    busy.mockReturnValue(false);
    setProfile({ sound_profile: "quiet", send_sound: true });
    expect(allowed("send")).toBe(false);
    setProfile({ sound_profile: "original", message_sound: false });
    expect(allowed("linked")).toBe(false);
    setProfile({ sound_profile: "original" });
    useSettings.setState({ owner: "other" });
    expect(allowed("retry")).toBe(false);
  } finally {
    vi.unstubAllGlobals();
    stop();
    bind.mockRestore();
    busy.mockRestore();
    useSettings.setState(previous);
  }
});

it("plays message alerts only for the current owner with notifications and sound enabled", async () => {
  const { useSettings } = await import("./settings");
  const ringtones = await import("@/lib/ringtones");
  const play = vi.fn();
  const stopAlert = vi.fn();
  const factory = vi
    .spyOn(ringtones, "createMessageAlert")
    .mockReturnValue({ play, stop: stopAlert });
  const previous = useSettings.getState();
  const stop = useChat.getState().start();
  try {
    useSettings.setState({ owner: "host", notificationsEnabled: true });
    useSettings
      .getState()
      .installLocal({ message_sound: true, message_tone: "wood" });
    const notify = () => captured.current!.onMessageAlert(null);
    notify();
    expect(play).toHaveBeenCalledWith("wood");
    useSettings
      .getState()
      .installLocal({ sound_profile: "original", message_tone: "relay" });
    captured.current!.onMessageAlert(true);
    expect(play).toHaveBeenLastCalledWith("mention");
    useSettings
      .getState()
      .installLocal({ sound_profile: "quiet", message_tone: "felt" });
    captured.current!.onMessageAlert(true);
    expect(play).toHaveBeenLastCalledWith("felt", true);
    play.mockClear();
    useSettings.getState().installLocal({ message_sound: false });
    notify();
    useSettings.getState().installLocal({ message_sound: true });
    useSettings.setState({ notificationsEnabled: false });
    notify();
    useSettings.setState({ owner: "other", notificationsEnabled: true });
    notify();
    useSettings.setState({ owner: "host" });
    useAuth.setState({ generation: useAuth.getState().generation + 1 });
    notify();
    expect(play).not.toHaveBeenCalled();
    expect(stopAlert).toHaveBeenCalled();
  } finally {
    stop();
    factory.mockRestore();
    useSettings.setState(previous);
  }
});

it.each(["deadline", "owner closure"] as const)(
  "retires only the active temporary room on %s",
  async (reason) => {
    vi.useFakeTimers();
    const stop = useChat.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      const now = Date.now();
      const ordinary = {
        channel_id: "keep",
        name: "Keep",
        owner: "me",
        member_count: 1,
      };
      const room = {
        ...ordinary,
        channel_id: "temporary",
        name: "Temporary",
        temporary: {
          created_at_ms: now,
          expires_at_ms: now + 1000,
          idle_ms: null,
          hard_deadline_ms: now + 1000,
        },
      };
      const key = "channel:temporary";
      const message = {
        id: "msg",
        fromMe: true,
        who: "me",
        text: "note",
        wallClock: now,
        replyTo: null,
      };
      const file = {
        fromName: "Friend",
        name: "note.txt",
        size: 1,
        mime: "text/plain",
        fileConv: "file",
        media: false,
      };
      useChat.setState({
        channels: [ordinary, room],
        active: { kind: "channel", id: room.channel_id, name: room.name },
        messages: { [key]: [message], "channel:keep": [message] },
        incomingFiles: [
          { ...file, conversationKey: key },
          { ...file, fileConv: "keep-file", conversationKey: "channel:keep" },
        ],
        searchTarget: {
          key,
          request: 1,
          reference: {
            kind: "channel",
            target: room.channel_id,
            message_id: "msg",
          },
          context: [message],
        },
      });
      await vi.advanceTimersByTimeAsync(999);
      expect(useChat.getState().active?.id).toBe(room.channel_id);
      if (reason === "deadline") await vi.advanceTimersByTimeAsync(1);
      else
        useChat.setState({
          channels: [ordinary, { ...room, dissolved: true }],
        });
      const state = useChat.getState();
      expect(state.active).toBeNull();
      expect(state.searchTarget).toBeNull();
      expect(state.messages[key] ?? []).toEqual([]);
      expect(state.messages["channel:keep"]).toEqual([message]);
      expect(state.channels.map((c) => c.channel_id)).toEqual(["keep"]);
      expect(state.incomingFiles.map((f) => f.fileConv)).toEqual(["keep-file"]);
    } finally {
      stop();
      vi.useRealTimers();
    }
  },
);
