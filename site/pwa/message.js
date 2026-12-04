// Deployed bincode fixint layout for a text-only MTDE1 / MTB1 direct message.
import { utf8, join, unhex, hex } from "./wire.js";
import { sealRatchet } from "./ratchet.js";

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
