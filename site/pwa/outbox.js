import { unlockKey } from "./privacy.js";
import { restoreExchangePair } from "./wire.js";
// The ciphertext queued for retry and the advanced ratchet checkpoint commit together.
import { loadDevice, openDatabase, savedBinding } from "./device.js";
import { makeReceipt, openReceipt } from "./receipt.js";
import { federatedMailbox, wrapMail, openMail } from "./mailbox.js";
import { ConnectionProblem } from "./connection.js";
import { mailRequest } from "./office.js";
import {
  GatewayError,
  accountChat,
  phoneAnnouncement,
  verifyRecipient,
} from "./recipient.js";
import {
  parseSignedMessage,
  signedMessage,
  prepareText,
  readReply,
  isReplyConversation,
} from "./message.js";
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
  if (saved) return unlockKey(saved);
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

// Order the visible window by send time before eviction. Stable ties keep
// the existing order. Mailbox cursors and ratchet processing stay in wire order.
function recentMessages(rows) {
  return rows.sort((a, b) => a.clock - b.clock).slice(-32);
}

function inboxForPeer(current, peer) {
  const inbox = current.inbox ?? { sequence: 1, messages: [] };
  const binding = peer.account + "/" + hex(peer.public.x25519_pub);
  if (inbox.binding && inbox.binding !== binding)
    throw Error(
      "Recipient account or exchange key changed. Verify the device before starting a new session.",
    );
  // Older checkpoints stored late mail in arrival order.
  inbox.messages = recentMessages(inbox.messages);
  inbox.binding = binding;
  return inbox;
}

// A device label is private. Only reuse the public profile received in a
// verified desktop reply. Older gateways can omit it without blocking mail.
function profileKey(binding) {
  return (
    "profile/" +
    hex(binding.certificate.account_ed25519_pub) +
    "/" +
    hex(binding.source.ed25519_pub)
  );
}

async function rememberProfile(binding, name) {
  if (typeof name !== "string" || !name.trim() || utf8(name).length > 256)
    return;
  const key = profileKey(binding);
  if ((await localPreference(key)) !== name) await localPreference(key, name);
}

// A restored office route can predate the account-name cache. Backfill it
// once per launch from the paired PC, without blocking delivery or submitting
// any text. A later foreground lease picks up the authenticated name.
let profileLookup;
async function officeName(binding, peer, guard) {
  const key = profileKey(binding);
  const name = await localPreference(key).catch(() => undefined);
  if (
    !name &&
    profileLookup !== key &&
    navigator.onLine &&
    binding.source.x25519_pub &&
    document.visibilityState === "visible"
  ) {
    guard?.();
    profileLookup = key;
    void accountChat(
      peer,
      undefined,
      undefined,
      binding,
      undefined,
      undefined,
      guard,
    )
      .then((answer) => rememberProfile(binding, answer.displayName))
      .catch((error) => {
        if (error.name === "AbortError" && profileLookup === key)
          profileLookup = undefined;
      });
  }
  return name;
}

// The active route and approved fallback offices share short-lived introductions.
// Its HTTPS port describes the ingress. No LAN address is published for a phone.
const introductions = new Map();
function presenceFor(office, device, binding, peer, box) {
  const key = JSON.stringify([
    office.url,
    office.key,
    hex(box.id),
    hex(binding.certificate.signature),
  ]);
  const introduction = introductions.get(key);
  if (
    office.beforeRequest &&
    office.presence &&
    introduction?.key === key &&
    performance.now() < introduction.until
  )
    return introduction.pending;
  const pending = announceAtOffice(office, device, binding, peer, box).catch(
    () => undefined,
  );
  if (office.presence) {
    if (introductions.size >= 8)
      introductions.delete(introductions.keys().next().value);
    introductions.set(key, { key, pending, until: performance.now() + 5000 });
  }
  return pending;
}
async function announceAtOffice(office, device, binding, peer, box) {
  if (!office.presence) return;
  const account = hex(binding.certificate.account_ed25519_pub),
    mailbox = hex(box.id);
  const announce = await phoneAnnouncement(
    device,
    binding.certificate,
    Number(new URL(office.url).port || 443),
    await officeName(binding, peer, office.beforeRequest),
  );
  const lease = JSON.stringify({
    account,
    device: hex(announce.ed25519_pub),
    mailbox,
    announce,
    target: peer.device,
    expires: Math.floor(Date.now() / 1000) + 15,
  });
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8("mesh-talk-office-presence-v1\n" + lease),
      ),
    ),
  );
  const result = await mailRequest(
    office,
    device,
    account,
    mailbox,
    "presence",
    JSON.stringify({ lease, signature, targetAccount: peer.account }),
  );
  const now = Date.now() / 1000;
  if (
    !Number.isSafeInteger(result.expires) ||
    result.expires <= now ||
    result.expires > now + 16
  )
    return;
  if (!result.peer) return false;
  const checked = await verifyRecipient(
    result.peer.announce,
    result.peer.announce.user_id,
  );
  if (
    checked.account !== peer.account ||
    (checked.device === peer.device &&
      hex(checked.public.x25519_pub) !== hex(peer.public.x25519_pub)) ||
    !Number.isSafeInteger(result.peer.expires_at_secs) ||
    result.peer.expires_at_secs > now + 16
  )
    return;
  return result.peer.expires_at_secs > now
    ? Math.min(result.peer.expires_at_secs, result.expires) * 1000
    : false;
}

// Early builds advanced the phone chain before an old pending draft was
// accepted as a desktop DM. That desktop event cannot be a phone DM parent.
// An acknowledged or still queued first phone event always owns its chain.
async function missingFirst(db, current, parent) {
  const inbox = current.inbox;
  return (
    parent &&
    !inbox.lastDelivery &&
    inbox.messages.some((m) => m.native && m.own) &&
    !inbox.messages.some((m) => m.outgoing === parent) &&
    !(await result(
      db.transaction("outbox").objectStore("outbox").getKey(parent),
    ))
  );
}

