import assert from "node:assert/strict";
import test from "node:test";
import { archivePair, compareMacArchives, finalTailMinutes, runnerImage, shardEvidence } from "./asan-reuse-audit.mjs";

function fixture() {
  const candidate = "a".repeat(40);
  const run = { id: 42, run_attempt: 2, conclusion: "success" };
  const jobs = [{ name: "ASan + LeakSanitizer (core)", run_attempt: 2, conclusion: "success",
    steps: [{ name: "Verify every actual shard and complete exact-source union", conclusion: "success" }] }];
  const artifacts = [];
  for (let i = 1; i <= 8; i++) {
    const attempt = i === 1 ? 2 : 1;
    jobs.push({ name: `ASan core shard (${i}/8)`, conclusion: "success", run_attempt: attempt,
      started_at: "2026-12-01T01:00:00Z", completed_at: "2026-12-01T01:01:00Z" });
    artifacts.push({ name: `asan-${candidate}-42-${attempt}-shard-${i}`, size_in_bytes: 100, expired: false });
  }
  return { run, jobs, artifacts, candidate };
}
test("partial rerun uses the successful producer attempt of every shard", () => {
  const { run, jobs, artifacts, candidate } = fixture();
  assert.deepEqual(shardEvidence(run, jobs, artifacts), { candidate, shardRunnerMinutes: 8 });
});
for (const [name, change] of Object.entries({
  skippedUnion: f => { f.jobs[0].steps[0].conclusion = "skipped"; },
  expiredReport: f => { f.artifacts[1].expired = true; },
  staleAttempt: f => { f.jobs[1].run_attempt = 1; },
  mixedSource: f => { f.artifacts[1].name = f.artifacts[1].name.replace(f.candidate, "b".repeat(40)); },
  missingShard: f => f.jobs.pop(),
})) {
  test(`rejects ${name}`, () => {
    const f = fixture();
    change(f);
    assert.throws(() => shardEvidence(f.run, f.jobs, f.artifacts));
  });
}
test("tail is pending while another workflow runs and zero when another finishes later", () => {
  const asan = { id: 1, status: "completed", updated_at: "2026-12-01T01:03:00Z" };
  const other = { id: 2, status: "in_progress", updated_at: "2026-12-01T01:01:00Z" };
  assert.equal(finalTailMinutes([asan, other], asan), null);
  other.status = "completed";
  assert.equal(finalTailMinutes([asan, other], asan), 2);
  other.updated_at = "2026-12-01T01:05:00Z";
  assert.equal(finalTailMinutes([asan, other], asan), 0);
});

function macFixture() {
  const source = "a".repeat(40);
  const run = { id: 42, head_sha: source, run_attempt: 2 };
  const artifacts = ["metadata", "binaries"].map(kind => ({
    name: `macos-remaining-${kind}-${source}-42-1`, expired: false,
    workflow_run: { id: 42, head_sha: source }, size_in_bytes: 100, digest: `sha256:${"b".repeat(64)}`,
  }));
  return { run, artifacts };
}

test("macOS metadata and binary use the original successful producer attempt", () => {
  const { run, artifacts } = macFixture();
  assert.equal(archivePair(run, artifacts).attempt, "1");
  for (const change of [
    rows => rows.pop(), rows => rows.push(rows[0]),
    rows => { rows[1].expired = true; }, rows => { rows[1].digest = ""; },
    rows => { rows[1].name = rows[1].name.replace(/-1$/, "-2"); },
    rows => { rows[1].workflow_run.id++; },
  ]) {
    const rows = structuredClone(artifacts);
    change(rows);
    assert.throws(() => archivePair(run, rows));
  }
});

test("runner label alone cannot prove macOS build and image", () => {
  assert.throws(() => runnerImage("macos-latest"));
  const setup = "##[group]Operating System\nmacOS\n26.7.2\n25G332\n##[endgroup]\n##[group]Runner Image\nImage: macos-26-arm64\nVersion: 20261130.0538.1\n";
  assert.equal(runnerImage(setup).build, "25G332");
  assert.throws(() => runnerImage("Prepare workflow directory\n" + setup));
});

test("matched observations cannot promote a PR executable into the main trust domain", () => {
  const before = { manifest: { archiveSha256: "a".repeat(64), inventoryFiles: {}, debugSymbols: [] },
    identity: { rustc: "rustc 1" }, image: { version: "1" } };
  const after = structuredClone(before);
  assert.equal(compareMacArchives(before, after).decision, "fresh-main-build");
  after.identity.rustc = "rustc 2";
  after.image.version = "2";
  after.manifest.archiveSha256 = "b".repeat(64);
  const row = compareMacArchives(before, after);
  assert.equal(row.imageMatches, false);
  assert.equal(row.buildIdentityMatches, false);
  assert.equal(row.sealedArchiveDigestMatches, false);
  assert.equal(row.decision, "fresh-main-build");
});
