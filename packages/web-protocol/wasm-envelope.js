// The PWA signs locally and uses the shared Rust verifier.
export * from "./event.js";
import { bytes } from "./event.js";
import init, {
  verify_envelope,
  verify_certificate,
  verify_custody_signature,
  office_request_text,
  custody_text,
  reuse_public_receipt,
  browser_mail_page_max_rows,
  browser_mail_page_allows,
} from "./mesh_talk_protocol.js";

let ready;
function initialized() {
  return (ready ??= init().catch((error) => {
    ready = undefined;
    throw error;
  }));
}

export async function officeRequestText(
  action,
  account,
  device,
  mailbox,
  nonce,
  payload,
) {
  await initialized();
  return office_request_text(action, account, device, mailbox, nonce, payload);
}

export async function custodyText(account, mailbox, id, cursor, expires) {
  await initialized();
  return custody_text(account, mailbox, id, String(cursor), String(expires));
}

export async function verifyCustodySignature(
  office,
  signature,
  account,
  mailbox,
  id,
  cursor,
  expires,
) {
  if (!Number.isSafeInteger(cursor) || !Number.isSafeInteger(expires))
    return false;
  await initialized();
  return verify_custody_signature(
    office,
    signature,
    account,
    mailbox,
    id,
    BigInt(cursor),
    BigInt(expires),
  );
}

export async function verifyCertificate(account, device, signature) {
  if (account.length !== 32 || device.length !== 32 || signature.length !== 64)
    return false;
  await initialized();
  return verify_certificate(account, device, signature);
}

export async function verifyEnvelope(data, mailbox) {
  if (data.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
    return false;
  await initialized();
  return verify_envelope(data, bytes(mailbox, 32));
}

export async function receiptIsLive(now, expires) {
  await initialized();
  return reuse_public_receipt(BigInt(now), BigInt(expires));
}

export async function mailPageFits(items) {
  await initialized();
  if (items.length > browser_mail_page_max_rows()) return false;
  let bytes = 0;
  for (const [index, item] of items.entries()) {
    const wire = item?.event;
    if (typeof wire !== "string" || wire.length % 2) return false;
    const size = wire.length / 2;
    if (!browser_mail_page_allows(index, bytes, size)) return false;
    bytes += size;
  }
  return true;
}
