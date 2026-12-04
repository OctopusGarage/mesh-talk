import { useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { captureOwner } from "./ownership";
import { useAuth } from "./auth";

const prefix = "mesh-talk:hidden-message:";
let active: { owner: string; keys: Set<string> | null } | null = null;

export function startConcealment(
  owner: string,
  failed: (error: unknown) => void,
) {
  const session: NonNullable<typeof active> = { owner, keys: null };
  active = session;
  notify();
  void (async () => {
    const read = (legacy: [string, string][] | null) =>
      invoke<[string, string][] | null>("load_hidden_messages", {
        owner,
        legacy,
      });
    let markers = await read(null);
    const oldKeys: string[] = [];
    if (active !== session) return;
    if (!markers) {
      const legacy: [string, string][] = [];
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i);
        if (!key?.startsWith(prefix)) continue;
        const [user, conversation, message] = JSON.parse(
          key.slice(prefix.length),
        );
        if (user === owner) {
          legacy.push([conversation, message]);
          oldKeys.push(key);
        }
      }
      markers = await read(legacy);
      if (!markers) throw new Error("Hidden messages could not be imported");
    }
    if (active !== session) return;
    session.keys = new Set(
      markers.map(([conversation, id]) =>
        concealmentKey(owner, conversation, id),
      ),
    );
    notify();
    for (const key of oldKeys) localStorage.removeItem(key);
  })().catch((error) => {
    if (active === session) failed(error);
  });
  return () => {
    if (active === session) {
      active = null;
      notify();
    }
  };
}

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
  return (
    !active?.keys ||
    active.owner !== useAuth.getState().user?.id ||
    active.keys.has(key)
  );
}

export async function setConcealed(key: string, hidden: boolean) {
  if (!key) return;
  const session = active;
  const lease = captureOwner();
  const [owner, conversation, message] = JSON.parse(key.slice(prefix.length));
  if (owner !== lease.owner || session?.owner !== owner || !session?.keys)
    throw new Error("Message visibility is unavailable");
  await invoke("set_message_hidden", { owner, conversation, message, hidden });
  if (session !== active || !lease.current()) return;
  if (hidden) session.keys.add(key);
  else session.keys.delete(key);
  notify();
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
function subscribeRevision(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
