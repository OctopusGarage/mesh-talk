import { useEffect, useMemo, useRef, useState } from "react";
import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  startRecoveryRefresh,
} from "@/lib/recoveryRefresh";
import { startTrackedRead } from "@/lib/readDeadline";
import { messageFavorites } from "@/lib/api/messageFavorites";
import {
  isDocumentInvalidation,
  subscribeSyncInvalidation,
} from "@/lib/syncInvalidation";
import { captureRuntimeOwner } from "@/store/ownership";
import type { ChatMessage, Conversation } from "@/store/conversationModel";
const EMPTY = new Set<string>();
/** Membership is independent from the collection browser's query and pages. */
export function useFavoriteMembership(
  conversation: Conversation | null,
  messages: ChatMessage[],
  scope: string,
) {
  const [state, setState] = useState<{
    scope: string;
    ids: Set<string>;
  } | null>(null);
  const published = useRef(state);
  const kind = conversation?.kind,
    target = conversation?.id;
  const { requested, expiries } = useMemo(() => {
    const ids: string[] = [];
    const deadlines: number[] = [];
    for (const message of messages) {
      if (message.announcement) continue;
      if (message.id) ids.push(message.id);
      if (message.expiresAtMs) deadlines.push(message.expiresAtMs);
    }
    return {
      requested: ids.sort().join(","),
      expiries: deadlines.sort((a, b) => a - b).join(","),
    };
  }, [messages]);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!kind || !target || !lease.owner || !lease.current()) return;
    let active = true,
      busy = false,
      dirty = false;
    const ids = requested ? requested.split(",") : [];
    const load = async () => {
      if (!active || !lease.current() || !isRefreshVisible()) return;
      if (busy) {
        dirty = true;
        return;
      }
      busy = true;
      try {
        const saved = new Set<string>();
        for (let offset = 0; offset < ids.length; offset += 500) {
          const read = startTrackedRead(() =>
            messageFavorites.inspect(lease.owner!, {
              kind,
              target,
              message_ids: ids.slice(offset, offset + 500),
            }),
          );
          try {
            const result = await read.result;
            if (!active || !lease.current() || !isRefreshVisible()) return;
            result.saved_message_ids.forEach((id) => saved.add(id));
          } catch (error) {
            await read.settled;
            throw error;
          }
        }
        if (active && lease.current()) {
          const previous = published.current;
          if (
            previous?.scope !== scope ||
            previous.ids.size !== saved.size ||
            ![...saved].every((id) => previous.ids.has(id))
          ) {
            const next = { scope, ids: saved };
            published.current = next;
            setState(next);
          }
        }
      } catch {
        /* An unknown membership does not claim a message is saved. */
      } finally {
        busy = false;
        if (dirty && active) {
          dirty = false;
          void load();
        }
      }
    };
    void load();
    let cancelExpiry: (() => void) | undefined;
    const deadlines = expiries.split(",").map(Number);
    const scheduleExpiry = () => {
      cancelExpiry?.();
      if (!isRefreshVisible()) return;
      const now = Date.now();
      const next = deadlines.find((end) => end > now);
      if (next === undefined) return;
      cancelExpiry = scheduleRefreshDeadline(
        Math.min(2_147_483_647, next - now),
        () => {
          if (Date.now() >= next) void load();
          scheduleExpiry();
        },
      );
    };
    scheduleExpiry();
    const stopRecovery = startRecoveryRefresh(
      () => {
        scheduleExpiry();
        void load();
      },
      { background: false },
    );
    const stop = subscribeSyncInvalidation((change) => {
      if (change.owner === lease.owner && isDocumentInvalidation(change))
        void load();
    });
    return () => {
      active = false;
      stopRecovery();
      cancelExpiry?.();
      stop();
    };
  }, [kind, target, requested, scope, expiries]);
  return state?.scope === scope ? state.ids : EMPTY;
}
