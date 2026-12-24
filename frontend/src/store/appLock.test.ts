import { beforeEach, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({
  invoke: vi.fn((_command: string): Promise<unknown> => Promise.resolve()),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { useAppLock } from "./appLock";
import { useAuth } from "./auth";
import { useChat } from "./chat";
import { useTransfers } from "./transfers";
import { useFileAvailability } from "./fileAvailability";
import { useAvatars } from "./avatars";
import { usePresence } from "./presence";
import { useContactPolicy } from "./contactPolicy";
import { usePrivacy } from "./privacy";
import { auth } from "@/lib/api/auth";

it("keeps chat locked when a foreground lock check fails", async () => {
  invoke.mockRejectedValueOnce(new Error("offline"));
  await useAppLock.getState().refresh();
  expect(useAppLock.getState().locked).toBe(true);
  expect(useChat.getState().active).toBeNull();
});
it("bounds the lock-status observation used before automatic login", async () => {
  vi.useFakeTimers();
  let finish!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const rejected = expect(auth.lockStatus()).rejects.toThrow("timed out");
  try {
    await vi.advanceTimersByTimeAsync(10_000);
    await rejected;
  } finally {
    finish?.(null);
    vi.useRealTimers();
  }
});

beforeEach(() => {
  useAppLock.setState({ locked: false, busy: false, error: null });
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 0,
  });
  useChat.setState({
    runEpoch: 0,
    ready: true,
    myId: "private-device",
    myAccountId: "private-account",
    active: { kind: "channel", id: "group", name: "Private group" },
    channelMembersById: {
      group: [{ user_id: "friend", name: "Friend" }],
    },
    unread: { "channel:group": 3 },
    unreadOwner: "owner",
    pendingUnknownUnread: { unknown: 1 },
    historyRequests: { "channel:group": 1 },
    cacheOrder: ["channel:group"],
    channelOwner: "private-device",
  });
  useTransfers.getState().reset();
  useTransfers.getState().applyProgress({
    file_conv: "private-file",
    direction: "send",
    done: 1,
    total: 10,
  });
  useFileAvailability.getState().reset();
  useFileAvailability
    .getState()
    .merge([{ file_conv: "private-file", ready: true, done: 10, total: 10 }]);
  useAvatars.setState({
    owner: "owner",
    ownId: "private-account",
    local: { friend: "private-photo" },
    received: { other: "received-photo" },
  });
  usePresence.setState({
    map: { friend: { online: true, last_seen_secs: 0 } },
  });
  useContactPolicy.setState({
    owner: "owner",
    contacts: { friend: { account_id: "friend", name: "Friend" } },
    loaded: true,
  });
  usePrivacy.setState({
    owner: "owner",
    snapshot: {
      owner: "owner",
      version: 1,
      invisible: false,
      allowed_accounts: [],
    },
    loaded: true,
  });
  invoke.mockReset();
  invoke.mockResolvedValue(undefined);
});

it("never unlocks a different native account from a stale renderer", async () => {
  invoke.mockImplementation(async (command) =>
    command === "lock_status" ? { id: "replacement" } : undefined,
  );
  await useAppLock.getState().refresh();
  expect(useAppLock.getState().locked).toBe(true);
  await useAppLock.getState().unlock("password");
  expect(useAppLock.getState().locked).toBe(true);
  expect(invoke.mock.calls.some(([command]) => command === "unlock_app")).toBe(
    false,
  );
});
it("clears session chat and file metadata when locking", async () => {
  await useAppLock.getState().lock();
  const chat = useChat.getState();
  expect(useAppLock.getState().locked).toBe(true);
  expect(chat.ready).toBe(false);
  expect(chat.myId).toBe("");
  expect(chat.myAccountId).toBe("");
  expect(chat.channelMembersById).toEqual({});
  expect(chat.unread).toEqual({});
  expect(chat.unreadOwner).toBe("");
  expect(chat.pendingUnknownUnread).toEqual({});
  expect(chat.historyRequests).toEqual({});
  expect(chat.cacheOrder).toEqual([]);
  expect(chat.channelOwner).toBe("");
  expect(useTransfers.getState().transfers).toEqual({});
  expect(useFileAvailability.getState().statuses).toEqual({});
  expect(useAvatars.getState().local).toEqual({});
  expect(useAvatars.getState().received).toEqual({});
  expect(usePresence.getState().map).toEqual({});
  expect(useContactPolicy.getState().contacts).toEqual({});
  expect(usePrivacy.getState().snapshot).toBeNull();
  expect(chat.runEpoch).toBe(1);
  expect(invoke).toHaveBeenCalledWith("lock_app");
});

it("keeps a late roster response from restoring locked session data", async () => {
  let finishPeers!: (peers: unknown[]) => void;
  invoke.mockImplementation((command: string) => {
    if (command === "owner_node_identity")
      return Promise.resolve({
        owner: "owner",
        device_id: "private-device",
        account_id: "private-account",
      });
    if (command === "list_peers")
      return new Promise((resolve) => {
        finishPeers = resolve;
      });
    if (command === "lock_status")
      return Promise.resolve(useAuth.getState().user);
    return Promise.resolve([]);
  });

  const roster = useChat.getState().refreshRoster();
  await vi.waitFor(() => expect(finishPeers).toBeDefined());
  await useAppLock.getState().refresh();
  finishPeers([
    {
      user_id: "late-peer",
      account_id: "late-account",
      name: "Late peer",
      addr: "127.0.0.1:47475",
      post_office: false,
    },
  ]);
  await roster;

  expect(useAppLock.getState().locked).toBe(true);
  expect(useChat.getState().peers).toEqual([]);
  expect(useChat.getState().ready).toBe(false);
});

it("keeps content covered when the native lock fails and retries before unlocking", async () => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "lock_app") throw new Error("lock unavailable");
  });
  await useAppLock.getState().lock();
  expect(useAppLock.getState().locked).toBe(true);
  await useAppLock.getState().unlock("password");
  expect(useAppLock.getState().locked).toBe(true);
  expect(invoke.mock.calls.some(([command]) => command === "unlock_app")).toBe(
    false,
  );
});

it("applies repeated lock notifications once and ignores notifications after sign-out", async () => {
  const { refresh } = useAppLock.getState();
  await refresh(true);
  expect(useChat.getState().active).toBeNull();
  const generation = useAuth.getState().generation;
  await refresh(true);
  expect(useAuth.getState().generation).toBe(generation);
  useAuth.setState({ user: null });
  useAppLock.setState({ locked: false });
  await refresh(true);
  expect(useAppLock.getState().locked).toBe(false);
});
it.each(["busy", "replacement", "failed replacement", "current"])(
  "checks the runtime generation before accepting a foreground lock (%s)",
  async (mode) => {
    let finish!: (value: unknown) => void;
    let fail!: (error: Error) => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = resolve;
          fail = reject;
        }),
    );
    const pending = useAppLock.getState().refresh();
    if (mode.includes("replacement")) useAuth.setState({ generation: 1 });
    if (mode === "busy") useAppLock.setState({ busy: true });
    if (mode === "failed replacement") fail(Error("old session"));
    else finish({ id: "owner" });
    await pending;
    expect(useAppLock.getState().locked).toBe(mode === "current");
    expect(useChat.getState().active === null).toBe(mode === "current");
  },
);
