// The outbox owns the atomic session + queue transaction. This module
// prepares its records and owns standalone draft and preference writes.
import { processRecord } from "./storage-jobs.js";
import { borrowDatabase, releaseDatabase, onRetire, restoreLocalExchange } from "./device.js";
import { unlockKey, createStorageKey, type StorageKey } from "./privacy.js";
import { utf8, hex, unhex } from "./wire.js";
import type { StoredExchange, Bytes } from "./wire.js";
import type { Ratchet } from "./ratchet.js";
import type { Chain } from "./message.js";

export interface Sealed {
  slot?: number;
  iv: Bytes;
  encrypted: ArrayBuffer;
}
interface SessionRecord extends Sealed {
  local: StoredExchange;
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
}
export interface Inbox {
  sequence: number;
  messages: StoredMessage[];
  archive?: { id: string; clock: number; slot: string }[];
  binding?: string;
  lastDelivery?: string;
  receiptChain?: Chain;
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
let loaded = new WeakMap<IDBDatabase, Promise<CryptoKey>>();
onRetire(() => {
  loaded = new WeakMap();
});
export function storageKey(db: IDBDatabase) {
  const existing = loaded.get(db);
  if (existing) return existing;
  const load = readKey(db).then((key) => {
    if (loaded.get(db) !== load) throw Error("Locked");
    return key;
  });
  loaded.set(db, load);
  void load.catch(() => loaded.delete(db));
  return load;
}
async function readKey(db: IDBDatabase): Promise<CryptoKey> {
  const name = "message-storage-key";
  const identity = db.transaction("identity").objectStore("identity");
  const [saved, config]: [StorageKey | undefined, { id: string } | undefined] =
    await Promise.all([
      result(identity.get(name)),
      result(identity.get("app-lock-v1")),
    ]);
  const protector = saved && "protector" in saved ? saved.protector : saved;
  if (
    config &&
    (!protector || !("locked" in protector) || protector.locked !== config.id)
  )
    throw Error("Locked");
  if (saved) return unlockKey(saved);
  const candidate = await createStorageKey();
  const tx = db.transaction("identity", "readwrite"),
    done = committed(tx);
  const store = tx.objectStore("identity");
  const existing: StorageKey | undefined = await result(store.get(name));
  if (!existing) store.add(candidate, name);
  await done;
  return unlockKey(existing ?? candidate);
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
  if (record.slot !== undefined || record.encrypted.byteLength >= 65536)
    return (await processRecord({
      op: "open",
      key,
      scope,
      record: { encrypted: record.encrypted, iv: record.iv, slot: record.slot },
    })) as T;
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
  const payload = {
    ...counters,
    root: hex(root),
    outgoing: outgoing && hex(outgoing),
    incoming: incoming && hex(incoming),
    skipped: Array.from(skipped, ([id, mk]) => [id, hex(mk)]),
    next,
    inbox,
  } satisfies EncodedSession<T>;
  const sealed =
    inbox && "messages" in inbox && inbox.messages.length >= 16
      ? ((await processRecord({
          op: "seal",
          key,
          scope,
          value: payload,
        })) as Sealed)
      : await protect(key, scope, payload);
  return { local: local.storage, ...sealed };
}
export async function restore<T extends HistoryCheckpoint | Inbox = Inbox>(
  key: CryptoKey,
  scope: string,
  record: SessionRecord,
) {
  const { root, outgoing, incoming, skipped, next, inbox, ...counters } =
    await unprotect<EncodedSession<T>>(key, scope, record);
  const local = await restoreLocalExchange(record.local);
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
  const db = await borrowDatabase();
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
    releaseDatabase(db);
  }
}

export const noticeSlot = "notice-presentation-v1";
// Keep the existing key across upgrades. Older writers stored the 32-byte
// salt alone. New writers commit the complete sealed view starting with it.
export const noticeBackgroundSlot = noticeSlot + "/salt";
// Only an installed Apple web app writes this disposable view. Never
// publish a stricter privacy choice behind an older offline copy.
export function noticeCache() {
  if ((navigator as Navigator & { standalone?: boolean }).standalone)
    return new URL(".notice-labels", location.href).href;
}
export async function retireNoticeCache() {
  const name = noticeCache();
  if (name && globalThis.caches) await caches.delete(name);
}

export function localPreference<T = unknown>(
  name: string,
): Promise<T | undefined>;
export function localPreference(name: string, value: unknown): Promise<void>;
export function localPreference(name: string, value?: unknown) {
  return preference(name, value);
}

