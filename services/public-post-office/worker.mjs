import { DurableObject } from "cloudflare:workers";
import { accountClass, office } from "./office-core.mjs";
import { checks } from "./worker-wasm.mjs";
export default {
  fetch(request, env) {
    return office.fetch(request, env, checks);
  },
};
export class AccountMail extends accountClass(DurableObject, checks) {}
