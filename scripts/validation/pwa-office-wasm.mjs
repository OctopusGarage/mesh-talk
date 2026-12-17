// Local comparison only. Run the real account transaction once, regardless
// of the number of verifiers. The fixture supplies a precompiled module.
import { DurableObject } from "cloudflare:workers";
import { checks } from "../../services/public-post-office/worker-wasm.mjs";
import {
  officeRequestText,
  verifyEnvelope,
  verifyCertificate,
} from "../../packages/web-protocol/envelope.js";
import {
  accountClass,
  publicCustodyAllows,
} from "../../services/public-post-office/office-core.mjs";
export { default } from "../../services/public-post-office/office-core.mjs";

async function compareEnvelope(wire, mailbox) {
  const expected = await verifyEnvelope(wire, mailbox);
  const actual = checks.verifyEnvelope(wire, mailbox);
  if (actual !== expected) throw Error("Office envelope verifier disagreement");
  return expected;
}

async function compareCertificate(account, device, signature) {
  const expected = await verifyCertificate(account, device, signature);
  const actual = checks.verifyCertificate(account, device, signature);
  if (actual !== expected)
    throw Error("Office certificate verifier disagreement");
  return expected;
}

export class AccountMail extends accountClass(DurableObject, {
  publicCustodyAllows(...usage) {
    const expected = publicCustodyAllows(...usage);
    if (checks.publicCustodyAllows(...usage) !== expected)
      throw Error("Office custody admission disagreement");
    return expected;
  },
  officeRequestText(...fields) {
    const expected = officeRequestText(...fields);
    if (checks.officeRequestText(...fields) !== expected)
      throw Error("Office request signing input disagreement");
    return expected;
  },
  verifyEnvelope: compareEnvelope,
  verifyCertificate: compareCertificate,
}) {}
