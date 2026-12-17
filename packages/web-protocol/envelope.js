// The federated RelayMailbox wire profile in mesh-talk-protocol/src/mailbox.
// Only the fixed outer headers are inspected by a post office.
export const text = (value) => new TextEncoder().encode(value);
export const hex = (data) =>
  Array.from(data, (b) => b.toString(16).padStart(2, "0")).join("");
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
export function bytes(value, length) {
  if (
    typeof value !== "string" ||
    value.length !== length * 2 ||
    !/^[a-f0-9]+$/.test(value)
  )
    throw new Error("Invalid hex");
  return Uint8Array.from(value.match(/../g), (pair) => parseInt(pair, 16));
}
export function join(...parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}
export const digest = async (data) =>
  new Uint8Array(await crypto.subtle.digest("SHA-256", data));
export async function verify(publicKey, signature, message) {
  const key = await crypto.subtle.importKey(
    "raw",
    publicKey,
    "Ed25519",
    false,
    ["verify"],
  );
  return crypto.subtle.verify("Ed25519", key, signature, message);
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

export const buckets = Object.freeze([512, 2048, 8192, 32768, 57344, 61440]);
const eventDomain = text("mesh-talk-event-v1");

export function u64(value) {
  const bytes = new Uint8Array(8);
  new DataView(bytes.buffer).setBigUint64(0, BigInt(value), true);
  return bytes;
}

export async function signEvent(fields, key) {
  const id = await digest(join(eventDomain, fields));
  const signature = new Uint8Array(
    await crypto.subtle.sign("Ed25519", key, join(eventDomain, id)),
  );
  return join(id, fields, u64(signature.length), signature);
}

// The caller validates the event kind, lengths and expected author first.
export async function verifyEvent(id, fields, author, signature) {
  return (
    signature.length === 64 &&
    hex(await digest(join(eventDomain, fields))) === hex(id) &&
    verify(author, signature, join(eventDomain, id))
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
