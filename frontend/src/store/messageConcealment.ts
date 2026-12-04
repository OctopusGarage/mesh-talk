import { useSyncExternalStore } from "react";
import { useAuth } from "./auth";

const prefix = "mesh-talk:hidden-message:";
const changed = "mesh-talk-hidden-message-change";

export function concealmentKey(
  owner?: string,
  conversation?: string,
  id?: string | null,
) {
  return owner && conversation && id
    ? prefix + JSON.stringify([owner, conversation, id])
    : "";
}

export function isConcealed(key: string) {
  if (!key) return false;
  try {
    return localStorage.getItem(key) !== null;
  } catch {
    return true;
  }
}

export function setConcealed(key: string, hidden: boolean) {
  if (!key) return;
  if (hidden) localStorage.setItem(key, "1");
  else localStorage.removeItem(key);
  window.dispatchEvent(new CustomEvent(changed));
}

export function useConcealed(conversation?: string, id?: string | null) {
  const owner = useAuth((s) => s.user?.id);
  const key = concealmentKey(owner, conversation, id);
  const hidden = useSyncExternalStore(
    subscribeRevision,
    () => isConcealed(key),
    () => false,
  );
  return { key, hidden };
}

// Lists re-evaluate their visible rows only when the durable marker set changes.
export function useConcealmentLookup() {
  return useSyncExternalStore(
    subscribeRevision,
    () => lookup,
    () => isConcealed,
  );
}
let lookup = isConcealed;
const listeners = new Set<() => void>();
function notify() {
  lookup = (key) => isConcealed(key);
  for (const listener of listeners) listener();
}
function storageChanged(event: StorageEvent) {
  if (event.key === null || event.key.startsWith(prefix)) notify();
}
function subscribeRevision(listener: () => void) {
  if (!listeners.size) {
    window.addEventListener(changed, notify);
    window.addEventListener("storage", storageChanged);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (!listeners.size) {
      window.removeEventListener(changed, notify);
      window.removeEventListener("storage", storageChanged);
    }
  };
}
