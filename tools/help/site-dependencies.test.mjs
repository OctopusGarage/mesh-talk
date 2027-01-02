import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

test("Pages and frontend fixtures install the same minifier and office QR encoder independently", async () => {
  const builds = [];
  for (const directory of ["tools/help", "frontend"]) {
    const root = new URL(`../../${directory}/`, import.meta.url);
    const read = async (name) => JSON.parse(await readFile(new URL(name, root), "utf8"));
    const manifest = await read("package.json");
    const lock = await read("package-lock.json");
    const tools = {};
    for (const name of ["esbuild", "qrcode-generator"]) {
      const tool = lock.packages["node_modules/" + name];
      assert.ok(tool?.integrity, `Missing locked ${name} in ${directory}`);
      assert.equal(manifest.devDependencies[name], tool.version, directory);
      tools[name] = { version: tool.version, integrity: tool.integrity };
    }
    builds.push(tools);
  }
  assert.deepEqual(builds[0], builds[1]);
});
