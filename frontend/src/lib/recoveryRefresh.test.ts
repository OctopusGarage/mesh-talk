import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  startRecoveryRefresh,
  RECOVERY_REFRESH_MS,
  subscribeRefreshActivation,
} from "./recoveryRefresh";
const native = vi.hoisted(() => ({
  minimized: false,
  listeners: new Set<() => void>(),
}));
vi.mock("./nativeWindowVisibility", () => ({
  isNativeWindowMinimized: () => native.minimized,
  subscribeNativeWindowMinimized: (listener: () => void) => {
    native.listeners.add(listener);
    return () => native.listeners.delete(listener);
  },
}));

function setMinimized(value: boolean) {
  native.minimized = value;
  for (const listener of native.listeners) listener();
}
let stop: (() => void) | undefined;
let events: EventTarget;
let page: EventTarget & { visibilityState: string };
beforeEach(() => {
  vi.useFakeTimers();
  native.minimized = false;
  events = new EventTarget();
  page = Object.assign(new EventTarget(), { visibilityState: "visible" });
  vi.stubGlobal("window", events);
  vi.stubGlobal("document", page);
});
afterEach(() => {
  stop?.();
  stop = undefined;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
it("does no eager work, coalesces activation, and keeps a minute-scale recovery", async () => {
  const run = vi.fn();
  stop = startRecoveryRefresh(run);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(run).not.toHaveBeenCalled();
  events.dispatchEvent(new Event("focus"));
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(0);
  expect(run).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
  expect(run).toHaveBeenCalledTimes(2);
});
it("retires queued activation, fallback, and listeners with the owner", async () => {
  const run = vi.fn();
  stop = startRecoveryRefresh(run);
  events.dispatchEvent(new Event("focus"));
  stop();
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS * 2);
  expect(run).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});
it("parks presentation-only recovery while hidden and refreshes on return", async () => {
  const run = vi.fn();
  stop = startRecoveryRefresh(run, { background: false });
  page.visibilityState = "hidden";
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS * 2);
  expect(run).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
  page.visibilityState = "visible";
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(0);
  expect(run).toHaveBeenCalledOnce();
});
it("retains durable reconciliation recovery while hidden", async () => {
  const run = vi.fn();
  page.visibilityState = "hidden";
  stop = startRecoveryRefresh(run);
  setMinimized(true);
  events.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
  expect(run).toHaveBeenCalledOnce();
});

it.each([false, true])(
  "keeps the original durable deadline when hidden (pending focus %s)",
  async (focus) => {
    const run = vi.fn();
    const intervalMs = vi.fn(() => 1000);
    stop = startRecoveryRefresh(run, { intervalMs });
    await vi.advanceTimersByTimeAsync(900);
    if (focus) events.dispatchEvent(new Event("focus"));
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(90);
    events.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(9);
    expect(run).not.toHaveBeenCalled();
    expect(intervalMs).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1);
    expect(run).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1000);
    expect(run).toHaveBeenCalledTimes(2);
  },
);

it("moves the recovery deadline once per delivered activation", async () => {
  const run = vi.fn();
  const intervalMs = vi.fn(() => 1000);
  stop = startRecoveryRefresh(run, { intervalMs });
  await vi.advanceTimersByTimeAsync(900);
  events.dispatchEvent(new Event("focus"));
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(999);
  expect(run).toHaveBeenCalledOnce();
  expect(intervalMs).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(run).toHaveBeenCalledTimes(2);
});

it("supports foreground-only recovery with no periodic timer", async () => {
  const run = vi.fn();
  stop = startRecoveryRefresh(run, { intervalMs: null });
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS * 2);
  expect(run).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
  page.visibilityState = "hidden";
  page.dispatchEvent(new Event("visibilitychange"));
  await vi.advanceTimersByTimeAsync(0);
  expect(run).not.toHaveBeenCalled();
  page.visibilityState = "visible";
  page.dispatchEvent(new Event("visibilitychange"));
  events.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(0);
  expect(run).toHaveBeenCalledOnce();
  stop();
  events.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
  expect(run).toHaveBeenCalledOnce();
});

