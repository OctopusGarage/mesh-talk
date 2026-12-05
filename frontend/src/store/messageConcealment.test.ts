// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import {
  concealmentKey,
  isConcealed,
  setConcealed,
  startConcealment,
} from "./messageConcealment";

import { useAuth } from "./auth";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => {
  localStorage.clear();
  invoke.mockReset();
  useAuth.setState({ user: null });
});
function login(id: string) {
  useAuth.setState({
    user: { id } as NonNullable<ReturnType<typeof useAuth.getState>["user"]>,
  });
}
const key = concealmentKey("alice", "channel:team", "secret");
it("migrates only this user's markers and waits for a durable update before revealing", async () => {
  useAuth.setState({
    user: { id: "alice" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
  });
  localStorage.setItem(key, "1");
  localStorage.setItem(concealmentKey("bob", "channel:team", "same"), "1");
  invoke
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce([["channel:team", "secret"]]);
  const stop = startConcealment("alice", vi.fn());
  expect(isConcealed(key)).toBe(true);
  await vi.waitFor(() => expect(localStorage.getItem(key)).toBeNull());
  expect(invoke).toHaveBeenCalledWith("load_hidden_messages", {
    owner: "alice",
    legacy: [["channel:team", "secret"]],
  });
  invoke.mockRejectedValueOnce(new Error("disk full"));
  await expect(setConcealed(key, false)).rejects.toThrow("disk full");
  expect(isConcealed(key)).toBe(true);
  await setConcealed(key, false);
  expect(isConcealed(key)).toBe(false);
  await setConcealed(key, true);
  expect(isConcealed(key)).toBe(true);
  stop();
});
it("fails closed when the backend cannot load and ignores a late retired response", async () => {
  let done!: (value: unknown) => void;
  invoke
    .mockReturnValueOnce(
      new Promise((resolve) => {
        done = resolve;
      }),
    )
    .mockRejectedValueOnce(new Error("corrupt"));
  login("alice");
  const first = startConcealment("alice", vi.fn());
  first();
  const failed = vi.fn();
  login("bob");
  const second = startConcealment("bob", failed);
  done([]);
  await vi.waitFor(() => expect(failed).toHaveBeenCalledOnce());
  expect(isConcealed(key)).toBe(true);
  await expect(setConcealed(key, true)).rejects.toThrow("unavailable");
  second();
  const placeholder = concealmentKey("alice", "channel:team", null);
  await setConcealed(placeholder, true);
  expect(isConcealed(placeholder)).toBe(false);
});

it("keeps legacy markers if migration fails or the originating session retires", async () => {
  login("alice");
  localStorage.setItem("unrelated", "1");
  localStorage.setItem(key, "1");
  const failed = vi.fn();
  invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
  const stop = startConcealment("alice", failed);
  await vi.waitFor(() => expect(failed).toHaveBeenCalledOnce());
  expect(localStorage.getItem(key)).toBe("1");
  stop();
  let finish!: (value: unknown) => void;
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  invoke.mockResolvedValueOnce(null).mockReturnValueOnce(pending);
  const retired = startConcealment("alice", failed);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(4));
  retired();
  retired();
  finish([]);
  await pending;
  expect(localStorage.getItem(key)).toBe("1");
});
it("discards a successful write reply after the initiating login has retired", async () => {
  useAuth.setState({
    user: { id: "alice" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
  });
  invoke.mockResolvedValueOnce([]);
  const stop = startConcealment("alice", vi.fn());
  await vi.waitFor(() => expect(isConcealed(key)).toBe(false));
  let finish!: () => void;
  invoke.mockReturnValueOnce(
    new Promise<void>((resolve) => {
      finish = resolve;
    }),
  );
  const write = setConcealed(key, true);
  stop();
  finish();
  await write;
  expect(isConcealed(key)).toBe(true);
});

it("ignores a read failure after the owner signs out", async () => {
  let fail!: (error: Error) => void;
  const request = new Promise((_, reject) => {
    fail = reject;
  });
  invoke.mockReturnValueOnce(request);
  const failed = vi.fn();
  startConcealment("alice", failed)();
  fail(new Error("retired"));
  await request.catch(() => {});
  await Promise.resolve();
  expect(failed).not.toHaveBeenCalled();
});

it("skips malformed keys and finishes owner-only cleanup after a lost commit reply", async () => {
  login("alice");
  const invalid = [
    "mesh-talk:hidden-message:{",
    "mesh-talk:hidden-message:null",
    concealmentKey("alice", "invalid", "secret"),
    concealmentKey("alice", "channel:team", "字".repeat(67)),
  ];
  const other = concealmentKey("bob", "channel:team", "secret");
  for (const item of [...invalid, other, key]) localStorage.setItem(item, "1");
  let finish!: () => void;
  invoke.mockResolvedValueOnce(null).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve([["channel:team", "secret"]]);
      }),
  );
  const stop = startConcealment("alice", vi.fn());
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
  expect(invoke.mock.calls[1][1].legacy).toEqual([["channel:team", "secret"]]);
  login("bob");
  finish();
  await Promise.resolve();
  expect(localStorage.getItem(key)).toBe("1");
  expect(isConcealed(key)).toBe(true);
  stop();

  // A native unhide after publication wins over the stale legacy marker.
  login("alice");
  invoke.mockResolvedValueOnce([]);
  const restarted = startConcealment("alice", vi.fn());
  expect(isConcealed(key)).toBe(true);
  await vi.waitFor(() => expect(localStorage.getItem(key)).toBeNull());
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(isConcealed(key)).toBe(false);
  for (const item of [...invalid, other])
    expect(localStorage.getItem(item)).toBe("1");
  restarted();
});

it("uses the native set when legacy storage cannot be enumerated", async () => {
  login("alice");
  const blocked = vi
    .spyOn(Storage.prototype, "length", "get")
    .mockImplementation(() => {
      throw new Error("blocked");
    });
  const failed = vi.fn();
  invoke.mockResolvedValueOnce([]);
  const stop = startConcealment("alice", failed);
  try {
    await vi.waitFor(() => expect(failed).toHaveBeenCalledOnce());
    expect(isConcealed(key)).toBe(false);
    expect(isConcealed(concealmentKey("bob", "channel:team", "secret"))).toBe(
      true,
    );
  } finally {
    stop();
    blocked.mockRestore();
  }
});

it("keeps first-use history concealed if the browser cannot provide its legacy markers", async () => {
  login("alice");
  invoke.mockResolvedValueOnce(null);
  const denied = vi.spyOn(Storage.prototype, "key").mockImplementation(() => {
    throw new Error("blocked");
  });
  localStorage.setItem(key, "1");
  const failed = vi.fn();
  const stop = startConcealment("alice", failed);
  try {
    await vi.waitFor(() => expect(failed).toHaveBeenCalledOnce());
    expect(isConcealed(key)).toBe(true);
    expect(localStorage.getItem(key)).toBe("1");
    expect(invoke).toHaveBeenCalledTimes(1);
  } finally {
    stop();
    denied.mockRestore();
  }
});
