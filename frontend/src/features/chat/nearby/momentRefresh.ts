import { invoke } from "@tauri-apps/api/core";
import { readWithDeadline, startTrackedRead } from "@/lib/readDeadline";
import {
  isRefreshVisible,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";

const MAX_EXCHANGES = 16;

// Register only when work actually parks. Both workers and the changed-page
// reader share a single wake. Disposal releases waiters without starting work.
export function momentActivity() {
  let pending: Promise<void> | undefined;
  let release: (() => void) | undefined;
  let disposed = false;
  return {
    async ready() {
      while (!disposed && !isRefreshVisible()) {
        pending ??= new Promise<void>((resolve) => {
          const stop = subscribeRefreshActivation(
            () => {
              if (isRefreshVisible()) release?.();
            },
            { background: false },
          );
          release = () => {
            stop();
            release = pending = undefined;
            resolve();
          };
        });
        await pending;
      }
      return !disposed;
    },
    dispose() {
      disposed = true;
      release?.();
    },
  };
}

// One native page read per visit. Keep only the newest invalidation while
// another read drains, even when the UI watchdog has already expired.
export function momentPageReader() {
  let active: Promise<void> | undefined;
  let expired = false;
  let wake: ((latest: boolean) => void) | undefined;
  function notify() {
    wake?.(true);
    wake = undefined;
  }
  return async function read<T>(
    activity: ReturnType<typeof momentActivity>,
    request: () => Promise<T>,
  ): Promise<T> {
    while (await activity.ready()) {
      if (expired) throw new Error("Previous Moments read still pending");
      if (active) {
        wake?.(false);
        const latest = await new Promise<boolean>((resolve) => {
          wake = resolve;
        });
        if (!latest) break;
        continue;
      }
      const { result, settled } = startTrackedRead(request);
      active = settled;
      void settled.then(() => {
        active = undefined;
        expired = false;
        notify();
      });
      try {
        return await result;
      } catch (error) {
        if (active === settled) {
          expired = true;
          notify();
        }
        throw error;
      }
    }
    throw new Error("Retired Moments view");
  };
}

type Visit = { owner: string; view: string };
type Outcome = [changed: boolean, more: boolean];
// Owned by the runtime-keyed draft holder, shared across visits, never persisted.
export interface RefreshCursor {
  current: string;
  cooldowns?: Map<string, { until: number; delay: number }>;
}
const attempts = new WeakMap<Visit, Map<string, Promise<Outcome>>>();

// A timed-out observer does not own native cancellation. Reuse the same
// exchange until the real promise settles or the visit is retired.
async function exchange(args: Visit, device: string, onLate: () => void) {
  let pending = attempts.get(args);
  if (!pending) {
    pending = new Map();
    attempts.set(args, pending);
  }
  const active = pending;
  let timedOut = false;
  try {
    return await readWithDeadline(() => {
      let operation = active.get(device);
      if (!operation) {
        operation = invoke<Outcome>("moment_refresh", {
          ...args,
          device,
        }).finally(() => active.delete(device));
        active.set(device, operation);
      }
      return operation.then((result) => {
        if (timedOut && result?.[0]) onLate();
        return result;
      });
    }, 18000);
  } catch (error) {
    timedOut = true;
    throw error;
  }
}

// Admit for one exchange window. Two workers can drain their last attempt.
// Rotate the start across manual refreshes so slow devices cannot starve later ones.
export async function refreshMoments(
  args: Visit,
  peers: string[],
  cursor: RefreshCursor,
  alive: () => boolean,
  reread: () => Promise<void>,
  onLate?: () => void,
  manual = false,
  activity?: ReturnType<typeof momentActivity>,
) {
  const cooldowns = (cursor.cooldowns ??= new Map());
  const unique = new Set(peers);
  for (const id of cooldowns.keys()) if (!unique.has(id)) cooldowns.delete(id);
  const now = performance.now();
  const ordered = [...unique]
    .filter((id) => manual || (cooldowns.get(id)?.until ?? 0) <= now)
    .sort();
  if (!ordered.length) return "moments.noPeers";
  const start = Math.max(
    0,
    ordered.findIndex((id) => id > cursor.current),
  );
  const limit = Math.min(ordered.length, MAX_EXCHANGES);
  let admitted = 0;
  const deadline = now + 15000;
  let checked = 0,
    fault = false,
    more = false,
    dirty = false,
    preview: Promise<void> | undefined;
  async function worker() {
    while (alive() && admitted < limit && performance.now() < deadline) {
      if (activity && !isRefreshVisible()) {
        if (!(await activity.ready())) return;
        continue;
      }
      const device = ordered[(start + admitted) % ordered.length];
      const active = attempts.get(args);
      if (active && active.size >= 2 && !active.has(device)) return;
      admitted++;
      cursor.current = device;
      try {
        const result = await exchange(args, device, () => {
          if (alive()) onLate?.();
        });
        if (!alive()) return;
        if (
          !Array.isArray(result) ||
          result.length !== 2 ||
          result.some((flag) => typeof flag !== "boolean")
        )
          throw new Error("Invalid Moments refresh response");
        cooldowns.delete(device);
        checked++;
        const [changed, pending] = result;
        more ||= pending;
        if (!changed) continue;
        // Publish the first changed page promptly, coalesce all later commits.
        if (!preview)
          preview = reread().catch(() => {
            dirty = true;
          });
        else dirty = true;
      } catch (error) {
        if (!alive()) return;
        // Native authorization intentionally conflates missing grants, unsupported
        // probes and unavailable routes. Never infer a contact's trust decision.
        fault ||= !(
          error &&
          typeof error === "object" &&
          "kind" in error &&
          error.kind === "authorization"
        );
        const delay = Math.min(
          60000,
          (cooldowns.get(device)?.delay ?? 2500) * 2,
        );
        cooldowns.delete(device);
        if (cooldowns.size >= 128)
          cooldowns.delete(cooldowns.keys().next().value!);
        cooldowns.set(device, { delay, until: performance.now() + delay });
      }
    }
  }
  await Promise.all([worker(), worker()]);
  await preview;
  if (alive() && dirty) await reread();
  if (!checked && fault) return "moments.cached";
  if (admitted < ordered.length || more) return "moments.incomplete";
  if (!checked) return "moments.noPeers";
  return checked < unique.size ? "moments.partial" : "moments.updated";
}
