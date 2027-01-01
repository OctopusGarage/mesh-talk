import { startRecoveryRefresh } from "./recoveryRefresh";
import {
  readLinkedSyncPolicy,
  type LinkedPolicyTrigger,
} from "./linkedSyncPolicy";
import {
  accountDocuments,
  type AccountDocumentKey,
  type AccountDocumentPage,
  type DocumentConversation,
} from "./api/accountDocuments";
import { chat } from "./api/chat";
import { useChat } from "@/store/chat";
import {
  validAccountSeenIdentity,
  type ReceptionLedger,
} from "@/store/reception";
import { captureRuntimeOwner } from "@/store/ownership";
import {
  isDocumentInvalidation,
  subscribeSyncInvalidation,
} from "./syncInvalidation";
import { readWithDeadline } from "./readDeadline";

interface ReceiptPorts {
  current: () => boolean;
  /** Published ledger snapshots are immutable, including their entries. */
  ledger: () => ReceptionLedger;
  apply: (key: string, ids: string[]) => void;
  subscribe: (changed: () => void) => () => void;
  policy: () => Promise<{ history: boolean }>;
  list: (
    after: AccountDocumentKey | null,
    limit?: number,
  ) => Promise<AccountDocumentPage>;
  mark: (conversation: DocumentConversation, id: string) => Promise<unknown>;
}
function conversation(key: string): DocumentConversation | null {
  const [kind, ...parts] = key.split(":");
  const id = parts.join(":");
  if (kind !== "account" && kind !== "channel") return null;
  return id.length === (kind === "account" ? 32 : 64) && /^[0-9a-f]+$/u.test(id)
    ? { kind, id }
    : null;
}

// The native store returns an all-zero digest while the domain is incomplete.
function receiptDigest(bytes: number[]): string | null {
  if (
    !Array.isArray(bytes) ||
    bytes.length !== 32 ||
    !bytes.every((n) => Number.isInteger(n) && n >= 0 && n <= 255) ||
    !bytes.some((n) => n !== 0)
  )
    return null;
  return bytes.join(",");
}

