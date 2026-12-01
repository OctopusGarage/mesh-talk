import { isNativeWindowMinimized } from "@/lib/nativeWindowVisibility";
import {
  subscribeSyncInvalidation,
  supportsPushState,
  type SyncInvalidation,
} from "@/lib/syncInvalidation";
import { readWithDeadline } from "@/lib/readDeadline";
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
    const poll = (invalidate = false) => {
      if (!active) return;
      if (busy || hidden()) {
        dirty ||= invalidate;
        return;
      }
      busy = true;
      dirty = false;
      cancelDeadline?.();
      let physical: Promise<void> | undefined;
      void readWithDeadline(() => {
        const operation = Promise.resolve(handlers.current.request());
        physical = operation.then(
          () => {},
          () => {},
        );
        return operation;
      })
        .then(
          (result) => {
            if (active) handlers.current.onResult(result);
          },
          (error) => {
            if (active) handlers.current.onError(error);
          },
        )
        .finally(() => {
          const release = () => {
            busy = false;
            if (!active) return;
            if (dirty && !hidden()) poll();
            else schedule();
          };
          // A UI timeout cannot cancel native work. Drain after actual settlement
          // and after the global read admission has released its original slot.
          if (physical) void physical.then(() => queueMicrotask(release));
          else release();
        });
    };
    const unlisten = subscribeSyncInvalidation((change) => {
      if (
        change.kind === wakeOn &&
        (handlers.current.acceptsInvalidation?.(change) ?? true)
      )
        poll(true);
    });
    const foreground = () => {
      if (!hidden()) poll(true);
      else cancelDeadline?.();
    };
    const stopActivation = subscribeRefreshActivation(foreground, {
      background: false,
      connectivity: wakeOn === "connectivity",
    });
    poll();
    return () => {
      active = false;
      cancelDeadline?.();
      stopActivation();
      unlisten();
    };
  }, [enabled, intervalMs, wakeOn, pushRecoveryMs]);
}
