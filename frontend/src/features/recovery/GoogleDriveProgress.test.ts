// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { GoogleDriveProgress } from "./GoogleDriveProgress";

const native = vi.hoisted(() => ({ listen: vi.fn(), progress: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: native.listen }));
vi.mock("@/lib/api/googleDrive", () => ({
  googleDrive: { progress: native.progress },
}));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.resetAllMocks();
});
it.each([true, false])(
  "uses scoped progress wakes and retains recovery when registration succeeds: %s",
  async (installed) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.useFakeTimers();
    const stop = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    let wake!: () => void;
    native.listen.mockImplementation(async (_event, callback) => {
      if (!installed) throw new Error("listener unavailable");
      wake = callback;
      return stop;
    });
    native.progress.mockResolvedValue({
      phase: "uploading",
      transferred: 1,
      total: 10,
    });
    try {
      await act(async () =>
        root.render(
          createElement(GoogleDriveProgress, { connectionId: "backup-a" }),
        ),
      );
      expect(native.listen).toHaveBeenCalledWith(
        "drive-progress-backup-a",
        expect.any(Function),
        { target: "main" },
      );
      const baseline = native.progress.mock.calls.length;
      expect(baseline).toBe(1);
      await act(async () => vi.advanceTimersByTimeAsync(1500));
      if (installed) {
        expect(native.progress).toHaveBeenCalledTimes(baseline);
        native.progress.mockResolvedValue({
          phase: "uploading",
          transferred: 9,
          total: 10,
        });
        await act(async () => wake());
        expect(host.querySelector("progress")?.value).toBe(9);
      } else
        expect(native.progress.mock.calls.length).toBeGreaterThan(baseline);
    } finally {
      await act(async () => root.unmount());
    }
    if (installed) expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("disposes a late listener without reading the retired connection", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  let install!: (stop: () => void) => void;
  const stop = vi.fn();
  native.listen.mockReturnValue(
    new Promise((done) => {
      install = done;
    }),
  );
  native.progress.mockResolvedValue({
    phase: "snapshot",
    transferred: 0,
    total: 0,
  });
  const root = createRoot(document.createElement("div"));
  await act(async () =>
    root.render(
      createElement(GoogleDriveProgress, { connectionId: "retired" }),
    ),
  );
  await act(async () => vi.advanceTimersByTimeAsync(500));
  expect(native.progress).toHaveBeenCalledTimes(1);
  await act(async () => root.unmount());
  await act(async () => install(stop));
  expect(stop).toHaveBeenCalledOnce();
  expect(native.progress).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);
});
