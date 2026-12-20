// The federated RelayMailbox wire profile in mesh-talk-protocol/src/mailbox.
// Only the fixed outer headers are inspected by a post office.
export * from "./event.js";
import { buckets, hex, join, text, verify, verifyEvent } from "./event.js";

// These preimages must match mesh_talk_protocol::mailbox::browser.
// Callers validate the fields and decide whether the request is authorized.
export function officeRequestText(
  action,
  account,
  device,
  mailbox,
  nonce,
  payload,
) {
  return [
    "mesh-talk-public-office-v1",
    action,
    account,
    device,
    mailbox,
    nonce,
    payload,
  ].join("\n");
}
export function custodyText(account, mailbox, id, cursor, expires) {
  return [
    "mesh-talk-public-office-custody-v1",
    account,
    mailbox,
    id,
    cursor,
    expires,
  ].join("\n");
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
  // Independent reference for the Node and browser conformance fixtures.
  if (cursor <= 0 || expires <= 0 || office.length !== 32 || signature.length !== 64)
    return false;
  return verify(
    office,
    signature,
    text(custodyText(account, mailbox, id, cursor, expires)),
  );
}

export function verifyCertificate(account, device, signature) {
  if (account.length !== 32 || device.length !== 32 || signature.length !== 64)
    return false;
  return verify(
    account,
    signature,
    join(text("mesh-talk-device-cert-v1"), account, device),
  );
}

export async function verifyEnvelope(data, mailbox) {
  const size = data.length;
  // id, mailbox, author, sequence, empty parents, lamport, clock, kind,
  // ciphertext length, nonce + padded encrypted body, and signature vector.
  const bodyStart = 140;
  const bodyBytes = size - bodyStart - 72;
  if (
    !buckets.includes(bodyBytes - 28) ||
    hex(data.subarray(32, 64)) !== mailbox ||
    !mailbox.startsWith("4d544633")
  )
    return false;
  const view = new DataView(data.buffer, data.byteOffset, size);
  if (
    view.getBigUint64(96, true) !== view.getBigUint64(bodyStart, true) ||
    data.subarray(104, 132).some((b) => b !== 0) ||
    view.getBigUint64(132, true) !== BigInt(bodyBytes) ||
    view.getBigUint64(size - 72, true) !== 64n
  )
    return false;
  return verifyEvent(
    data.subarray(0, 32),
    data.subarray(32, size - 72),
    data.subarray(64, 96),
    data.subarray(size - 64),
  );
}

// Independent reference for the Node and browser conformance fixtures.
export function receiptIsLive(now, expires) {
  return expires > now;
}

export function mailPageFits(items) {
  return (
    items.length <= 8 &&
    items.every(
      (item) => typeof item?.event === "string" && item.event.length % 2 === 0,
    ) &&
    items.reduce((sum, item) => sum + item.event.length, 0) <= 2 * 64 * 1024
  );
}
