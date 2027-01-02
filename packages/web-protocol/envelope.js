// The federated RelayMailbox wire profile in mesh-talk-protocol/src/mailbox.
// Only the fixed outer headers are inspected by a post office.
export * from "./event.js";
import { buckets, hex, join, quietHeader, text, verify, verifyEvent } from "./event.js";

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
    view.getBigUint64(104, true) !== 0n ||
    (view.getBigUint64(112, true) !== 0n &&
      (hex(data.subarray(112, 120)) !== hex(quietHeader) ||
        (mailbox.startsWith("4d54463353687274") && mailbox.slice(16, 22) === "000000"))) ||
    data.subarray(120, 132).some((b) => b !== 0) ||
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


// Independent reference for the Node interoperability fixture. The published
// PWA loads wasm-envelope.js and uses the Foundation implementation.
export async function ratchetProfile() {
  return {
    maxGap: 1000,
    maxSkipped: 2000,
    header(key, previous, number) {
      if (key.length !== 32) return undefined;
      const header = new Uint8Array(40);
      header.set(key);
      const view = new DataView(header.buffer);
      view.setUint32(32, previous, true);
      view.setUint32(36, number, true);
      return header;
    },
    counters(header) {
      if (header.length !== 40) return undefined;
      const view = new DataView(header.buffer, header.byteOffset, header.byteLength);
      return Uint32Array.of(view.getUint32(32, true), view.getUint32(36, true));
    },
  };
}
