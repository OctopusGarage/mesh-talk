// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { deferredView } from "./deferredView";
import { CameraCaptureDialog, VoiceCaptureDialog } from "./chatViews";
import { warmChatViews } from "./warmChatViews";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("reserves the requested dialog frame during a slow module load", async () => {
  const View = deferredView(
    async () => new Promise<() => null>(() => {}),
    "wide",
  );
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(createElement(View, { cancelLoad: vi.fn() })),
    );
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(201));
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toBe(
      "common.loading",
    );
    expect(
      document
        .querySelector('[role="dialog"]')
        ?.classList.contains("h-[min(42rem,85dvh)]"),
    ).toBe(true);
  } finally {
    act(() => root.unmount());
  }
});

it("shares an intent import with a cold open and never renders retired props", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = vi.fn(({ owner }: { owner: string }) =>
    createElement("span", null, owner),
  );
  let resolve!: (view: typeof render) => void;
  const load = vi.fn(
    () =>
      new Promise<typeof render>((done) => {
        resolve = done;
      }),
  );
  const View = deferredView(load);
  const first = View.intent.onFocus();
  void View.intent.onPointerEnter();
  await act(async () => root.render(createElement(View, { owner: "old" })));
  expect(load).toHaveBeenCalledTimes(1);
  expect(container.textContent).toBe("");
  await act(async () => vi.advanceTimersByTimeAsync(200));
  expect(container.textContent).toContain("common.loading");
  act(() => root.render(null));
  resolve(render);
  await first;
  expect(render).not.toHaveBeenCalled();
  act(() => root.render(createElement(View, { owner: "current" })));
  expect(container.textContent).toBe("current");
  act(() => root.unmount());
});

it("retries failed warmup on open and lets the user recover after another failure", async () => {
  const load = vi
    .fn(async () => () => createElement("span", null, "ready"))
    .mockRejectedValueOnce(new Error("warm"))
    .mockRejectedValueOnce(new Error("open"));
  const View = deferredView(load);
  await View.warm();
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(createElement(View)));
  expect(container.textContent).toContain("common.loadFailed");
  await act(async () => container.querySelector("button")!.click());
  expect(container.textContent).toBe("ready");
  expect(load).toHaveBeenCalledTimes(3);
  act(() => root.unmount());
});

it("pauses while hidden, serializes work and retires the queue on session change", async () => {
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  let finish!: () => void;
  const first = vi.fn(
    () =>
      new Promise<void>((done) => {
        finish = done;
      }),
  );
  const second = vi.fn(async () => {});
  const third = vi.fn(async () => {});
  const stop = warmChatViews(
    [first, second, third].map((warm) => ({ loaded: () => false, warm })),
  );
  try {
    await vi.advanceTimersByTimeAsync(1000);
    expect(first).not.toHaveBeenCalled();
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(349);
    expect(first).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1000);
    expect(first).toHaveBeenCalledTimes(1);
    expect(second).not.toHaveBeenCalled();
    finish();
    await vi.advanceTimersByTimeAsync(350);
    expect(second).toHaveBeenCalledTimes(1);
  } finally {
    stop?.();
  }
  await vi.advanceTimersByTimeAsync(1000);
  expect(third).not.toHaveBeenCalled();
  expect(warmChatViews([{ loaded: () => true, warm: third }])).toBeUndefined();
});
it("cancels an idle callback and ignores late dispatch after teardown", async () => {
  let run!: () => void;
  vi.stubGlobal("requestIdleCallback", (fn: () => void) => {
    run = fn;
    return 42;
  });
  const cancel = vi.fn();
  vi.stubGlobal("cancelIdleCallback", cancel);
  const warm = vi.fn(async () => {});
  const stop = warmChatViews([{ loaded: () => false, warm }]);
  await vi.advanceTimersByTimeAsync(350);
  stop?.();
  expect(cancel).toHaveBeenCalledWith(42);
  run();
  expect(warm).not.toHaveBeenCalled();
});

it("prepares the real media dialogs without acquiring a device", async () => {
  const getUserMedia = vi.fn();
  vi.stubGlobal(
    "navigator",
    Object.assign(Object.create(navigator), {
      mediaDevices: { getUserMedia },
    }),
  );
  await Promise.all([CameraCaptureDialog.warm(), VoiceCaptureDialog.warm()]);
  expect(CameraCaptureDialog.loaded()).toBe(true);
  expect(VoiceCaptureDialog.loaded()).toBe(true);
  expect(getUserMedia).not.toHaveBeenCalled();
});

it("cancels pending browser idle work and drains a completed warmup", async () => {
  let idle!: () => void;
  const cancel = vi.fn();
  vi.stubGlobal("requestIdleCallback", (callback: () => void) => {
    idle = callback;
    return 42;
  });
  vi.stubGlobal("cancelIdleCallback", cancel);
  const view = { loaded: () => false, warm: vi.fn(async () => {}) };
  const stop = warmChatViews([view]);
  await vi.advanceTimersByTimeAsync(350);
  stop?.();
  expect(cancel).toHaveBeenCalledWith(42);
  idle();
  expect(view.warm).not.toHaveBeenCalled();
  const done = warmChatViews([view]);
  await vi.advanceTimersByTimeAsync(350);
  idle();
  await vi.advanceTimersByTimeAsync(1000);
  window.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(1000);
  expect(view.warm).toHaveBeenCalledOnce();
  done?.();
});

it("allows Escape before displaying the loading dialog and releases the listener on retirement", async () => {
  const cancelLoad = vi.fn();
  const onLoadCancelFocus = vi.fn();
  const View = deferredView(async () => new Promise<() => null>(() => {}));
  const root = createRoot(document.createElement("div"));
  const escape = () =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  await act(async () =>
    root.render(createElement(View, { cancelLoad, onLoadCancelFocus })),
  );
  expect(escape()).toBe(false);
  act(() => root.unmount());
  expect(escape()).toBe(true);
  expect(cancelLoad).toHaveBeenCalledOnce();
  expect(onLoadCancelFocus).toHaveBeenCalledOnce();
});

it("lets Escape cancel a failed dialog import", async () => {
  const cancelLoad = vi.fn();
  const onLoadCancelFocus = vi.fn();
  const View = deferredView(async () => {
    throw new Error("offline");
  });
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(createElement(View, { cancelLoad, onLoadCancelFocus })),
    );
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      "common.loadFailed",
    );
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(cancelLoad).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    await act(async () => vi.runOnlyPendingTimers());
  }
  expect(onLoadCancelFocus).toHaveBeenCalledOnce();
});

it("does not start pending warmup after the window becomes hidden", async () => {
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("visible");
  const warm = vi.fn(async () => {});
  const stop = warmChatViews([{ loaded: () => false, warm }]);
  try {
    visibility.mockReturnValue("hidden");
    await vi.advanceTimersByTimeAsync(400);
    expect(warm).not.toHaveBeenCalled();
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(400);
    expect(warm).toHaveBeenCalledOnce();
  } finally {
    stop?.();
  }
});
