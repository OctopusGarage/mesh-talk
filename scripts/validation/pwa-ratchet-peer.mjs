// Runtime half of the native/web wire compatibility test.
import assert from "node:assert/strict";
import { verifyEnvelope } from "../../packages/web-protocol/envelope.js";
import { once } from "node:events";
import { createInterface } from "node:readline";
import {
  federatedMailbox,
  wrapMail,
  openMail,
} from "../../packages/web-protocol/mailbox.js";
import {
  parseSignedMessage,
  prepareText,
  readReply,
  signedMessage,
} from "../../pwa/src/message.ts";
import { startRatchet, openRatchet } from "../../pwa/src/ratchet.ts";
import {
  createExchangePair,
  restoreExchangePair,
  hex,
  unhex,
} from "../../packages/web-protocol/wire.js";

const config = JSON.parse(process.argv[2]);
const signing = await crypto.subtle.generateKey("Ed25519", false, [
  "sign",
  "verify",
]);
const generated = await createExchangePair();
const exchange = await restoreExchangePair(structuredClone(generated.storage));
assert.equal(exchange.privateKey.extractable, false);
await assert.rejects(
  restoreExchangePair({ privateKey: exchange.privateKey, publicKey: exchange.publicKey }),
  /Missing wrapped exchange key/,
);
const damagedKey = structuredClone(generated.storage);
new Uint8Array(damagedKey.ciphertext)[0] ^= 1;
await assert.rejects(restoreExchangePair(damagedKey), { name: "OperationError" });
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

const crossing = await readReply(
  wires[7],
  { signing, exchange },
  config.peer,
  config.account,
  message.state,
  1,
);
assert.equal(crossing.text, "native first");
const recovered = await prepareText(
  { signing, exchange },
  config.peer,
  crossing.state,
  config.account,
  "hello from the phone",
  { seq: 2, lamport: 2 },
  { logicalId: message.logicalId, clock: 1 },
);
console.log(
  JSON.stringify({
    changedDirection: crossing.changedDirection,
    event: hex(recovered.event),
  }),
);

// A valid signature must not turn a damaged first ciphertext into a new
// receiving session. A valid bootstrap must not reset an established one.
const remote = {
  signing: await crypto.subtle.generateKey("Ed25519", false, [
    "sign",
    "verify",
  ]),
  exchange: await createExchangePair(),
};
const me = {
  account: config.account,
  public: { ed25519_pub: await pub(signing), x25519_pub: await pub(exchange) },
};
const them = {
  account: config.peer.account,
  public: {
    ed25519_pub: await pub(remote.signing),
    x25519_pub: await pub(remote.exchange),
  },
};
const initiate = (device, peer) =>
  startRatchet(device.exchange, Uint8Array.from(peer.public.x25519_pub), true);
const outgoing = await prepareText(
  { signing, exchange },
  them,
  await initiate({ exchange }, them),
  me.account,
  "outbound",
  null,
);
const initial = await prepareText(
  remote,
  me,
  await initiate(remote, me),
  them.account,
  "incoming",
  null,
);
const incoming = await parseSignedMessage(initial.event, them);
const damaged = incoming.ciphertext.slice();
damaged[damaged.length - 1] ^= 1;
const invalid = await signedMessage(
  remote,
  Uint8Array.from(them.public.ed25519_pub),
  incoming.conversation,
  damaged,
  null,
  incoming.clock,
);
const receive = (event, state) =>
  readReply(event, { signing, exchange }, them, me.account, state, 1);
await assert.rejects(receive(invalid.event, outgoing.state), {
  name: "OperationError",
});
const opened = await receive(initial.event, outgoing.state);
assert.equal(opened.text, "incoming");
const responder = await startRatchet(
  exchange,
  Uint8Array.from(them.public.x25519_pub),
  false,
);
const established = await receive(initial.event, responder);
const replay = await prepareText(
  remote,
  me,
  await initiate(remote, me),
  them.account,
  "fresh bootstrap",
  null,
);
await assert.rejects(receive(replay.event, established.state), {
  name: "OperationError",
});
