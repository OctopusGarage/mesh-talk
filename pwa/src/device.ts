import {
  fingerprint,
  createExchangePair,
  restoreExchangePair,
} from "./wire.js";

import type { StoredExchange, ExchangePair } from "./wire.js";

interface StoredDevice {
  signing: CryptoKeyPair;
  exchange: StoredExchange;
}
export interface PublicDevice {
  ed25519_pub: number[];
  x25519_pub: number[];
}
export interface Binding {
  gateway: string;
  source: PublicDevice;
  certificate: {
    account_ed25519_pub: number[];
    device_ed25519_pub: number[];
    signature: number[];
  };
}

// CryptoKeys are structured-cloned by IndexedDB. Private keys stay non-extractable.
const databaseName = "mesh-talk-pwa-devices";
const storeName = "identity";
const localDevice = "local";

export class DeviceDatabaseError extends Error {
  constructor(readonly reason: "blocked" | "format" | "newer", readonly detail = "") {
    super(reason);
  }
}

// The first Chrome installations stored browser-owned X25519 keys directly.
// Keep this exception local to IndexedDB. The protocol still requires a
// wrapped record, and no private key is exported or made extractable.
function nativeExchange(record: StoredExchange): record is CryptoKeyPair {
  if (!record || typeof record !== "object" || "wrappingKey" in record ||
      !("privateKey" in record) || !("publicKey" in record)) return false;
  const { privateKey, publicKey } = record;
  return privateKey instanceof CryptoKey && publicKey instanceof CryptoKey &&
    privateKey.type === "private" && !privateKey.extractable &&
    privateKey.algorithm.name === "X25519" && privateKey.usages.includes("deriveBits") &&
    publicKey.type === "public" && publicKey.extractable &&
    publicKey.algorithm.name === "X25519";
}

export async function restoreLocalExchange(record: StoredExchange): Promise<ExchangePair> {
  if (nativeExchange(record))
    return { privateKey: record.privateKey, publicKey: record.publicKey, storage: record };
  if (record && typeof record === "object" && "wrappingKey" in record)
    return restoreExchangePair(record);
  throw new DeviceDatabaseError("format", "exchange");
}

function checkLegacyIdentity(tx: IDBTransaction, abort: (reason: string) => void) {
  const read = tx.objectStore(storeName).get(localDevice);
  read.onsuccess = () => {
    // WebKit may report success and then throw DataCloneError when the
    // getter tries to deserialize an old X25519 CryptoKey.
    let device: StoredDevice | undefined;
    try {
      device = read.result;
    } catch {
      return abort("unreadable");
    }
    if (device === undefined) {
      // An interrupted first launch may have created only the empty stores.
      for (const name of Array.from(tx.objectStoreNames)) {
        const first = tx.objectStore(name).openKeyCursor();
        first.onsuccess = () => {
          if (first.result) abort("identity");
        };
      }
      return;
    }
    const exchange = device?.exchange;
    if (
      !(device?.signing?.privateKey instanceof CryptoKey) ||
      !(device.signing.publicKey instanceof CryptoKey) ||
      device.signing.privateKey.algorithm.name !== "Ed25519" ||
      device.signing.privateKey.extractable ||
      !device.signing.privateKey.usages.includes("sign") ||
      device.signing.publicKey.algorithm.name !== "Ed25519" ||
      !device.signing.publicKey.usages.includes("verify")
    ) return abort("signing");
    if (nativeExchange(exchange)) return;
    if (
      !exchange || typeof exchange !== "object" || !("wrappingKey" in exchange) ||
      exchange.wrappingKey?.algorithm?.name !== "AES-GCM" ||
      exchange.wrappingKey.extractable ||
      !exchange.wrappingKey.usages?.includes("unwrapKey") ||
      exchange.publicBytes?.byteLength !== 32 ||
      exchange.iv?.byteLength !== 12 ||
      !exchange.ciphertext?.byteLength
    )
      abort("exchange");
  };
}

