import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

test("Pages and frontend fixtures install the same PWA minifier independently", async () => {
  const builds = [];
  for (const directory of ["tools/help", "frontend"]) {
    const root = new URL(`../../${directory}/`, import.meta.url);
    const read = async (name) => JSON.parse(await readFile(new URL(name, root), "utf8"));
    const manifest = await read("package.json");
    const lock = await read("package-lock.json");
    const tool = lock.packages["node_modules/esbuild"];
    assert.ok(tool?.integrity, `Missing locked esbuild in ${directory}`);
    assert.equal(manifest.devDependencies.esbuild, tool.version, directory);
    builds.push({ version: tool.version, integrity: tool.integrity });
  }
  assert.deepEqual(builds[0], builds[1]);
});
