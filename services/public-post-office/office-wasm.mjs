import { bytes } from "../../packages/web-protocol/envelope.js";

// Initialize once per host, before admitting requests. Never change verifier
// after an error or retry the surrounding custody transaction.
export function officeVerifier(binding, module) {
  binding.initSync({ module });
  return (wire, mailbox) => {
    if (wire.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
      return false;
    return binding.verify_envelope(wire, bytes(mailbox, 32));
  };
}
