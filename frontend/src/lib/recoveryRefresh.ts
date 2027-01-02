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
type ActivationListener = (source: ActivationSource) => void;
const observers = new Map<
  ActivationListener,
  { background: boolean; connectivity: boolean }
>();

function batchDeadlines(work: () => void) {
  const outerBatch = batching;
  batching = true;
  try {
    work();
  } finally {
    batching = outerBatch;
    if (!batching && needsRearm) {
      needsRearm = false;
      armNearest();
    }
  }
}

function notifyActivation(
  notify: ActivationListener,
  source: ActivationSource,
) {
  try {
    notify(source);
  } catch {
    console.error("Refresh activation listener failed", source);
  }
}

let disconnect: (() => void) | undefined;

export function subscribeRefreshActivation(
  observer: ActivationListener,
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
      batchDeadlines(() => {
        for (const [notify, options] of observers) {
          if (source === "native" && options.background) continue;
          if (source === "connectivity" && !options.connectivity) continue;
          notifyActivation(notify, source);
        }
      });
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

// Focus and visibility can change in the same turn. Only a delivered refresh
// can replace a durable deadline. Batch the resulting timer changes together.
let pendingRecovery = new Map<ActivationListener, ActivationSource>();
function flushRecovery() {
  const pending = pendingRecovery;
  pendingRecovery = new Map();
  batchDeadlines(() => {
    for (const [notify, source] of pending) notifyActivation(notify, source);
  });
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
  const activate = () => {
    if (!active || !visible()) return;
    arm();
    refresh();
  };
  const stop = subscribeRefreshActivation(
    (source) => {
      if (!visible()) {
        if (!background) cancel?.();
        return;
      }
      if (!pendingRecovery.size) queueMicrotask(flushRecovery);
      pendingRecovery.set(activate, source);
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
