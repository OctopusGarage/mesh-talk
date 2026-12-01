import { isNativeWindowMinimized } from "@/lib/nativeWindowVisibility";
import {
  subscribeSyncInvalidation,
  supportsPushState,
  type SyncInvalidation,
} from "@/lib/syncInvalidation";
import { startTrackedRead } from "@/lib/readDeadline";
import {
  RECOVERY_REFRESH_MS,
  scheduleRefreshDeadline,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import { useEffect, useRef } from "react";

/** Event-owned refresh with one visible recovery deadline and one actual read. */
export function useSerialPoll<T>(
  enabled: boolean,
  intervalMs: number,
  request: () => Promise<T>,
  onResult: (result: T) => void,
  onError: (error: unknown) => void,
  wakeOn?: SyncInvalidation["kind"] | "connectivity",
  acceptsInvalidation?: (change: SyncInvalidation) => boolean,
  pushRecoveryMs = RECOVERY_REFRESH_MS,
) {
  const handlers = useRef({ request, onResult, onError, acceptsInvalidation });
  useEffect(() => {
    handlers.current = { request, onResult, onError, acceptsInvalidation };
  }, [request, onResult, onError, acceptsInvalidation]);

  useEffect(() => {
    if (!enabled) return;
    let active = true;
    let busy = false;
    let dirty = false;
    let servingActivation = false;
    let cancelDeadline: (() => void) | undefined;
    const hidden = () => document.hidden || isNativeWindowMinimized();
    const schedule = () => {
      cancelDeadline?.();
      if (!active || busy || hidden()) return;
      const delay =
        wakeOn && wakeOn !== "connectivity" && supportsPushState()
          ? pushRecoveryMs
          : intervalMs;
      cancelDeadline = scheduleRefreshDeadline(delay, () => poll());
    };
    const poll = (invalidate = false, activation = false) => {
      if (!active) return;
      if (busy || hidden()) {
        dirty ||= invalidate;
        return;
      }
      busy = true;
      servingActivation = activation;
      dirty = false;
      cancelDeadline?.();
      const read = startTrackedRead(() => handlers.current.request());
      void read.result
        .then(
          (result) => {
            if (active) handlers.current.onResult(result);
          },
          (error) => {
            servingActivation = false;
            if (active) handlers.current.onError(error);
          },
        )
        .finally(() => {
          const release = () => {
            busy = false;
            servingActivation = false;
            if (!active) return;
            if (dirty && !hidden()) poll();
            else schedule();
          };
          // A UI timeout cannot cancel native work. Drain after actual settlement
          // and after the global read admission has released its original slot.
          void read.settled.then(release);
        });
    };
    const unlisten = subscribeSyncInvalidation((change) => {
      if (
        change.kind === wakeOn &&
        (handlers.current.acceptsInvalidation?.(change) ?? true)
      )
        poll(true);
    });
    let activationQueued = false;
    const stopActivation = subscribeRefreshActivation(
      (source) => {
        if (hidden()) {
          servingActivation = false;
          cancelDeadline?.();
          return;
        }
        if (source === "connectivity") {
          poll(true);
          return;
        }
        if (activationQueued) return;
        activationQueued = true;
        queueMicrotask(() => {
          activationQueued = false;
          if (active && !hidden() && !servingActivation) poll(true, true);
        });
      },
      {
        background: false,
        connectivity: wakeOn === "connectivity",
      },
    );
    poll();
    return () => {
      active = false;
      cancelDeadline?.();
      stopActivation();
      unlisten();
    };
  }, [enabled, intervalMs, wakeOn, pushRecoveryMs]);
}
