import { bindings, defineConfig, exports } from "cf/config";
import * as entrypoint from "./worker.mjs" with { type: "cf-worker" };

const workerName =
  process.env.MESH_TALK_OFFICE_DEVELOPMENT === "1"
    ? "mesh-talk-public-post-office-dev"
    : "mesh-talk-public-post-office";

export default defineConfig({
  worker: {
    name: workerName,
    entrypoint,
    compatibilityDate: "2026-07-01",
    exports: { AccountMail: exports.durableObject({ storage: "sqlite" }) },
    env: {
      OFFICE_FEDERATION: process.env.MESH_TALK_OFFICE_FEDERATION
        ? bindings.text(process.env.MESH_TALK_OFFICE_FEDERATION)
        : undefined,
      MAIL_OVERFLOW: process.env.MESH_TALK_MAIL_OVERFLOW === "oldest"
        ? bindings.text("oldest")
        : undefined,
      MAIL: bindings.durableObject({
        worker: workerName,
        exportName: "AccountMail",
      }),
    },
  },
});
