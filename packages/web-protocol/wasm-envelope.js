// Opt-in build adapter. Keep envelope verification single-owner for each build.
export * from "./web-envelope.js";
import { bytes } from "./web-envelope.js";
import init, { verify_envelope } from "./mesh_talk_protocol.js";

let ready;
export async function verifyEnvelope(data, mailbox) {
  if (data.length > 65519 || !/^4d544633[a-f0-9]{56}$/.test(mailbox))
    return false;
  await (ready ??= init().catch((error) => {
    ready = undefined;
    throw error;
  }));
  return verify_envelope(data, bytes(mailbox, 32));
}
