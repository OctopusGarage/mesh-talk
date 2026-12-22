import { beforeEach, expect, it, vi } from "vitest";

const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

import {
  notifySyncInvalidation,
  subscribeSyncInvalidation,
} from "./syncInvalidation";
import { obs } from "./api/diagnostics";
import { subscribeNodeEvents } from "./events";

beforeEach(() => {
  listen.mockReset();
});

it("forwards only subscribed event payloads and releases every listener", async () => {
  const subscriptions = new Map<
    string,
    (event: { payload: unknown }) => void
  >();
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    subscriptions.set(name, callback);
    return Promise.resolve(unlisten);
  });
  const onDm = vi.fn();
  const onFileProgress = vi.fn();
  const onMessageAlert = vi.fn();
  const stop = subscribeNodeEvents({ onMessageAlert, onDm, onFileProgress });

  expect([...subscriptions.keys()]).toEqual([
    "message-alert",
    "dm-received",
    "file-progress",
  ]);
  subscriptions.get("message-alert")!({ payload: null });
  expect(onMessageAlert).toHaveBeenCalledExactlyOnceWith(false);
  subscriptions.get("message-alert")!({ payload: true });
  expect(onMessageAlert).toHaveBeenLastCalledWith(true);
  const message = { text: "hello" };
  subscriptions.get("dm-received")?.({ payload: message });
  subscriptions.get("file-progress")?.({ payload: { done: 2 } });
  expect(onDm).toHaveBeenCalledWith(message);
  expect(onFileProgress).toHaveBeenCalledWith({ done: 2 });

  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledTimes(3));
});

it("releases a listener even when registration resolves after cleanup", async () => {
  let finish!: (fn: () => void) => void;
  const unlisten = vi.fn();
  listen.mockReturnValue(new Promise((resolve) => (finish = resolve)));
  const stop = subscribeNodeEvents({ onProfile: vi.fn() });

  stop();
  finish(unlisten);
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("forwards content-free integration acceptance events and releases the listener", async () => {
  let forward!: (event: { payload: unknown }) => void;
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    expect(name).toBe("integration-message-accepted");
    forward = callback;
    return Promise.resolve(unlisten);
  });
  const onIntegrationMessageAccepted = vi.fn();
  const stop = subscribeNodeEvents({ onIntegrationMessageAccepted });
  const payload = {
    owner: "host",
    account_id: "account",
    destination: { kind: "channel", id: "team" },
  };
  forward({ payload });
  expect(onIntegrationMessageAccepted).toHaveBeenCalledWith(payload);
  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("forwards scoped group invalidations including lag recovery", async () => {
  let forward!: (event: { payload: unknown }) => void;
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    expect(name).toBe("channel-changed");
    forward = callback;
    return Promise.resolve(unlisten);
  });
  const onChannelChanged = vi.fn();
  const stop = subscribeNodeEvents({ onChannelChanged });
  const payload = {
    owner: "host",
    account_id: "account",
    device_id: "device",
    channel_id: null,
  };
  forward({ payload });
  expect(onChannelChanged).toHaveBeenCalledWith(payload);
  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("forwards scoped state invalidations and releases the listener", async () => {
  let forward!: (event: { payload: unknown }) => void;
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    expect(name).toBe("node-state-changed");
    forward = callback;
    return Promise.resolve(unlisten);
  });
  const onStateChanged = vi.fn();
  const stop = subscribeNodeEvents({ onStateChanged });
  const payload = {
    owner: "host",
    account_id: "account",
    device_id: "device",
    kind: "files",
  };
  forward({ payload });
  expect(onStateChanged).toHaveBeenCalledWith(payload);
  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("forwards account profile projections and releases their listener", async () => {
  let forward!: (event: { payload: unknown }) => void;
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    expect(name).toBe("account-profile-changed");
    forward = callback;
    return Promise.resolve(unlisten);
  });
  const onAccountProfile = vi.fn();
  const stop = subscribeNodeEvents({ onAccountProfile });
  const user = {
    id: "host",
    username: "local-login",
    display_name: "Shared account",
  };
  const payload = { user, account_id: "account", device_id: "device" };
  forward({ payload });
  expect(onAccountProfile).toHaveBeenCalledWith(payload);
  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("preserves runtime identity on roster invalidations and releases the registration", async () => {
  let forward!: (event: { payload: unknown }) => void;
  const unlisten = vi.fn();
  listen.mockImplementation((name, callback) => {
    expect(name).toBe("node-roster-changed");
    forward = callback;
    return Promise.resolve(unlisten);
  });
  const onRosterChanged = vi.fn();
  const stop = subscribeNodeEvents({ onRosterChanged });
  const scope = {
    owner: "local-user",
    account_id: "account",
    device_id: "device",
  };
  forward({ payload: scope });
  expect(onRosterChanged).toHaveBeenCalledWith(scope);
  stop();
  await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce());
});

it("delivers invalidations in order after a listener fails synchronously", async () => {
  const order: number[] = [];
  const clock = vi.spyOn(performance, "now").mockReturnValue(100);
  const report = vi
    .spyOn(obs, "reportSyncListenerFailure")
    .mockRejectedValueOnce(new Error("host unavailable"))
    .mockResolvedValue();
  const diagnostic = vi.spyOn(console, "error").mockImplementation(() => {});
  const stops = [
    subscribeSyncInvalidation(() => {
      order.push(1);
      throw Error("test failure");
    }),
    subscribeSyncInvalidation(() => {
      order.push(2);
    }),
  ];
  try {
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    order.push(3);
    expect(order).toEqual([1, 2, 3]);
    notifySyncInvalidation({ owner: "private", kind: "state" });
    expect(report.mock.calls).toEqual([[]]);
    expect(diagnostic).toHaveBeenCalledOnce();
    await Promise.resolve();
    clock.mockReturnValue(60_099);
    notifySyncInvalidation({ owner: "private", kind: "state" });
    expect(report).toHaveBeenCalledTimes(1);
    clock.mockReturnValue(60_100);
    notifySyncInvalidation({ owner: "private", kind: "state" });
    await Promise.resolve();
    clock.mockReturnValue(180_100);
    notifySyncInvalidation({ owner: "private", kind: "state" });
    expect(report.mock.calls).toEqual([[], []]);
  } finally {
    stops.forEach((stop) => stop());
    diagnostic.mockRestore();
    report.mockRestore();
    clock.mockRestore();
  }
});
