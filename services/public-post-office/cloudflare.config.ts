import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./worker.mjs" with { type: "cf-worker" };

export default defineConfig({
  worker: {
    name: "mesh-talk-public-post-office",
    entrypoint,
    compatibilityDate: "2026-07-01",
    exports: { AccountMail: exports.durableObject({ storage: "sqlite" }) },
    env: {
      MAIL: bindings.durableObject({
        worker: "mesh-talk-public-post-office",
        exportName: "AccountMail",
      }),
    },
  },
});
