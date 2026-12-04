// Deployed bincode fixint layout for a text-only MTDE1 / MTB1 direct message.
import { utf8, join, unhex, hex, verify } from "./wire.js";
import { openRatchet, sealRatchet } from "./ratchet.js";

function u64(value) {
  const bytes = new Uint8Array(8);
  new DataView(bytes.buffer).setBigUint64(0, BigInt(value), true);
  return bytes;
}
const vec = (bytes) => join(u64(bytes.length), bytes);
const digest = async (...parts) =>
  new Uint8Array(await crypto.subtle.digest("SHA-256", join(...parts)));
const eventDomain = utf8("mesh-talk-event-v1");

export async function prepareText(
  device,
  peer,
  session,
  senderAccount,
  text,
  chain,
) {
  if (
    !/^[a-f0-9]{32}$/.test(senderAccount) ||
    !/^[a-f0-9]{32}$/.test(peer.account)
  )
    throw Error("Invalid account");
  const content = utf8(text);
  if (!content.length || content.length > 8192)
    throw Error("Message must contain 1–8192 UTF-8 bytes");
  const id = crypto.getRandomValues(new Uint8Array(32));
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
    u64(Date.now()),
    new Uint8Array(4),
    vec(sealed.wire),
  );
  const eventId = await digest(eventDomain, fields);
  const sig = new Uint8Array(
    await crypto.subtle.sign(
      "Ed25519",
      device.signing.privateKey,
      join(eventDomain, eventId),
    ),
  );
  return {
    state: sealed.state,
    event: join(eventId, fields, vec(sig)),
    eventId: hex(eventId),
    logicalId: hex(id),
    next: { parent: hex(eventId), seq: seq + 1, lamport: lamport + 1 },
  };
}

function reader(data) {
  let offset = 0;
  const take = (length) => {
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
const decodeText = (bytes) =>
  new TextDecoder("utf-8", { fatal: true }).decode(bytes);

export async function readReply(wire, device, peer, account, state, sequence) {
  const r = reader(wire);
  const id = r.take(32),
    conversation = r.take(32),
    author = r.take(32);
  const own = new Uint8Array(
    await crypto.subtle.exportKey("raw", device.signing.publicKey),
  );
  const pair = hex(own) <= hex(author) ? [own, author] : [author, own];
  if (
    hex(author) !== hex(peer.public.ed25519_pub) ||
    hex(conversation) !==
      hex(await digest(utf8("mesh-talk-dm-conversation-v1"), ...pair)) ||
    r.number() !== sequence
  )
    throw Error("Unexpected reply author or sequence");
  r.take(32 * r.number());
  const lamport = r.number();
  r.number();
  if (hex(r.take(4)) !== "00000000") throw Error("Unsupported event");
  const ciphertext = r.vec(),
    end = r.offset(),
    signature = r.vec();
  r.finish();
  if (
    hex(id) !== hex(await digest(eventDomain, wire.subarray(32, end))) ||
    !(await verify(author, signature, join(eventDomain, id)))
  )
    throw Error("Invalid reply signature");
  const opened = await openRatchet(state, ciphertext);
  const env = reader(opened.plaintext);
  if (
    decodeText(env.take(5)) !== "MTDE1" ||
    decodeText(env.vec()) !== peer.account ||
    decodeText(env.vec()) !== account
  )
    throw Error("Unexpected message account");
  const logicalId = hex(env.take(32)),
    body = reader(env.vec());
  env.finish();
  let text = "Unsupported message type";
  if (decodeText(body.take(4)) === "MTB1") {
    text = decodeText(body.vec());
    const flag = body.take(1)[0];
    if (flag === 1) body.take(32);
    else if (flag !== 0) throw Error("Invalid reply reference");
    body.finish();
  }
  return { state: opened.state, text, logicalId, eventId: hex(id), lamport };
}
