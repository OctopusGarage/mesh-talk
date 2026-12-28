import {
  isNativeWindowMinimized,
  subscribeNativeWindowMinimized,
} from "./nativeWindowVisibility";

export const RECOVERY_REFRESH_MS = 5 * 60_000;

const deadlines = new Map<() => void, number>();
let timer: ReturnType<typeof setTimeout> | undefined;
let armedAt = Infinity;

let batching = false;
let needsRearm = false;

function armNearest() {
  if (batching) {
    needsRearm = true;
    return;
  }
  let nearest = Infinity;
  for (const due of deadlines.values()) nearest = Math.min(nearest, due);
  if (nearest === armedAt) return;
  clearTimeout(timer);
  armedAt = nearest;
  if (nearest === Infinity) return;
  timer = setTimeout(
    () => {
      armedAt = Infinity;
      const now = performance.now();
      for (const [fire, due] of deadlines) {
        if (due <= now) {
          deadlines.delete(fire);
          // Isolate callbacks and allow retirement before dispatch.
          queueMicrotask(fire);
        }
      }
      armNearest();
    },
    Math.ceil(nearest - performance.now()),
  );
}

/** One cancellable wake per registration, backed by one WebView timer. */
export function scheduleRefreshDeadline(delay: number, refresh: () => void) {
  let active = true;
  const fire = () => {
    if (active) refresh();
  };
  const due = performance.now() + Math.max(1, delay);
  deadlines.set(fire, due);
  if (due < armedAt) armNearest();
  return () => {
    active = false;
    if (deadlines.delete(fire) && due === armedAt) armNearest();
  };
}

type ActivationSource = "window" | "native" | "connectivity";
const observers = new Map<
  (source: ActivationSource) => void,
  { background: boolean; connectivity: boolean }
>();
let disconnect: (() => void) | undefined;

export function subscribeRefreshActivation(
  observer: (source: ActivationSource) => void,
  {
    background,
    connectivity = false,
  }: { background: boolean; connectivity?: boolean },
) {
  observers.set(observer, { background, connectivity });
  if (!disconnect) {
    const host = typeof window === "undefined" ? undefined : window;
    const page = typeof document === "undefined" ? undefined : document;
    const dispatch = (source: ActivationSource) => {
      const outerBatch = batching;
      batching = true;
      try {
        for (const [notify, options] of observers) {
          if (source === "native" && options.background) continue;
          if (source === "connectivity" && !options.connectivity) continue;
          try {
            notify(source);
          } catch {
            console.error("Refresh activation listener failed", source);
          }
        }
      } finally {
        batching = outerBatch;
        if (!batching && needsRearm) {
          needsRearm = false;
          armNearest();
        }
      }
    };
    const activate = () => dispatch("window");
    const networkChanged = () => dispatch("connectivity");
    host?.addEventListener?.("online", networkChanged);
    host?.addEventListener?.("offline", networkChanged);
    host?.addEventListener?.("focus", activate);
    page?.addEventListener?.("visibilitychange", activate);
    const stopNative = subscribeNativeWindowMinimized(() => dispatch("native"));
    disconnect = () => {
      host?.removeEventListener?.("online", networkChanged);
      host?.removeEventListener?.("offline", networkChanged);
      host?.removeEventListener?.("focus", activate);
      page?.removeEventListener?.("visibilitychange", activate);
      stopNative();
    };
  }
  return () => {
    observers.delete(observer);
    if (!observers.size) {
      disconnect?.();
      disconnect = undefined;
    }
  };
}

export function isRefreshVisible(background = false) {
  return (
    (typeof document === "undefined" ||
      document.visibilityState !== "hidden") &&
    (background || !isNativeWindowMinimized())
  );
}

/** Recheck a visible wall-clock deadline after suspension. Presentation only. */
export function observeVisibleDeadline(
  until: number,
  update: () => void,
  stepMs?: number,
) {
  const initial = until - Date.now();
  if (!(initial > 0)) return;
  const bucket = (left: number) =>
    stepMs ? Math.ceil(left / stepMs) : Number(left > 0);
  let last = bucket(initial);
  let cancel: (() => void) | undefined;
  const retire = () => {
    cancel?.();
    unsubscribe();
  };
  const check = () => {
    cancel?.();
    if (!isRefreshVisible()) return;
    const left = until - Date.now();
    if (left <= 0) retire();
    else {
      const delay = stepMs ? left % stepMs || stepMs : left;
      cancel = scheduleRefreshDeadline(Math.min(delay, 2_147_483_647), check);
    }
    const next = bucket(left);
    if (next !== last) {
      last = next;
      update();
    }
  };
  const unsubscribe = subscribeRefreshActivation(check, { background: false });
  check();
  return retire;
}

export function startRecoveryRefresh(
  refresh: () => void,
  {
    background = true,
    intervalMs = () => RECOVERY_REFRESH_MS,
  }: {
    background?: boolean;
    intervalMs?: (() => number) | null;
  } = {},
): () => void {
  let active = true;
  let queued = false;
  let cancel: (() => void) | undefined;
  const visible = () => isRefreshVisible(background);
  const arm = () => {
    cancel?.();
    if (!active || !intervalMs || (!background && !visible())) return;
    cancel = scheduleRefreshDeadline(intervalMs(), () => {
      arm();
      if (background || visible()) refresh();
    });
  };
  const stop = subscribeRefreshActivation(
    () => {
      arm();
      if (!visible() || queued) return;
      queued = true;
      queueMicrotask(() => {
        queued = false;
        if (active && visible()) refresh();
      });
    },
    { background },
  );
  arm();
  return () => {
    active = false;
    cancel?.();
    stop();
  };
}