export function openDatabase() {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(databaseName, 5);
    let blocked = false;
    let incompatible = "";
    request.onupgradeneeded = ({ oldVersion }) => {
      const tx = request.transaction!;
      if (blocked) {
        tx.abort();
        return;
      }
      const db = request.result;
      const abort = (reason = "layout") => {
        if (incompatible) return;
        incompatible = "v" + oldVersion + "/" + reason;
        tx.abort();
      };
      const expected = oldVersion === 0 ? [] : [storeName];
      if (oldVersion >= 2) expected.push("sessions", "outbox");
      if (oldVersion >= 3) expected.push("sentHistory");
      if (db.objectStoreNames.length !== expected.length) return abort();
      for (const name of expected) {
        if (!db.objectStoreNames.contains(name)) return abort();
        const store = tx.objectStore(name);
        if (
          store.autoIncrement ||
          store.indexNames.length ||
          store.keyPath !== (name === "outbox" ? "eventId" : null)
        )
          return abort();
      }
      if (oldVersion > 0 && oldVersion < 4) checkLegacyIdentity(tx, abort);
      if (oldVersion < 1) db.createObjectStore(storeName);
      if (oldVersion < 2) {
        db.createObjectStore("sessions");
        db.createObjectStore("outbox", { keyPath: "eventId" });
      }
      if (oldVersion < 3) db.createObjectStore("sentHistory");
      const outbox = tx.objectStore("outbox");
      outbox.createIndex("conversation", ["account", "recipient"]);
      outbox.createIndex("owner", "account");
      db.createObjectStore("archive");
    };
    request.onblocked = () => {
      blocked = true;
      reject(new DeviceDatabaseError("blocked"));
    };
    request.onerror = () =>
      reject(
        incompatible
          ? new DeviceDatabaseError("format", incompatible)
          : request.error?.name === "VersionError"
            ? new DeviceDatabaseError("newer")
            : request.error,
      );
    request.onsuccess = () => {
      const db = request.result;
      if (blocked) {
        db.close();
        return;
      }
      db.onversionchange = () => db.close();
      resolve(db);
    };
  });
}

function readDevice(db: IDBDatabase) {
  return new Promise<StoredDevice | undefined>((resolve, reject) => {
    const request = db
      .transaction(storeName)
      .objectStore(storeName)
      .get(localDevice);
    request.onsuccess = () => {
      try {
        resolve(request.result);
      } catch (error) {
        reject(error);
      }
    };
    request.onerror = () => reject(request.error);
  });
}

async function createDevice(): Promise<StoredDevice> {
  const signing = await crypto.subtle.generateKey("Ed25519", false, [
    "sign",
    "verify",
  ]);
  const exchange = await createExchangePair();
  return { signing, exchange: exchange.storage };
}

// Internal callers borrow one connection per active page. Independent
// diagnostic callers still own and close the handle from openDatabase().
let connection: Promise<IDBDatabase> | undefined;
let identity: ReturnType<typeof restoreDevice> | undefined;
let retired = false;
const users = new WeakMap<IDBDatabase, number>();
let shared: IDBDatabase | undefined;
function closeIdle(db: IDBDatabase) {
  if (!users.get(db) && document.hidden) {
    db.close();
    if (shared === db) {
      shared = undefined;
      connection = undefined;
    }
  }
}
if (typeof document !== "undefined")
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) void connection?.then(closeIdle, () => {});
  });
