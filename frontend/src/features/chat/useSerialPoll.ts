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
  wakeOn?:
    | SyncInvalidation["kind"]
    | "connectivity"
    | ((wake: () => void) => Promise<() => void>),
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
    let nativeSubscribed = false;
    const schedule = () => {
      cancelDeadline?.();
      if (!active || busy || hidden()) return;
      const delay =
        nativeSubscribed ||
        (typeof wakeOn === "string" &&
          wakeOn !== "connectivity" &&
          supportsPushState())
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
    let unlisten: (() => void) | undefined;
    let installing = false;
    const install = () => {
      if (typeof wakeOn !== "function" || installing || nativeSubscribed)
        return;
      installing = true;
      void wakeOn(() => poll(true)).then(
        (stop) => {
          installing = false;
          if (!active) {
            stop();
            return;
          }
          nativeSubscribed = true;
          unlisten = stop;
          poll(true);
        },
        () => {
          installing = false;
          poll(true);
        },
      );
    };
    if (typeof wakeOn === "function") install();
    else if (wakeOn && wakeOn !== "connectivity") {
      unlisten = subscribeSyncInvalidation((change) => {
        if (
          change.kind === wakeOn &&
          (handlers.current.acceptsInvalidation?.(change) ?? true)
        )
          poll(true);
      });
    }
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
          if (!active || hidden()) return;
          if (typeof wakeOn === "function" && !nativeSubscribed && !installing)
            install();
          else if (!servingActivation) poll(true, true);
        });
      },
      {
        background: false,
        connectivity: wakeOn === "connectivity",
      },
    );
    if (typeof wakeOn === "function")
      schedule(); // A stalled registration still has a deadline.
    else poll();
    return () => {
      active = false;
      cancelDeadline?.();
      stopActivation();
      unlisten?.();
    };
  }, [enabled, intervalMs, wakeOn, pushRecoveryMs]);
}
