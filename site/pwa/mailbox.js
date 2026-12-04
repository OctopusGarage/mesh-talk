// Federated RelayMailbox v3. Only the two endpoint devices derive this key set.
import { hex, join, unhex, utf8, verify } from "./wire.js";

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
const hash = async (bytes) =>
  new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
const domain = utf8("mesh-talk-event-v1");
const buckets = [512, 2048, 8192, 32768, 57344, 61440];
const sizeWord = (n) => {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(n), true);
  return out;
};

export async function federatedMailbox(device, peer) {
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
  const material = await expand(
    shared,
    join(utf8("mesh-talk-post-office-opaque-v3"), ...pair),
    "mailbox-keys",
    160,
  );
  shared.fill(0);
  try {
    const id = material.slice(0, 32);
    id.set(utf8("MTF3"));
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
    new Uint8Array(28),
    sizeWord(body.length),
    body,
  );
  const id = await hash(join(domain, fields));
  const sig = await crypto.subtle.sign("Ed25519", box.signer, join(domain, id));
  return join(id, fields, sizeWord(64), new Uint8Array(sig));
}
export async function openMail(box, event) {
  const end = event.length - 72,
    bodySize = end - 140;
  if (!buckets.includes(bodySize - 28))
    throw Error("Invalid custody envelope size");
  const v = new DataView(event.buffer, event.byteOffset, event.byteLength);
  const id = event.subarray(0, 32),
    iv = event.subarray(140, 152);
  if (
    hex(event.subarray(32, 64)) !== hex(box.id) ||
    hex(event.subarray(64, 96)) !== hex(box.author) ||
    v.getBigUint64(96, true) !== v.getBigUint64(140, true) ||
    event.subarray(104, 132).some((b) => b !== 0) ||
    v.getBigUint64(132, true) !== BigInt(bodySize) ||
    v.getBigUint64(end, true) !== 64n ||
    hex(await hash(join(domain, event.subarray(32, end)))) !== hex(id) ||
    !(await verify(box.author, event.subarray(end + 8), join(domain, id)))
  )
    throw Error("Invalid custody envelope");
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
  return inner;
}
