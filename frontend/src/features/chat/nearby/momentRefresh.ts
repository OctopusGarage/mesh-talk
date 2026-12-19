import { invoke } from "@tauri-apps/api/core";
import { readWithDeadline } from "@/lib/readDeadline";

type Visit = { owner: string; view: string };
type Outcome = [changed: boolean, more: boolean];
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
  cursor: { current: string },
  alive: () => boolean,
  reread: () => Promise<void>,
  onLate?: () => void,
) {
  if (!peers.length) return "moments.noPeers";
  const ordered = peers.slice().sort();
  const start = Math.max(
    0,
    ordered.findIndex((id) => id > cursor.current),
  );
  const queue = ordered.slice(start).concat(ordered.slice(0, start));
  const deadline = performance.now() + 15000;
  let failed = 0,
    more = false,
    dirty = false,
    preview: Promise<void> | undefined;
  async function worker() {
    while (alive() && queue.length && performance.now() < deadline) {
      const device = queue.shift()!;
      cursor.current = device;
      try {
        const [changed, pending] = (await exchange(args, device, () => {
          if (alive()) onLate?.();
        })) ?? [true, false];
        more ||= pending;
        if (!alive() || !changed) continue;
        // Publish the first changed page promptly, coalesce all later commits.
        if (!preview)
          preview = reread().catch(() => {
            dirty = true;
          });
        else dirty = true;
      } catch {
        failed++;
      }
    }
  }
  await Promise.all([worker(), worker()]);
  await preview;
  if (alive() && dirty) await reread();
  if (failed === peers.length) return "moments.cached";
  if (queue.length || more) return "moments.incomplete";
  return failed ? "moments.partial" : "moments.updated";
}