// Repair only the single stranded successor on chat open. Never rewind the
// ratchet or sign conflicting events at the same sequence. Keep the exact
// ciphertext, logical id and clock, and replace the queue and head atomically.
async function repairFirstOfficeMessage(
  db,
  key,
  scope,
  current,
  peer,
  account,
) {
  const head = current.next,
    inbox = current.inbox;
  if (
    head?.seq !== 3 ||
    !head.parent ||
    inbox.lastDelivery ||
    !inbox.messages.some((m) => m.native && m.own)
  )
    return;
  const msg = inbox.messages.find((m) => m.outgoing === head.parent);
  if (!msg) return;
  const row = await result(
    db.transaction("outbox").objectStore("outbox").get(head.parent),
  );
  if (
    row?.route !== "office" ||
    row.sequence !== 2 ||
    row.logicalId !== msg.id ||
    row.account !== account ||
    row.recipient !== peer.device
  )
    return;
  const device = await loadDevice();
  const author = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const old = await parseSignedMessage(row.event, {
    public: { ed25519_pub: author },
  });
  if (
    old.seq !== 2 ||
    hex(old.id) !== head.parent ||
    !(await isReplyConversation(row.event, device, peer)) ||
    !(await missingFirst(db, current, old.singleParent))
  )
    return;
  const draft = await unprotect(key, head.parent, row.draft);
  const replacement = await signedMessage(
    device,
    author,
    old.conversation,
    old.ciphertext,
    { seq: head.seq, lamport: head.lamport },
    old.clock,
  );
  const updated = await protect(key, replacement.eventId, draft);
  msg.outgoing = replacement.eventId;
  current.next = replacement.next;
  const saved = await checkpoint(
    key,
    scope,
    current.state,
    current.next,
    inbox,
  );
  const tx = db.transaction(["sessions", "outbox"], "readwrite"),
    done = committed(tx);
  tx.objectStore("sessions").put(saved, scope);
  const queue = tx.objectStore("outbox");
  queue.delete(head.parent);
  queue.add({
    ...row,
    event: replacement.event,
    eventId: replacement.eventId,
    sequence: head.seq,
    draft: updated,
    custody: undefined,
  });
  await done;
}

// A verified crossing invalidates the losing initial sending chain. Re-seal
// only unconfirmed phone drafts, preserving logical IDs and original times.
// The new signed chain cannot reference a parent the recipient could not open.
async function rebaseDrafts(db, key, device, peer, account, current, office) {
  const pending = await result(
    db.transaction("outbox").objectStore("outbox").getAll(),
  );
  const replacements = [];
  const author = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  delete current.next.parent;
  for (const row of pending.sort((a, b) => a.sequence - b.sequence)) {
    if (
      row.route !== "office" ||
      row.account !== account ||
      row.recipient !== peer.device
    )
      continue;
    const draft = await unprotect(key, row.eventId, row.draft);
    if (
      draft.peer.account !== peer.account ||
      hex(draft.peer.public.x25519_pub) !== hex(peer.public.x25519_pub)
    )
      throw Error("Recipient account or exchange key changed");
    const old = await parseSignedMessage(row.event, {
      public: { ed25519_pub: author },
    });
    if (
      hex(old.id) !== row.eventId ||
      !(await isReplyConversation(row.event, device, peer))
    )
      throw Error("Invalid queued message");
    const next = await prepareText(
      device,
      peer,
      current.state,
      account,
      draft.text,
      current.next,
      { logicalId: row.logicalId, clock: old.clock },
    );
    const msg = current.inbox.messages.find((m) => m.outgoing === row.eventId);
    if (msg) msg.outgoing = next.eventId;
    replacements.push([
      row.eventId,
      {
        ...row,
        eventId: next.eventId,
        event: next.event,
        sequence: current.next.seq,
        draft: await protect(key, next.eventId, draft),
        custody: undefined,
        recoveryOffice: office.key,
      },
    ]);
    current.next = next.next;
    current.state = next.state;
  }
  // Keep the retry trigger even if incoming history pushes the last draft
  // outside the visible window before the first deposit attempt.
  if (replacements.length)
    current.inbox.recoveryHead = {
      id: replacements.at(-1)[1].eventId,
      office: office.key,
    };
  return replacements;
}

