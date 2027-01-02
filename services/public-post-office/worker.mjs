import { DurableObject } from "cloudflare:workers";
import { accountClass, office } from "./office-core.mjs";
import { checks } from "./worker-wasm.mjs";
import { OfficeUsage } from "./usage.mjs";
export default {
  fetch(request, env) {
    return office.fetch(request, env, checks);
  },
};
export class AccountMail extends accountClass(DurableObject, checks) {
  #usage = new OfficeUsage();

  mailEvicted(count) {
    this.#usage.mailEvicted(count);
  }

  mailFull(rows) {
    this.#usage.mailFull(rows);
  }

  async handle(action, body, socket, ...rest) {
    const result = await super.handle(action, body, socket, ...rest);
    const sample = this.#usage.record(action, socket, result[0]);
    if (sample) console.info(sample);
    return result;
  }
}
