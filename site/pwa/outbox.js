import { restoreExchangePair } from "./wire.js";
// The ciphertext queued for retry and the advanced ratchet checkpoint commit together.
import { loadDevice, openDatabase, savedBinding } from "./device.js";
import { makeReceipt, openReceipt } from "./receipt.js";
import { federatedMailbox, wrapMail, openMail } from "./mailbox.js";
import { mailRequest } from "./office.js";
import { fetchReply, submitEvent } from "./recipient.js";
import { prepareText, readReply, isReplyConversation } from "./message.js";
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
async function checkpoint(key, scope, state, next, inbox) {
  const { local, root, outgoing, incoming, skipped, ...counters } = state;
  const sealed = await protect(key, scope, {
    ...counters,
    root: hex(root),
    outgoing: outgoing && hex(outgoing),
    incoming: incoming && hex(incoming),
    skipped: Array.from(skipped, ([id, mk]) => [id, hex(mk)]),
    next,
    inbox,
  });
  return { local: local.storage ?? local, ...sealed };
}
async function restore(key, scope, record) {
  const { root, outgoing, incoming, skipped, next, inbox, ...counters } =
    await unprotect(key, scope, record);
  return {
    state: {
      ...counters,
      local: await restoreExchangePair(record.local),
      root: unhex(root, 32),
      outgoing: outgoing && unhex(outgoing, 32),
      incoming: incoming && unhex(incoming, 32),
      skipped: new Map(skipped.map(([id, mk]) => [id, unhex(mk, 32)])),
    },
    next,
    inbox,
  };
}

function inboxForPeer(current, peer) {
  const inbox = current.inbox ?? { sequence: 1, messages: [] };
  const binding = peer.account + "/" + hex(peer.public.x25519_pub);
  if (inbox.binding && inbox.binding !== binding)
    throw Error(
      "Recipient account or exchange key changed. Verify the device before starting a new session.",
    );
  inbox.binding = binding;
  return inbox;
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
      current.inbox = inboxForPeer(current, peer);
      const prepared = await prepareText(
        device,
        peer,
        current.state,
        account,
        text,
        current.next,
      );
      current.inbox.messages.push({
        id: prepared.logicalId,
        outgoing: prepared.eventId,
        clock: Date.now(),
        text,
      });
      current.inbox.messages = current.inbox.messages.slice(-32);
      const saved = await checkpoint(
        key,
        scope,
        prepared.state,
        prepared.next,
        current.inbox,
      );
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
        sequence: prepared.next.seq - 1,
      });
      await done;
      return prepared.eventId;
    } finally {
      db.close();
    }
  });
}

export async function deliverPending(office, target) {
  const binding = await savedBinding();
  const device = await loadDevice();
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  return navigator.locks.request("mesh-talk-pwa/submission", async () => {
    const db = await openDatabase();
    try {
      const rows = await result(
        db.transaction("outbox").objectStore("outbox").getAll(),
      );
      rows.sort(
        (a, b) =>
          a.recipient.localeCompare(b.recipient) ||
          (a.sequence ?? a.created) - (b.sequence ?? b.created),
      );
      let delivered = 0;
      const key = await storageKey(db);
      for (const row of rows) {
        if (row.account !== owner || row.recipient !== target.device) continue;
        const { peer } = await unprotect(key, row.eventId, row.draft);
        if (
          peer.account !== target.account ||
          hex(peer.public.x25519_pub) !== hex(target.public.x25519_pub)
        )
          throw Error("Recipient account or exchange key changed");
        let receipt;
        if (office) {
          const box = await federatedMailbox(device, peer);
          receipt = await mailRequest(
            office,
            device,
            hex(binding.certificate.account_ed25519_pub),
            hex(box.id),
            "deposit",
            await wrapMail(box, row.event),
          );
        } else {
          await submitEvent(row, peer);
        }
        const tx = db.transaction("outbox", "readwrite");
        const done = committed(tx);
        if (
          receipt &&
          (await result(tx.objectStore("outbox").getKey(row.eventId)))
        )
          tx.objectStore("outbox").put({
            ...row,
            custody: { office: office.key, receipt },
          });
        else tx.objectStore("outbox").delete(row.eventId);
        await done;
        delivered++;
      }
      return delivered;
    } finally {
      db.close();
    }
  });
}

