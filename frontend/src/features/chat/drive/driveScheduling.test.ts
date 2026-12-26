// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { watchDriveReview } from "./driveScheduling";

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("shares one deadline, parks all hidden reviews and catches up once after sleep", async () => {
  vi.useFakeTimers();
  const visibility = vi.spyOn(document, "visibilityState", "get");
  const expire = vi.fn(),
    activate = vi.fn();
  const stops = Array.from({ length: 32 }, (_, i) =>
    watchDriveReview(Date.now() + 1000 + i * 100, expire, activate),
  );
  try {
    expect(vi.getTimerCount()).toBe(1);
    visibility.mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(1050);
    expect(expire).not.toHaveBeenCalled();
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(expire).toHaveBeenCalledTimes(1);
    expect(activate).toHaveBeenCalledTimes(31);
    expect(vi.getTimerCount()).toBe(1);
  } finally {
    stops.forEach((stop) => stop());
  }
  expect(vi.getTimerCount()).toBe(0);
});

it("does not overflow long grant deadlines or dispatch a retired activation", async () => {
  vi.useFakeTimers();
  const expire = vi.fn(),
    activate = vi.fn();
  const stop = watchDriveReview(
    Date.now() + 2147483647 + 1000,
    expire,
    activate,
  );
  try {
    await vi.advanceTimersByTimeAsync(2147483647);
    expect(expire).not.toHaveBeenCalled();
    window.dispatchEvent(new Event("focus"));
    stop();
    await vi.advanceTimersByTimeAsync(2000);
    expect(activate).not.toHaveBeenCalled();
    expect(expire).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    stop();
  }
});
