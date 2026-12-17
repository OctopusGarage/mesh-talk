import { bytes } from "../../packages/web-protocol/envelope.js";

// Initialize once per host, before admitting requests. Never change verifier
// after an error or retry the surrounding custody transaction.
export function officeVerifier(binding, module) {
  binding.initSync({ module });
  if (
    typeof binding.office_request_text !== "function" ||
    typeof binding.verify_certificate !== "function" ||
    typeof binding.verify_envelope !== "function" ||
    typeof binding.public_custody_allows !== "function"
  )
    throw Error("Incomplete office verifier");
  return {
    officeRequestText: binding.office_request_text,
    verifyCertificate: binding.verify_certificate,
    publicCustodyAllows(rows, bytes, incomingBytes) {
      return (
        [rows, bytes, incomingBytes].every(
          (value) =>
            Number.isInteger(value) && value >= 0 && value <= 0xffffffff,
        ) && binding.public_custody_allows(rows, bytes, incomingBytes)
      );
    },
    verifyEnvelope(wire, mailbox) {
      if (wire.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
        return false;
      return binding.verify_envelope(wire, bytes(mailbox, 32));
    },
  };
}