export async function replies(peer, refresh, office) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  return navigator.locks.request("mesh-talk-pwa/dm/" + scope, async () => {
    const db = await openDatabase();
    try {
      const last = await result(
        db.transaction("sessions").objectStore("sessions").get(scope),
      );
      if (!last) return [];
      const key = await storageKey(db);
      const current = await restore(key, scope, last);
      const inbox = inboxForPeer(current, peer);
      if (refresh) {
        const device = await loadDevice();
        const box = office && (await federatedMailbox(device, peer));
        inbox.cursors ??= {};
        inbox.ahead ??= [];
        async function save(confirmed) {
          const saved = await checkpoint(
            key,
            scope,
            current.state,
            current.next,
            inbox,
          );
          const tx = db.transaction(["sessions", "outbox"], "readwrite");
          const done = committed(tx);
          tx.objectStore("sessions").put(saved, scope);
          if (confirmed) tx.objectStore("outbox").delete(confirmed);
          await done;
        }
        async function flushReceipt() {
          if (!inbox.pendingReceipt) return;
          const wire = unhex(
            inbox.pendingReceipt,
            inbox.pendingReceipt.length / 2,
          );
          if (office) {
            await mailRequest(
              office,
              device,
              hex(binding.certificate.account_ed25519_pub),
              hex(box.id),
              "deposit",
              await wrapMail(box, wire),
            );
          } else {
            await submitEvent(
              { eventId: hex(wire.subarray(0, 32)), event: wire },
              peer,
              true,
            );
          }
          delete inbox.pendingReceipt;
          await save();
        }
        await flushReceipt();
        for (let i = 0; i < 8; i++) {
          let sequence = inbox.sequence;
          let wire, confirmed;
          if (office) {
            const after = inbox.cursors[office.key] ?? 0;
            const page = await mailRequest(
              office,
              device,
              hex(binding.certificate.account_ed25519_pub),
              hex(box.id),
              "read",
              after,
            );
            if (page.items.length === 0) break;
            const item = page.items[0];
            if (
              !Number.isSafeInteger(item.cursor) ||
              item.cursor <= after ||
              typeof item.event !== "string" ||
              item.event.length > 128 * 1024
            )
              throw Error("Invalid post-office page");
            const outer = unhex(item.event, item.event.length / 2);
            if (hex(outer.subarray(0, 32)) !== item.id)
              throw Error("Mailbox item identity mismatch");
            const inner = await openMail(box, outer);
            if (
              inner.length > 140 &&
              hex(inner.subarray(64, 96)) === hex(peer.public.ed25519_pub) &&
              (await isReplyConversation(inner, device, peer))
            ) {
              sequence = Number(
                new DataView(inner.buffer, inner.byteOffset).getBigUint64(
                  96,
                  true,
                ),
              );
              if (
                !Number.isSafeInteger(sequence) ||
                sequence < 1 ||
                sequence - inbox.sequence > 1000
              )
                throw Error("Invalid reply sequence");
              if (sequence >= inbox.sequence && !inbox.ahead.includes(sequence))
                wire = inner;
            }
            if (
              !wire &&
              hex(inner.subarray(64, 96)) === hex(peer.public.ed25519_pub)
            ) {
              const proof = await openReceipt(device, peer, account, inner);
              if (proof) {
                const row = await result(
                  db
                    .transaction("outbox")
                    .objectStore("outbox")
                    .get(proof.eventId),
                );
                if (
                  row &&
                  row.account === account &&
                  row.recipient === peer.device &&
                  row.logicalId === proof.logicalId &&
                  hex(row.event.subarray(32, 64)) === proof.conv
                ) {
                  const src = new DataView(
                    row.event.buffer,
                    row.event.byteOffset,
                    row.event.byteLength,
                  );
                  const parentCount = Number(src.getBigUint64(104, true));
                  if (
                    Number(src.getBigUint64(120 + parentCount * 32, true)) ===
                    proof.clock
                  ) {
                    confirmed = proof.eventId;
                    inbox.lastDelivery = proof.logicalId;
                  }
                }
              }
            }
            inbox.cursors[office.key] = item.cursor;
          } else {
            wire = await fetchReply(peer, inbox.sequence);
            if (!wire) break;
          }
          if (wire) {
            const reply = await readReply(
              wire,
              device,
              peer,
              account,
              current.state,
              sequence,
            );
            if (!inbox.messages.some((row) => row.id === reply.logicalId))
              inbox.messages.push({
                id: reply.logicalId,
                text: reply.text,
                clock: reply.clock,
              });
            inbox.messages = inbox.messages.slice(-32);
            inbox.ahead.push(sequence);
            while (inbox.ahead.includes(inbox.sequence)) {
              inbox.ahead.splice(inbox.ahead.indexOf(inbox.sequence), 1);
              inbox.sequence++;
            }
            {
              const receipt = await makeReceipt(
                device,
                peer,
                account,
                reply,
                inbox.receiptChain,
              );
              inbox.pendingReceipt = hex(receipt.event);
              inbox.receiptChain = receipt.next;
            }
            current.state = reply.state;
            current.next.lamport = Math.max(
              current.next.lamport,
              reply.lamport + 1,
            );
          }
          await save(confirmed);
          await flushReceipt();
        }
      }
      const store = db.transaction("outbox").objectStore("outbox");
      return await Promise.all(
        inbox.messages.map(async (row) => {
          if (!row.outgoing) return { text: row.text, clock: row.clock };
          const pending = await result(store.get(row.outgoing));
          const state = !pending
            ? "delivered"
            : pending.custody?.receipt.expires > Date.now()
              ? "held"
              : "queued";
          return { text: row.text, clock: row.clock, state, own: true };
        }),
      );
    } finally {
      db.close();
    }
  });
}

export async function localPreference(name, value) {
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
