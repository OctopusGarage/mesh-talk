import {
  nativeDownloads,
  checkSavedPath,
  readDownloadPaths,
  readSavedTime,
  registerOriginal,
  resolveOriginal,
} from "./downloadProjection";
import { useSyncExternalStore } from "react";
import { invalidateFileAvailability } from "@/store/fileAvailability";
import { isMacOverlay } from "./platform";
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
  if (nativeDownloads())
    return nativeScope?.owner === owner ? nativeScope.paths : EMPTY;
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
let nativeScope: {
  owner: string;
  scope: string;
  paths: Record<string, string>;
  originals: ReadonlySet<string>;
  manual: Set<string>;
  writes: Promise<void>;
} | null = null;
export function installDownloadPaths(
  owner: string,
  scope: string,
  paths: Record<string, string>,
  originals: string[] = [],
) {
  nativeScope = {
    owner,
    scope,
    paths,
    originals: new Set(originals),
    manual: new Set(),
    writes: Promise.resolve(),
  };
  cached = { owner, paths };
  listeners.forEach((listener) => listener());
}
export function clearDownloadPaths(owner: string, scope: string) {
  if (nativeScope?.owner === owner && nativeScope.scope === scope) {
    nativeScope = null;
    cached = null;
    listeners.forEach((listener) => listener());
  }
}
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export function savedDownloadPath(fileConv: string): string | undefined {
  return snapshot(useAuth.getState().user?.id ?? null)[fileConv];
}

export async function savedDownloadTime(fileConv: string) {
  const profile = nativeScope;
  if (
    !profile ||
    profile.owner !== useAuth.getState().user?.id ||
    !profile.paths[fileConv]
  )
    return;
  const time = await readSavedTime(profile.owner, profile.scope, fileConv);
  return profile === nativeScope ? (time ?? undefined) : undefined;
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

export function rememberSavedDownload(fileConv: string, path: string) {
  const owner = useAuth.getState().user?.id;
  if (owner) return rememberSavedDownloadForOwner(owner, fileConv, path);
}

/** Native exports may finish after logout. Record their captured owner without
 * publishing that path into another account's in-memory snapshot. */
export function rememberSavedDownloadForOwner(
  owner: string,
  fileConv: string,
  path: string,
) {
  const active = useAuth.getState().user?.id === owner;
  if (nativeDownloads()) {
    const profile = nativeScope;
    if (!active || profile?.owner !== owner)
      return Promise.reject(new Error("Download profile is unavailable"));
    const write = profile.writes.then(async () => {
      if (nativeScope !== profile) throw new Error("Download profile changed");
      const paths = await readDownloadPaths(owner, profile.scope);
      if (nativeScope !== profile) return;
      const evicted = Object.keys(profile.paths).filter(
        (id) => !Object.prototype.hasOwnProperty.call(paths, id),
      );
      profile.paths = paths;
      for (const id of profile.manual) if (paths[id]) profile.manual.delete(id);
      if (evicted.length) invalidateFileAvailability(evicted);
      listeners.forEach((listener) => listener());
    });
    profile.writes = write.catch(() => {});
    return write;
  }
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

// The existing automatic journal already completed this item. A user-initiated
// recovery must never replay that journal or silently reuse a deleted path.
export function manualRecovery(id: string) {
  return !!nativeScope?.manual.has(id);
}

export async function checkSavedDestination(
  id: string,
  path: string,
  recover: boolean,
) {
  const profile = nativeScope;
  const current = () =>
    profile === nativeScope &&
    profile?.owner === useAuth.getState().user?.id &&
    profile?.paths[id] === path;
  if (!profile || !current()) return "changed";
  const result = await checkSavedPath(
    profile.owner,
    profile.scope,
    id,
    path,
    recover,
  );
  if (!current()) return "changed";
  if (result === "retired") {
    profile.manual.add(id);
    if (profile.manual.size > CAP)
      profile.manual.delete(profile.manual.values().next().value!);
  }
  if (result === "changed" || result === "retired")
    await rememberSavedDownloadForOwner(profile.owner, id, path);
  return result;
}

const noOriginals: ReadonlySet<string> = new Set();
export function useOriginals(enabled: boolean) {
  const owner = useAuth((s) => (enabled ? s.user?.id : undefined));
  return useSyncExternalStore(
    enabled ? subscribe : subscribeNothing,
    () =>
      owner && nativeScope?.owner === owner
        ? nativeScope.originals
        : noOriginals,
    () => noOriginals,
  );
}

// Recording a hint is optional. Never convert a committed send into a retry.
export function rememberOriginal(owner: string, id: string, path: string) {
  const profile = nativeScope;
  if (!id || !path || profile?.owner !== owner || profile.originals.has(id))
    return;
  profile.writes = profile.writes
    .then(async () => {
      if (profile !== nativeScope || profile.originals.has(id)) return;
      const ids = await registerOriginal(owner, profile.scope, id, path);
      if (profile !== nativeScope || !ids) return;
      profile.originals = new Set(ids);
      listeners.forEach((notify) => notify());
    })
    .catch(() => {});
}

export async function withOriginal(
  id: string,
  lease: { current: () => boolean },
  activate: (path: string) => Promise<void>,
  unavailable: () => void,
) {
  const profile = nativeScope;
  const current = () =>
    lease.current() &&
    profile === nativeScope &&
    profile?.owner === useAuth.getState().user?.id;
  if (!profile?.originals.has(id) || !current()) return;
  try {
    const path = await resolveOriginal(profile.owner, profile.scope, id);
    if (!current()) return;
    if (path) return await activate(path);
    const next = new Set(profile.originals);
    next.delete(id);
    profile.originals = next;
    listeners.forEach((notify) => notify());
  } catch {
    // An opener or clipboard failure does not prove the original was removed.
  }
  if (current()) unavailable();
}

export function originalLocationLabel() {
  if (isMacOverlay()) return "files.originalFinder";
  return typeof navigator !== "undefined" &&
    /Windows/i.test(navigator.userAgent)
    ? "files.originalExplorer"
    : "files.originalFolder";
}
