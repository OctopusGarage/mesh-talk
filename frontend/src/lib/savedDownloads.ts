import { useSyncExternalStore } from "react";
import { invalidateFileAvailability } from "@/store/fileAvailability";
import { useAuth } from "@/store/auth";

const KEY = "mesh-talk-downloads";
const CAP = 500;
const listeners = new Set<() => void>();
const EMPTY: Record<string, string> = {};

function key(owner: string) {
  return `${KEY}:${owner}`;
}

function quarantineLegacy(): void {
  try {
    const old = localStorage.getItem(KEY);
    if (!old) return;
    let archive = `${KEY}:legacy-unassigned`;
    for (let index = 1; index <= 1000 && localStorage.getItem(archive); index++)
      archive = `${KEY}:legacy-unassigned:${index}`;
    if (localStorage.getItem(archive)) return;
    localStorage.setItem(archive, old);
    localStorage.removeItem(KEY);
  } catch {
    // Storage can be unavailable; the unowned key is never read as account data.
  }
}

function load(owner: string): Record<string, string> {
  try {
    const stored: unknown = JSON.parse(
      localStorage.getItem(key(owner)) || "{}",
    );
    if (!stored || typeof stored !== "object" || Array.isArray(stored))
      return {};
    return Object.fromEntries(
      Object.entries(stored).filter(
        ([, path]) => typeof path === "string" && path.length > 0,
      ),
    );
  } catch {
    return {};
  }
}

let cached: { owner: string; paths: Record<string, string> } | null = null;
const snapshot = (owner: string | null) => {
  if (!owner) {
    cached = null;
    return EMPTY;
  }
  if (cached?.owner !== owner) {
    quarantineLegacy();
    cached = { owner, paths: load(owner) };
  }
  return cached.paths;
};
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export function savedDownloadPath(fileConv: string): string | undefined {
  return snapshot(useAuth.getState().user?.id ?? null)[fileConv];
}

export function useSavedDownloadPath(fileConv: string): string | undefined {
  const owner = useAuth((s) => s.user?.id ?? null);
  return useSyncExternalStore(
    subscribe,
    () => snapshot(owner)[fileConv],
    () => undefined,
  );
}

const subscribeNothing = () => () => {};

export function useSavedDownloads(open: boolean): Record<string, string> {
  const owner = useAuth((s) => (open ? (s.user?.id ?? null) : null));
  return useSyncExternalStore(
    open ? subscribe : subscribeNothing,
    () => (open ? snapshot(owner) : EMPTY),
    () => EMPTY,
  );
}

export function rememberSavedDownload(fileConv: string, path: string): void {
  const owner = useAuth.getState().user?.id;
  if (owner) rememberSavedDownloadForOwner(owner, fileConv, path);
}

/** Native exports may finish after logout. Record their captured owner without
 * publishing that path into another account's in-memory snapshot. */
export function rememberSavedDownloadForOwner(
  owner: string,
  fileConv: string,
  path: string,
): void {
  const active = useAuth.getState().user?.id === owner;
  const next = {
    ...(active ? snapshot(owner) : load(owner)),
    [fileConv]: path,
  };
  const keys = Object.keys(next);
  const evicted = keys.slice(0, Math.max(0, keys.length - CAP));
  for (const key of evicted) delete next[key];
  if (active && evicted.length) invalidateFileAvailability(evicted);
  if (active) cached = { owner, paths: next };
  try {
    localStorage.setItem(key(owner), JSON.stringify(next));
    // A closed surface may not observe logout before the same account returns.
    if (!active && cached?.owner === owner) cached = null;
  } catch {
    // The in-memory location remains available for this session.
  }
  if (active) listeners.forEach((listener) => listener());
}
