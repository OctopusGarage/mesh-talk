// The federated RelayMailbox wire profile in mesh-talk-protocol/src/mailbox.
// Only the fixed outer headers are inspected by a post office.
export const text = (value) => new TextEncoder().encode(value);
export const hex = (data) =>
  Array.from(data, (b) => b.toString(16).padStart(2, "0")).join("");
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

export async function verifyEnvelope(data, mailbox) {
  const size = data.length;
  // id, mailbox, author, sequence, empty parents, lamport, clock, kind,
  // ciphertext length, nonce + padded encrypted body, and signature vector.
  const bodyStart = 140;
  const bodyBytes = size - bodyStart - 72;
  if (
    ![512, 2048, 8192, 32768, 57344, 61440].includes(bodyBytes - 28) ||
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
  const domain = text("mesh-talk-event-v1"),
    id = data.subarray(0, 32);
  return (
    hex(await digest(join(domain, data.subarray(32, size - 72)))) === hex(id) &&
    (await verify(
      data.subarray(64, 96),
      data.subarray(size - 64),
      join(domain, id),
    ))
  );
}