// Draft content uses the same non-exportable key as pending messages.
// A compare-and-swap prevents an older window clearing another writer's text.
export async function saveDraft(name, previous, text, quote = "") {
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

export async function queueText(
  peer,
  text,
  office,
  editor,
  fallbackKey,
  intent,
) {
  if (!text.length || utf8(text).length > 8192)
    throw Error("Message must contain 1–8192 UTF-8 bytes");
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  if (intent && (intent.account !== account || !canSubmit(intent, office)))
    throw Error("Send route changed");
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
      if (
        office &&
        current.next?.seq === 2 &&
        (await missingFirst(db, current, current.next.parent))
      )
        delete current.next.parent;
      const id = hex(crypto.getRandomValues(new Uint8Array(32)));
      const prepared = !office
        ? {
            logicalId: id,
            eventId: id,
            state: current.state,
            next: current.next,
          }
        : await prepareText(
            device,
            peer,
            current.state,
            account,
            text,
            current.next,
            intent && { logicalId: intent.logicalId, clock: intent.created },
          );
      if (intent) {
        const msg = current.inbox.messages.find(
          (m) => m.outgoing === intent.eventId,
        );
        if (msg) msg.outgoing = prepared.eventId;
      } else
        current.inbox.messages.push({
          id: prepared.logicalId,
          outgoing: prepared.eventId,
          clock: prepared.clock ?? Date.now(),
          text,
        });
      current.inbox.messages = recentMessages(current.inbox.messages);
      const saved = await checkpoint(
        key,
        scope,
        prepared.state,
        prepared.next,
        current.inbox,
      );
      const draft = await protect(key, prepared.eventId, { text, peer });
      const tx = db.transaction(
          ["outbox", "sessions", "sentHistory", "identity"],
          "readwrite",
        ),
        done = committed(tx);
      const outbox = tx.objectStore("outbox");
      if (intent) {
        const previous = await result(outbox.get(intent.eventId));
        if (
          !previous ||
          !canSubmit(previous, office) ||
          previous.route !== "desktop" ||
          previous.account !== account ||
          previous.recipient !== peer.device
        ) {
          await done;
          throw Error("Message already assigned");
        }
      }
      const pending = (await result(outbox.count())) - (intent ? 1 : 0);
      // Reserve the history slot before accepting an office send. Receipts
      // atomically move drafts out of the outbox, even after UI eviction.
      if (
        office &&
        pending + (await result(tx.objectStore("sentHistory").count())) >= 4096
      ) {
        tx.abort();
        await done.catch(() => {});
        throw Error(
          "Connect to your paired computer to sync sent history before sending more.",
        );
      }
      if (pending >= 256) {
        tx.abort();
        await done.catch(() => {});
        throw Error(
          "Outbox is full. Retry pending messages before sending more.",
        );
      }
      if (editor?.revision) {
        const store = tx.objectStore("identity");
        const record = await result(store.get(editor.name));
        if (record?.revision === editor.revision) store.delete(editor.name);
      }
      tx.objectStore("sessions").put(saved, scope);
      if (intent) outbox.delete(intent.eventId);
      const row = {
        ...(fallbackKey && !office
          ? Array.isArray(fallbackKey)
            ? {
                fallbackKey: fallbackKey[0],
                alternates: fallbackKey.slice(1, 8),
              }
            : { fallbackKey }
          : {}),
        ...(office?.key ? { officeKey: office.key } : {}),
        eventId: prepared.eventId,
        logicalId: prepared.logicalId,
        recipient: peer.device,
        account,
        event: prepared.event,
        clock: prepared.clock,
        draft,
        created: intent?.created ?? Date.now(),
        sequence: office ? prepared.next.seq - 1 : Date.now(),
        route: office ? "office" : "desktop",
      };
      outbox.add(row);
      await done;
      return intent ? row : prepared.eventId;
    } finally {
      db.close();
    }
  });
}

// The visible history is capped at 32. Check all durable submissions before
// leaving an office, including a pending receipt outside the visible window.
export async function hasOfficeWork(target, office) {
  const binding = await savedBinding();
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const db = await openDatabase();
  try {
    const scope = account + "/" + target.device;
    const tx = db.transaction(["sessions", "outbox"]);
    const [record, rows] = await Promise.all([
      result(tx.objectStore("sessions").get(scope)),
      result(tx.objectStore("outbox").getAll()),
    ]);
    if (
      rows.some(
        (r) =>
          r.recipient === target.device &&
          r.account === account &&
          (r.route === "office" || r.custody),
      )
    )
      return true;
    if (!record) return false;
    const session = await restore(await storageKey(db), scope, record);
    return (
      !!session.inbox?.pendingReceipt ||
      !!session.inbox?.pendingReceipts?.[office?.key]
    );
  } finally {
    db.close();
  }
}

// Native account fanout uses the recipient account in MTDE1, but encrypts
// the device event for the sibling. Its independent MTF3 scope must have a
// separate grant. The submission lock serializes this chain across all chats.
async function depositHistory(
  db,
  key,
  office,
  device,
  binding,
  owner,
  peer,
  { text, row, retryIds },
) {
  if (
    !binding.source?.x25519_pub ||
    (!retryIds && (!row.clock || row.historyCustody))
  )
    return;
  const account = hex(binding.certificate.account_ed25519_pub);
  const sibling = { public: binding.source, account: peer.account };
  const box = await federatedMailbox(device, sibling);
  const mailbox = hex(box.id);
  const scope = "history/" + owner + "/" + mailbox;
  const last = await result(
    db.transaction("sessions").objectStore("sessions").get(scope),
  );
  const current = last ? await restore(key, scope, last) : undefined;
  // A receipt can be lost after custody. Never create a new sequence until
  // its predecessor is confirmed. A different office needs its own grant.
  const pending = current?.inbox?.pending;
  // Receipt recovery can only replay a matching encrypted checkpoint.
  // Never create a copy, probe a grant or advance the chain on this path.
  if (retryIds && (!pending || !retryIds.has(pending.id))) return;
  if (pending && pending.office !== office.key) return;
  if (!pending && current?.inbox?.office !== office.key)
    await mailRequest(
      office,
      device,
      account,
      mailbox,
      "read",
      Number.MAX_SAFE_INTEGER,
    );
  const save = async (state, next, inbox) => {
    const record = await checkpoint(key, scope, state, next, inbox);
    const tx = db.transaction("sessions", "readwrite"),
      done = committed(tx);
    tx.objectStore("sessions").put(record, scope);
    await done;
  };
  const submit = async (state, next, entry) => {
    const wire = unhex(entry.wire, entry.wire.length / 2);
    await mailRequest(office, device, account, mailbox, "deposit", wire);
    await save(state, next, { last: entry.id, office: entry.office });
    if (row && entry.id === row.logicalId) row.historyCustody = true;
  };
  if (pending) {
    await submit(current.state, current.next, pending);
    if (retryIds || pending.id === row.logicalId) return;
  } else if (current?.inbox?.last === row.logicalId) {
    row.historyCustody = true;
    return;
  }
  const state =
    current?.state ??
    (await startRatchet(
      device.exchange,
      Uint8Array.from(binding.source.x25519_pub),
      true,
    ));
  const copy = await prepareText(
    device,
    sibling,
    state,
    owner,
    text,
    current?.next,
    row,
  );
  const entry = {
    id: copy.logicalId,
    office: office.key,
    wire: hex(await wrapMail(box, copy.event)),
  };
  await save(copy.state, copy.next, { pending: entry });
  await submit(copy.state, copy.next, entry);
}

