// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import {
  concealmentKey,
  isConcealed,
  setConcealed,
} from "./messageConcealment";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});

it("retains only the exact local user, conversation and message marker", () => {
  const key = concealmentKey("alice", "channel:team", "message");
  setConcealed(key, true);
  expect(localStorage.getItem(key)).toBe("1");
  expect(isConcealed(key)).toBe(true);
  expect(isConcealed(concealmentKey("bob", "channel:team", "message"))).toBe(
    false,
  );
  expect(isConcealed(concealmentKey("alice", "account:team", "message"))).toBe(
    false,
  );
  expect(isConcealed(concealmentKey("alice", "channel:team", "other"))).toBe(
    false,
  );
  setConcealed(key, false);
  expect(localStorage.getItem(key)).toBeNull();
});

it("conceals content on storage read failure and reports a rejected write", () => {
  const key = concealmentKey("alice", "account:bob", "message");
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
    throw new Error("read failed");
  });
  expect(isConcealed(key)).toBe(true);
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("write failed");
  });
  expect(() => setConcealed(key, true)).toThrow("write failed");
});

it("does not persist placeholders without a stable id", () => {
  const key = concealmentKey("alice", "channel:team", null);
  setConcealed(key, true);
  expect(localStorage.length).toBe(0);
  expect(isConcealed(key)).toBe(false);
});
