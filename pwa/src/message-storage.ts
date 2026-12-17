// The outbox owns the atomic session + queue transaction. This module
// prepares its records and owns standalone draft and preference writes.
import { openDatabase } from "./device.js";
import { unlockKey } from "./privacy.js";
import { restoreExchangePair, utf8, hex, unhex } from "./wire.js";
import type { WrappedExchange, Bytes } from "./wire.js";
import type { Ratchet } from "./ratchet.js";
import type { Chain } from "./message.js";

export interface Sealed {
  iv: Bytes;
  encrypted: ArrayBuffer;
}
interface SessionRecord extends Sealed {
  local: CryptoKeyPair | WrappedExchange;
}
export interface MessageTimes {
  receivedAt?: number;
  confirmedAt?: number;
  receiptAt?: number;
  officeAt?: number;
}
export interface StoredMessage extends MessageTimes {
  clock: number;
  text: string;
  id?: string;
  outgoing?: string;
  native?: string;
  own?: boolean;
  delivered?: boolean;
  copied?: boolean;
  historyQueued?: boolean;
}
export interface Inbox {
  sequence: number;
  messages: StoredMessage[];
  binding?: string;
  lastDelivery?: string;
  receiptChain?: Chain;
  pendingReceipt?: string;
  pendingReceipts?: Record<string, string>;
  recoveryHead?: { id: string; office: string };
  cursors?: Record<string, number>;
  ahead?: number[];
}
export interface HistoryEntry {
  id: string;
  office: string;
  wire: string;
}
export type HistoryCheckpoint =
  | { pending: HistoryEntry; last?: never; office?: never }
  | { pending?: never; last: string; office: string };
interface EncodedSession<T> extends Pick<
  Ratchet,
  "sent" | "received" | "remote" | "previous"
> {
  root: string;
  outgoing: string | null;
  incoming: string | null;
  skipped: [string, string][];
  next?: Chain | null;
  inbox?: T;
}
export function result<T>(request: IDBRequest<T>) {
  return new Promise<T>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}
export function committed(tx: IDBTransaction) {
  return new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () =>
      reject(tx.error ?? new Error("Local message transaction aborted"));
  });
}
export async function storageKey(db: IDBDatabase): Promise<CryptoKey> {
  const name = "message-storage-key";
  const saved: CryptoKey | { locked: string } | undefined = await result(
    db.transaction("identity").objectStore("identity").get(name),
  );
  if (saved) return unlockKey(saved);
  const candidate = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  const tx = db.transaction("identity", "readwrite"),
    done = committed(tx);
  const store = tx.objectStore("identity");
  const existing: CryptoKey | { locked: string } | undefined = await result(
    store.get(name),
  );
  if (!existing) store.add(candidate, name);
  await done;
  return existing ? unlockKey(existing) : candidate;
}
export async function protect(
  key: CryptoKey,
  scope: string,
  value: unknown,
): Promise<Sealed> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: utf8(scope) },
    key,
    utf8(JSON.stringify(value)),
  );
  return { iv, encrypted };
}
export async function unprotect<T = unknown>(
  key: CryptoKey,
  scope: string,
  record: Sealed,
): Promise<T> {
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: record.iv, additionalData: utf8(scope) },
    key,
    record.encrypted,
  );
  return JSON.parse(new TextDecoder().decode(plain));
}
export async function checkpoint<T extends HistoryCheckpoint | Inbox = Inbox>(
  key: CryptoKey,
  scope: string,
  state: Ratchet,
  next?: Chain | null,
  inbox?: T,
): Promise<SessionRecord> {
  const { local, root, outgoing, incoming, skipped, ...counters } = state;
  const sealed = await protect(key, scope, {
    ...counters,
    root: hex(root),
    outgoing: outgoing && hex(outgoing),
    incoming: incoming && hex(incoming),
    skipped: Array.from(skipped, ([id, mk]) => [id, hex(mk)]),
    next,
    inbox,
  } satisfies EncodedSession<T>);
  return { local: local.storage ?? local, ...sealed };
}
export async function restore<T extends HistoryCheckpoint | Inbox = Inbox>(
  key: CryptoKey,
  scope: string,
  record: SessionRecord,
) {
  const { root, outgoing, incoming, skipped, next, inbox, ...counters } =
    await unprotect<EncodedSession<T>>(key, scope, record);
  const local = await restoreExchangePair(record.local);
  if (!local) throw Error("Missing ratchet key");
  return {
    state: {
      ...counters,
      local,
      root: unhex(root, 32),
      outgoing: outgoing === null ? null : unhex(outgoing, 32),
      incoming: incoming === null ? null : unhex(incoming, 32),
      skipped: new Map(skipped.map(([id, mk]) => [id, unhex(mk, 32)])),
    } satisfies Ratchet,
    next,
    inbox,
  };
}

// Draft content uses the same non-exportable key as pending messages.
// A compare-and-swap prevents an older window clearing another writer's text.
export async function saveDraft(
  name: string,
  previous: string | undefined,
  text: string,
  quote = "",
) {
  const keep = !!(text || quote);
  const db = await openDatabase();
  try {
    const revision = keep
      ? hex(crypto.getRandomValues(new Uint8Array(16)))
      : undefined;
    const sealed =
      keep &&
      (await protect(await storageKey(db), name, { text, quote, revision }));
    const tx = db.transaction("identity", "readwrite"),
      done = committed(tx);
    const store = tx.objectStore("identity");
    const old = await result(store.get(name));
    if (old?.revision !== previous) {
      await done;
      throw new DOMException("Draft changed in another window", "VersionError");
    }
    if (keep) {
      if (
        !old &&
        (await result(
          store.count(IDBKeyRange.bound("draft/", "draft/\uffff")),
        )) >= 32
      ) {
        await done;
        throw new DOMException("Draft limit reached", "ConstraintError");
      }
      store.put({ ...sealed, revision }, name);
    } else store.delete(name);
    await done;
    return revision;
  } finally {
    db.close();
  }
}

export function localPreference<T = unknown>(
  name: string,
): Promise<T | undefined>;
export function localPreference(name: string, value: unknown): Promise<void>;
export async function localPreference(name: string, value?: unknown) {
  const db = await openDatabase();
  try {
    const key = await storageKey(db);
    if (value === undefined) {
      const record = await result(
        db.transaction("identity").objectStore("identity").get(name),
      );
      return record && (await unprotect(key, name, record));
    }
    const record = await protect(key, name, value);
    const tx = db.transaction("identity", "readwrite"),
      done = committed(tx);
    tx.objectStore("identity").put(record, name);
    await done;
  } finally {
    db.close();
  }
}