export function temporaryDeliveryFailure(error) {
  return (
    (error instanceof ConnectionProblem && !error.status) ||
    (error instanceof GatewayError && [502, 503, 504].includes(error.status))
  );
}
function canSubmit(row, office, transfer = false) {
  if (!office) return row.route !== "office" && !row.custody && !row.officeKey;
  if (row.route === "desktop")
    return (
      !!row.fallbackKey &&
      (row.fallbackKey === office.key || row.alternates?.includes(office.key))
    );
  // Previous builds retained the office only after custody or chain repair.
  const owner = row.officeKey ?? row.custody?.office ?? row.recoveryOffice;
  // A verified custody receipt authorizes a deliberate copy of the signed
  // event. An ambiguous attempt must first be resolved at the original office.
  return (
    !owner ||
    owner === office.key ||
    (transfer && row.custody?.office === owner)
  );
}
// Pin before I/O, including manual transfers and legacy unassigned rows.
// Re-read in the write transaction so a receipt cannot be resurrected.
async function pinRoute(db, row, office, transfer) {
  const tx = db.transaction("outbox", "readwrite"),
    done = committed(tx),
    store = tx.objectStore("outbox");
  const current = await result(store.get(row.eventId));
  if (
    !current ||
    current.account !== row.account ||
    current.recipient !== row.recipient ||
    !canSubmit(current, office, transfer)
  ) {
    await done;
    return;
  }
  delete current.fallbackKey;
  delete current.alternates;
  if (office) current.officeKey = office.key;
  else current.route = "desktop";
  store.put(current);
  await done;
  return current;
}
// Only on chat open, route changes or submission. The window of 32 rendered
// messages cannot prove that the bounded, durable queue is empty.
export async function pendingWork(target, office) {
  const binding = await savedBinding();
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const db = await openDatabase();
  try {
    const rows = await result(
      db.transaction("outbox").objectStore("outbox").getAll(),
    );
    const waiting = rows.filter(
      (row) =>
        row.account === owner &&
        row.recipient === target.device &&
        !(row.custody?.receipt.expires > Date.now()),
    );
    const eligible = waiting.filter((row) => canSubmit(row, office));
    if (eligible.some((row) => row.requiresRetry)) return "manual";
    if (eligible.length) return "ready";
    return waiting.length ? "route" : null;
  } finally {
    db.close();
  }
}
export async function deliverPending(
  office,
  target,
  { recoveryOnly = false, explicitRetry = false, transfer = false, probe } = {},
) {
  const binding = await savedBinding();
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  return navigator.locks.request("mesh-talk-pwa/submission", async () => {
    const db = await openDatabase();
    let attempted;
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
      for (let row of rows) {
        if (recoveryOnly && (row.recoveryOffice !== office.key || row.custody))
          continue;
        if (row.account !== owner || row.recipient !== target.device) continue;
        if (!canSubmit(row, office, transfer)) continue;
        if (!transfer && row.custody?.receipt.expires > Date.now()) continue;
        if (row.requiresRetry && recoveryOnly) break;
        if (row.requiresRetry && !explicitRetry)
          throw Object.assign(Error("Retry the saved message first"), {
            retryRequired: true,
          });
        attempted = row.eventId;
        // Run preflight under the same retry policy and lock as submission.
        // A transport outage can select the backup only before pinning.
        if (!office && probe) {
          if (!(await probe())) return delivered;
          probe = undefined;
        }
        const { peer, text } = await unprotect(key, row.eventId, row.draft);
        if (
          peer.account !== target.account ||
          hex(peer.public.x25519_pub) !== hex(target.public.x25519_pub)
        )
          throw Error("Recipient account or exchange key changed");
        // Only an unattempted desktop send can be sealed for its configured
        // backup. The submission lock covers conversion and first transmission.
        if (row.fallbackKey && office) {
          row = await queueText(peer, text, office, undefined, undefined, row);
          attempted = row.eventId;
        } else if (
          office
            ? row.officeKey !== office.key
            : row.route !== "desktop" || row.fallbackKey
        ) {
          row = await pinRoute(db, row, office, transfer);
          if (!row) {
            attempted = undefined;
            continue;
          }
        }
        // A lost response may mean the first route has already committed.
        // Never resubmit such a row through an independent delivery owner.
        if (!office) {
          const scope = owner + "/" + peer.device;
          const answer = await accountChat(peer, { id: row.eventId, text });
          await navigator.locks.request(
            "mesh-talk-pwa/dm/" + scope,
            async () => {
              const last = await result(
                db.transaction("sessions").objectStore("sessions").get(scope),
              );
              const current = await restore(key, scope, last);
              const inbox = inboxForPeer(current, peer);
              const message = inbox.messages.find(
                (m) => m.outgoing === row.eventId,
              );
              if (message) {
                delete message.outgoing;
                message.native = answer.accepted;
                message.own = true;
                message.delivered = answer.delivered;
              }
              const saved = await checkpoint(
                key,
                scope,
                current.state,
                current.next,
                inbox,
              );
              const tx = db.transaction(["sessions", "outbox"], "readwrite"),
                done = committed(tx);
              tx.objectStore("sessions").put(saved, scope);
              tx.objectStore("outbox").delete(row.eventId);
              await done;
            },
          );
          attempted = undefined;
          delivered++;
          continue;
        }
        let receipt;
        {
          const box = await federatedMailbox(device, peer);
          await announceAtOffice(office, device, binding, peer, box).catch(
            () => {},
          );
          receipt = await mailRequest(
            office,
            device,
            hex(binding.certificate.account_ed25519_pub),
            hex(box.id),
            "deposit",
            await wrapMail(box, row.event),
          );
        }
        if (receipt)
          await depositHistory(db, key, office, device, binding, owner, peer, {
            text,
            row,
          }).catch(() => {
            // An unavailable account mailbox never invalidates recipient custody.
            // The direct sent-history checkpoint remains eligible for repair.
          });
        const tx = db.transaction("outbox", "readwrite");
        const done = committed(tx);
        if (
          receipt &&
          (await result(tx.objectStore("outbox").getKey(row.eventId)))
        )
          tx.objectStore("outbox").put({
            ...row,
            requiresRetry: false,
            custody: { office: office.key, receipt },
          });
        else tx.objectStore("outbox").delete(row.eventId);
        await done;
        attempted = undefined;
        delivered++;
      }
      return delivered;
    } catch (error) {
      const requiresRetry = !temporaryDeliveryFailure(error);
      if (attempted && (requiresRetry || explicitRetry || recoveryOnly)) {
        // Never resurrect a row retired by a concurrent receipt.
        const tx = db.transaction("outbox", "readwrite"),
          done = committed(tx),
          store = tx.objectStore("outbox");
        const current = await result(store.get(attempted));
        if (current) {
          // A crossed first send can also trigger submission from inbox reads.
          // Bound that path even across reloads, without another retry timer.
          const recoveryFailures = recoveryOnly
            ? (current.recoveryFailures ?? 0) + 1
            : 0;
          const paused = requiresRetry || recoveryFailures >= 4;
          if (paused) error.retryRequired = true;
          if (
            !!current.requiresRetry !== paused ||
            recoveryFailures !== (current.recoveryFailures ?? 0)
          )
            store.put({ ...current, requiresRetry: paused, recoveryFailures });
        }
        await done;
      }
      throw error;
    } finally {
      db.close();
    }
  });
}

