import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// Static site tests exercise packaging without a Rust toolchain. PWA browser
// conformance and Pages deployments still require the generated binding.
export async function writeProtocolFixture(dir) {
  await writeFile(
    join(dir, "mesh_talk_protocol.js"),
    "export default async function init() {}",
  );
  await writeFile(
    join(dir, "mesh_talk_protocol_bg.wasm"),
    Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0),
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const { buildPublicSite } = await import("./build-site.mjs");
  const bindings = await mkdtemp(join(tmpdir(), "mesh-site-binding-"));
  try {
    await writeProtocolFixture(bindings);
    await buildPublicSite({ out: process.argv[2], bindings });
  } finally {
    await rm(bindings, { recursive: true, force: true });
  }
}
