// Local comparison only. Run the real account transaction once, regardless
// of the number of verifiers. The fixture supplies a precompiled module.
import { DurableObject } from "cloudflare:workers";
import module from "./mesh_talk_protocol_bg.wasm";
import {
  initSync,
  verify_envelope,
} from "../../tmp/pwa-wasm/mesh_talk_protocol.js";
import { bytes, verifyEnvelope } from "../../packages/web-protocol/envelope.js";
import { accountClass } from "../../services/public-post-office/office-core.mjs";
export { default } from "../../services/public-post-office/office-core.mjs";

initSync({ module });
async function compareEnvelope(wire, mailbox) {
  const expected = await verifyEnvelope(wire, mailbox);
  const actual = verify_envelope(wire, bytes(mailbox, 32));
  if (actual !== expected) throw Error("Office envelope verifier disagreement");
  return expected;
}

export class AccountMail extends accountClass(DurableObject, compareEnvelope) {}