export async function openHistory(peer) {
  // Match submission lock order. If another tab is sending, show history
  // immediately and defer the one-time repair to the next open.
  return navigator.locks.request(
    "mesh-talk-pwa/submission",
    { ifAvailable: true },
    (lock) => replies(peer, false, undefined, !!lock),
  );
}

// Scope reads to one certified peer. Never hold the DM lock over a
// desktop request. Duplicate acknowledgements are safe across tabs.
function historyRange(scope) {
  return IDBKeyRange.bound(scope + "/", scope + "/\uffff");
}
// One indexed seek per conversation on app recovery, not one scan per
// foreground poll. Stop at the first transport failure when the PC is down.
export async function resumeSentHistory(binding) {
  if (!binding?.source.x25519_pub || !navigator.onLine || document.hidden)
    return;
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  await navigator.locks.request(
    "mesh-talk-pwa/history-recovery/" + account,
    { ifAvailable: true },
    async (owner) => {
      if (!owner) return;
      const db = await openDatabase();
      try {
        const key = await storageKey(db);
        const range = historyRange(account);
        let lower = range.lower;
        while (!document.hidden && navigator.onLine) {
          const cursor = await result(
            db
              .transaction("sentHistory")
              .objectStore("sentHistory")
              .openCursor(IDBKeyRange.bound(lower, range.upper)),
          );
          if (!cursor) break;
          const { target } = await unprotect(key, cursor.key, cursor.value);
          const scope = account + "/" + target.device;
          if (!cursor.key.startsWith(scope + "/"))
            throw Error("History owner changed");
          lower = historyRange(scope).upper;
          try {
            await mirrorSent(
              target,
              binding,
              scope,
              "mesh-talk-pwa/dm/" + scope,
              [],
            );
          } catch (error) {
            if (!error.status || error.status >= 500) throw error;
          }
        }
      } finally {
        db.close();
      }
    },
  );
}

// Explicit checks join any in-flight copy before reading the desktop projection.
// An earlier lost reply must not turn a refresh into a second contact send.
export async function verifySentHistory(peer, binding, id) {
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  await mirrorSent(peer, binding, scope, "mesh-talk-pwa/dm/" + scope, [], true);
  const answer = await accountChat(peer, undefined, undefined, binding);
  if (answer.messages.some((m) => m.own && m.id === id)) return "confirmed";
  return answer.historySync === false ? "disabled" : "unconfirmed";
}

