// The Worker host supplies a precompiled WebAssembly.Module.
import module from "../../packages/web-protocol/generated/mesh_talk_protocol_bg.wasm";
import * as binding from "../../packages/web-protocol/generated/mesh_talk_protocol.js";
import { officeVerifier } from "./office-wasm.mjs";

export const verifyEnvelope = officeVerifier(binding, module);
