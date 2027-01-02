// The PWA signs locally and uses the shared Rust verifier.
export * from "./event.js";
import { bytes } from "./event.js";
import init, {
  verify_participant, participant_reference, verify_availability_grant, verify_availability_lease, availability_reference, notes_writer,
  ratchet_header,
  ratchet_counters,
  ratchet_max_gap,
  ratchet_skipped_capacity,
  verify_envelope,
  verify_certificate,
  verify_custody_signature,
  office_request_text,
  custody_text,
  reuse_public_receipt,
  outbox_route_allowed,
  outbox_retry_action,
  outbox_recovery_paused,
  RetryAction,
  browser_mail_page_max_rows,
  browser_mail_page_allows,
} from "./mesh_talk_protocol.js";

let ready;
function initialized() {
  return (ready ??= init().catch((error) => {
    ready = undefined;
    throw error;
  }));
}

// On first use, share the same WASM instance as envelope verification.
// Private keys and the durable ratchet checkpoint stay in the client.
let profile;
export async function ratchetProfile() {
  await initialized();
  return (profile ??= Object.freeze({
    maxGap: ratchet_max_gap(),
    maxSkipped: ratchet_skipped_capacity(),
    header: ratchet_header,
    counters: ratchet_counters,
  }));
}

// Load before opening IndexedDB transactions. Rechecks against the latest
// stored row must not yield to network or WASM initialization.
const outbox = Object.freeze({
  canSubmit(row, office, transfer = false) {
    if (!["office", "desktop"].includes(row.route) || (row.custody && !row.custody.office)) return false;
    const alternate = row.route === "office" && !!office && office.key !== row.officeKey &&
      !transfer && !row.custody && !row.desktop && !row.recoveryOffice && !row.requiresRetry &&
      Array.isArray(row.officeSet) && row.officeSet.includes(row.officeKey) &&
      row.officeSet.includes(office.key);
    return outbox_route_allowed(
      alternate ? "office-set" : row.route,
      row.officeKey ?? "",
      row.custody?.office ?? "",
      row.fallbackKey ?? "",
      alternate || (!!office && Array.isArray(row.alternates) && row.alternates.includes(office.key)),
      office ? office.key ?? "" : undefined,
      transfer,
    );
  },
  retryAction(live, transfer, paused, recovery, explicit) {
    return RetryAction[outbox_retry_action(live, transfer, paused, recovery, explicit)];
  },
  recoveryPaused(temporary, failures) {
    return !Number.isInteger(failures) || failures < 0 || failures > 0xffffffff || outbox_recovery_paused(temporary, failures);
  },
});
export async function outboxPolicy() {
  await initialized();
  return outbox;
}

export async function officeRequestText(
  action,
  account,
  device,
  mailbox,
  nonce,
  payload,
) {
  await initialized();
  return office_request_text(action, account, device, mailbox, nonce, payload);
}

export async function custodyText(account, mailbox, id, cursor, expires) {
  await initialized();
  return custody_text(account, mailbox, id, String(cursor), String(expires));
}

export async function verifyCustodySignature(
  office,
  signature,
  account,
  mailbox,
  id,
  cursor,
  expires,
) {
  if (!Number.isSafeInteger(cursor) || !Number.isSafeInteger(expires))
    return false;
  await initialized();
  return verify_custody_signature(
    office,
    signature,
    account,
    mailbox,
    id,
    BigInt(cursor),
    BigInt(expires),
  );
}

export async function verifyCertificate(account, device, signature) {
  if (account.length !== 32 || device.length !== 32 || signature.length !== 64)
    return false;
  await initialized();
  return verify_certificate(account, device, signature);
}

export async function verifyEnvelope(data, mailbox) {
  if (data.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
    return false;
  await initialized();
  return verify_envelope(data, bytes(mailbox, 32));
}

export async function receiptIsLive(now, expires) {
  await initialized();
  return reuse_public_receipt(BigInt(now), BigInt(expires));
}

export async function mailPageFits(items) {
  await initialized();
  if (items.length > browser_mail_page_max_rows()) return false;
  let bytes = 0;
  for (const [index, item] of items.entries()) {
    const wire = item?.event;
    if (typeof wire !== "string" || wire.length % 2) return false;
    const size = wire.length / 2;
    if (!browser_mail_page_allows(index, bytes, size)) return false;
    bytes += size;
  }
  return true;
}

export async function availabilityChecks() {
  await initialized();
  return {
    notesWriter: notes_writer,
    participant: verify_participant,
    participantReference: participant_reference,
    grant: verify_availability_grant,
    lease: verify_availability_lease,
    reference: availability_reference,
  };
}