async function mirrorSent(peer, binding, scope, lock, legacy, wait = false) {
  await navigator.locks.request(
    lock + "/history",
    { ifAvailable: !wait },
    async (owner) => {
      if (!owner) return;
      const db = await openDatabase();
      try {
        const key = await storageKey(db);
        const range = historyRange(scope);
        for (
          let page = 0;
          page < 128 && navigator.onLine && !document.hidden;
          page++
        ) {
          const store = db
            .transaction("sentHistory")
            .objectStore("sentHistory");
          const [keys, records] = await Promise.all([
            result(store.getAllKeys(range, 32)),
            result(store.getAll(range, 32)),
          ]);
          const pending = await Promise.all(
            records.map(async (record, i) => {
              const { target, copy } = await unprotect(key, keys[i], record);
              if (
                target.device !== peer.device ||
                target.account !== peer.account ||
                keys[i] !== scope + "/" + copy.id
              )
                throw Error("History owner changed");
              return copy;
            }),
          );
          const copies = [...legacy, ...pending];
          legacy = [];
          if (!copies.length) return;
          while (copies.length) {
            if (document.hidden || !navigator.onLine) return;
            const batch = [];
            let bytes = 0;
            while (copies.length && batch.length < 32) {
              bytes += utf8(copies[0].text).length;
              if (bytes > 8192) break;
              batch.push(copies.shift());
            }
            if (!batch.length) return;
            const answer = await accountChat(peer, undefined, batch, binding);
            if (answer.copied !== true) return;
            await navigator.locks.request(lock, async () => {
              const last = await result(
                db.transaction("sessions").objectStore("sessions").get(scope),
              );
              if (!last) throw Error("Conversation removed");
              const current = await restore(key, scope, last);
              const inbox = inboxForPeer(current, peer);
              for (const row of inbox.messages)
                if (row.outgoing && batch.some((m) => m.id === row.id))
                  row.copied = true;
              const saved = await checkpoint(
                key,
                scope,
                current.state,
                current.next,
                inbox,
              );
              const tx = db.transaction(
                ["sessions", "sentHistory"],
                "readwrite",
              );
              const done = committed(tx);
              for (const m of batch)
                tx.objectStore("sentHistory").delete(scope + "/" + m.id);
              tx.objectStore("sessions").put(saved, scope);
              await done;
            });
          }
        }
      } finally {
        db.close();
      }
    },
  );
}

async function visibleMessages(db, inbox) {
  const store = db.transaction("outbox").objectStore("outbox");
  const rows = await Promise.all(
    inbox.messages.map(async (row) => {
      if (row.native)
        return {
          text: row.text,
          clock: row.clock,
          own: row.own,
          state: row.delivered ? "delivered" : "accepted",
        };
      if (!row.outgoing) return { text: row.text, clock: row.clock };
      const pending = await result(store.get(row.outgoing));
      const state = !pending
        ? "delivered"
        : pending.custody?.receipt.expires > Date.now()
          ? "held"
          : "queued";
      return {
        text: row.text,
        clock: row.clock,
        state,
        own: true,
      };
    }),
  );
  rows.forEach((row, i) => {
    row.id = inbox.messages[i].id ?? inbox.messages[i].native;
  });
  rows.lastDelivery = inbox.lastDelivery;
  return rows;
}

// One volatile hint. A fresh AES-GCM IV identifies the exact authenticated
// local checkpoint, including writes by another tab or an office receipt.
// Never reuse a version after eviction, relinking or a failed local commit.
let desktopRead;

