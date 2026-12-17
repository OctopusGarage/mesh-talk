// Default build for operators without the Rust toolchain.
import {
  verifyEnvelope,
  verifyCertificate,
} from "../../packages/web-protocol/envelope.js";
export const checks = { verifyEnvelope, verifyCertificate };
