// Native MTDE1 direct messages use bincode fixint framing.
import { newMessageId } from "./mailbox.js";
import { utf8, join, unhex, hex, fingerprint } from "./wire.js";
import { openRatchet, sealRatchet, startRatchet } from "./ratchet.ts";
import type { Ratchet } from "./ratchet.ts";
import type { Bytes, ExchangePair } from "./wire.js";
import type { PublicDevice } from "./device.js";

export interface DeviceKeys {
  signing: CryptoKeyPair;
  exchange: ExchangePair;
}
export interface Peer {
  account: string;
  public: PublicDevice;
}
export interface Chain {
  seq: number;
  lamport: number;
  parent?: string;
}
interface Retry {
  logicalId: string;
  clock: number;
}

import { u64, signEvent, verifyEvent } from "./envelope.js";
export { u64 };
export const vec = (bytes: Bytes) => join(u64(bytes.length), bytes);
const digest = async (...parts: Bytes[]) =>
  new Uint8Array(await crypto.subtle.digest("SHA-256", join(...parts)));

export async function prepareText(
  device: DeviceKeys,
  peer: Peer,
  session: Ratchet,
  senderAccount: string,
  text: string,
  chain: Chain | null | undefined,
  retry?: Retry | null,
) {
  if (
    !/^[a-f0-9]{32}$/.test(senderAccount) ||
    !/^[a-f0-9]{32}$/.test(peer.account)
  )
    throw Error("Invalid account");
  const content = utf8(text);
  if (!content.length || content.length > 8192)
    throw Error("Message must contain 1–8192 UTF-8 bytes");
  const id = retry
    ? unhex(retry.logicalId, 32)
    : newMessageId();
  const body = join(utf8("MTB1"), vec(content), Uint8Array.of(0));
  const envelope = join(
    utf8("MTDE1"),
    vec(utf8(senderAccount)),
    vec(utf8(peer.account)),
    id,
    vec(body),
  );
  const sealed = await sealRatchet(session, envelope);
  const author = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const other = Uint8Array.from(peer.public.ed25519_pub);
  const pair = hex(author) <= hex(other) ? [author, other] : [other, author];
  const conv = await digest(utf8("mesh-talk-dm-conversation-v1"), ...pair);
  const event = await signedMessage(
    device,
    author,
    conv,
    sealed.wire,
    chain,
    retry?.clock ?? Date.now(),
  );
  return { ...event, state: sealed.state, logicalId: hex(id) };
}

export async function signedMessage(
  device: DeviceKeys,
  author: Bytes,
  conv: Bytes,
  ciphertext: Bytes,
  chain: Chain | null | undefined,
  clock: number,
) {
  const seq = chain?.seq ?? 1,
    lamport = chain?.lamport ?? 1;
  if (
    ![seq, lamport].every(
      (v) => Number.isSafeInteger(v) && v > 0 && v < Number.MAX_SAFE_INTEGER,
    )
  )
    throw Error("Invalid event counter");
  const parents = chain?.parent ? [unhex(chain.parent, 32)] : [];
  const fields = join(
    conv,
    author,
    u64(seq),
    u64(parents.length),
    ...parents,
    u64(lamport),
    u64(clock),
    new Uint8Array(4),
    vec(ciphertext),
  );
  const event = await signEvent(fields, device.signing.privateKey);
  const eventId = hex(event.subarray(0, 32));
  return {
    event,
    clock,
    eventId,
    next: { parent: eventId, seq: seq + 1, lamport: lamport + 1 },
  };
}

export function reader(data: Bytes) {
  let offset = 0;
  const take = (length: number) => {
    if (
      !Number.isSafeInteger(length) ||
      length < 0 ||
      length > data.length - offset
    )
      throw Error("Invalid message length");
    const start = offset;
    offset += length;
    return data.subarray(start, offset);
  };
  const number = () => {
    const word = take(8);
    const value = Number(
      new DataView(word.buffer, word.byteOffset, 8).getBigUint64(0, true),
    );
    if (!Number.isSafeInteger(value)) throw Error("Invalid message counter");
    return value;
  };
  return {
    take,
    number,
    vec: () => take(number()),
    offset: () => offset,
    finish: () => {
      if (offset !== data.length) throw Error("Trailing message bytes");
    },
  };
}
const decodeText = (bytes: Bytes) =>
  new TextDecoder("utf-8", { fatal: true }).decode(bytes);

