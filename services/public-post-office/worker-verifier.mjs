// Default build for operators without the Rust toolchain.
import {
  officeRequestText,
  verifyEnvelope,
  verifyCertificate,
} from "../../packages/web-protocol/envelope.js";
export const checks = { officeRequestText, verifyEnvelope, verifyCertificate };
