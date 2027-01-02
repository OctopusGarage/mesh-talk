import { useEffect, useRef, useState } from "react";
import { chat } from "@/lib/api/chat";
import {
  RECOVERY_REFRESH_MS,
  isRefreshVisible,
  subscribeRefreshActivation,
  scheduleRefreshDeadline,
} from "@/lib/recoveryRefresh";
import { useChat, type ChatMessage } from "@/store/chat";
import { visibleUntil } from "@/store/chatExpiry";
import { fromHistoryItem } from "@/store/conversationState";
import { captureRuntimeOwner } from "@/store/ownership";
import { useSettings } from "@/store/settings";

// Scrolling can expose many uncached contacts at once. Only actual native
// settlement releases a slot. Rows leaving the viewport withdraw queued work.
const waiting = new Set<() => Promise<void>>();
let running = 0;
let stopResume: (() => void) | undefined;
function drain() {
  // A row can stay intersecting when the WebView is hidden or minimized.
  // Only a queue with an available slot needs a shared activation listener.
  while (running < 2 && waiting.size) {
    if (!isRefreshVisible()) {
      stopResume ??= subscribeRefreshActivation(drain, { background: false });
      return;
    }
    const read = waiting.values().next().value!;
    waiting.delete(read);
    running++;
    void read().finally(() => {
      running--;
      drain();
    });
  }
  stopResume?.();
  stopResume = undefined;
}

/** One visible sidebar excerpt, never a transcript or a read receipt. */
export function useContactPreview(
  account: string | undefined,
  owner: string | undefined,
  generation: number,
) {
  const rowRef = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const key = account ? `account:${account}` : "";
  const runtime = useChat((s) =>
    account && s.ready
      ? `${s.runEpoch}:${s.identityEpoch}:${s.historyRequests[key] ?? 0}`
      : null,
  );
  const ledger = useChat((s) => (account ? s.ledger[key] : undefined));
  const deleted = useChat((s) => (account ? s.deleted[key] : undefined));
  const local = useSettings((s) => (account ? s.local : undefined));
  const scope = JSON.stringify([owner, generation, runtime, account]);
  const [result, setResult] = useState<{
    scope: string;
    message: ChatMessage;
  }>();
  useEffect(() => {
    const node = rowRef.current;
    if (!account || !runtime || !owner || !node) return;
    if (typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting),
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [account, runtime, owner]);
  useEffect(() => {
    if (!account || !owner || !runtime || !visible) {
      setResult(undefined);
      return;
    }
    const lease = captureRuntimeOwner();
    let live = true;
    const current = () => live && lease.owner === owner && lease.current();
    const read = async () => {
      if (!current()) return;
      try {
        const rows = await chat.ownerHistory(owner, account, 1);
        if (!current()) return;
        const last = rows[rows.length - 1];
        setResult(
          last && !(last.id && deleted?.includes(last.id))
            ? { scope, message: fromHistoryItem(last) }
            : undefined,
        );
      } catch {
        if (current()) setResult(undefined);
      }
    };
    waiting.add(read);
    drain();
    return () => {
      live = false;
      if (waiting.delete(read) && !waiting.size) drain();
    };
  }, [scope, owner, account, runtime, visible, ledger, deleted]);
  const message = result?.scope === scope ? result.message : undefined;
  const until = message ? visibleUntil(message, local) : Infinity;
  useEffect(() => {
    if (!Number.isFinite(until)) return;
    let cancel: (() => void) | undefined;
    const expire = () => {
      const remaining = until - Date.now();
      if (remaining <= 0) setResult(undefined);
      else
        cancel = scheduleRefreshDeadline(
          Math.min(remaining, RECOVERY_REFRESH_MS),
          expire,
        );
    };
    expire();
    return () => cancel?.();
  }, [until]);
  return {
    rowRef,
    preview: visible && until > Date.now() ? message : undefined,
  };
}
