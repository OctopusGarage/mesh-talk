import { scheduleRefreshDeadline } from "@/lib/recoveryRefresh";
import {
  CLIENT_COMPATIBILITY_TTL_MS,
  freshCompatibilityIssue,
} from "@/lib/clientCompatibility";
import type { ChatState } from "./chat";

export type HistoryPolicy = { windowMs: number; hiddenThrough: number };
export function visibleUntil(
  row: { wallClock?: number; expiresAtMs?: number | null },
  policy?: HistoryPolicy,
) {
  const expiry = row.expiresAtMs ?? Infinity;
  if (!policy || row.wallClock == null) return expiry;
  if (policy.hiddenThrough > 0 && row.wallClock <= policy.hiddenThrough)
    return 0;
  return policy.windowMs
    ? Math.min(expiry, row.wallClock + policy.windowMs)
    : expiry;
}

type ExpiryState = Partial<
  Pick<ChatState, "channels" | "compatibilityByAccount">
> &
  Pick<
    ChatState,
    | "messages"
    | "intents"
    | "ledger"
    | "incomingFiles"
    | "searchTarget"
    | "expiryNow"
  >;

export function expireCompatibility(
  observations: ChatState["compatibilityByAccount"],
  now: number,
) {
  let next = observations;
  for (const [account, observation] of Object.entries(observations)) {
    if (freshCompatibilityIssue(observation, now)) continue;
    if (next === observations) next = { ...observations };
    delete next[account];
  }
  return next;
}

/** One actual-deadline registration per chat owner. No data means no timer and no clock
 * publication. The host retains authoritative expiry; this retires presentation. */
export function startChatExpiry(ports: {
  get: () => ExpiryState;
  current: () => boolean;
  expire: (now: number) => void;
  policy?: () => HistoryPolicy;
}) {
  const wallStart = Date.now();
  const monotonicStart = performance.now();
  let stopped = false;
  let refreshQueued = false;
  let cancelDeadline: (() => void) | undefined;
  const now = () =>
    Math.max(
      ports.get().expiryNow,
      Date.now(),
      wallStart + Math.floor(performance.now() - monotonicStart),
    );
  const nextDeadline = () => {
    const state = ports.get();
    let next = Infinity;
    const policy = ports.policy?.();
    const take = (at: number | null | undefined) => {
      if (at != null && Number.isFinite(at)) next = Math.min(next, at);
    };
    // The observation remains fresh through the inclusive TTL boundary.
    for (const observation of Object.values(state.compatibilityByAccount ?? {}))
      take(observation.observedAt + CLIENT_COMPATIBILITY_TTL_MS + 1);
    for (const channel of state.channels ?? [])
      take(channel.temporary?.expires_at_ms);
    for (const rows of Object.values(state.messages))
      for (const row of rows) take(visibleUntil(row, policy));
    for (const intent of Object.values(state.intents))
      take(intent.message.expiresAtMs);
    for (const entries of Object.values(state.ledger))
      for (const entry of Object.values(entries))
        if (!entry.suppressed) take(visibleUntil(entry, policy));
    for (const file of state.incomingFiles) take(visibleUntil(file, policy));
    if (state.searchTarget && "context" in state.searchTarget)
      for (const message of state.searchTarget.context)
        take(visibleUntil(message, policy));
    return next;
  };
  const schedule = () => {
    cancelDeadline?.();
    cancelDeadline = undefined;
    if (stopped || !ports.current()) return;
    const deadline = nextDeadline();
    if (deadline === Infinity) return;
    // A state publication can run before an already-due timer. Do not defer
    // retirement to another timer tick after cancelling that deadline. A
    // microtask keeps store updates out of the current subscriber dispatch.
    if (deadline <= now()) {
      if (!refreshQueued) {
        refreshQueued = true;
        queueMicrotask(() => {
          refreshQueued = false;
          refresh();
        });
      }
      return;
    }
    // A sparse clock check only while expiring content exists also bounds wall-clock jumps.
    cancelDeadline = scheduleRefreshDeadline(
      Math.min(5 * 60_000, deadline - now()),
      refresh,
    );
  };
  const refresh = () => {
    if (stopped || !ports.current()) return;
    const at = now();
    if (nextDeadline() <= at) ports.expire(at);
    schedule();
  };
  schedule();
  return {
    schedule,
    refresh,
    stop: () => {
      stopped = true;
      cancelDeadline?.();
    },
  };
}