export async function replies(
  peer,
  refresh,
  office,
  opening = false,
  foreground = false,
  onFirstReply,
  guard,
  standby = false,
) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  const lock = "mesh-talk-pwa/dm/" + scope;
  let copies, hasBacklog, retryDevice;
  const retryIds = new Set();
  const history = await navigator.locks.request(lock, async () => {
    guard?.();
    const db = await openDatabase();
    try {
      const last = await result(
        db.transaction("sessions").objectStore("sessions").get(scope),
      );
      if (!last && !refresh) return [];
      const key = await storageKey(db);
      const current = last
        ? await restore(key, scope, last)
        : {
            state: await startRatchet(
              (await loadDevice()).exchange,
              Uint8Array.from(peer.public.x25519_pub),
              true,
            ),
            next: null,
          };
      const inbox = inboxForPeer(current, peer);
      if (opening)
        await repairFirstOfficeMessage(db, key, scope, current, peer, account);
      let presence,
        offices,
        listen,
        more = false;
      let wake = opening || foreground;
      if (refresh && !office) {
        const owner = profileKey(binding) + "/" + scope + "/" + peer.account;
        let iv = last && hex(last.iv);
        const base =
          iv && desktopRead?.owner === owner && desktopRead.iv === iv
            ? desktopRead
            : undefined;
        const known = base?.version;
        // Keep only IDs in memory. The previous authenticated IDB record
        // supplies the texts. Local trimming or deduplication can leave holes.
        const prior =
          known &&
          base.ids.map((id) => {
            const row = inbox.messages.find((item) => item.native === id);
            return (
              row && {
                id,
                clock: row.clock,
                text: row.text,
                own: row.own,
                delivered: row.delivered,
              }
            );
          });
        const answer = await accountChat(
          peer,
          undefined,
          undefined,
          binding,
          known,
          prior?.every(Boolean) ? prior : undefined,
          guard,
        );
        await rememberProfile(binding, answer.displayName).catch(() => {});
        wake = answer.historySync === true;
        presence = answer.online;
        offices = answer.offices;
        if (!answer.unchanged) {
          // Reconcile only the desktop projection. Never discard pending drafts or
          // independently verified office messages when a desktop page changes.
          const local = inbox.messages.filter((m) => !m.native);
          const ids = new Set(local.map((m) => m.id));
          const merged = [
            ...local,
            ...answer.messages
              .filter((m) => !ids.has(m.id))
              .map((m) => ({
                native: m.id,
                clock: m.clock,
                text: m.text,
                own: m.own,
                delivered: m.delivered,
              })),
          ];
          const messages = recentMessages(merged);
          if (
            !last ||
            JSON.stringify(inbox.messages) !== JSON.stringify(messages)
          ) {
            inbox.messages = messages;
            const saved = await checkpoint(
              key,
              scope,
              current.state,
              current.next,
              inbox,
            );
            const tx = db.transaction("sessions", "readwrite"),
              done = committed(tx);
            tx.objectStore("sessions").put(saved, scope);
            await done;
            iv = hex(saved.iv);
          }
        }
        desktopRead = answer.historyVersion && {
          owner,
          iv,
          version: answer.historyVersion,
          ids: answer.unchanged ? base.ids : answer.messages.map((m) => m.id),
        };
      }
      if (refresh && office) {
        // Attach the guard to this read only. Never persist it on the route.
        let kind;
        const readOffice = {
          ...office,
          beforeRequest: guard,
          capability: (value) => {
            kind = value;
          },
        };
        const device = {
          ...(await loadDevice()),
          certificate: binding.certificate,
        };
        const box = await federatedMailbox(device, peer);
        listen = (listener) =>
          listener.start(
            office,
            device,
            hex(binding.certificate.account_ed25519_pub),
            hex(box.id),
            kind,
            inbox.cursors[office.key] ?? 0,
          );
        presence = presenceFor(readOffice, device, binding, peer, box);
        inbox.cursors ??= {};
        inbox.ahead ??= [];
        async function save(confirmed, replacements = []) {
          const saved = await checkpoint(
            key,
            scope,
            current.state,
            current.next,
            inbox,
          );
          const tx = db.transaction(
            ["sessions", "outbox", "sentHistory"],
            "readwrite",
          );
          const done = committed(tx);
          tx.objectStore("sessions").put(saved, scope);
          const store = tx.objectStore("outbox");
          if (confirmed) {
            store.delete(confirmed.eventId);
            tx.objectStore("sentHistory").put(confirmed.record, confirmed.name);
          }
          for (const [old, replacement] of replacements) {
            store.delete(old);
            store.add(replacement);
          }
          await done;
        }
        // A failed standby upload must not stall another office's inbox.
        // Older checkpoints have one unscoped receipt for the primary.
        const pending = (inbox.pendingReceipts ??= {});
        async function flushReceipt() {
          if (inbox.pendingReceipt) {
            if (standby)
              throw new DOMException("Primary receipt pending", "AbortError");
            pending[office.key] = inbox.pendingReceipt;
            delete inbox.pendingReceipt;
          }
          const receipt = pending[office.key];
          if (!receipt) return;
          const wire = unhex(receipt, receipt.length / 2);
          await mailRequest(
            readOffice,
            device,
            hex(binding.certificate.account_ed25519_pub),
            hex(box.id),
            "deposit",
            await wrapMail(box, wire),
          );
          delete pending[office.key];
          await save();
        }
        await flushReceipt();
        if (inbox.recoveryHead) {
          const head = await result(
            db
              .transaction("outbox")
              .objectStore("outbox")
              .get(inbox.recoveryHead.id),
          );
          if (!head || head.custody) delete inbox.recoveryHead;
        }
        // Consume a bounded page in order. A later failure leaves the last
        // authenticated cursor durable and the unprocessed tail retrievable.
        let page;
        for (let i = 0; i < 8; i++) {
          let sequence = inbox.sequence;
          let wire, confirmed, replacements;
          if (office) {
            const after = inbox.cursors[office.key] ?? 0;
            if (!page?.items.length) {
              if (page && !page.more) break;
              page = await mailRequest(
                readOffice,
                device,
                hex(binding.certificate.account_ed25519_pub),
                hex(box.id),
                "read",
                after,
                true,
              );
            }
            if (page.items.length === 0) break;
            const item = page.items.shift();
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
                    wake = true;
                    const { text } = await unprotect(
                      key,
                      row.eventId,
                      row.draft,
                    );
                    const name = scope + "/" + proof.logicalId;
                    confirmed = {
                      eventId: proof.eventId,
                      name,
                      record: await protect(key, name, {
                        target: {
                          account: peer.account,
                          device: peer.device,
                          public: peer.public,
                        },
                        copy: { id: proof.logicalId, text, clock: proof.clock },
                      }),
                    };
                    const visible = inbox.messages.find(
                      (m) => m.outgoing === proof.eventId,
                    );
                    if (visible) visible.historyQueued = true;
                    inbox.lastDelivery = proof.logicalId;
                    if (
                      !row.historyCustody &&
                      row.custody?.office === office.key
                    ) {
                      retryDevice = device;
                      retryIds.add(proof.logicalId);
                    }
                  }
                }
              }
            }
            inbox.cursors[office.key] = item.cursor;
          }
          if (wire) {
            // Opening a chat can checkpoint an unused sending chain. If the
            // peer speaks first, authenticate against our static receiver key.
            const firstInbound =
              current.next == null &&
              current.state.sent === 0 &&
              current.state.received === 0 &&
              !current.state.incoming;
            const reply = await readReply(
              wire,
              device,
              peer,
              account,
              firstInbound
                ? await startRatchet(
                    device.exchange,
                    Uint8Array.from(peer.public.x25519_pub),
                    false,
                  )
                : current.state,
              sequence,
            );
            inbox.ahead.push(sequence);
            while (inbox.ahead.includes(inbox.sequence)) {
              inbox.ahead.splice(inbox.ahead.indexOf(inbox.sequence), 1);
              inbox.sequence++;
            }
            if (reply === null) {
              // Commit the authenticated control and cursor together, without
              // changing the initial direction or advancing the text ratchet.
              await save(confirmed);
              continue;
            }
            if (!inbox.messages.some((row) => row.id === reply.logicalId))
              inbox.messages.push({
                id: reply.logicalId,
                text: reply.text,
                clock: reply.clock,
              });
            inbox.messages = recentMessages(inbox.messages);
            {
              const receipt = await makeReceipt(
                device,
                peer,
                account,
                reply,
                inbox.receiptChain,
              );
              pending[office.key] = hex(receipt.event);
              inbox.receiptChain = receipt.next;
            }
            current.state = reply.state;
            current.next ??= { seq: 1, lamport: 1 };
            current.next.lamport = Math.max(
              current.next.lamport,
              reply.lamport + 1,
            );
            if (reply.changedDirection)
              replacements = await rebaseDrafts(
                db,
                key,
                device,
                peer,
                account,
                current,
                office,
              );
          }
          await save(confirmed, replacements);
          // Present once per pass after the durable commit, before a slow
          // or lost receipt upload. The checkpoint still owns receipt retry.
          if (wire && onFirstReply) {
            onFirstReply(await visibleMessages(db, inbox));
            onFirstReply = undefined;
          }
          await flushReceipt();
          // A coalesced wake may cover more than one bounded page.
          if (i === 7 && page) more = page.more || page.items.length > 0;
        }
      }
      const rows = await visibleMessages(db, inbox);
      if (
        wake &&
        binding.source.x25519_pub &&
        navigator.onLine &&
        !document.hidden
      ) {
        hasBacklog = !!(await result(
          db
            .transaction("sentHistory")
            .objectStore("sentHistory")
            .getKey(historyRange(scope)),
        ));
        copies = inbox.messages.flatMap(
          ({ id, outgoing, copied, historyQueued, clock, text }, i) =>
            outgoing &&
            !historyQueued &&
            !copied &&
            rows[i].state === "delivered"
              ? [{ id, clock, text }]
              : [],
        );
      }
      rows.recover =
        refresh && office && inbox.recoveryHead?.office === office.key;
      rows.more = more;
      rows.listen = listen;
      rows.presence = await presence;
      rows.offices = offices;
      return rows;
    } finally {
      db.close();
    }
  });
  // After receipt commit and DM lock release, use the single submission
  // writer. A batch of up to eight receipts can wake at most one upload.
  if (retryIds.size && navigator.onLine && !document.hidden) {
    void navigator.locks
      .request("mesh-talk-pwa/submission", async () => {
        const db = await openDatabase();
        try {
          await depositHistory(
            db,
            await storageKey(db),
            office,
            retryDevice,
            binding,
            account,
            peer,
            { retryIds },
          );
        } finally {
          db.close();
        }
      })
      .catch(() => {
        // Keep the pending ciphertext and the independent direct repair queue.
      });
  }
  if (hasBacklog || copies?.length)
    void mirrorSent(peer, binding, scope, lock, copies).catch(() => {
      // A failed or lost acknowledgement leaves the encrypted checkpoint eligible.
    });
  // Submission may acquire the DM lock. Release it before retrying.
  if (history.recover) {
    await deliverPending(office, peer, { recoveryOnly: true });
    const updated = await replies(peer, false);
    updated.more = history.more;
    updated.listen = history.listen;
    updated.presence = history.presence;
    return updated;
  }
  return history;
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

