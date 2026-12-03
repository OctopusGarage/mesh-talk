// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const native = vi.hoisted(() => ({
  minimized: false,
  listeners: new Set<() => void>(),
}));
vi.mock("@/lib/nativeWindowVisibility", () => ({
  isNativeWindowMinimized: () => native.minimized,
  subscribeNativeWindowMinimized: (listener: () => void) => {
    native.listeners.add(listener);
    return () => native.listeners.delete(listener);
  },
}));
import { startUnreadBadge, useUnreadBadge } from "./unreadBadge";
import { useAuth } from "./auth";
import { useChat } from "./chat";

let stop: (() => void) | undefined;
beforeEach(() => {
  vi.useFakeTimers();
  native.minimized = false;
  invoke.mockReset().mockResolvedValue(undefined);
  useAuth.setState({
    user: { id: "host", username: "alice", display_name: "Alice" },
    generation: 0,
  });
  useChat.setState({
    ready: true,
    unreadOwner: "host",
    myAccountId: "account",
    unread: { "channel:hidden": 2 },
    pendingUnknownUnread: { ghost: 1 },
  });
});
afterEach(() => {
  stop?.();
  stop = undefined;
  vi.restoreAllMocks();
  vi.useRealTimers();
});
it("paints all sources, reasserts on focus, and clears after the owning store changes", async () => {
  stop = startUnreadBadge("host");
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ owner: "host", count: 3 }),
  );
  const read = vi
    .spyOn(useChat.getState(), "markLegacyActiveRead")
    .mockImplementation(() => useChat.setState({ pendingUnknownUnread: {} }));
  window.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(2);
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(2);
  expect(read).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(20);
  expect(read).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 2 }),
  );
  useChat.setState({ unread: {}, pendingUnknownUnread: {} });
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 0 }),
  );
});
it("retired owner failures cannot update diagnostics or retry into the new session", async () => {
  let reject!: (error: Error) => void;
  invoke.mockImplementation(
    () =>
      new Promise((_, r) => {
        reject = r;
      }),
  );
  stop = startUnreadBadge("host");
  useAuth.setState({ generation: 1 });
  reject(new Error("old failure"));
  await vi.advanceTimersByTimeAsync(60_000);
  expect(useUnreadBadge.getState().error).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(1);
});

import { useSettings } from "./settings";
it("reprojects existing unread immediately on mute and unmute without reading messages", async () => {
  useSettings.setState({ mutedGroups: [] });
  stop = startUnreadBadge("host");
  await vi.advanceTimersByTimeAsync(0);
  useSettings.setState({ mutedGroups: ["hidden"] });
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 1 }),
  );
  expect(useChat.getState().unread["channel:hidden"]).toBe(2);
  useSettings.setState({ mutedGroups: [] });
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 3 }),
  );
});

it("reprojects late mention enrichment without changing raw unread", async () => {
  useSettings.setState({ mutedGroups: ["hidden"] });
  useChat.setState({ ledger: {} });
  stop = startUnreadBadge("host");
  await vi.advanceTimersByTimeAsync(0);
  useChat.setState({
    ledger: {
      "channel:hidden": {
        event: { seen: false, late: false, mentioned: true },
      },
    },
  });
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 2 }),
  );
  expect(useChat.getState().unread["channel:hidden"]).toBe(2);
  useSettings.setState({ mutedGroups: [] });
});

it("ignores hidden and minimized activation, delivers background unread, and retires queued work", async () => {
  const visible = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  const read = vi.spyOn(useChat.getState(), "markLegacyActiveRead");
  stop = startUnreadBadge("host");
  await vi.advanceTimersByTimeAsync(0);
  window.dispatchEvent(new Event("focus"));
  document.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(0);
  visible.mockReturnValue("visible");
  native.minimized = true;
  for (const notify of native.listeners) notify();
  window.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(0);
  expect(read).not.toHaveBeenCalled();
  expect(invoke).toHaveBeenCalledTimes(1);
  useChat.setState({ pendingUnknownUnread: { ghost: 4 } });
  await vi.advanceTimersByTimeAsync(0);
  expect(invoke).toHaveBeenLastCalledWith(
    "set_badge",
    expect.objectContaining({ count: 6 }),
  );
  native.minimized = false;
  for (const notify of native.listeners) notify();
  await vi.advanceTimersByTimeAsync(2);
  window.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(20);
  expect(read).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledTimes(3);
  window.dispatchEvent(new Event("focus"));
  visible.mockReturnValue("hidden");
  document.dispatchEvent(new Event("visibilitychange"));
  expect(vi.getTimerCount()).toBe(0);
  await vi.advanceTimersByTimeAsync(20);
  expect(read).toHaveBeenCalledOnce();
  visible.mockReturnValue("visible");
  window.dispatchEvent(new Event("focus"));
  stop();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(native.listeners.size).toBe(0);
  expect(vi.getTimerCount()).toBe(0);
});
