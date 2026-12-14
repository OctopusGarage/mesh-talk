// Legacy sealed-box automatic delivery confirmations shared with the native node.
import { join, unhex, hex, utf8 } from "./wire.js";
import {
  u64,
  vec,
  reader,
  parseSignedMessage,
  signedMessage,
} from "./message.js";
const domain = utf8("mesh-talk-dm-delivery-v1");
const frame = join(domain, Uint8Array.of(1), new Uint8Array(15));
const raw = async (k) =>
  new Uint8Array(await crypto.subtle.exportKey("raw", k.publicKey));
async function dh(secret, pub) {
  const key = await crypto.subtle.importKey("raw", pub, "X25519", false, []);
  return new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X25519", public: key },
      secret,
      256,
    ),
  );
}
async function crypt(
  mode,
  staticSecret,
  oneTime,
  sender,
  recipient,
  eph,
  data,
) {
  const material = await crypto.subtle.importKey(
    "raw",
    join(staticSecret, oneTime),
    "HKDF",
    false,
    ["deriveBits"],
  );
  staticSecret.fill(0);
  oneTime.fill(0);
  const bits = new Uint8Array(
    await crypto.subtle.deriveBits(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: new Uint8Array(0),
        info: join(utf8("mesh-talk-dm-v1"), sender, recipient, eph),
      },
      material,
      352,
    ),
  );
  const key = await crypto.subtle.importKey(
    "raw",
    bits.subarray(0, 32),
    "AES-GCM",
    false,
    [mode],
  );
  try {
    return new Uint8Array(
      await crypto.subtle[mode](
        { name: "AES-GCM", iv: bits.subarray(32) },
        key,
        data,
      ),
    );
  } finally {
    bits.fill(0);
  }
}
async function receiptScope(a, b) {
  return new Uint8Array(
    await crypto.subtle.digest(
      "SHA-256",
      join(domain, ...(hex(a) < hex(b) ? [a, b] : [b, a])),
    ),
  );
}
export async function makeReceipt(device, peer, account, reply, chain) {
  const ed = await raw(device.signing),
    x = await raw(device.exchange);
  const otherEd = Uint8Array.from(peer.public.ed25519_pub),
    otherX = Uint8Array.from(peer.public.x25519_pub);
  const clock = Date.now();
  const payload = join(
    Uint8Array.of(1),
    domain,
    new Uint8Array(4),
    reply.conversation,
    unhex(reply.eventId, 32),
    unhex(reply.logicalId, 32),
    u64(reply.clock),
    otherEd,
    otherX,
    ed,
    x,
    vec(utf8(peer.account)),
    vec(utf8(account)),
    u64(clock),
  );
  const ephemeral = await crypto.subtle.generateKey("X25519", false, [
      "deriveBits",
    ]),
    eph = await raw(ephemeral);
  const encrypted = await crypt(
    "encrypt",
    await dh(device.exchange.privateKey, otherX),
    await dh(ephemeral.privateKey, otherX),
    x,
    otherX,
    eph,
    payload,
  );
  return signedMessage(
    device,
    ed,
    await receiptScope(ed, otherEd),
    join(frame, eph, vec(encrypted)),
    chain,
    clock,
  );
}
export async function openReceipt(device, peer, account, inner) {
  const ed = await raw(device.signing),
    otherEd = Uint8Array.from(peer.public.ed25519_pub);
  if (hex(inner.subarray(32, 64)) !== hex(await receiptScope(ed, otherEd)))
    return null;
  const ev = await parseSignedMessage(inner, peer),
    r = reader(ev.ciphertext);
  if (hex(r.take(40)) !== hex(frame)) throw Error("Invalid delivery control");
  const eph = r.take(32),
    ciphertext = r.vec();
  r.finish();
  const x = await raw(device.exchange),
    otherX = Uint8Array.from(peer.public.x25519_pub);
  const p = reader(
    await crypt(
      "decrypt",
      await dh(device.exchange.privateKey, otherX),
      await dh(device.exchange.privateKey, eph),
      otherX,
      x,
      eph,
      ciphertext,
    ),
  );
  if (
    hex(p.take(29)) !== hex(join(Uint8Array.of(1), domain, new Uint8Array(4)))
  )
    throw Error("Invalid receipt payload");
  const conv = hex(p.take(32)),
    eventId = hex(p.take(32)),
    logicalId = hex(p.take(32)),
    clock = p.number();
  if (
    hex(p.take(128)) !== hex(join(ed, x, otherEd, otherX)) ||
    hex(p.vec()) !== hex(utf8(account)) ||
    hex(p.vec()) !== hex(utf8(peer.account)) ||
    p.number() !== ev.clock
  )
    throw Error("Invalid receipt binding");
  p.finish();
  return { conv, eventId, logicalId, clock };
}

// Reuse the native control envelope for paired-device RPCs. Domain separation
// keeps commands distinct from receipt payloads, even with the same key pair.
export async function sealCommand(device, source, data) {
  const other = Uint8Array.from(source.x25519_pub);
  const ephemeral = await crypto.subtle.generateKey("X25519", false, [
    "deriveBits",
  ]);
  const eph = await raw(ephemeral);
  return join(
    eph,
    vec(
      await crypt(
        "encrypt",
        await dh(device.exchange.privateKey, other),
        await dh(ephemeral.privateKey, other),
        await raw(device.exchange),
        other,
        eph,
        data,
      ),
    ),
  );
}
export async function openCommand(device, source, data) {
  const r = reader(data),
    eph = r.take(32),
    ciphertext = r.vec();
  r.finish();
  const other = Uint8Array.from(source.x25519_pub);
  return crypt(
    "decrypt",
    await dh(device.exchange.privateKey, other),
    await dh(device.exchange.privateKey, eph),
    other,
    await raw(device.exchange),
    eph,
    ciphertext,
  );
}
