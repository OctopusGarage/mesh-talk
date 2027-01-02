import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { chromiumShardCount } from "../evals/chromium-evidence.mjs";

const collector = new URL("../ci/collect-ui-coverage.mjs", import.meta.url);
const merger = new URL("../../frontend/scripts/merge-e2e-coverage.mjs", import.meta.url);
const sha = "a".repeat(40);
const total = chromiumShardCount("linux");

async function fixture(t) {
  const root = await mkdtemp(path.join(tmpdir(), "mesh-ui-shards-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const input = path.join(root, "artifacts");
  const output = path.join(root, "coverage/e2e-parts");
  for (let shard = 1; shard <= total; shard++) {
    const dir = path.join(input, `ui-coverage-${shard}-2`);
    await mkdir(path.join(dir, "e2e-parts"), { recursive: true });
    await writeFile(path.join(dir, "shard.json"), JSON.stringify({ sourceSha: sha, shard, total }));
    // Identical filenames across runners must not overwrite one another.
    await writeFile(path.join(dir, "e2e-parts/case.json"), JSON.stringify({ "http://localhost/src/app.tsx": [shard] }));
  }
  const run = () => spawnSync(process.execPath, [fileURLToPath(collector), input, output, sha, String(total)], { encoding: "utf8", env: { ...process.env, GITHUB_RUN_ATTEMPT: "2" } });
  return { root, input, output, run };
}

test("all shard coverage survives collection and the real LCOV merge", async t => {
  const f = await fixture(t);
  // Exercise the actual producer, not just metadata synthesized by fixture().
  const workflow = await readFile(new URL("../../.github/workflows/ui-shards.yml", import.meta.url), "utf8");
  const step = workflow.split("      - name: Record Linux coverage identity")[1].split("\n      - name:")[0];
  const script = step.match(/node --input-type=module -e\s+'([^']+)'/u)?.[1];
  assert.ok(script);
  await mkdir(f.output, { recursive: true });
  for (let shard = 1; shard <= total; shard++) {
    const producer = spawnSync(process.execPath, ["--input-type=module", "-e", script], {
      cwd: f.root, encoding: "utf8",
      env: { ...process.env, SOURCE_SHA: sha, SHARD: String(shard), SHARD_TOTAL: String(total) },
    });
    assert.equal(producer.status, 0, producer.stderr);
    await writeFile(path.join(f.input, `ui-coverage-${shard}-2/shard.json`), await readFile(path.join(f.root, "coverage/shard.json")));
  }
  assert.ok(step.includes("SHARD_TOTAL: ${{ inputs.shard_total }}"));
  await writeFile(path.join(f.output, "stale.json"), "{}");
  const result = f.run();
  assert.equal(result.status, 0, result.stderr);
  assert.equal((await readdir(f.output)).length, total);
  const lines = Array.from({ length: total }, (_, i) => `DA:${i + 1},0`).join("\n");
  await writeFile(path.join(f.root, "coverage/lcov.info"), `SF:src/app.tsx\n${lines}\nend_of_record\n`);
  const merge = spawnSync(process.execPath, [fileURLToPath(merger)], { cwd: f.root, encoding: "utf8" });
  assert.equal(merge.status, 0, merge.stderr);
  const lcov = await readFile(path.join(f.root, "coverage/e2e.lcov"), "utf8");
  for (let line = 1; line <= total; line++) assert.ok(lcov.includes(`DA:${line},1\n`));
  assert.ok(lcov.includes(`LH:${total}\n`));
});

const lastShard = `ui-coverage-${total}-2`;
for (const [name, message, change] of [
  ["missing shard", /Missing browser coverage shards/, f => rm(path.join(f.input, lastShard), { recursive: true })],
  ["duplicate shard", /Invalid or duplicate coverage shard/, f => writeFile(path.join(f.input, lastShard, "shard.json"), JSON.stringify({ sourceSha: sha, shard: 3, total }))],
  ["stale revision", /Coverage belongs to another revision/, f => writeFile(path.join(f.input, lastShard, "shard.json"), JSON.stringify({ sourceSha: "b".repeat(40), shard: total, total }))],
  ["wrong total", /Coverage shard count changed/, f => writeFile(path.join(f.input, lastShard, "shard.json"), JSON.stringify({ sourceSha: sha, shard: total, total: 5 }))],
  ["empty coverage", /No browser coverage for shard/, f => rm(path.join(f.input, lastShard, "e2e-parts/case.json"))],
  ["invalid coverage map", /Invalid browser coverage map/, f => writeFile(path.join(f.input, lastShard, "e2e-parts/case.json"), "null")],
  ["invalid coverage lines", /Invalid browser coverage lines/, f => writeFile(path.join(f.input, lastShard, "e2e-parts/case.json"), JSON.stringify({ "http://localhost/src/app.tsx": [-1] }))],
  ["invalid coverage JSON", /SyntaxError/, f => writeFile(path.join(f.input, lastShard, "e2e-parts/case.json"), "{")],
]) {
  test(`collection rejects ${name} before replacing previous output`, async t => {
    const f = await fixture(t);
    await mkdir(f.output, { recursive: true });
    await writeFile(path.join(f.output, "previous.json"), "{}");
    await change(f);
    const result = f.run();
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, message);
    assert.deepEqual(await readdir(f.output), ["previous.json"]);
  });
}

