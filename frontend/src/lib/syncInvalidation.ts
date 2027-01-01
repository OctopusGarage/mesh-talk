import { obs } from "./api/diagnostics";
import type { createRosterObservation } from "./rosterObservation";
import type { RosterObservation } from "./types";
export type RosterTicket = ReturnType<
  typeof createRosterObservation<RosterObservation>
>;
/** Local fan-out after the chat owner validates a native invalidation. */
export type SyncInvalidation = {
  owner: string;
  origin?: "favorites-store";
  rosterObservation?: RosterTicket;
  scope?: "documents" | "sync_status" | "read_receipts";
  kind:
    | "state"
    | "roster"
    | "delivery"
    | "files"
    | "archive"
    | "archive_receipts"
    | "contacts"
    | "account_profile";
};
const listeners = new Set<(change: SyncInvalidation) => void>();
export function subscribeSyncInvalidation(
  listener: (change: SyncInvalidation) => void,
) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
/** Qualified status and receipt scopes exclude generic saved-data readers. Legacy, unknown
 * and missing scopes retain conservative document/preference recovery. */
export function isDocumentInvalidation(change: SyncInvalidation): boolean {
  return (
    change.kind === "state" &&
    change.scope !== "sync_status" &&
    change.scope !== "read_receipts"
  );
}

export function isDeviceSyncInvalidation(
  change: SyncInvalidation,
  owner: string,
) {
  return (
    change.owner === owner &&
    change.kind === "state" &&
    (change.scope == null || change.scope === "sync_status")
  );
}

/** One lifecycle-owned subscription for saved documents and preferences. */
export function subscribeDocumentInvalidation(
  owner: string,
  refresh: (change: SyncInvalidation) => void,
) {
  return subscribeSyncInvalidation((change) => {
    if (change.owner === owner && isDocumentInvalidation(change))
      refresh(change);
  });
}

// One native report per WebView. After an IPC failure, another listener failure
// can retry after a minute without scheduling work while the app is idle.
let nextFailureReportAt = 0;
function reportListenerFailure() {
  if (performance.now() < nextFailureReportAt) return;
  nextFailureReportAt = Infinity;
  console.error("Sync invalidation listener failed");
  void obs.reportSyncListenerFailure().catch(() => {
    nextFailureReportAt = performance.now() + 60_000;
  });
}

export function notifySyncInvalidation(change: SyncInvalidation) {
  for (const listener of listeners) {
    try {
      listener(change);
    } catch {
      reportListenerFailure();
    }
  }
}

let pushOwner: string | null = null;
export function setPushStateSupport(owner: string | null) {
  pushOwner = owner;
}
export function supportsPushState(owner?: string | null) {
  return pushOwner !== null && (owner === undefined || pushOwner === owner);
}
