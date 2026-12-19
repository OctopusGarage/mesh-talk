import { invoke } from "@tauri-apps/api/core";
import { readWithDeadline } from "@/lib/readDeadline";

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
  const queue = ordered.slice(start).concat(ordered.slice(0, start));
  const deadline = now + 15000;
  let checked = 0,
    fault = false,
    more = false,
    dirty = false,
    preview: Promise<void> | undefined;
  async function worker() {
    while (alive() && queue.length && performance.now() < deadline) {
      const device = queue.shift()!;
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
  if (queue.length || more) return "moments.incomplete";
  if (!checked) return "moments.noPeers";
  return checked < unique.size ? "moments.partial" : "moments.updated";
}