const cleanups = new Set<() => void>();
export function onRetire(clean: () => void) {
  cleanups.add(clean);
}
export function retireDevice() {
  retired = true;
  identity = undefined;
  for (const clean of cleanups) clean();
  const opening = connection;
  shared = undefined;
  connection = undefined;
  void opening?.then(
    (db) => db.close(),
    () => {},
  );
}
export function borrowDatabase() {
  if (retired) return Promise.reject<IDBDatabase>(Error("Locked"));
  if (!connection) {
    const opening = openDatabase().then((db) => {
      shared = db;
      db.onversionchange = () => {
        retireDevice();
        db.close();
      };
      db.onclose = () => {
        if (connection === opening) {
          connection = undefined;
          shared = undefined;
          identity = undefined;
        }
      };
      return db;
    });
    connection = opening;
    void opening.catch(() => {
      if (connection === opening) connection = undefined;
    });
  }
  const active = connection;
  return active.then((db) => {
    if (retired || active !== connection) throw Error("Locked");
    users.set(db, (users.get(db) ?? 0) + 1);
    return db;
  });
}
export function releaseDatabase(db: IDBDatabase) {
  users.set(db, Math.max(0, (users.get(db) ?? 0) - 1));
  if (retired) db.close();
  else closeIdle(db);
}
export function loadDevice() {
  if (retired)
    return Promise.reject<Awaited<ReturnType<typeof restoreDevice>>>(
      Error("Locked"),
    );
  if (!identity) {
    const loading = restoreDevice().then((keys) => {
      if (retired || identity !== loading) throw Error("Locked");
      return keys;
    });
    identity = loading;
    void loading.catch(() => {
      if (identity === loading) identity = undefined;
    });
  }
  return identity;
}
async function restoreDevice() {
  const db = await borrowDatabase();
  try {
    const lock = await new Promise<{ id: string } | undefined>(
      (resolve, reject) => {
        const req = db
          .transaction(storeName)
          .objectStore(storeName)
          .get("app-lock-v1");
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => reject(req.error);
      },
    );
    if (lock && !(await import("./privacy.js")).isUnlocked(lock.id))
      throw Error("Locked");
    let saved = await readDevice(db);
    if (saved === undefined) {
      if (lock || (await savedBinding()))
        throw Error("Stored device key is missing");
      const candidate = await createDevice();
      // Concurrent launches share the first committed identity. Verify the copy
      // IndexedDB returns, including on the launch that created it.
      await new Promise<void>((resolve, reject) => {
        const transaction = db.transaction(storeName, "readwrite");
        const store = transaction.objectStore(storeName);
        const request = store.get(localDevice);
        request.onsuccess = () => {
          if (request.result === undefined) store.add(candidate, localDevice);
        };
        transaction.oncomplete = () => resolve();
        transaction.onabort = () =>
          reject(transaction.error ?? new Error("Device storage aborted"));
      });
      saved = await readDevice(db);
    }
    if (!saved) throw Error("Stored device key is unreadable");
    const signing = saved.signing;
    const exchange = await restoreLocalExchange(saved.exchange);
    if (
      !signing?.privateKey?.usages.includes("sign") ||
      !signing.publicKey?.usages.includes("verify") ||
      !exchange?.privateKey?.usages.includes("deriveBits") ||
      exchange.publicKey?.algorithm.name !== "X25519"
    )
      throw Error("Stored device key is unreadable");
    return { signing, exchange };
  } finally {
    releaseDatabase(db);
  }
}

export async function deviceId(device: Pick<StoredDevice, "signing">) {
  const key = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  return fingerprint("mesh-talk-id-v1", key);
}

export async function savedBinding() {
  const db = await borrowDatabase();
  try {
    return await new Promise<Binding | undefined>((resolve, reject) => {
      const read = db
        .transaction(storeName)
        .objectStore(storeName)
        .get("binding");
      read.onsuccess = () => resolve(read.result);
      read.onerror = () => reject(read.error);
    });
  } finally {
    releaseDatabase(db);
  }
}

export async function saveBinding(binding: Binding) {
  const db = await borrowDatabase();
  try {
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(storeName, "readwrite");
      const store = tx.objectStore(storeName);
      const request = store.get("binding");
      request.onsuccess = () => {
        const saved: Binding | undefined = request.result;
        const prior = saved?.certificate.account_ed25519_pub;
        if (
          prior &&
          !prior.every(
            (v, i) => v === binding.certificate.account_ed25519_pub[i],
          )
        ) {
          tx.abort();
        } else {
          store.put(binding, "binding");
        }
      };
      tx.oncomplete = () => resolve();
      tx.onabort = () =>
        reject(new Error("Could not save this account binding"));
    });
  } finally {
    releaseDatabase(db);
  }
}
