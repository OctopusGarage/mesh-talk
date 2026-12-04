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
  const first = startConcealment("alice", vi.fn());
  first();
  const failed = vi.fn();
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
