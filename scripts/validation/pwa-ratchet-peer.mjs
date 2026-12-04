// Runtime half of the native/web wire compatibility test.
import assert from "node:assert/strict";
import { once } from "node:events";
import { createInterface } from "node:readline";
import {
  federatedMailbox,
  wrapMail,
  openMail,
} from "../../site/pwa/mailbox.js";
import { prepareText } from "../../site/pwa/message.js";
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
const tampered = wires[0].slice();
tampered[tampered.length - 1] ^= 1;
await assert.rejects(openRatchet(message.state, tampered));
const later = await openRatchet(message.state, wires[1]);
const earlier = await openRatchet(later.state, wires[0]);
assert.equal(new TextDecoder().decode(later.plaintext), "reply two");
assert.equal(new TextDecoder().decode(earlier.plaintext), "reply one");
await assert.rejects(openRatchet(earlier.state, wires[0]));
