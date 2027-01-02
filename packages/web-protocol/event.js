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

export const buckets = Object.freeze([512, 2048, 8192, 32768, 57344, 61440]);
// Signed MTF3 envelope disposition. The other fixed outer fields remain zero.
export const quietHeader = join(text("MTQ1"), new Uint8Array(4));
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
