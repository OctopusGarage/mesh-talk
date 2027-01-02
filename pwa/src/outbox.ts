import {
  result,
  localPreference,
  committed,
  storageKey,
  protect,
  unprotect,
  stageArchive,
  archivePage,
  checkpoint,
  restore,
} from "./message-storage.js";
export { localPreference, saveDraft } from "./message-storage.js";
// Freeze a bounded set of approved alternatives at enqueue, independent of discovery.
const envelopeRouteLimit = 16;
// The ciphertext queued for retry and the advanced ratchet checkpoint commit together.
import {
  loadDevice,
  borrowDatabase,
  releaseDatabase,
  savedBinding,
} from "./device.js";
import { outboxPolicy, receiptIsLive, type OutboxPolicy } from "./envelope.js";
import { makeReceipt, openReceipt } from "./receipt.js";
import { federatedMailbox, wrapMail, openMail, newMessageId } from "./mailbox.js";
import { ConnectionProblem } from "./connection.js";
import { readRestrictions } from "./office-access.js";
import { mailRequest, OfficeUnavailable } from "./office.js";
import {
  GatewayError,
  accountChat,
  activeDesktop,
  type Gateway,
} from "./recipient.js";
import {
  profileKey,
  rememberProfile,
  presenceFor,
  announceAtOffice,
} from "./directory.js";
export { renewPhone, directoryExchange } from "./directory.js";
import {
  parseSignedMessage,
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
import type { longPollListener } from "./office.js";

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
  desktop?: Sealed;
  officeKey?: string;
  fallbackKey?: string;
  alternates?: string[];
  // Same immutable event, bounded by the approvals at enqueue time.
  // Absence on older installations preserves the single-office decision.
  officeSet?: string[];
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
  archive?: Inbox["archive"];
  lastDelivery?: string;
  recover?: boolean;
  more?: boolean;
  presence?: number | boolean;
  offices?: unknown;
  listen?: (listener: ReturnType<typeof longPollListener>) => unknown;
}
interface SubmitOptions {
  eventIds?: string[];
  remainingOffices?: readonly Office[];
  current?: () => boolean;
  recoveryOnly?: boolean;
  explicitRetry?: boolean;
  transfer?: boolean;
  // User-confirmed retry of a specific batch of older, single-office rows.
  confirmedMove?: { from: string; to: string };
  probe?: () => Promise<boolean>;
}

// Order the visible window by send time before eviction. Stable ties keep
// the existing order. Mailbox cursors and ratchet processing stay in wire order.
function recentMessages(rows: StoredMessage[]) {
  // A desktop projection can precede or follow the same office delivery.
  // Keep the local record (including its receipt times) in both the live
  // window and the eviction candidates. Also repairs older mixed snapshots
  // on read without touching the durable cursor or skipping a receipt.
  const local = new Set(rows.map((row) => row.id));
  let kept = 0;
  for (const row of rows) {
    if (row.native && local.has(row.native)) continue;
    rows[kept++] = row;
  }
  rows.length = kept;
  return rows.sort((a, b) => a.clock - b.clock).slice(-32);
}

