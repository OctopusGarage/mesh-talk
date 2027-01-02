// Federated RelayMailbox v3. Only the two endpoint devices derive this key set.
import { hex, join, unhex, utf8 } from "./wire.js";
import { buckets, quietHeader, signEvent, u64, verifyEnvelope } from "./envelope.js";

async function expand(secret, salt, info, length) {
  const key = await crypto.subtle.importKey("raw", secret, "HKDF", false, [
    "deriveBits",
  ]);
  return new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt, info: utf8(info) },
      key,
      length * 8,
    ),
  );
}
async function mailboxMaterial(device, peer, length) {
  const publicRaw = async (pair) =>
    new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  const own = join(
    await publicRaw(device.exchange),
    await publicRaw(device.signing),
  );
  const remote = join(
    Uint8Array.from(peer.public.x25519_pub),
    Uint8Array.from(peer.public.ed25519_pub),
  );
  if (hex(own) === hex(remote)) throw Error("Choose a different peer");
  const pair = hex(own) < hex(remote) ? [own, remote] : [remote, own];
  const x = await crypto.subtle.importKey(
    "raw",
    remote.subarray(0, 32),
    "X25519",
    false,
    [],
  );
  const shared = new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X25519", public: x },
      device.exchange.privateKey,
      256,
    ),
  );
  try {
    return await expand(
      shared,
      join(utf8("mesh-talk-post-office-opaque-v3"), ...pair),
      "mailbox-keys",
      length,
    );
  } finally {
    shared.fill(0);
  }
}
function mailboxId(material) {
  const id = material.slice(0, 32);
  id.set(utf8("MTF3"));
  return id;
}
// Watch registration needs only the public identifier, never a mail signer.
export async function federatedMailboxId(device, peer) {
  return mailboxId(await mailboxMaterial(device, peer, 32));
}
export async function federatedMailbox(device, peer) {
  const material = await mailboxMaterial(device, peer, 160);
  try {
    const id = mailboxId(material);
    const aes = await crypto.subtle.importKey(
      "raw",
      material.subarray(32, 64),
      "AES-GCM",
      false,
      ["encrypt", "decrypt"],
    );
    const nonceKey = material.slice(64, 96);
    const pkcs8 = join(
      unhex("302e020100300506032b657004220420", 16),
      material.subarray(96, 128),
    );
    // The SDK derives this mailbox-specific signer from DH. The phone's
    // permanent device signing and exchange private keys stay non-extractable.
    const signer = await crypto.subtle.importKey(
      "pkcs8",
      pkcs8,
      "Ed25519",
      true,
      ["sign"],
    );
    pkcs8.fill(0);
    const jwk = await crypto.subtle.exportKey("jwk", signer);
    const author = Uint8Array.from(
      atob(jwk.x.replace(/-/g, "+").replace(/_/g, "/")),
      (c) => c.charCodeAt(0),
    );
    return { id, author, aes, nonceKey, signer };
  } finally {
    material.fill(0);
  }
}
// MTDE1 logical ids are private, application-level random ids. New authors
// request silent delivery control without changing the old MTDE1 decoder.
const request = utf8("MTQuiet1");
// A native unlimited-recall agreement owns bytes 0..16. Its request
// follows the entire grant, leaving 12 independent random bytes.
const grantedRequest = hex(utf8("MTG1"));
export function newMessageId() {
  return join(request, crypto.getRandomValues(new Uint8Array(24)));
}
export const deliveryFrame = (quiet) =>
  join(utf8("mesh-talk-dm-delivery-v1"), Uint8Array.of(1, +quiet), new Uint8Array(14));
export const requestsQuiet = (id) =>
  id.length === 64 && (id.startsWith(hex(request)) || id.startsWith(grantedRequest, 32));
const quietFrame = deliveryFrame(true);

// Read the signed inner event's fixed-int parent count, then its control
// frame. Retried or relayed receipts need no separately persisted hint.
function quietControl(event) {
  if (event.length < 140 + 40 + 72) return false;
  const view = new DataView(event.buffer, event.byteOffset, event.length);
  const parents = view.getBigUint64(104, true);
  if (parents > 1024n) return false;
  const start = 140 + 32 * Number(parents);
  return start + 40 + 72 <= event.length &&
    view.getUint32(start - 12, true) === 0 &&
    view.getBigUint64(start - 8, true) === BigInt(event.length - start - 72) &&
    quietFrame.every((b, i) => event[start + i] === b);
}

export async function wrapMail(box, event) {
  const bucket = buckets.find((size) => size >= event.length + 4);
  if (!bucket) throw Error("Message too large for post-office custody");
  const plain = new Uint8Array(bucket);
  new DataView(plain.buffer).setUint32(0, event.length, true);
  plain.set(event, 4);
  const iv = await expand(
    event.subarray(0, 32),
    box.nonceKey,
    "event-nonce",
    12,
  );
  const encrypted = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv, additionalData: box.id },
    box.aes,
    plain,
  );
  const body = join(iv, new Uint8Array(encrypted));
  const fields = join(
    box.id,
    box.author,
    iv.subarray(0, 8),
    u64(0),
    quietControl(event) ? quietHeader : u64(0),
    new Uint8Array(12),
    u64(body.length),
    body,
  );
  return signEvent(fields, box.signer);
}

export async function openMail(box, event) {
  if (
    hex(event.subarray(64, 96)) !== hex(box.author) ||
    !(await verifyEnvelope(event, hex(box.id)))
  )
    throw Error("Invalid custody envelope");
  const end = event.length - 72;
  const iv = event.subarray(140, 152);
  const plain = new Uint8Array(
    await crypto.subtle.decrypt(
      { name: "AES-GCM", iv, additionalData: box.id },
      box.aes,
      event.subarray(152, end),
    ),
  );
  const size = new DataView(plain.buffer).getUint32(0, true);
  if (
    size < 32 ||
    size + 4 > plain.length ||
    plain.subarray(size + 4).some((b) => b !== 0)
  )
    throw Error("Invalid mailbox padding");
  const inner = plain.slice(4, size + 4);
  if (
    hex(
      await expand(inner.subarray(0, 32), box.nonceKey, "event-nonce", 12),
    ) !== hex(iv)
  )
    throw Error("Invalid mailbox nonce");
  if (quietControl(inner) !== (event[112] !== 0))
    throw Error("Invalid mailbox disposition");
  return inner;
}