function replyText(bytes: Bytes) {
  // Only known ordinary bodies have a text projection. In particular, never
  // unwrap a protected or expiring message as an ordinary text fallback.
  const unsupported = "Unsupported message type";
  if (bytes.length < 4) return unsupported;
  const body = reader(bytes);
  const magic = String.fromCharCode(...body.take(4));
  const sticker = magic === "MTB2";
  if (sticker) {
    if (bytes.length < 5 || body.take(1)[0] !== 1) return unsupported;
  } else if (magic !== "MTB1") return unsupported;

  // A malformed sticker must not strand later authenticated replies.
  try {
    const text = decodeText(body.vec());
    const reply = body.take(1)[0];
    if (reply === 1) body.take(32);
    else if (reply !== 0) return unsupported;
    if (sticker) {
      const present = body.take(1)[0];
      if (present === 1) decodeText(body.vec());
      else if (present !== 0) return unsupported;
    }
    body.finish();
    return text;
  } catch {
    return unsupported;
  }
}

export async function readReply(
  wire: Bytes,
  device: DeviceKeys,
  peer: Peer,
  account: string,
  state: Ratchet,
  sequence: number,
) {
  const { id, seq, lamport, clock, ciphertext, conversation, kind } =
    await parsePeerEvent(wire, peer);
  if (seq !== sequence || !(await isReplyConversation(wire, device, peer)))
    throw Error("Unexpected reply author or sequence");
  // Native DM controls share the signed author sequence but are sealed
  // independently. They have no text projection or message delivery receipt.
  if ([1, 2, 3, 4, 7, 8].includes(kind)) return null;
  if (kind !== 0) throw Error("Unsupported private conversation event");
  let opened,
    changedDirection = false;
  try {
    opened = await openRatchet(state, ciphertext);
  } catch (error) {
    // Both endpoints may have initiated before the office delivered either
    // message. Only try bootstrap for a signed initial chain, never after
    // successful reception. An invalid tag on both paths commits nothing.
    if (
      !(error instanceof Error) ||
      error.name !== "OperationError" ||
      state.incoming ||
      state.received ||
      !state.sent ||
      state.remote !== hex(peer.public.x25519_pub) ||
      ciphertext.length < 58 ||
      new DataView(ciphertext.buffer, ciphertext.byteOffset).getUint32(
        34,
        true,
      ) !== 0
    )
      throw error;
    const fresh = await startRatchet(
      device.exchange,
      Uint8Array.from(peer.public.x25519_pub),
      false,
    );
    opened = await openRatchet(fresh, ciphertext);
    const own = new Uint8Array(
      await crypto.subtle.exportKey("raw", device.signing.publicKey),
    );
    // Match native dm_ratchet. The lower ID keeps its sending chain.
    // Its detached read still lets it acknowledge the crossed text.
    changedDirection =
      (await fingerprint(
        "mesh-talk-id-v1",
        Uint8Array.from(peer.public.ed25519_pub),
      )) < (await fingerprint("mesh-talk-id-v1", own));
    if (!changedDirection) opened.state = state;
  }
  const env = reader(opened.plaintext);
  if (
    decodeText(env.take(5)) !== "MTDE1" ||
    decodeText(env.vec()) !== peer.account ||
    decodeText(env.vec()) !== account
  )
    throw Error("Unexpected message account");
  const logicalId = hex(env.take(32));
  const body = env.vec();
  env.finish();
  return {
    state: opened.state,
    changedDirection,
    text: replyText(body),
    logicalId,
    eventId: hex(id),
    clock,
    conversation,
    lamport,
  };
}

export async function isReplyConversation(
  wire: Bytes,
  device: DeviceKeys,
  peer: Peer,
) {
  const own = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const other = Uint8Array.from(peer.public.ed25519_pub);
  const pair = hex(own) <= hex(other) ? [own, other] : [other, own];
  return (
    hex(wire.subarray(32, 64)) ===
    hex(await digest(utf8("mesh-talk-dm-conversation-v1"), ...pair))
  );
}

type Author = { public: { ed25519_pub: number[] | Bytes } };
export async function parseSignedMessage(wire: Bytes, peer: Author) {
  const event = await parsePeerEvent(wire, peer);
  if (event.kind !== 0) throw Error("Expected a signed message");
  return event;
}

async function parsePeerEvent(wire: Bytes, peer: Author) {
  const r = reader(wire),
    id = r.take(32),
    conversation = r.take(32),
    author = r.take(32),
    seq = r.number();
  if (hex(author) !== hex(peer.public.ed25519_pub))
    throw Error("Unexpected message author");
  const parentCount = r.number();
  const parentBytes = r.take(32 * parentCount);
  const lamport = r.number(),
    clock = r.number();
  const tag = r.take(4);
  const kind = new DataView(tag.buffer, tag.byteOffset, 4).getUint32(0, true);
  const ciphertext = r.vec(),
    end = r.offset(),
    signature = r.vec();
  r.finish();
  if (!(await verifyEvent(id, wire.subarray(32, end), author, signature)))
    throw Error("Invalid reply signature");
  return {
    id,
    conversation,
    seq,
    lamport,
    clock,
    ciphertext,
    kind,
    singleParent: parentCount === 1 ? hex(parentBytes) : undefined,
  };
}
