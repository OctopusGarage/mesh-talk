import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import type { NearbyBoard, NearbyPost } from "@/lib/api/nearby";

// Fixed window from the first change. Continuous events cannot postpone delivery.
// The reader retains the dirty device IDs by forgetting only known routes.
export function subscribeForumRefresh(run: (all: boolean) => void) {
  let dirty = false;
  let full = false;
  let cancel: (() => void) | undefined;
  function clear() {
    cancel?.();
    cancel = undefined;
    dirty = full = false;
  }
  function flush() {
    cancel = undefined;
    if (!dirty || !isRefreshVisible()) return;
    const all = full;
    clear();
    run(all);
  }
  const stop = subscribeRefreshActivation(
    () => {
      if (!isRefreshVisible()) {
        cancel?.();
        cancel = undefined;
      } else if (dirty && !cancel) flush();
    },
    { background: false },
  );
  return {
    visible: isRefreshVisible,
    queue(all = false) {
      dirty = true;
      full ||= all;
      if (!cancel && isRefreshVisible())
        cancel = scheduleRefreshDeadline(250, flush);
    },
    clear,
    dispose() {
      clear();
      stop();
    },
  };
}

function samePost(a: NearbyPost, b: NearbyPost) {
  if (a === b) return true;
  for (const key in a)
    if (a[key as keyof NearbyPost] !== b[key as keyof NearbyPost]) return false;
  for (const key in b) if (!(key in a)) return false;
  return true;
}

// Workspace state is consumed separately on open. Compare only bounded index rows.
export function sameForumBoard(a: NearbyBoard | null, b: NearbyBoard) {
  return (
    a !== null &&
    a.scope === b.scope &&
    a.discussions === b.discussions &&
    a.hosting === b.hosting &&
    a.sharing === b.sharing &&
    a.more === b.more &&
    a.peers.length === b.peers.length &&
    a.posts.length === b.posts.length &&
    a.peers.every((id, i) => id === b.peers[i]) &&
    a.posts.every((post, i) => samePost(post, b.posts[i]))
  );
}

// One summary fetch at a time leaves the second reader slot for the selected body.
export function createNearbyReader(
  snapshot: () => Promise<string[]>,
  refresh: (device: string) => Promise<void>,
  current: () => boolean,
  onError: (error: unknown) => void,
  onPeerError = onError,
  activity?: Pick<
    ReturnType<typeof subscribeForumRefresh>,
    "visible" | "queue"
  >,
) {
  let known = new Set<string>();
  const failed = new Set<string>();
  let pending: Promise<void> | undefined;
  let rosterChanged = false;
  let fullRefreshRequested = false;
  async function reconcile(all: boolean) {
    do {
      rosterChanged = false;
      const peers = new Set(await snapshot());
      if (!current()) return;
      for (const device of failed)
        if (!peers.has(device)) failed.delete(device);
      // New routes go ahead of retries. One automatic retry per failed route,
      // then wait for an invalidation, reconnection or explicit refresh.
      const wanted = [...peers].filter((device) => all || !known.has(device));
      wanted.sort((a, b) => Number(failed.has(a)) - Number(failed.has(b)));
      known = peers;
      let completed = 0;
      for (const [index, device] of wanted.entries()) {
        if (!current()) return;
        if (activity && !activity.visible()) {
          // Finish the current exchange, but do not start another while hidden.
          for (let i = index; i < wanted.length; i++) known.delete(wanted[i]);
          activity.queue(fullRefreshRequested);
          fullRefreshRequested = false;
          return;
        }
        try {
          await refresh(device);
        } catch (error) {
          if (!failed.has(device)) known.delete(device);
          failed.add(device);
          if (current()) onPeerError(error);
          continue;
        }
        failed.delete(device);
        // Show early results without taking another network reader slot.
        completed++;
        if (
          (completed === 1 || completed % 4 === 0) &&
          device !== wanted[wanted.length - 1] &&
          (!activity || activity.visible()) &&
          current()
        )
          await snapshot().catch((error) => {
            if (current()) onError(error);
          });
      }
      if (wanted.length && current()) {
        if (activity && !activity.visible()) {
          activity.queue(fullRefreshRequested);
          fullRefreshRequested = false;
          return;
        }
        // A queued pass starts with the same local projection.
        if (!rosterChanged) await snapshot();
      }
      all = fullRefreshRequested;
      fullRefreshRequested = false;
    } while (rosterChanged && current());
  }
  return {
    forget(device: string) {
      failed.delete(device);
      known.delete(device);
    },
    run(all: boolean) {
      if (!current()) return Promise.resolve();
      if (pending) {
        rosterChanged = true;
        fullRefreshRequested ||= all;
        return pending;
      }
      pending = reconcile(all)
        .catch((error) => {
          if (current()) onError(error);
        })
        .finally(() => {
          pending = undefined;
        });
      return pending;
    },
  };
}