it("parks presentation recovery on native minimize even when the WebView reports visible", async () => {
  const run = vi.fn();
  stop = startRecoveryRefresh(run, { background: false });
  setMinimized(true);
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS * 2);
  expect(run).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
  setMinimized(false);
  await vi.advanceTimersByTimeAsync(0);
  expect(run).toHaveBeenCalledOnce();
  stop();
  setMinimized(true);
  setMinimized(false);
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
  expect(run).toHaveBeenCalledOnce();
});

it("shares one wake across different cadences and removes retired work", async () => {
  const fast = vi.fn();
  const slow = vi.fn();
  const stopFast = startRecoveryRefresh(fast, { intervalMs: () => 10 });
  stop = startRecoveryRefresh(slow, { intervalMs: () => 25 });
  expect(vi.getTimerCount()).toBe(1);
  await vi.advanceTimersByTimeAsync(20);
  expect(fast).toHaveBeenCalledTimes(2);
  expect(slow).not.toHaveBeenCalled();
  stopFast();
  await vi.advanceTimersByTimeAsync(5);
  expect(slow).toHaveBeenCalledOnce();
  stop();
  expect(vi.getTimerCount()).toBe(0);
  expect(native.listeners.size).toBe(0);
});

it.each([10, 100, 500])(
  "reconciles deadlines once on focus with %i visible readers",
  async (count) => {
    const run = vi.fn();
    const stops = Array.from({ length: count }, (_, index) =>
      startRecoveryRefresh(run, { intervalMs: () => 1000 + index }),
    );
    try {
      await vi.advanceTimersByTimeAsync(100);
      const scans = vi.spyOn(Map.prototype, "values");
      const arms = vi.spyOn(globalThis, "setTimeout");
      let scanCount, armCount;
      try {
        events.dispatchEvent(new Event("focus"));
        await Promise.resolve();
        scanCount = scans.mock.calls.length;
        armCount = arms.mock.calls.length;
      } finally {
        scans.mockRestore();
        arms.mockRestore();
      }
      expect({ scanCount, armCount }).toEqual({ scanCount: 1, armCount: 1 });
      await vi.advanceTimersByTimeAsync(0);
      expect(run).toHaveBeenCalledTimes(count);
    } finally {
      stops.forEach((stop) => stop());
    }
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("isolates a failed recovery and honors retirement within the same activation batch", async () => {
  const diagnostic = vi.spyOn(console, "error").mockImplementation(() => {});
  const retired = vi.fn();
  const live = vi.fn();
  const first = startRecoveryRefresh(
    () => {
      cancel();
      throw Error("recovery failure");
    },
    { intervalMs: null },
  );
  const cancel = startRecoveryRefresh(retired);
  stop = startRecoveryRefresh(live);
  try {
    events.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(diagnostic).toHaveBeenCalledOnce();
    expect(retired).not.toHaveBeenCalled();
    expect(live).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(retired).not.toHaveBeenCalled();
    expect(live).toHaveBeenCalledTimes(2);
  } finally {
    first();
    cancel();
    diagnostic.mockRestore();
  }
});

it("keeps activation and deadline delivery live after a synchronous observer failure", async () => {
  const diagnostic = vi.spyOn(console, "error").mockImplementation(() => {});
  const release = subscribeRefreshActivation(
    () => {
      throw Error("observer failure");
    },
    { background: false },
  );
  const refresh = vi.fn();
  stop = startRecoveryRefresh(refresh, {
    background: false,
    intervalMs: () => 1000,
  });
  try {
    events.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(diagnostic).toHaveBeenCalledOnce();
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(refresh).toHaveBeenCalledTimes(2);
  } finally {
    release();
    diagnostic.mockRestore();
  }
});