/** Monotone exact reads. Remote application never becomes a local write. */
export function createLinkedReadReceiptSync(ports: ReceiptPorts) {
  let active = true;
  let enabled = false;
  let polling = false;
  let applyingPage = false;
  let pollDirty = false;
  let writing = false;
  let writeContinuation: ReturnType<typeof setTimeout> | undefined;
  let writeDirty = false;
  let after: AccountDocumentKey | null = null;
  let continuation: ReturnType<typeof setTimeout> | undefined;
  let completedDigest: string | null = null;
  let scanDigest: string | null = null;
  let drainedLedger: ReceptionLedger | undefined;
  // Keep a single immutable snapshot across yielded pages. Local reads made
  // since the scan started can publish before the remaining pages arrive.
  let scanLedger: ReceptionLedger | undefined;
  const known = new Map<string, Set<string>>();
  const current = () => active && ports.current();
  const applyPending = (pending: Map<string, string[]>) => {
    for (const [key, ids] of pending) {
      if (!current()) return;
      ports.apply(key, ids);
    }
  };
  const queueApplied = (
    pending: Map<string, string[]>,
    key: string,
    id: string,
  ) => {
    // A sibling observation can finish while the matching local mark is pending.
    let seen = known.get(key);
    if (!seen) {
      seen = new Set();
      known.set(key, seen);
    }
    if (seen.has(id)) return;
    seen.add(id);
    const ids = pending.get(key);
    if (ids) ids.push(id);
    else pending.set(key, [id]);
  };
  const flush = async () => {
    if (!current() || !enabled) return;
    if (writing) {
      writeDirty = true;
      return;
    }
    writing = true;
    writeDirty = false;
    if (writeContinuation !== undefined) clearTimeout(writeContinuation);
    writeContinuation = undefined;
    let exhausted = false;
    let failed = false;
    const pending = new Map<string, string[]>();
    try {
      const ledger = ports.ledger();
      if (ledger === drainedLedger) return;
      const deferred = scanLedger;
      let budget = 64;
      for (const [key, entries] of Object.entries(ledger)) {
        const target = conversation(key);
        if (!target) continue;
        for (const [id, entry] of Object.entries(entries)) {
          if (!current() || !enabled || !budget) return;
          if (
            !entry.seen ||
            entry.suppressed ||
            known.get(key)?.has(id) ||
            !validAccountSeenIdentity(id)
          )
            continue;
          const prior = deferred?.[key]?.[id];
          if (prior?.seen && !prior.suppressed) continue;
          await ports.mark(target, id);
          if (!current()) return;
          queueApplied(pending, key, id);
          if (--budget === 0) {
            exhausted = true;
            return;
          }
        }
      }
      // Only a complete pass counts. A missed notification still changes the
      // snapshot identity, and a failed or budget-limited pass must retry.
      if (current() && enabled && !writeDirty && !deferred)
        drainedLedger = ledger;
    } catch {
      failed = true;
      /* Retain local seen evidence for the next policy-enabled retry. */
    } finally {
      try {
        applyPending(pending);
      } finally {
        writing = false;
      }
      if (!failed && (exhausted || writeDirty) && current() && enabled)
        writeContinuation = setTimeout(() => void flush(), 0);
    }
  };
  const unsubscribe = ports.subscribe(() => {
    drainedLedger = undefined;
    // Import replaces the ledger synchronously. The current scan will
    // reconcile it once later pages have had a chance to cover those IDs.
    // A local edit during an awaited read still publishes immediately.
    if (!applyingPage) void flush();
  });
  const poll = async (
    readPolicy = () => readWithDeadline(ports.policy),
    recovery = false,
  ) => {
    if (!current()) return;
    if (polling) {
      pollDirty = true;
      return;
    }
    polling = true;
    pollDirty = false;
    if (continuation !== undefined) clearTimeout(continuation);
    continuation = undefined;
    let more = false;
    // A continuation may fail before applying any page of its own.
    let reconcile = after !== null;
    try {
      enabled = false;
      const policy = await readPolicy();
      if (!current()) return;
      enabled = policy.history;
      if (!enabled) {
        drainedLedger = undefined;
        completedDigest = scanDigest = null;
        after = null;
        return;
      }
      scanLedger ??= ports.ledger();
      // A low-frequency repair must not make each already-available page wait
      // another five minutes. Drain bounded batches and yield between them.
      for (let budget = 0; budget < 8; budget++) {
        const cursor = after;
        // A single item carries the same domain digest. On a miss it is
        // already the first result, so continue at its cursor with full pages.
        const probe = recovery && cursor === null && completedDigest !== null;
        const page = await readWithDeadline(() =>
          probe ? ports.list(cursor, 1) : ports.list(cursor),
        );
        if (!current() || !enabled) return;
        const digest = receiptDigest(page.digest);
        if (cursor === null) {
          // A hit skips the rest of this scan, never the independent local flush.
          if (digest !== null && digest === completedDigest) break;
          completedDigest = null;
          scanDigest = digest;
        } else if (digest !== scanDigest) {
          scanDigest = null;
        }
        const pending = new Map<string, string[]>();
        for (const meta of page.items) {
          if (meta.key.kind !== "read_receipt" || meta.tombstone) continue;
          const { conversation, message_id } = meta.key;
          const key = `${conversation.kind}:${conversation.id}`;
          queueApplied(pending, key, message_id);
        }
        if (pending.size) {
          reconcile = true;
          applyingPage = true;
          try {
            applyPending(pending);
          } finally {
            applyingPage = false;
          }
        }
        if (
          page.next !== null &&
          JSON.stringify(page.next) === JSON.stringify(cursor)
        )
          throw new Error("Receipt cursor did not advance");
        after = page.next;
        if (after === null) {
          completedDigest = scanDigest;
          scanDigest = null;
          break;
        }
      }
      more = after !== null;
      // A successful empty scan or digest hit must also drain local work.
      reconcile = true;
    } catch {
      completedDigest = scanDigest = null;
      /* A later invalidation or bounded recovery retries the retained cursor. */
    } finally {
      // Yielding to the next batch is not the end of the scan. Release
      // existing work on completion or a failed read, subject to policy.
      if (!more) {
        scanLedger = undefined;
        if (reconcile) void flush();
      }
      polling = false;
      if ((more || pollDirty) && current())
        continuation = setTimeout(() => void poll(), 0);
    }
  };
  return {
    poll,
    stop: () => {
      active = false;
      enabled = false;
      drainedLedger = scanLedger = undefined;
      if (continuation !== undefined) clearTimeout(continuation);
      if (writeContinuation !== undefined) clearTimeout(writeContinuation);
      unsubscribe();
    },
  };
}

export function startLinkedReadReceipts(owner: string): () => void {
  const lease = captureRuntimeOwner();
  const accountId = useChat.getState().myAccountId;
  const current = () =>
    lease.owner === owner &&
    lease.current() &&
    useChat.getState().ready &&
    useChat.getState().myAccountId === accountId &&
    Boolean(accountId);
  const sync = createLinkedReadReceiptSync({
    current,
    ledger: () => useChat.getState().ledger,
    subscribe: (changed) =>
      useChat.subscribe((state, previous) => {
        if (state.ledger !== previous.ledger) changed();
      }),
    apply: (key, ids) => {
      if (current())
        useChat.getState().applyAccountReadReceipts(owner, accountId, key, ids);
    },
    policy: () => chat.getDeviceSyncPolicy(owner),
    list: (after, limit) =>
      accountDocuments.list(owner, accountId, "read_receipt", after, limit),
    mark: (conversation, id) =>
      accountDocuments.markSeen(owner, accountId, conversation, id),
  });
  const observe = (trigger: LinkedPolicyTrigger) =>
    sync.poll(
      () => readLinkedSyncPolicy(owner, accountId!, trigger),
      trigger === "recovery",
    );
  const stopRecovery = startRecoveryRefresh(() => void observe("recovery"));
  const unsubscribe = subscribeSyncInvalidation((change) => {
    if (
      change.owner === owner &&
      (change.scope === "read_receipts" || isDocumentInvalidation(change))
    )
      void observe(change);
  });
  void sync.poll();
  return () => {
    stopRecovery();
    unsubscribe();
    sync.stop();
  };
}
