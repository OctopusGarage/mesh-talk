// Local comparison only. Run the real account transaction once, regardless
// of the number of verifiers. The fixture supplies a precompiled module.
import { DurableObject } from "cloudflare:workers";
import { verifyEnvelope as rustVerify } from "../../services/public-post-office/worker-wasm.mjs";
import { verifyEnvelope } from "../../packages/web-protocol/envelope.js";
import { accountClass } from "../../services/public-post-office/office-core.mjs";
export { default } from "../../services/public-post-office/office-core.mjs";

async function compareEnvelope(wire, mailbox) {
  const expected = await verifyEnvelope(wire, mailbox);
  const actual = rustVerify(wire, mailbox);
  if (actual !== expected) throw Error("Office envelope verifier disagreement");
  return expected;
}

export class AccountMail extends accountClass(DurableObject, compareEnvelope) {}
