import { readFileSync } from "node:fs";
import * as binding from "../../packages/web-protocol/generated/mesh_talk_protocol.js";
import { officeVerifier } from "./office-wasm.mjs";

export const checks = officeVerifier(
  binding,
  readFileSync(
    new URL(
      "../../packages/web-protocol/generated/mesh_talk_protocol_bg.wasm",
      import.meta.url,
    ),
  ),
);
