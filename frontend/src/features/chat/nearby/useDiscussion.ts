import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { startTrackedRead } from "@/lib/readDeadline";
import { isCommandError } from "@/lib/error";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import type {
  nearbyApi,
  NearbyPost,
  DiscussionAction,
  DiscussionWrite,
  PullResult,
} from "@/lib/api/nearby";

export type DiscussionReader = {
  api: ReturnType<typeof nearbyApi>;
  post: NearbyPost;
  current: () => boolean;
  onPostChange?: () => Promise<unknown>;
};

type Feedback =
  "saved" | "queued" | "failed" | "capacity" | "unavailable" | "changed";

// Keep one live projection and at most one queued reread. No network traffic
// or retained comment history is needed for a view invalidation.
export function useLocalPage<T>(
  api: DiscussionReader["api"],
  current: DiscussionReader["current"],
  load: () => Promise<T>,
  clearPage?: () => void,
) {
  const [page, setPage] = useState<T | null>(null);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const writer = useRef(false);
  const reader = useRef<{
    reload: (clear?: boolean) => void;
    live: () => boolean;
  } | null>(null);

  useLayoutEffect(() => {
    let mounted = true;
    let dirty = false;
    let running = false;
    const live = () => mounted && current();
    async function drain() {
      if (running || !live() || !isRefreshVisible()) return;
      running = true;
      try {
        while (dirty && live() && isRefreshVisible()) {
          dirty = false;
          const pending = startTrackedRead(load);
          try {
            const result = await pending.result;
            if (!isRefreshVisible()) dirty = true;
            if (!live() || dirty) continue;
            if (!writer.current) setBusy(false);
            setPage(result);
            setFailed(false);
          } catch {
            if (!live() || dirty) continue;
            if (!writer.current) setBusy(false);
            setPage(null);
            setFailed(true);
          } finally {
            // A deadline does not cancel the native operation. Keep its slot
            // until completion even when the reader asks to retry.
            await pending.settled;
          }
        }
      } finally {
        running = false;
      }
    }
    function reload(clear = false) {
      if (!live()) return;
      dirty = true;
      if (clear) {
        setPage(null);
        setFailed(false);
        clearPage?.();
      }
      void drain();
    }
    reader.current = { live, reload };
    const unsubscribe = api.onDiscussion(reload);
    const wake = subscribeRefreshActivation(
      () => {
        if (dirty) void drain();
      },
      { background: false },
    );
    reload();
    return () => {
      mounted = false;
      unsubscribe();
      wake();
      reader.current = null;
    };
  }, [api, current, load, clearPage]);

  return { page, failed, busy, setBusy, reader, writer };
}

export function useDiscussion({
  api,
  post,
  current,
  onPostChange,
}: DiscussionReader) {
  const [feedback, setFeedback] = useState<Feedback>();
  const [pull, setPull] = useState<(PullResult & { device: string }) | null>(
    null,
  );
  const [cursor, setCursor] = useState<string | null>(null);
  const last = useRef<
    Partial<
      Record<DiscussionWrite["kind"], { payload: string; intent: string }>
    >
  >({});
  const after = useRef<string | null>(null);
  const { id, author_key, carry_ticket } = post;
  const load = useCallback(
    () => api.discussion({ id, author_key }, after.current),
    [api, id, author_key],
  );
  const reset = useCallback(() => setPull(null), []);
  const { page, failed, busy, setBusy, reader, writer } = useLocalPage(
    api,
    current,
    load,
    reset,
  );
  const ticket = useRef(carry_ticket);
  useLayoutEffect(() => {
    if (ticket.current !== carry_ticket) {
      ticket.current = carry_ticket;
      reader.current?.reload();
    }
  }, [carry_ticket, reader]);

  function move(next: string | null) {
    after.current = next;
    setCursor(next);
    setFeedback(undefined);
    reader.current?.reload(true);
  }

  async function perform(action: DiscussionAction) {
    if (!reader.current?.live() || writer.current) return false;
    writer.current = true;
    setBusy(true);
    if (action.kind === "pull") setPull(null);
    setFeedback(undefined);
    try {
      const receipt = await api.actOnDiscussion(post, action);
      if (!current() || !reader.current?.live()) return false;
      if (receipt.status === "pulled" && action.kind === "pull") {
        setPull({ ...receipt, device: action.device });
        return true;
      }
      if (receipt.status !== "saved") return false;
      if ("intent" in action) {
        delete last.current[action.kind];
        if (action.kind !== "retain") setFeedback("saved");
      } else if (action.kind === "refresh") setFeedback("queued");
      return true;
    } catch (error) {
      if (current() && reader.current?.live()) {
        setFeedback(
          isCommandError(error) && error.kind === "storage-full"
            ? "capacity"
            : action.kind === "join" || action.kind === "pull"
              ? "unavailable"
              : isCommandError(error) && error.kind === "invalid-input"
                ? "changed"
                : "failed",
        );
      }
      return false;
    } finally {
      // A lost response can still mean both native choices committed.
      if (
        action.kind === "retain" &&
        action.also_post &&
        current() &&
        reader.current?.live()
      ) {
        try {
          await onPostChange?.();
        } catch {
          if (reader.current?.live()) setFeedback("failed");
        }
      }
      writer.current = false;
      if (reader.current?.live()) {
        reader.current.reload();
      }
    }
  }

  // A retention change must not replace a pending comment retry identity.
  function write(op: DiscussionWrite) {
    if (writer.current) return Promise.resolve(false);
    const payload = JSON.stringify(op);
    if (last.current[op.kind]?.payload !== payload)
      last.current[op.kind] = {
        payload,
        intent: crypto.randomUUID().replace(/-/g, ""),
      };
    return perform({ ...op, intent: last.current[op.kind]!.intent });
  }
  return { page, failed, feedback, busy, cursor, move, perform, write, pull };
}