function inboxForPeer(current: Session, peer: Target) {
  const inbox: Inbox = current.inbox ?? { sequence: 1, messages: [] };
  const binding = peer.account + "/" + hex(peer.public.x25519_pub);
  if (inbox.binding && inbox.binding !== binding)
    throw Error(
      "Recipient account or exchange key changed. Verify the device before starting a new session.",
    );
  inbox.messages = recentMessages(inbox.messages);
  inbox.binding = binding;
  return inbox;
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
    db
      .transaction("outbox")
      .objectStore("outbox")
      .index("conversation")
      .getAll([account, peer.device]),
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
  fallbackKeys?: string[],
  intent?: Row,
) {
  if (office && !office.key) throw Error("Missing office key");
  if (!text.length || utf8(text).length > 8192)
    throw Error("Message must contain 1–8192 UTF-8 bytes");
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  const policy = intent ? await outboxPolicy() : undefined;
  if (
    intent &&
    (intent.account !== account || !policy?.canSubmit(intent, office))
  )
    throw Error("Send route changed");
  const device = await loadDevice();
  return navigator.locks.request("mesh-talk-pwa/dm/" + scope, async () => {
    const db = await borrowDatabase();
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
      const id = hex(newMessageId());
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
      const before = current.inbox.messages;
      current.inbox.messages = recentMessages(before);
      const archive = await stageArchive(key, current.inbox, before);
      const saved = await checkpoint(
        key,
        scope,
        prepared.state,
        prepared.next,
        current.inbox,
      );
      const draft = await protect(key, prepared.eventId, { text, peer });
      const tx = db.transaction(
          ["outbox", "sessions", "sentHistory", "identity", "archive"],
          "readwrite",
        ),
        done = committed(tx);
      const outbox = tx.objectStore("outbox");
      if (intent) {
        const previous = await result(outbox.get(intent.eventId));
        if (
          !previous ||
          !policy?.canSubmit(previous, office) ||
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
      archive(tx);
      tx.objectStore("sessions").put(saved, scope);
      if (intent) outbox.delete(intent.eventId);
      const approved = office && [...new Set([
        office.key,
        ...(intent ? [intent.fallbackKey!, ...(intent.alternates ?? [])] : fallbackKeys ?? []),
      ])].slice(0, envelopeRouteLimit);
      const row: Row = {
        ...(office
          ? { officeKey: office.key, ...(approved && approved.length > 1 ? { officeSet: approved } : {}) }
          : fallbackKeys?.length
            ? {
                fallbackKey: fallbackKeys[0],
                alternates: fallbackKeys.slice(1, envelopeRouteLimit),
              }
            : {}),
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
      releaseDatabase(db);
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
  const db = await borrowDatabase();
  try {
    const scope = account + "/" + target.device;
    const tx = db.transaction(["sessions", "outbox"]);
    const [record, rows] = await Promise.all([
      result(tx.objectStore("sessions").get(scope)),
      result(
        tx
          .objectStore("outbox")
          .index("conversation")
          .getAll([account, target.device]),
      ),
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
    return !!office && !!session.inbox?.pendingReceipts?.[office.key];
  } finally {
    releaseDatabase(db);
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
    error instanceof OfficeUnavailable ||
    (error instanceof ConnectionProblem && !error.status) ||
    (error instanceof GatewayError && [502, 503, 504].includes(error.status))
  );
}
// Pin a manual transfer or retire desktop fallback before I/O.
// Re-read in the write transaction so a receipt cannot be resurrected.
async function pinRoute(
  policy: OutboxPolicy,
  db: IDBDatabase,
  row: Row,
  office: Office | undefined,
  transfer: boolean,
  desktop?: Sealed,
) {
  const tx = db.transaction("outbox", "readwrite"),
    done = committed(tx),
    store = tx.objectStore("outbox");
  const current: Row | undefined = await result(store.get(row.eventId));
  if (
    !current ||
    current.account !== row.account ||
    current.recipient !== row.recipient ||
    !policy.canSubmit(current, office, transfer)
  ) {
    await done;
    return;
  }
  delete current.fallbackKey;
  delete current.alternates;
  if (office) {
    current.officeKey = office.key;
    if (transfer) delete current.officeSet;
  }
  else {
    current.route = "desktop";
    if (!current.desktop && desktop) current.desktop = desktop;
  }
  store.put(current);
  await done;
  return current;
}
// An explicit transfer pins its destination before I/O. Keep earlier proof
// for history, but only the pinned office can settle the new attempt.
function hasLiveCustody(row: Row, now: number) {
  if (!row.officeKey || row.custody?.office !== row.officeKey) return false;
  const expires = row.custody.receipt.expires;
  return (
    expires !== undefined &&
    Number.isSafeInteger(expires) &&
    receiptIsLive(now, expires)
  );
}

// On open, route change, submission or a receipt while retry is visible.
// The window of 32 rendered
// messages cannot prove that the bounded, durable queue is empty.
export async function pendingWork(target: Target, office?: Office) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const owner = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const db = await borrowDatabase();
  try {
    const rows: Row[] = await result(
      db
        .transaction("outbox")
        .objectStore("outbox")
        .index("conversation")
        .getAll([owner, target.device]),
    );
    const now = Date.now();
    const waiting: Row[] = [];
    for (const row of rows) {
      if (row.account !== owner || row.recipient !== target.device) continue;
      if (!(await hasLiveCustody(row, now))) waiting.push(row);
    }
    if (!waiting.length) return null;
    const policy = await outboxPolicy();
    const eligible = waiting.filter((row) => policy.canSubmit(row, office));
    if (eligible.some((row) => row.requiresRetry)) return "manual";
    if (eligible.length) return "ready";
    return "route";
  } finally {
    releaseDatabase(db);
  }
}
// Discover work from durable intents, never from the visible conversation list.
// Submission re-reads the rows under the existing cross-window lock.
export async function pendingDestinations(binding: Binding) {
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const db = await borrowDatabase();
  try {
    const rows: Row[] = await result(
      db
        .transaction("outbox")
        .objectStore("outbox")
        .index("owner")
        .getAll(account),
    );
    const groups = new Map<string, Row[]>();
    for (const row of rows) {
      if (row.account !== account) continue;
      const group = groups.get(row.recipient) ?? [];
      group.push(row);
      groups.set(row.recipient, group);
    }
    const work: {
      peer: Target;
      officeKey?: string;
      fallbackKey?: string;
      eventIds: string[];
    }[] = [];
    if (!groups.size) return work;
    const key = await storageKey(db);
    const now = Date.now();
    for (const group of groups.values()) {
      try {
        let peer: Target | undefined;
        let batch: (typeof work)[number] | undefined;
        for (const row of group.sort(
          (a, b) => a.created - b.created || a.sequence - b.sequence,
        )) {
          if (await hasLiveCustody(row, now)) continue;
          if (row.requiresRetry) break;
          peer ??= (await unprotect<Draft>(key, row.eventId, row.draft)).peer;
          if (peer.device !== row.recipient) break;
          if (
            !batch ||
            batch.officeKey !== row.officeKey ||
            batch.fallbackKey !== row.fallbackKey
          ) {
            batch = {
              peer,
              officeKey: row.officeKey,
              fallbackKey: row.fallbackKey,
              eventIds: [],
            };
            work.push(batch);
          }
          batch.eventIds.push(row.eventId);
        }
      } catch {
        // A damaged destination must not block unrelated work.
      }
    }
    return work;
  } finally {
    releaseDatabase(db);
  }
}

export async function deliverPending(
  office: Office | undefined,
  target: Target,
  {
    current,
    eventIds,
    remainingOffices,
    recoveryOnly = false,
    explicitRetry = false,
    transfer = false,
    confirmedMove,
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
    const db = await borrowDatabase();
    let attempted;
    try {
      if (confirmedMove) {
        if (!office || !explicitRetry || !current?.() || !eventIds?.length ||
            transfer || recoveryOnly || confirmedMove.to !== office.key ||
            confirmedMove.from === office.key) return 0;
        const saved = await localPreference<{office?: Office; backups?: Office[]}>(
          "route/" + target.account + "/" + target.device,
        );
        if ((await readRestrictions()).some(r => r.key === office.key) ||
            saved?.office?.key !== confirmedMove.from ||
            !saved.backups?.some(o => o.key === office.key && o.url === office.url))
          return 0;
      }
      const store = db.transaction("outbox").objectStore("outbox");
      // Recheck only this batch under the submission lock. A receipt in
      // another window may have retired a row since the account scan.
      const rows: Row[] = eventIds
        ? (
            await Promise.all(eventIds.map((id) => result(store.get(id))))
          ).filter(Boolean)
        : await result(
            store.index("conversation").getAll([owner, target.device]),
          );
      rows.sort(
        (a, b) =>
          a.recipient.localeCompare(b.recipient) || a.sequence - b.sequence,
      );
      let delivered = 0;
      if (!rows.length) return delivered;
      const policy = await outboxPolicy();
      const key = await storageKey(db);
      for (let row of rows) {
        if (current && !current()) break;
        if (recoveryOnly && (!office || row.recoveryOffice !== office.key))
          continue;
        if (row.account !== owner || row.recipient !== target.device) continue;
        if (confirmedMove) {
          if (confirmedMove.from !== row.officeKey ||
              row.route !== "office" || !row.event || row.custody || row.desktop ||
              row.recoveryOffice || row.requiresRetry || row.officeSet) continue;
          row = { ...row, officeSet: [confirmedMove.from, confirmedMove.to] };
        }
        if (!policy.canSubmit(row, office, transfer)) continue;
        const action = policy.retryAction(
          await hasLiveCustody(row, Date.now()),
          transfer,
          !!row.requiresRetry,
          recoveryOnly,
          explicitRetry,
        );
        if (action === "Skip") continue;
        if (action === "StopRecovery") break;
        if (action === "RequireRetry")
          throw Object.assign(Error("Retry the saved message first"), {
            retryRequired: true,
          });
        attempted = row.eventId;
        // Run preflight under the same retry policy and lock as submission.
        // A transport outage can select the backup only before pinning.
        if (!office && probe && row.fallbackKey) {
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
        } else if (office && row.officeKey !== office.key && transfer) {
          const pinned = await pinRoute(policy, db, row, office, transfer);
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
          const pin = "desktop/" + row.eventId;
          const desktop = row.desktop
            ? await unprotect<Gateway>(key, pin, row.desktop)
            : activeDesktop(binding);
          const answer = await accountChat(
            peer,
            {
              id: row.eventId,
              text,
              desktop,
              // A failed challenge cannot submit a message. Commit the exact
              // outbox owner only after authentication, before the first POST.
              beforeSubmit: async () => {
                if (row.desktop) return;
                const sealed = await protect(key, pin, {
                  gateway: desktop.gateway,
                  source: desktop.source,
                });
                const pinned = await pinRoute(
                  policy,
                  db,
                  row,
                  undefined,
                  transfer,
                  sealed,
                );
                if (!pinned?.desktop) throw Error("Desktop submission retired");
                const winner = await unprotect<Gateway>(
                  key,
                  pin,
                  pinned.desktop,
                );
                if (
                  winner.gateway !== desktop.gateway ||
                  hex(winner.source.ed25519_pub) !==
                    hex(desktop.source.ed25519_pub) ||
                  hex(winner.source.x25519_pub) !==
                    hex(desktop.source.x25519_pub)
                )
                  throw Error("Desktop submission owner changed");
                row = pinned;
              },
            },
            undefined,
            binding,
          );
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
        if (row.eventId !== hex(row.event.subarray(0, 32)))
          throw Error("Queued message identity changed");
        let receipt;
        {
          const box = await federatedMailbox(device, peer);
          // Recheck the row after any desktop conversion and under the
          // submission lock. The last eligible office retains its normal
          // timeout. Do not carry a short deadline into sibling history.
          const budget = remainingOffices?.some(next =>
            next.key !== office.key && policy.canSubmit(row, next))
            ? AbortSignal.timeout(5000) : undefined;
          const route = budget ? {
            ...office,
            signal: office.signal ? AbortSignal.any([office.signal, budget]) : budget,
            beforeRequest() {
              office.beforeRequest?.();
              if (budget.aborted) throw new ConnectionProblem(new URL(office.url).origin);
            },
          } : office;
          await announceAtOffice(route, device, binding, peer, box).catch(
            () => {},
          );
          if (current && !current()) break;
          receipt = await mailRequest(
            { ...route, recipient: peer },
            device,
            hex(binding.certificate.account_ed25519_pub),
            hex(box.id),
            "deposit",
            await wrapMail(box, row.event),
          );
        }
        const observedAt = Date.now();
        // Commit the verified owner before any sibling network I/O. A reload
        // during history upload must not reopen automatic multi-office replay.
        const tx = db.transaction("outbox", "readwrite");
        const done = committed(tx);
        if (
          receipt &&
          (await result(tx.objectStore("outbox").getKey(row.eventId)))
        )
          tx.objectStore("outbox").put({
            ...row,
            officeKey: office.key,
            officeSet: undefined,
            requiresRetry: false,
            custody: { office: office.key, receipt, observedAt },
          });
        else tx.objectStore("outbox").delete(row.eventId);
        await done;
        attempted = undefined;
        if (receipt && !row.historyCustody) {
          try {
            await depositHistory(db, key, office, device, binding, owner, peer, {
              text,
              row,
            });
            if (row.historyCustody) {
              // A concurrent recipient receipt can retire the row during upload.
              const tx = db.transaction("outbox", "readwrite"),
                done = committed(tx),
                store = tx.objectStore("outbox");
              const live: Row | undefined = await result(store.get(row.eventId));
              if (live?.custody?.office === office.key)
                store.put({ ...live, historyCustody: true });
              await done;
            }
          } catch {
            // Independent history repair never invalidates recipient custody.
          }
        }
        delivered++;
      }
      return delivered;
    } catch (error) {
      const requiresRetry = !temporaryDeliveryFailure(error);
      if (attempted && (requiresRetry || explicitRetry || recoveryOnly)) {
        const policy = await outboxPolicy();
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
          const paused = policy.recoveryPaused(
            !requiresRetry,
            recoveryFailures,
          );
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
      releaseDatabase(db);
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
      const db = await borrowDatabase();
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
        releaseDatabase(db);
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
  await mirrorSent(peer, binding, scope, "mesh-talk-pwa/dm/" + scope, true);
  const answer = await accountChat(peer, undefined, undefined, binding);
  if (answer.messages.some((m) => m.own && m.id === id)) return "confirmed";
  return answer.historySync === false ? "disabled" : "unconfirmed";
}

async function mirrorSent(
  peer: Target,
  binding: Binding,
  scope: string,
  lock: string,
  wait = false,
) {
  await navigator.locks.request(
    lock + "/history",
    { ifAvailable: !wait },
    async (owner) => {
      if (!owner) return;
      const db = await borrowDatabase();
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
          if (!pending.length) return;
          while (pending.length) {
            if (document.hidden || !navigator.onLine) return;
            const batch: Copy[] = [];
            let bytes = 0;
            while (pending.length && batch.length < 32) {
              bytes += utf8(pending[0].text).length;
              if (bytes > 8192) break;
              batch.push(pending[0]);
              pending.shift();
            }
            if (!batch.length) return;
            const answer = await accountChat(peer, undefined, batch, binding);
            if (answer.copied !== true) return;
            await navigator.locks.request(lock, async () => {
              const last = await result(
                db.transaction("sessions").objectStore("sessions").get(scope),
              );
              if (!last) throw Error("Conversation removed");
              inboxForPeer(await restore(key, scope, last), peer);
              const tx = db.transaction("sentHistory", "readwrite");
              const done = committed(tx);
              for (const m of batch)
                tx.objectStore("sentHistory").delete(scope + "/" + m.id);
              await done;
            });
          }
        }
      } finally {
        releaseDatabase(db);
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
        : (await hasLiveCustody(pending, Date.now()))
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
  rows.archive = inbox.archive;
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
  hintedTail?: number,
): Promise<View> {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const account = await fingerprint(
    "mesh-talk-account-v1",
    Uint8Array.from(binding.certificate.account_ed25519_pub),
  );
  const scope = account + "/" + peer.device;
  const lock = "mesh-talk-pwa/dm/" + scope;
  let hasBacklog, retryDevice: Paired | undefined;
  const retryIds = new Set<string>();
  const history = await navigator.locks.request(
    lock,
    async (): Promise<View> => {
      guard?.();
      const db = await borrowDatabase();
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
        let presence,
          offices,
          listen,
          more = false;
        let wake = opening || foreground;
        if (refresh && !office) {
          const owner =
            profileKey(activeDesktop(binding)) +
            "/" +
            scope +
            "/" +
            peer.account;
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
            const merged = [
              ...local,
              ...answer.messages.map((m) => ({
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
              const displaced = inbox.messages.filter(
                (m) =>
                  m.clock <= (messages[0]?.clock ?? 0) &&
                  messages.length === 32,
              );
              inbox.messages = messages;
              const archive = await stageArchive(key, inbox, [
                ...displaced,
                ...merged,
              ]);
              const saved = await checkpoint(
                key,
                scope,
                current.state,
                current.next,
                inbox,
              );
              const tx = db.transaction(["sessions", "archive"], "readwrite"),
                done = committed(tx);
              archive(tx);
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
        // A mailbox head only describes incoming mail. Its last transaction
        // may also have committed a receipt that still needs signed custody.
        const caughtUp =
          standby &&
          office &&
          hintedTail &&
          (inbox.cursors?.[office.key] ?? 0) >= hintedTail;
        if (office && caughtUp && !inbox.pendingReceipts?.[office.key])
          return [];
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
          listen = (listener: ReturnType<typeof longPollListener>) =>
            listener.start(
              office,
              device,
              hex(binding.certificate.account_ed25519_pub),
              hex(box.id),
              kind,
              inbox.cursors?.[office.key] ?? 0,
            );
          inbox.cursors ??= {};
          inbox.ahead ??= [];
          async function save(
            confirmed?: { eventId: string; name: string; record: Sealed },
            replacements: Replacement[] = [],
          ) {
            const before = inbox.messages;
            inbox.messages = recentMessages(before);
            const archive = await stageArchive(key, inbox, before);
            const saved = await checkpoint(
              key,
              scope,
              current.state,
              current.next,
              inbox,
            );
            const tx = db.transaction(
              ["sessions", "outbox", "sentHistory", "archive"],
              "readwrite",
            );
            const done = committed(tx);
            archive(tx);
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
          const pending = (inbox.pendingReceipts ??= {});
          let retriedReceipt = false;
          const flushReceipt = async () => {
            const receipt = pending[office.key];
            if (!receipt) return;
            const envelope = await wrapMail(box, unhex(receipt, receipt.length / 2));
            const upload = () =>
              mailRequest(
                { ...readOffice, recipient: peer },
                device,
                hex(binding.certificate.account_ed25519_pub),
                hex(box.id),
                "deposit",
                envelope,
              );
            try {
              await upload();
            } catch (error) {
              // A lost response leaves custody unknown. Reuse the exact
              // envelope with fresh proof once per foreground read pass.
              if (
                retriedReceipt ||
                !(error instanceof ConnectionProblem) ||
                error.status ||
                document.hidden ||
                !navigator.onLine
              )
                throw error;
              guard?.();
              retriedReceipt = true;
              await upload();
            }
            delete pending[office.key];
            await save();
          };
          await flushReceipt();
          if (caughtUp) return visibleMessages(db, inbox);
          presence = presenceFor(readOffice, device, binding, peer, box);
          if (inbox.recoveryHead) {
            const head = await result(
              db
                .transaction("outbox")
                .objectStore("outbox")
                .get(inbox.recoveryHead.id),
            );
            if (!head || (await hasLiveCustody(head, Date.now())))
              delete inbox.recoveryHead;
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
        }
        rows.recover =
          refresh && office && inbox.recoveryHead?.office === office.key;
        rows.more = more;
        rows.listen = listen;
        rows.presence = await presence;
        rows.offices = offices;
        return rows;
      } finally {
        releaseDatabase(db);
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
        const db = await borrowDatabase();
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
          releaseDatabase(db);
        }
      })
      .catch(() => {
        // Keep the pending ciphertext and the independent direct repair queue.
      });
  }
  if (hasBacklog)
    void mirrorSent(peer, binding, scope, lock).catch(() => {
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

export async function olderMessages(refs: NonNullable<Inbox["archive"]>) {
  const db = await borrowDatabase();
  try {
    const messages = await archivePage(db, await storageKey(db), refs);
    return await visibleMessages(db, { messages, sequence: 0 });
  } finally {
    releaseDatabase(db);
  }
}
