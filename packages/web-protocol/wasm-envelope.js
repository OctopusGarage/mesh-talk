// Opt-in build adapter. Keep envelope verification single-owner for each build.
export * from "./web-envelope.js";
import { bytes } from "./web-envelope.js";
import init, {
  verify_envelope,
  verify_certificate,
} from "./mesh_talk_protocol.js";

let ready;
function initialized() {
  return (ready ??= init().catch((error) => {
    ready = undefined;
    throw error;
  }));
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