// Each office gets only the paired phone's authenticated ciphertext. The
// local key stays inside the same privacy boundary as history and drafts.
export async function directoryExchange(offices, peer, local, guard) {
  if (!peer || !offices.length || !navigator.onLine) return;
  const binding = await savedBinding();
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, peer);
  const account = hex(binding.certificate.account_ed25519_pub);
  const scope =
    "contacts-v1/" + account + "/" + hex(binding.certificate.signature);
  const db = await openDatabase();
  let key;
  try {
    key = await storageKey(db);
  } finally {
    db.close();
  }
  const version = local?.revision ?? 0;
  let sealed;
  async function seal() {
    const contacts = local.contacts.map(({ avatar, ...peer }) => peer);
    let remaining = 91000 - utf8(JSON.stringify(contacts)).length;
    if (remaining < 0) throw Error("Directory too large");
    for (const [i, p] of local.contacts.entries()) {
      if (!p.avatar) continue;
      if (p.avatar.length + 16 > remaining) {
        delete contacts[i].avatarRevision;
        continue;
      }
      contacts[i].avatar = p.avatar;
      remaining -= p.avatar.length + 16;
    }
    const { iv, encrypted } = await protect(
      key,
      scope + "/" + version,
      contacts,
    );
    const data = new Uint8Array(encrypted);
    let binary = "";
    for (let i = 0; i < data.length; i += 8192)
      binary += String.fromCharCode(...data.subarray(i, i + 8192));
    return hex(iv) + btoa(binary);
  }
  const rows = await Promise.allSettled(
    offices.map(async (office) => {
      const send = (body) =>
        mailRequest(
          {
            ...office,
            beforeRequest: guard,
            signal: AbortSignal.timeout(4500),
          },
          device,
          account,
          hex(box.id),
          "directory",
          JSON.stringify(body),
        );
      const reply = await send({ revision: version });
      if (!Number.isSafeInteger(reply.revision) || reply.revision < 0) return;
      if (reply.revision < version) {
        sealed ??= seal();
        await send({ revision: version, data: await sealed });
      } else if (
        reply.revision > version &&
        typeof reply.data === "string" &&
        reply.data.length <= 120 * 1024
      ) {
        const contacts = await unprotect(key, scope + "/" + reply.revision, {
          iv: unhex(reply.data.slice(0, 24), 12),
          encrypted: Uint8Array.from(atob(reply.data.slice(24)), (c) =>
            c.charCodeAt(0),
          ),
        });
        if (Array.isArray(contacts) && contacts.length <= 64)
          return { revision: reply.revision, contacts };
      }
    }),
  );
  return rows
    .flatMap((r) => (r.value ? [r.value] : []))
    .sort((a, b) => b.revision - a.revision)[0];
}

export async function renewPhone(offices, peer, guard) {
  const binding = await savedBinding();
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, peer);
  const results = await Promise.allSettled(
    offices.map((office) =>
      navigator.locks.request(
        "phone-lease/" + office.key,
        { ifAvailable: true },
        async (lock) => {
          if (!lock) return;
          guard();
          return presenceFor(
            {
              ...office,
              beforeRequest: guard,
              signal: AbortSignal.timeout(5000),
            },
            device,
            binding,
            peer,
            box,
          );
        },
      ),
    ),
  );
  return Math.max(
    0,
    ...results.map((r) => (typeof r.value === "number" ? r.value : 0)),
  );
}
