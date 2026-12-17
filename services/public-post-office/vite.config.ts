import { defineConfig } from "vite";
import { cloudflare } from "@cloudflare/vite-plugin";
import { fileURLToPath } from "node:url";

const verifier = process.env.MESH_TALK_OFFICE_VERIFIER ?? "js";
if (verifier !== "js" && verifier !== "wasm")
  throw Error("Unknown office verifier");

export default defineConfig({
  plugins: [cloudflare()],
  resolve: {
    alias:
      verifier === "wasm"
        ? {
            "./worker-verifier.mjs": fileURLToPath(
              new URL("./worker-wasm.mjs", import.meta.url),
            ),
          }
        : {},
  },
});
