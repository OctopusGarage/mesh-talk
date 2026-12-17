import {
  result,
  committed,
  storageKey,
  protect,
  unprotect,
  checkpoint,
  restore,
} from "./message-storage.js";
export { localPreference, saveDraft } from "./message-storage.js";
// The ciphertext queued for retry and the advanced ratchet checkpoint commit together.
import { loadDevice, openDatabase, savedBinding } from "./device.js";
import { makeReceipt, openReceipt } from "./receipt.js";
import { federatedMailbox, wrapMail, openMail } from "./mailbox.js";
import { ConnectionProblem } from "./connection.js";
import { mailRequest } from "./office.js";
import { GatewayError, accountChat } from "./recipient.js";
import {
  profileKey,
  rememberProfile,
  presenceFor,
  announceAtOffice,
} from "./directory.js";
export { renewPhone, directoryExchange } from "./directory.js";
import {
  parseSignedMessage,
  signedMessage,
  prepareText,
  readReply,
  isReplyConversation,
} from "./message.js";
import { startRatchet } from "./ratchet.js";
import { fingerprint, hex, unhex, utf8 } from "./wire.js";

import type { Bytes } from "./wire.js";
import type { Ratchet } from "./ratchet.js";
import type { Contact } from "./recipient.js";
import type { Chain, DeviceKeys } from "./message.js";
import type { Binding } from "./device.js";
import type {
  Inbox,
  HistoryCheckpoint,
  HistoryEntry,
  StoredMessage,
  Sealed,
} from "./message-storage.js";
import type { Office, CustodyReceipt, Page } from "./office-request.js";
import type { legacyListener } from "./office.js";

type Target = Pick<Contact, "device" | "account" | "public">;
type Paired = DeviceKeys & { certificate: Binding["certificate"] };
interface Session {
  state: Ratchet;
  next?: Chain | null;
  inbox?: Inbox;
}
interface Draft {
  text: string;
  peer: Target;
}
interface Row {
  eventId: string;
  logicalId: string;
  recipient: string;
  account: string;
  event?: Bytes;
  clock?: number;
  draft: Sealed;
  created: number;
  sequence: number;
  route: "desktop" | "office";
  officeKey?: string;
  fallbackKey?: string;
  alternates?: string[];
  custody?: { office: string; receipt: CustodyReceipt; observedAt?: number };
  requiresRetry?: boolean;
  historyCustody?: boolean;
  recoveryOffice?: string;
}
type Replacement = [string, Row];
interface Copy {
  id: string;
  text: string;
  clock: number;
}
interface HistoryRecord {
  target: Target;
  copy: Copy;
}
export interface View extends Array<
  import("./message-storage.js").MessageTimes & {
    id?: string;
    text: string;
    clock: number;
    own?: boolean;
    state?: string;
  }
> {
  lastDelivery?: string;
  recover?: boolean;
  more?: boolean;
  presence?: number | boolean;
  offices?: unknown;
  listen?: (listener: ReturnType<typeof legacyListener>) => unknown;
}
interface SubmitOptions {
  recoveryOnly?: boolean;
  explicitRetry?: boolean;
  transfer?: boolean;
  probe?: () => Promise<boolean>;
}

// Order the visible window by send time before eviction. Stable ties keep
// the existing order. Mailbox cursors and ratchet processing stay in wire order.
function recentMessages(rows: StoredMessage[]) {
  return rows.sort((a, b) => a.clock - b.clock).slice(-32);
}

