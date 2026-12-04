// CryptoKeys are structured-cloned by IndexedDB. Private keys stay non-extractable.
const databaseName = "mesh-talk-pwa-devices";
const storeName = "identity";
const localDevice = "local";

function openDatabase() {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(databaseName, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(storeName);
    request.onerror = () => reject(request.error);
    request.onsuccess = () => resolve(request.result);
  });
}

function readDevice(db) {
  return new Promise((resolve, reject) => {
    const request = db
      .transaction(storeName)
      .objectStore(storeName)
      .get(localDevice);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function createDevice() {
  const signing = await crypto.subtle.generateKey({ name: "Ed25519" }, false, [
    "sign",
    "verify",
  ]);
  const exchange = await crypto.subtle.generateKey({ name: "X25519" }, false, [
    "deriveBits",
  ]);
  return { signing, exchange };
}

export async function loadDevice() {
  const db = await openDatabase();
  try {
    const existing = await readDevice(db);
    if (existing) return existing;
    const candidate = await createDevice();
    // Serialize concurrent first launches. Return the winning keys only after commit.
    return await new Promise((resolve, reject) => {
      const transaction = db.transaction(storeName, "readwrite");
      const store = transaction.objectStore(storeName);
      const request = store.get(localDevice);
      let device;
      request.onsuccess = () => {
        device = request.result ?? candidate;
        if (!request.result) store.add(device, localDevice);
      };
      transaction.oncomplete = () => resolve(device);
      transaction.onabort = () =>
        reject(transaction.error ?? new Error("Device storage aborted"));
    });
  } finally {
    db.close();
  }
}

export async function deviceId(device) {
  const key = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const domain = new TextEncoder().encode("mesh-talk-id-v1");
  const input = new Uint8Array(domain.length + key.length);
  input.set(domain);
  input.set(key, domain.length);
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", input));
  return Array.from(hash.slice(0, 16), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

export async function savedBinding() {
  const db = await openDatabase();
  try {
    return await new Promise((resolve, reject) => {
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

export async function saveBinding(binding) {
  const db = await openDatabase();
  try {
    await new Promise((resolve, reject) => {
      const tx = db.transaction(storeName, "readwrite");
      const store = tx.objectStore(storeName);
      const request = store.get("binding");
      request.onsuccess = () => {
        const prior = request.result?.certificate.account_ed25519_pub;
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
      tx.oncomplete = resolve;
      tx.onabort = () =>
        reject(new Error("Could not save this account binding"));
    });
  } finally {
    db.close();
  }
}
