import {
  fingerprint,
  createExchangePair,
  restoreExchangePair,
} from "./wire.js";

import type { WrappedExchange } from "./wire.js";

interface StoredDevice {
  signing: CryptoKeyPair;
  exchange: WrappedExchange | CryptoKeyPair;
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

export function openDatabase() {
  return new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(databaseName, 4);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(storeName))
        db.createObjectStore(storeName);
      if (!db.objectStoreNames.contains("sessions"))
        db.createObjectStore("sessions");
      if (!db.objectStoreNames.contains("outbox"))
        db.createObjectStore("outbox", { keyPath: "eventId" });
      if (!db.objectStoreNames.contains("sentHistory"))
        db.createObjectStore("sentHistory");
    };
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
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
    request.onsuccess = () => resolve(request.result);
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

export async function loadDevice() {
  const db = await openDatabase();
  try {
    let saved = await readDevice(db);
    if (saved === undefined) {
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
    const signing = saved?.signing;
    const exchange = await restoreExchangePair(saved?.exchange);
    if (
      !signing?.privateKey?.usages.includes("sign") ||
      !signing.publicKey?.usages.includes("verify") ||
      !exchange?.privateKey?.usages.includes("deriveBits") ||
      exchange.publicKey?.algorithm.name !== "X25519"
    )
      throw Error("Stored device key is unreadable");
    return { signing, exchange };
  } finally {
    db.close();
  }
}

export async function deviceId(device: Pick<StoredDevice, "signing">) {
  const key = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  return fingerprint("mesh-talk-id-v1", key);
}

export async function savedBinding() {
  const db = await openDatabase();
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
    db.close();
  }
}

export async function saveBinding(binding: Binding) {
  const db = await openDatabase();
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
    db.close();
  }
}
