// The ciphertext queued for retry and the advanced ratchet checkpoint commit together.
import { loadDevice, openDatabase, savedBinding } from "./device.js";
import { prepareText } from "./message.js";
import { startRatchet } from "./ratchet.js";
import { fingerprint, hex, unhex, utf8 } from "./wire.js";

function result(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}
function committed(tx) {
  return new Promise((resolve, reject) => {
    tx.oncomplete = resolve;
    tx.onabort = () =>
      reject(tx.error ?? new Error("Local message transaction aborted"));
  });
}
async function storageKey(db) {
  const name = "message-storage-key";
  const saved = await result(
    db.transaction("identity").objectStore("identity").get(name),
  );
  if (saved) return saved;
  const candidate = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  const tx = db.transaction("identity", "readwrite"),
    done = committed(tx);
  const store = tx.objectStore("identity");
  const existing = await result(store.get(name));
  if (!existing) store.add(candidate, name);
  await done;
  return existing ?? candidate;
}
async function protect(key, scope, value) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: utf8(scope) },
    key,
    utf8(JSON.stringify(value)),
  );
  return { iv, encrypted };
}
async function unprotect(key, scope, record) {
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: record.iv, additionalData: utf8(scope) },
    key,
    record.encrypted,
  );
  return JSON.parse(new TextDecoder().decode(plain));
}
async function checkpoint(key, scope, state, next) {
  const { local, root, outgoing, incoming, skipped, ...counters } = state;
  const sealed = await protect(key, scope, {
    ...counters,
    root: hex(root),
    outgoing: outgoing && hex(outgoing),
    incoming: incoming && hex(incoming),
    skipped: Array.from(skipped, ([id, mk]) => [id, hex(mk)]),
    next,
  });
  return { local, ...sealed };
}
async function restore(key, scope, record) {
  const { root, outgoing, incoming, skipped, next, ...counters } =
    await unprotect(key, scope, record);
  return {
    state: {
      ...counters,
      local: record.local,
      root: unhex(root, 32),
      outgoing: outgoing && unhex(outgoing, 32),
      incoming: incoming && unhex(incoming, 32),
      skipped: new Map(skipped.map(([id, mk]) => [id, unhex(mk, 32)])),
    },
    next,
  };
}

export async function queueText(peer, text) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  const device = await loadDevice();
  return navigator.locks.request("mesh-talk-pwa/dm/" + scope, async () => {
    const db = await openDatabase();
    try {
      const key = await storageKey(db);
      const last = await result(
        db.transaction("sessions").objectStore("sessions").get(scope),
      );
      const current = last
        ? await restore(key, scope, last)
        : {
            state: await startRatchet(
              device.exchange,
              Uint8Array.from(peer.public.x25519_pub),
              true,
            ),
            next: null,
          };
      const prepared = await prepareText(
        device,
        peer,
        current.state,
        account,
        text,
        current.next,
      );
      const saved = await checkpoint(key, scope, prepared.state, prepared.next);
      const draft = await protect(key, prepared.eventId, { text, peer });
      const tx = db.transaction(["outbox", "sessions"], "readwrite"),
        done = committed(tx);
      const outbox = tx.objectStore("outbox");
      if ((await result(outbox.count())) >= 256) {
        tx.abort();
        await done.catch(() => {});
        throw Error(
          "Outbox is full. Retry pending messages before sending more.",
        );
      }
      tx.objectStore("sessions").put(saved, scope);
      outbox.add({
        eventId: prepared.eventId,
        logicalId: prepared.logicalId,
        recipient: peer.device,
        account,
        event: prepared.event,
        draft,
        created: Date.now(),
      });
      await done;
      return prepared.eventId;
    } finally {
      db.close();
    }
  });
}