function inboxForPeer(current: Session, peer: Target) {
  const inbox: Inbox = current.inbox ?? { sequence: 1, messages: [] };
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

// Early builds advanced the phone chain before an old pending draft was
// accepted as a desktop DM. That desktop event cannot be a phone DM parent.
// An acknowledged or still queued first phone event always owns its chain.
async function missingFirst(
  db: IDBDatabase,
  current: Session,
  parent?: string,
) {
  const inbox = current.inbox;
  if (!inbox) throw Error("Missing message checkpoint");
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
  db: IDBDatabase,
  key: CryptoKey,
  scope: string,
  current: Session,
  peer: Target,
  account: string,
) {
  const head = current.next,
    inbox = current.inbox;
  if (!inbox) throw Error("Missing message checkpoint");
  if (
    head?.seq !== 3 ||
    !head.parent ||
    inbox.lastDelivery ||
    !inbox.messages.some((m) => m.native && m.own)
  )
    return;
  const msg = inbox.messages.find((m) => m.outgoing === head.parent);
  if (!msg) return;
  const row: Row | undefined = await result(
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
  if (!row.event) throw Error("Missing queued event");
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
async function rebaseDrafts(
  db: IDBDatabase,
  key: CryptoKey,
  device: DeviceKeys,
  peer: Target,
  account: string,
  current: Session,
  office: Office,
) {
  const pending: Row[] = await result(
    db.transaction("outbox").objectStore("outbox").getAll(),
  );
  const replacements: Replacement[] = [];
  const author = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  if (!current.next || !current.inbox) throw Error("Missing sending chain");
  delete current.next.parent;
  for (const row of pending.sort((a, b) => a.sequence - b.sequence)) {
    if (
      row.route !== "office" ||
      row.account !== account ||
      row.recipient !== peer.device
    )
      continue;
    const draft = await unprotect<Draft>(key, row.eventId, row.draft);
    if (
      draft.peer.account !== peer.account ||
      hex(draft.peer.public.x25519_pub) !== hex(peer.public.x25519_pub)
    )
      throw Error("Recipient account or exchange key changed");
    if (!row.event) throw Error("Missing queued event");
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
      id: replacements[replacements.length - 1][1].eventId,
      office: office.key,
    };
  return replacements;
}

export async function queueText(
  peer: Target,
  text: string,
  office?: Office,
  editor?: { name: string; revision?: string },
  fallbackKey?: string | string[],
  intent?: Row,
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
      const current: Session = last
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
            event: undefined,
            clock: undefined,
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
      const row: Row = {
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
        sequence: prepared.event ? prepared.next.seq - 1 : Date.now(),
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
export async function hasOfficeWork(target: Target, office?: Office) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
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
      (!!office && !!session.inbox?.pendingReceipts?.[office.key])
    );
  } finally {
    db.close();
  }
}

// Native account fanout uses the recipient account in MTDE1, but encrypts
// the device event for the sibling. Its independent MTF3 scope must have a
// separate grant. The submission lock serializes this chain across all chats.
async function depositHistory(
  db: IDBDatabase,
  key: CryptoKey,
  office: Office,
  device: Paired,
  binding: Binding,
  owner: string,
  peer: Target,
  {
    text,
    row,
    retryIds,
  }:
    | { text: string; row: Row; retryIds?: never }
    | { text?: never; row?: never; retryIds: Set<string> },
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
  const current = last
    ? await restore<HistoryCheckpoint>(key, scope, last)
    : undefined;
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
  const save = async (
    state: Ratchet,
    next: Chain | null | undefined,
    inbox: HistoryCheckpoint,
  ) => {
    const record = await checkpoint(key, scope, state, next, inbox);
    const tx = db.transaction("sessions", "readwrite"),
      done = committed(tx);
    tx.objectStore("sessions").put(record, scope);
    await done;
  };
  const submit = async (
    state: Ratchet,
    next: Chain | null | undefined,
    entry: HistoryEntry,
  ) => {
    const wire = unhex(entry.wire, entry.wire.length / 2);
    await mailRequest(office, device, account, mailbox, "deposit", wire);
    await save(state, next, { last: entry.id, office: entry.office });
    if (row && entry.id === row.logicalId) row.historyCustody = true;
  };
  if (pending) {
    await submit(current.state, current.next, pending);
    if (retryIds || pending.id === row.logicalId) return;
  }
  if (retryIds || !row.clock) return;
  if (current?.inbox?.last === row.logicalId) {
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
    { logicalId: row.logicalId, clock: row.clock },
  );
  const entry = {
    id: copy.logicalId,
    office: office.key,
    wire: hex(await wrapMail(box, copy.event)),
  };
  await save(copy.state, copy.next, { pending: entry });
  await submit(copy.state, copy.next, entry);
}

export function temporaryDeliveryFailure(error: unknown) {
  return (
    (error instanceof ConnectionProblem && !error.status) ||
    (error instanceof GatewayError && [502, 503, 504].includes(error.status))
  );
}
function canSubmit(row: Row, office?: Office, transfer = false) {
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
async function pinRoute(
  db: IDBDatabase,
  row: Row,
  office: Office | undefined,
  transfer: boolean,
) {
  const tx = db.transaction("outbox", "readwrite"),
    done = committed(tx),
    store = tx.objectStore("outbox");
  const current: Row | undefined = await result(store.get(row.eventId));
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
export async function pendingWork(target: Target, office?: Office) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const db = await openDatabase();
  try {
    const rows: Row[] = await result(
      db.transaction("outbox").objectStore("outbox").getAll(),
    );
    const waiting = rows.filter(
      (row) =>
        row.account === owner &&
        row.recipient === target.device &&
        !((row.custody?.receipt.expires ?? 0) > Date.now()),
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
  office: Office | undefined,
  target: Target,
  {
    recoveryOnly = false,
    explicitRetry = false,
    transfer = false,
    probe,
  }: SubmitOptions = {},
) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  return navigator.locks.request("mesh-talk-pwa/submission", async () => {
    const db = await openDatabase();
    let attempted;
    try {
      const rows: Row[] = await result(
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
        if (
          recoveryOnly &&
          (!office || row.recoveryOffice !== office.key || row.custody)
        )
          continue;
        if (row.account !== owner || row.recipient !== target.device) continue;
        if (!canSubmit(row, office, transfer)) continue;
        if (!transfer && (row.custody?.receipt.expires ?? 0) > Date.now())
          continue;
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
        const { peer, text } = await unprotect<Draft>(
          key,
          row.eventId,
          row.draft,
        );
        if (
          peer.account !== target.account ||
          hex(peer.public.x25519_pub) !== hex(target.public.x25519_pub)
        )
          throw Error("Recipient account or exchange key changed");
        // Only an unattempted desktop send can be sealed for its configured
        // backup. The submission lock covers conversion and first transmission.
        if (row.fallbackKey && office) {
          const converted = await queueText(
            peer,
            text,
            office,
            undefined,
            undefined,
            row,
          );
          if (typeof converted === "string")
            throw Error("Missing assigned message");
          row = converted;
          attempted = row.eventId;
        } else if (
          office
            ? row.officeKey !== office.key
            : row.route !== "desktop" || row.fallbackKey
        ) {
          const pinned = await pinRoute(db, row, office, transfer);
          if (!pinned) {
            attempted = undefined;
            continue;
          }
          row = pinned;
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
                message.native = answer.accepted ?? undefined;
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
        if (!row.event) throw Error("Missing queued event");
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
        const observedAt = Date.now();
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
            custody: { office: office.key, receipt, observedAt },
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
          if (paused && error instanceof Error)
            Object.assign(error, { retryRequired: true });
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

export async function openHistory(peer: Target) {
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
function historyRange(scope: string) {
  return IDBKeyRange.bound(scope + "/", scope + "/\uffff");
}
// One indexed seek per conversation on app recovery, not one scan per
// foreground poll. Stop at the first transport failure when the PC is down.
export async function resumeSentHistory(binding?: Binding) {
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
          if (typeof cursor.key !== "string")
            throw Error("Invalid history key");
          const { target } = await unprotect<HistoryRecord>(
            key,
            cursor.key,
            cursor.value,
          );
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
            if (
              !(
                error instanceof GatewayError ||
                error instanceof ConnectionProblem
              ) ||
              !error.status ||
              error.status >= 500
            )
              throw error;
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
export async function verifySentHistory(
  peer: Target,
  binding: Binding,
  id: string,
) {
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

async function mirrorSent(
  peer: Target,
  binding: Binding,
  scope: string,
  lock: string,
  legacy: Copy[] = [],
  wait = false,
) {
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
              const id = keys[i];
              if (typeof id !== "string") throw Error("Invalid history key");
              const { target, copy } = await unprotect<HistoryRecord>(
                key,
                id,
                record,
              );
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
            const batch: Copy[] = [];
            let bytes = 0;
            while (copies.length && batch.length < 32) {
              bytes += utf8(copies[0].text).length;
              if (bytes > 8192) break;
              batch.push(copies[0]);
              copies.shift();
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

async function visibleMessages(db: IDBDatabase, inbox: Inbox) {
  const store = db.transaction("outbox").objectStore("outbox");
  const rows: View = await Promise.all(
    inbox.messages.map(async (row) => {
      if (row.native)
        return {
          text: row.text,
          clock: row.clock,
          own: row.own,
          state: row.delivered ? "delivered" : "accepted",
        };
      if (!row.outgoing)
        return { text: row.text, clock: row.clock, receivedAt: row.receivedAt };
      const pending: Row | undefined = await result(store.get(row.outgoing));
      const state = !pending
        ? "delivered"
        : (pending.custody?.receipt.expires ?? 0) > Date.now()
          ? "held"
          : "queued";
      return {
        text: row.text,
        clock: row.clock,
        confirmedAt: row.confirmedAt,
        receiptAt: row.receiptAt,
        officeAt: row.officeAt ?? pending?.custody?.observedAt,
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
let desktopRead:
  { owner: string; iv: string; version: string; ids: string[] } | undefined;

export async function replies(
  peer: Target,
  refresh: boolean,
  office?: Office,
  opening = false,
  foreground = false,
  onFirstReply?: (view: View) => void,
  guard?: () => void,
  standby = false,
): Promise<View> {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  const lock = "mesh-talk-pwa/dm/" + scope;
  let copies: Copy[] | undefined, hasBacklog, retryDevice: Paired | undefined;
  const retryIds = new Set<string>();
  const history = await navigator.locks.request(
    lock,
    async (): Promise<View> => {
      guard?.();
      const db = await openDatabase();
      try {
        const last = await result(
          db.transaction("sessions").objectStore("sessions").get(scope),
        );
        if (!last && !refresh) return [];
        const key = await storageKey(db);
        const current: Session = last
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
          await repairFirstOfficeMessage(
            db,
            key,
            scope,
            current,
            peer,
            account,
          );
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
          const prior = base?.ids.map((id) => {
            const row = inbox.messages.find((item) => item.native === id);
            return row &&
              typeof row.own === "boolean" &&
              typeof row.delivered === "boolean"
              ? {
                  id,
                  clock: row.clock,
                  text: row.text,
                  own: row.own,
                  delivered: row.delivered,
                }
              : undefined;
          });
          const answer = await accountChat(
            peer,
            undefined,
            undefined,
            binding,
            known,
            prior?.every((row) => row !== undefined) ? prior : undefined,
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
          desktopRead = answer.historyVersion
            ? {
                owner,
                iv,
                version: answer.historyVersion,
                ids:
                  answer.unchanged && base
                    ? base.ids
                    : answer.messages.map((m) => m.id),
              }
            : undefined;
        }
        if (refresh && office) {
          // Attach the guard to this read only. Never persist it on the route.
          let kind: "events" | "watch" | undefined;
          const readOffice: Office = {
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
          listen = (listener: ReturnType<typeof legacyListener>) =>
            listener.start(
              office,
              device,
              hex(binding.certificate.account_ed25519_pub),
              hex(box.id),
              kind,
              inbox.cursors?.[office.key] ?? 0,
            );
          presence = presenceFor(readOffice, device, binding, peer, box);
          inbox.cursors ??= {};
          inbox.ahead ??= [];
          async function save(
            confirmed?: { eventId: string; name: string; record: Sealed },
            replacements: Replacement[] = [],
          ) {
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
              tx.objectStore("sentHistory").put(
                confirmed.record,
                confirmed.name,
              );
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
          const flushReceipt = async () => {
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
          };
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
          let page: Page | undefined;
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
                );
              }
              if (page.items.length === 0) break;
              const item = page.items.shift();
              if (!item) throw Error("Empty mailbox page");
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
                if (
                  sequence >= inbox.sequence &&
                  !inbox.ahead.includes(sequence)
                )
                  wire = inner;
              }
              if (
                !wire &&
                hex(inner.subarray(64, 96)) === hex(peer.public.ed25519_pub)
              ) {
                const proof = await openReceipt(device, peer, account, inner);
                if (proof) {
                  const row: Row | undefined = await result(
                    db
                      .transaction("outbox")
                      .objectStore("outbox")
                      .get(proof.eventId),
                  );
                  if (
                    row?.event &&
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
                      const receiptAt = Date.now();
                      wake = true;
                      const { text } = await unprotect<Draft>(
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
                          copy: {
                            id: proof.logicalId,
                            text,
                            clock: proof.clock,
                          },
                        }),
                      };
                      const visible = inbox.messages.find(
                        (m) => m.outgoing === proof.eventId,
                      );
                      if (visible) {
                        visible.historyQueued = true;
                        visible.confirmedAt ??= proof.confirmedAt;
                        visible.receiptAt ??= receiptAt;
                        visible.officeAt ??= row.custody?.observedAt;
                      }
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
              const previous = inbox.messages.find(
                (row) => row.id === reply.logicalId,
              );
              const receivedAt = previous?.receivedAt ?? Date.now();
              if (!previous)
                inbox.messages.push({
                  id: reply.logicalId,
                  receivedAt,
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
                  receivedAt,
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
              id &&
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
    },
  );
  // After receipt commit and DM lock release, use the single submission
  // writer. A batch of up to eight receipts can wake at most one upload.
  if (
    retryIds.size &&
    office &&
    retryDevice &&
    navigator.onLine &&
    !document.hidden
  ) {
    const sender = retryDevice;
    void navigator.locks
      .request("mesh-talk-pwa/submission", async () => {
        const db = await openDatabase();
        try {
          await depositHistory(
            db,
            await storageKey(db),
            office,
            sender,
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
