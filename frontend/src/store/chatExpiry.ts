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
  let wake:
    { deadline: number; checkAt: number; cancel: () => void } | undefined;
  const disarm = () => {
    wake?.cancel();
    wake = undefined;
  };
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
  const arm = (deadline: number, at: number) => {
    if (deadline === Infinity) return disarm();
    const delay = Math.min(5 * 60_000, deadline - at);
    const checkAt = performance.now() + delay;
    // Unrelated publications must not postpone a clock check. A forward
    // wall-clock adjustment can still bring the same deadline closer.
    if (delay > 0 && wake?.deadline === deadline && wake.checkAt <= checkAt)
      return;
    disarm();
    // A state publication can run before an already-due timer. Do not defer
    // retirement to another timer tick after cancelling that deadline. A
    // microtask keeps store updates out of the current subscriber dispatch.
    if (delay <= 0) {
      if (!refreshQueued) {
        refreshQueued = true;
        queueMicrotask(() => {
          refreshQueued = false;
          refresh();
        });
      }
      return;
    }
    const cancel = scheduleRefreshDeadline(delay, () => {
      wake = undefined;
      if (stopped || !ports.current()) return;
      // State and policy changes reschedule independently. An early clock
      // check needs only the absolute deadline. Recheck live rows when due.
      const checkedAt = now();
      if (checkedAt < deadline) arm(deadline, checkedAt);
      else refresh();
    });
    wake = { deadline, checkAt, cancel };
  };
  const schedule = () => {
    if (stopped || !ports.current()) return disarm();
    arm(nextDeadline(), now());
  };
  const refresh = () => {
    if (stopped || !ports.current()) return;
    const deadline = nextDeadline();
    const at = now();
    if (deadline > at) return arm(deadline, at);
    ports.expire(at);
    schedule();
  };
  schedule();
  return {
    schedule,
    refresh,
    stop: () => {
      stopped = true;
      disarm();
    },
  };
}
