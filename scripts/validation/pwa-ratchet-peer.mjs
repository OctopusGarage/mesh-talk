// Runtime half of the native/web wire compatibility test.
import assert from "node:assert/strict";
import { verifyEnvelope } from "../../site/pwa/envelope.js";
import { once } from "node:events";
import { createInterface } from "node:readline";
import {
  federatedMailbox,
  wrapMail,
  openMail,
} from "../../site/pwa/mailbox.js";
import {
  parseSignedMessage,
  prepareText,
  readReply,
} from "../../site/pwa/message.js";
import { startRatchet, openRatchet } from "../../site/pwa/ratchet.js";
import {
  createExchangePair,
  restoreExchangePair,
  hex,
  unhex,
} from "../../site/pwa/wire.js";

const config = JSON.parse(process.argv[2]);
const signing = await crypto.subtle.generateKey("Ed25519", false, [
  "sign",
  "verify",
]);
const generated = await createExchangePair();
const exchange = await restoreExchangePair(structuredClone(generated.storage));
assert.equal(exchange.privateKey.extractable, false);
assert.equal(generated.storage.wrappingKey.extractable, false);
assert.equal(generated.storage.privateKey, undefined);
const pub = async (key) => [
  ...new Uint8Array(await crypto.subtle.exportKey("raw", key.publicKey)),
];
const session = await startRatchet(
  exchange,
  Uint8Array.from(config.peer.public.x25519_pub),
  true,
);
const message = await prepareText(
  { signing, exchange },
  config.peer,
  session,
  config.account,
  "hello from the phone",
  null,
);
const box = await federatedMailbox({ signing, exchange }, config.peer);
const outer = await wrapMail(box, message.event);
assert.deepEqual(await openMail(box, outer), message.event);
assert.ok(await verifyEnvelope(outer, hex(box.id)));
assert.equal(await verifyEnvelope(outer, "00".repeat(32)), false);
await assert.rejects(
  openMail({ ...box, author: new Uint8Array(32) }, outer),
  /Invalid custody envelope/,
);
for (const index of [
  0,
  96,
  104,
  132,
  152,
  outer.length - 72,
  outer.length - 1,
]) {
  const corrupt = outer.slice();
  corrupt[index] ^= 1;
  assert.equal(await verifyEnvelope(corrupt, hex(box.id)), false);
  await assert.rejects(openMail(box, corrupt), /Invalid custody envelope/);
}
const input = createInterface({ input: process.stdin });
const reply = once(input, "line");
console.log(
  JSON.stringify({
    ed25519_pub: await pub(signing),
    x25519_pub: await pub(exchange),
    event: hex(message.event),
    outer: hex(outer),
  }),
);
const [line] = await reply;
input.close();
const wires = JSON.parse(line).map((s) => unhex(s, s.length / 2));
const first = await parseSignedMessage(wires[0], config.peer);
const tampered = first.ciphertext.slice();
tampered[tampered.length - 1] ^= 1;
await assert.rejects(openRatchet(message.state, tampered));
const read = (state, sequence) =>
  readReply(
    wires[sequence - 1],
    { signing, exchange },
    config.peer,
    config.account,
    state,
    sequence,
  );
const later = await read(message.state, 2);
const earlier = await read(later.state, 1);
assert.equal(later.text, "reply two");
assert.equal(earlier.text, "😂");
await assert.rejects(read(earlier.state, 1));
const protectedReply = await read(earlier.state, 3);
assert.equal(protectedReply.text, "Unsupported message type");
const unknown = await read(protectedReply.state, 4);
assert.equal(unknown.text, "Unsupported message type");
const malformed = await read(unknown.state, 5);
assert.equal(malformed.text, "Unsupported message type");
const expiring = await read(malformed.state, 6);
assert.equal(expiring.text, "Unsupported message type");
const next = await read(expiring.state, 7);
assert.equal(next.text, "next message");
