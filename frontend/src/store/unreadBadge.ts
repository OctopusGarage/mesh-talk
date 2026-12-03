import { useSettings } from "./settings";
import { groupAttentionCount } from "./groupMute";
import { create } from "zustand";
import { chat } from "@/lib/api/chat";
import { createBadgeSync } from "@/lib/badgeSync";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import { captureRuntimeOwner } from "./ownership";
import { useChat } from "./chat";

export function unreadTotal(
  state: {
    unread: Record<string, number>;
    pendingUnknownUnread: Record<string, number>;
    ledger?: Record<
      string,
      Record<
        string,
        { seen: boolean; suppressed?: boolean; mentioned?: boolean }
      >
    >;
  },
  muted: readonly string[] = useSettings.getState().mutedGroups,
): number {
  const ledger = state.ledger ?? {};
  return [
    ...Object.entries(state.unread).map(([key, count]) =>
      groupAttentionCount(
        count,
        key.startsWith("channel:") && muted.includes(key.slice(8)),
        (key.startsWith("channel:") && muted.includes(key.slice(8))
          ? Object.values(ledger[key] ?? {})
          : []
        ).filter((entry) => !entry.seen && !entry.suppressed && entry.mentioned)
          .length,
      ),
    ),
    ...Object.values(state.pendingUnknownUnread),
  ].reduce(
    (sum, count) =>
      sum + (Number.isSafeInteger(count) && count > 0 ? count : 0),
    0,
  );
}

export const useUnreadBadge = create<{
  error: string | null;
  retry: () => void;
}>(() => ({ error: null, retry: () => {} }));

/** Bind badge work once to the exact desktop/account/runtime lifetime. */
export function startUnreadBadge(owner: string): () => void {
  const lease = captureRuntimeOwner();
  const account = useChat.getState().myAccountId;
  const current = () =>
    lease.owner === owner &&
    lease.current() &&
    useChat.getState().myAccountId === account;
  const sync = createBadgeSync({
    current,
    write: (count) => chat.setBadge(Math.min(0xffffffff, count), owner),
    status: (error) => {
      if (current()) useUnreadBadge.setState({ error });
    },
  });
  const retry = () => {
    if (current()) sync.update(unreadTotal(useChat.getState()), true);
  };
  useUnreadBadge.setState({ error: null, retry });
  let refreshing = false;
  const unsubscribe = useChat.subscribe((state, previous) => {
    if (refreshing) return;
    if (
      state.unread !== previous.unread ||
      state.ledger !== previous.ledger ||
      state.pendingUnknownUnread !== previous.pendingUnknownUnread
    )
      sync.update(unreadTotal(state));
  });
  const unsubscribeSettings = useSettings.subscribe((state, previous) => {
    if (state.mutedGroups !== previous.mutedGroups)
      sync.update(unreadTotal(useChat.getState()));
  });
  let frame: number | undefined;
  const cancelFrame = () => {
    if (frame !== undefined) cancelAnimationFrame(frame);
    frame = undefined;
  };
  const refreshForeground = () => {
    frame = undefined;
    if (!current() || !isRefreshVisible()) return;
    refreshing = true;
    try {
      useChat.getState().markLegacyActiveRead();
    } finally {
      refreshing = false;
    }
    retry();
  };
  const stopActivation = subscribeRefreshActivation(
    () => {
      if (!current() || !isRefreshVisible()) cancelFrame();
      else if (frame === undefined)
        frame = requestAnimationFrame(refreshForeground);
    },
    { background: false },
  );
  retry();
  return () => {
    unsubscribe();
    unsubscribeSettings();
    sync.stop();
    stopActivation();
    cancelFrame();
    if (useUnreadBadge.getState().retry === retry)
      useUnreadBadge.setState({ error: null, retry: () => {} });
  };
}