const unitArtifact = new URL("../ci/unit-coverage-artifact.mjs", import.meta.url);

async function unitFixture(t) {
  const root = await mkdtemp(path.join(tmpdir(), "mesh-unit-coverage-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const source = path.join(root, "unit.lcov");
  const artifact = path.join(root, "artifact");
  const output = path.join(root, "restored/lcov.info");
  const lcov = "SF:src/app.tsx\nDA:1,1\nDA:2,0\nend_of_record\n";
  await writeFile(source, lcov);
  const env = { ...process.env, GITHUB_SHA: sha, GITHUB_RUN_ID: "1234", GITHUB_RUN_ATTEMPT: "2", GITHUB_WORKFLOW: "UI E2E" };
  const run = (mode, overrides = {}) => spawnSync(process.execPath, [fileURLToPath(unitArtifact), mode, mode === "seal" ? source : artifact, mode === "seal" ? artifact : output], { env: { ...env, ...overrides }, encoding: "utf8" });
  return { root, source, artifact, output, lcov, run };
}

test("unit coverage artifact restores the exact line map for this source and workflow attempt", async t => {
  const f = await unitFixture(t);
  assert.equal(f.run("seal").status, 0);
  const restored = f.run("restore");
  assert.equal(restored.status, 0, restored.stderr);
  assert.equal(await readFile(f.output, "utf8"), f.lcov);
  // The existing browser merger still receives all coverable unit lines,
  // while browser hits (rather than unit hits) determine its numerator.
  await mkdir(path.join(f.root, "coverage/e2e-parts"), { recursive: true });
  await writeFile(path.join(f.root, "coverage/lcov.info"), await readFile(f.output));
  await writeFile(path.join(f.root, "coverage/e2e-parts/case.json"), JSON.stringify({ "http://localhost/src/app.tsx": [2] }));
  const merged = spawnSync(process.execPath, [fileURLToPath(merger)], { cwd: f.root, encoding: "utf8" });
  assert.equal(merged.status, 0, merged.stderr);
  assert.match(await readFile(path.join(f.root, "coverage/e2e.lcov"), "utf8"), /DA:1,0\nDA:2,1\nLF:2\nLH:1/);
});

for (const [name, overrides] of [
  ["revision", { GITHUB_SHA: "b".repeat(40) }],
  ["run", { GITHUB_RUN_ID: "5678" }],
  ["rerun attempt", { GITHUB_RUN_ATTEMPT: "3" }],
  ["workflow", { GITHUB_WORKFLOW: "Other workflow" }],
]) {
  test(`unit coverage artifact rejects the wrong ${name} before replacing output`, async t => {
    const f = await unitFixture(t);
    assert.equal(f.run("seal").status, 0);
    await mkdir(path.dirname(f.output), { recursive: true });
    await writeFile(f.output, "previous");
    const result = f.run("restore", overrides);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /Coverage provenance mismatch/);
    assert.equal(await readFile(f.output, "utf8"), "previous");
  });
}

for (const [name, change] of [
  ["missing manifest", f => rm(path.join(f.artifact, "provenance.json"))],
  ["missing line map", f => rm(path.join(f.artifact, "lcov.info"))],
  ["tampered line map", f => writeFile(path.join(f.artifact, "lcov.info"), "SF:src/other.ts\nDA:1,1\nend_of_record\n")],
  ["unsupported manifest", f => writeFile(path.join(f.artifact, "provenance.json"), JSON.stringify({ schemaVersion: 999 }))],
]) {
  test(`unit coverage artifact fails closed for ${name}`, async t => {
    const f = await unitFixture(t);
    assert.equal(f.run("seal").status, 0);
    await change(f);
    assert.notEqual(f.run("restore").status, 0);
  });
}

test("unit coverage artifact cannot be sealed without complete identity or measured lines", async t => {
  const f = await unitFixture(t);
  assert.notEqual(f.run("seal", { GITHUB_RUN_ATTEMPT: "" }).status, 0);
  await writeFile(f.source, "");
  assert.notEqual(f.run("seal").status, 0);
});


test("unit coverage consumer rerun restores its earlier successful producer attempt", async t => {
  const f = await unitFixture(t);
  assert.equal(f.run("seal").status, 0);
  const saved = `${f.artifact}-saved`;
  await rename(f.artifact, saved);
  await mkdir(f.artifact);
  await rename(saved, path.join(f.artifact, `ui-unit-coverage-${sha}-1234-2`));
  const result = f.run("restore-latest", { GITHUB_RUN_ATTEMPT: "3" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(await readFile(f.output, "utf8"), f.lcov);
  assert.notEqual(f.run("restore-latest", { GITHUB_RUN_ATTEMPT: "1" }).status, 0);
});

test("browser coverage consumer rerun selects the latest completed attempt of each shard", async t => {
  const f = await fixture(t);
  const newer = path.join(f.input, "ui-coverage-1-3");
  await mkdir(path.join(newer, "e2e-parts"), { recursive: true });
  await writeFile(path.join(newer, "shard.json"), JSON.stringify({ sourceSha: sha, shard: 1, total }));
  await writeFile(path.join(newer, "e2e-parts/case.json"), JSON.stringify({ "http://localhost/src/app.tsx": [10] }));
  const result = spawnSync(process.execPath, [fileURLToPath(collector), f.input, f.output, sha, String(total)], { encoding: "utf8", env: { ...process.env, GITHUB_RUN_ATTEMPT: "3" } });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(await readFile(path.join(f.output, "shard-1-0.json"), "utf8")), { "http://localhost/src/app.tsx": [10] });
});


test("unit coverage consumer rerun accepts the single-artifact flat download layout", async t => {
  const f = await unitFixture(t);
  assert.equal(f.run("seal").status, 0);
  const result = f.run("restore-latest", { GITHUB_RUN_ATTEMPT: "3" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(await readFile(f.output, "utf8"), f.lcov);
  assert.notEqual(f.run("restore-latest", { GITHUB_RUN_ATTEMPT: "1" }).status, 0);
  assert.notEqual(f.run("restore-latest", { GITHUB_SHA: "b".repeat(40) }).status, 0);
  assert.notEqual(f.run("restore-latest", { GITHUB_RUN_ID: "5678" }).status, 0);
  await writeFile(path.join(f.artifact, "lcov.info"), "SF:src/changed.ts\nDA:1,1\n");
  assert.notEqual(f.run("restore-latest", { GITHUB_RUN_ATTEMPT: "3" }).status, 0);
});
