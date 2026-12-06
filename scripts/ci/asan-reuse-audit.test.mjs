import assert from "node:assert/strict";
import test from "node:test";
import { finalTailMinutes, shardEvidence } from "./asan-reuse-audit.mjs";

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
