import {
  isRefreshVisible,
  startRecoveryRefresh,
  RECOVERY_REFRESH_MS,
} from "@/lib/recoveryRefresh";
import {
  isDocumentInvalidation,
  subscribeSyncInvalidation,
  supportsPushState,
} from "@/lib/syncInvalidation";
import { readWithDeadline, startTrackedRead } from "@/lib/readDeadline";
import { useEffect } from "react";
import { create } from "zustand";
import { chat } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import type { FileStatus } from "@/lib/types";

interface AvailabilityState {
  statuses: Record<string, FileStatus>;
  merge: (statuses: FileStatus[]) => void;
  reset: () => void;
}

const STATUS_CACHE_CAP = 1000;

export const useFileAvailability = create<AvailabilityState>((set) => ({
  statuses: {},
  merge: (statuses) =>
    set((state) => {
      const next = { ...state.statuses };
      for (const status of statuses) {
        const previous = next[status.file_conv];
        delete next[status.file_conv];
        const merged =
          !status.ready &&
          (status.total === 0 || status.done >= status.total) &&
          status.consent !== "pending" &&
          status.consent !== "declined" &&
          (previous?.ready || previous?.unavailable)
            ? { ...status, unavailable: true }
            : status;
        next[status.file_conv] =
          JSON.stringify(previous) === JSON.stringify(merged)
            ? previous
            : merged;
      }
      if (
        Object.keys(next).length === Object.keys(state.statuses).length &&
        Object.keys(next).every((key) => next[key] === state.statuses[key])
      )
        return state;
      return {
        statuses: Object.fromEntries(
          Object.entries(next).slice(-STATUS_CACHE_CAP),
        ),
      };
    }),
  reset: () => set({ statuses: {} }),
}));

/** A saved file may have its chunks pruned, so a cached ready result must not outlive
 * the remembered local destination. */
export function invalidateFileAvailability(fileConvs: string[]) {
  // Reject any reply that began before the local copy was evicted. Otherwise an
  // old ready snapshot could restore a Save action after chunks were pruned.
  generation++;
  // The invalidated reply may include unrelated background downloads.
  // Recompute current demand once the original native read settles.
  if (activeWatch) activeWatch.dirty = true;
  useFileAvailability.setState((state) => {
    const statuses = { ...state.statuses };
    for (const fileConv of fileConvs) delete statuses[fileConv];
    return { statuses };
  });
}

const cards = new Map<string, number>();
const downloads = new Map<string, number>();
let stopRecovery: (() => void) | undefined;
let activeWatch: { dirty: boolean } | undefined;
let generation = 0;
let invalidationCleanup: (() => void) | undefined;

export function refreshFileAvailability(fileConvs: string[]) {
  return readAvailability(fileConvs, false);
}

async function readWatchedPage(page: string[]) {
  const read = startTrackedRead(() => chat.fileStatuses(page));
  try {
    return await read.result;
  } finally {
    // The shared watcher must retain its slot after a UI timeout. Explicit
    // save and download checks keep their own admission and deadline.
    await read.settled;
  }
}

async function readAvailability(fileConvs: string[], watching: boolean) {
  const current = generation;
  for (let i = 0; i < fileConvs.length; i += 500) {
    let page = fileConvs.slice(i, i + 500);
    if (watching) {
      // Recheck demand between pages. Hidden cards cannot extend a
      // background download's status query to unrelated attachments.
      const visible = isRefreshVisible();
      page = page.filter(
        (id) => downloads.has(id) || (visible && cards.has(id)),
      );
      if (!page.length) continue;
    }
    const statuses = watching
      ? await readWatchedPage(page)
      : await readWithDeadline(() => chat.fileStatuses(page));
    if (current !== generation) return;
    useFileAvailability.getState().merge(statuses);
  }
}

async function poll() {
  const visible = isRefreshVisible();
  if (!downloads.size && (!visible || !cards.size)) return;
  if (activeWatch) {
    activeWatch.dirty = true;
    return;
  }
  // Ready manifests can expire or be removed while a card remains mounted.
  const pending =
    visible && cards.size
      ? [...new Set([...cards.keys(), ...downloads.keys()])]
      : [...downloads.keys()];
  const watch = { dirty: false };
  activeWatch = watch;
  try {
    await readAvailability(pending, true);
  } catch {
    // A disconnected node must never make an incomplete file actionable.
  } finally {
    if (activeWatch === watch) {
      activeWatch = undefined;
      if (watch.dirty) void poll();
    }
  }
}

export function watchFileAvailability(fileConv: string) {
  return watch(fileConv, cards);
}

export function watchDownloadAvailability(fileConv: string) {
  return watch(fileConv, downloads);
}

function watch(fileConv: string, source: Map<string, number>) {
  source.set(fileConv, (source.get(fileConv) ?? 0) + 1);
  if (!stopRecovery) {
    // A visible activation must catch up even during a download-only read.
    stopRecovery = startRecoveryRefresh(() => void poll(), {
      background: false,
      intervalMs: () => (supportsPushState() ? RECOVERY_REFRESH_MS : 5000),
    });
    invalidationCleanup = subscribeSyncInvalidation((change) => {
      if (change.kind === "files" || isDocumentInvalidation(change))
        void poll();
    });
  }
  if (source === downloads || isRefreshVisible()) void poll();
  return () => {
    const count = source.get(fileConv) ?? 0;
    if (count <= 1) source.delete(fileConv);
    else source.set(fileConv, count - 1);
    if (!cards.size && !downloads.size && stopRecovery) {
      stopRecovery();
      stopRecovery = undefined;
      invalidationCleanup?.();
      invalidationCleanup = undefined;
    }
  };
}

/** Readiness can change before a native save. Missing content is unavailable;
 * incomplete transfers remain pending so background recovery can resume them. */
export function markUnavailableFileError(
  fileConv: string,
  error: unknown,
): boolean {
  const message = errorMessage(error);
  if (/incomplete/i.test(message)) {
    const previous = useFileAvailability.getState().statuses[fileConv];
    useFileAvailability.getState().merge([
      {
        file_conv: fileConv,
        ready: false,
        done: 0,
        total: Math.max(1, previous?.total ?? 1),
        consent: previous?.consent,
      },
    ]);
    return true;
  }
  if (!/unknown\s*file|expired/i.test(message)) return false;
  useFileAvailability.getState().merge([
    {
      file_conv: fileConv,
      ready: false,
      done: 0,
      total: 0,
      unavailable: true,
    },
  ]);
  return true;
}

export function resetFileAvailability() {
  generation++;
  // A retired runtime keeps its native admission until settlement, but
  // cannot hold or release the replacement runtime's watcher slot.
  activeWatch = undefined;
  useFileAvailability.getState().reset();
  if (cards.size || downloads.size) void poll();
}

export function useFileStatus(fileConv: string | undefined) {
  useEffect(() => {
    if (fileConv) return watchFileAvailability(fileConv);
  }, [fileConv]);
  return useFileAvailability((s) =>
    fileConv ? s.statuses[fileConv] : undefined,
  );
}
