import { bytes } from "../../packages/web-protocol/envelope.js";

// Initialize once per host, before admitting requests. Never change verifier
// after an error or retry the surrounding custody transaction.
export function officeVerifier(binding, module) {
  binding.initSync({ module });
  if (
    typeof binding.office_request_text !== "function" ||
    typeof binding.custody_text !== "function" ||
    typeof binding.verify_certificate !== "function" ||
    typeof binding.verify_envelope !== "function" ||
    typeof binding.reuse_public_receipt !== "function" ||
    typeof binding.public_custody_allows !== "function" ||
    typeof binding.alert_retry_ms !== "function" ||
    typeof binding.phone_route !== "function" ||
    typeof binding.public_retention_ms !== "function" ||
    typeof binding.account_route_limit !== "function" ||
    typeof binding.directory_max_rows !== "function" ||
    typeof binding.directory_max_bytes !== "function" ||
    typeof binding.browser_mail_page_max_rows !== "function" ||
    typeof binding.browser_mail_page_allows !== "function"
  )
    throw Error("Incomplete office verifier");
  return {
    officeRequestText: binding.office_request_text,
    custodyText(account, mailbox, id, cursor, expires) {
      return binding.custody_text(
        account,
        mailbox,
        id,
        String(cursor),
        String(expires),
      );
    },
    retentionMs: binding.public_retention_ms(),
    alertRetryMs: binding.alert_retry_ms,
    phoneRoute(now, expiry) {
      const action = binding.phone_route(
        BigInt(now),
        expiry == null ? undefined : BigInt(expiry),
      );
      return binding.PhoneRoute[action];
    },
    accountRouteLimit: binding.account_route_limit(),
    directoryMaxRows: binding.directory_max_rows(),
    directoryMaxBytes: binding.directory_max_bytes(),
    mailPageScanLimit: binding.browser_mail_page_max_rows() + 1,
    mailPageAllows: binding.browser_mail_page_allows,
    verifyCertificate: binding.verify_certificate,
    reusePublicReceipt(now, expiry) {
      return binding.reuse_public_receipt(BigInt(now), BigInt(expiry));
    },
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
