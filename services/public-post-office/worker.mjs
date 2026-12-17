import { DurableObject } from "cloudflare:workers";
import { accountClass } from "./office-core.mjs";
import { checks } from "./worker-wasm.mjs";
export { default } from "./office-core.mjs";
export class AccountMail extends accountClass(DurableObject, checks) {}
