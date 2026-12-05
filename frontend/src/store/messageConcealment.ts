import { useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { captureOwner } from "./ownership";
import { useAuth } from "./auth";

const prefix = "mesh-talk:hidden-message:";
const encoder = new TextEncoder();
let active: {
  keyPrefix: string;
  lease: ReturnType<typeof captureOwner>;
  keys: Set<string> | null;
} | null = null;

function legacyMarker(key: string, owner: string): [string, string] | null {
  let fields: unknown;
  try {
    fields = JSON.parse(key.slice(prefix.length));
  } catch {
    return null;
  }
  if (!Array.isArray(fields) || fields.length !== 3 || fields[0] !== owner)
    return null;
  const [, conversation, message] = fields;
  if (
    typeof conversation !== "string" ||
    !(
      conversation.startsWith("channel:") || conversation.startsWith("account:")
    ) ||
    typeof message !== "string" ||
    !message ||
    encoder.encode(conversation).length > 200 ||
    encoder.encode(message).length > 200
  )
    return null;
  return [conversation, message];
}

export function startConcealment(
  owner: string,
  failed: (error: unknown) => void,
) {
  const lease = captureOwner();
  const session: NonNullable<typeof active> = {
    lease,
    keyPrefix: prefix + "[" + JSON.stringify(owner) + ",",
    keys: null,
  };
  const current = () =>
    active === session && lease.owner === owner && lease.current();
  active = session;
  notify();
  void (async () => {
    const read = (legacy: [string, string][] | null) =>
      invoke<[string, string][] | null>("load_hidden_messages", {
        owner,
        legacy,
      });
    let markers = await read(null);
    if (!current()) return;
    const oldKeys: string[] = [];
    const legacy: [string, string][] = [];
    try {
      for (let i = 0; i < localStorage.length; i++) {
        const key = localStorage.key(i);
        if (!key?.startsWith(prefix)) continue;
        const marker = legacyMarker(key, owner);
        if (marker) {
          oldKeys.push(key);
          if (!markers) legacy.push(marker);
        }
      }
    } catch (error) {
      if (!markers) throw error;
      // The committed native set remains authoritative when browser cleanup
      // is temporarily unavailable.
      failed(error);
    }
    if (!markers) {
      markers = await read(legacy);
      if (!markers) throw new Error("Hidden messages could not be imported");
    }
    if (!current()) return;
    session.keys = new Set(
      markers.map(([conversation, id]) =>
        concealmentKey(owner, conversation, id),
      ),
    );
    try {
      for (const key of oldKeys) localStorage.removeItem(key);
    } finally {
      notify();
    }
  })().catch((error) => {
    if (current()) failed(error);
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
    !active.lease.current() ||
    !key.startsWith(active.keyPrefix) ||
    active.keys.has(key)
  );
}

export async function setConcealed(key: string, hidden: boolean) {
  if (!key) return;
  const session = active;
  const lease = captureOwner();
  const [owner, conversation, message] = JSON.parse(key.slice(prefix.length));
  if (
    owner !== lease.owner ||
    !session ||
    session.lease.owner !== owner ||
    !session.lease.current() ||
    !session.keys
  )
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
