import { DurableObject } from "cloudflare:workers";
import { accountClass } from "./office-core.mjs";
import { verifyEnvelope } from "./worker-verifier.mjs";
export { default } from "./office-core.mjs";
export class AccountMail extends accountClass(DurableObject, verifyEnvelope) {}