// Only authenticated contact refresh can rebuild a lost directory file.
// Keep ordinary reads strict and propagate database and key failures.
export async function directoryForRefresh<T>(
  name: string,
): Promise<T | undefined> {
  if (!name.startsWith("directory/")) throw Error("Invalid directory scope");
  return (await preference(name, undefined, true)) as T | undefined;
}

async function preference(name: string, value?: unknown, recoverFile = false) {
  const db = await borrowDatabase();
  try {
    const key = await storageKey(db);
    const directory = name.startsWith("directory/");
    const perform = async () => {
      if (value === undefined) {
        const record = await result(
          db.transaction("identity").objectStore("identity").get(name),
        );
        if (!record) return undefined;
        try {
          return await unprotect(key, name, record);
        } catch (error) {
          if (recoverFile && record.slot !== undefined) return undefined;
          throw error;
        }
      }
      let record: Sealed;
      if (directory) {
        const store = db.transaction("identity").objectStore("identity");
        const [prior, wrapper] = await Promise.all([
          result(store.get(name)),
          result(store.get("message-storage-key")),
        ]);
        // Legacy rotation must never leave chunks encrypted with a retired key.
        const slot =
          wrapper?.version === 1 ? (prior?.slot === 0 ? 1 : 0) : undefined;
        record = (await processRecord({
          op: "seal",
          key,
          scope: name,
          value,
          slot,
        })) as Sealed;
      } else record = await protect(key, name, value);
      const denied = directory && (value as { denied?: boolean })?.denied;
      const commit = async () => {
        if (denied) await retireNoticeCache();
        const tx = db.transaction("identity", "readwrite"),
          done = committed(tx);
        tx.objectStore("identity").put(record, name);
        if (denied) {
          tx.objectStore("identity").delete(noticeSlot);
          tx.objectStore("identity").delete(noticeBackgroundSlot);
        }
        await done;
      };
      // Publication never takes the directory lock. Retire both worker
      // views before a suspended page can leave a denied directory behind.
      if (denied) await navigator.locks.request(noticeSlot, commit);
      else await commit();
    };
    return await (directory
      ? navigator.locks.request("mesh-talk/storage/" + name, perform)
      : perform());
  } finally {
    releaseDatabase(db);
  }
}

// Only a committed inbox may publish its page references. Keep the index
// inside the authenticated session and evict ciphertext in the same transaction.
export async function stageArchive(
  key: CryptoKey,
  inbox: Inbox,
  candidates: StoredMessage[],
) {
  const live = new Set(inbox.messages.map((m) => m.id ?? m.native));
  const previous = inbox.archive ?? [];
  const index = previous.filter((ref) => !live.has(ref.id));
  const known = new Set(index.map((ref) => ref.id));
  const pending = new Map<string, StoredMessage>();
  for (const m of candidates) {
    const id = m.id ?? m.native;
    if (!id || live.has(id) || known.has(id)) continue;
    const slot = "page/" + hex(crypto.getRandomValues(new Uint8Array(16)));
    known.add(id);
    index.push({ id, clock: m.clock, slot });
    pending.set(slot, m);
  }
  index.sort((a, b) => a.clock - b.clock);
  const kept = index.slice(-256);
  if (kept.length || previous.length) inbox.archive = kept;
  const ids = new Set(kept.map((ref) => ref.slot));
  const writes = new Map<string, Sealed>();
  for (const [slot, m] of pending)
    if (ids.has(slot)) writes.set(slot, await protect(key, slot, m));
  return (tx: IDBTransaction) => {
    const store = tx.objectStore("archive");
    for (const ref of previous) if (!ids.has(ref.slot)) store.delete(ref.slot);
    for (const [slot, record] of writes) store.put(record, slot);
  };
}
export async function archivePage(
  db: IDBDatabase,
  key: CryptoKey,
  refs: NonNullable<Inbox["archive"]>,
) {
  if (refs.length > 32) throw Error("Oversized history page");
  const store = db.transaction("archive").objectStore("archive");
  const records = await Promise.all(
    refs.map((ref) => result(store.get(ref.slot))),
  );
  return Promise.all(
    records.map(async (record, i) => {
      const ref = refs[i];
      const row = await unprotect<StoredMessage>(key, ref.slot, record);
      if ((row.id ?? row.native) !== ref.id || row.clock !== ref.clock)
        throw Error("History changed");
      return row;
    }),
  );
}
