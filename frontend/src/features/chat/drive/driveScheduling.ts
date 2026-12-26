import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";

// Wall-clock grants can expire during sleep. Recompute the remaining time on
// activation, sharing the WebView timer with read watchdogs and other readers.
export function watchDriveReview(
  expires: number,
  expire: () => void,
  activate: () => void,
  hide?: () => void,
) {
  let cancel: (() => void) | undefined;
  let active = true;
  let queued = false;
  function arm() {
    cancel?.();
    cancel = undefined;
    if (!active || !isRefreshVisible()) return;
    if (!expires || expires === Number.MAX_SAFE_INTEGER) return;
    const remaining = expires - Date.now();
    if (remaining <= 0) {
      active = false;
      expire();
      return;
    }
    cancel = scheduleRefreshDeadline(Math.min(remaining, 2147483647), arm);
  }
  const stop = subscribeRefreshActivation(
    () => {
      if (!active) return;
      if (!isRefreshVisible()) {
        cancel?.();
        cancel = undefined;
        hide?.();
        return;
      }
      if (queued) return;
      queued = true;
      queueMicrotask(() => {
        queued = false;
        arm();
        if (active && isRefreshVisible()) activate();
      });
    },
    { background: false },
  );
  arm();
  return () => {
    active = false;
    cancel?.();
    stop();
  };
}

// Only park between operations. An admitted native transfer retains its slot
// until it settles. The caller checks visit ownership again after waking.
export function waitForDriveWindow(signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    if (signal.aborted || isRefreshVisible()) return resolve();
    const stop = subscribeRefreshActivation(
      () => {
        if (isRefreshVisible()) wake();
      },
      { background: false },
    );
    function wake() {
      stop();
      signal.removeEventListener("abort", wake);
      resolve();
    }
    signal.addEventListener("abort", wake, { once: true });
  });
}
