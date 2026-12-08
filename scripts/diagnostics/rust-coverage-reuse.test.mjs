import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";
import { coverageArtifacts } from "../ci/verified-rust-coverage.mjs";

function windowsEvidence() {
  const job = (name, ...steps) => ({
    name, conclusion: "success", run_attempt: 1,
    steps: steps.map(name => ({ name, conclusion: "success" })),
  });
  const jobs = [job("windows / Windows workspace build", "Validate Windows native build dependencies", "Validate archive and coverage contracts",
    "Build frontend", "Clippy", "Build production workspace", "Workspace doctests", "Build one instrumented workspace archive", "Upload sealed workspace archive")];
  const artifacts = [];
  for (let shard = 1; shard <= 8; shard++) {
    jobs.push(job(`windows / Windows workspace tests (${shard}/8)`, "Run validated serial shard and export partial coverage",
      "Preserve inventory, execution receipt and coverage", "Upload validated partial coverage to Codecov", `Sealed Rust coverage artifact ${shard}`));
    artifacts.push({ name: `windows-workspace-results-${shard}-1`, id: shard, expired: false,
      size_in_bytes: 100, digest: `sha256:${"a".repeat(64)}` });
  }
  return { evidence: { jobs, run: { id: 1234, run_attempt: 1 }, candidate: "b".repeat(40) }, page: { total_count: 8, artifacts } };
}

test("every Windows shard must retain first-attempt execution, coverage upload and an immutable report independently of Linux", () => {
  const { evidence, page } = windowsEvidence();
  assert.deepEqual(coverageArtifacts("windows", evidence, page).map(report => report.shard), [1,2,3,4,5,6,7,8]);
  assert.throws(() => coverageArtifacts("linux", evidence, page));
  for (const invalidate of [
    ({ evidence }) => { evidence.run.run_attempt++; },
    ({ evidence }) => { evidence.jobs[1].run_attempt++; },
    ({ evidence }) => { evidence.jobs.pop(); },
    ({ evidence }) => { evidence.jobs[3].steps.pop(); },
    ({ page }) => { page.artifacts[4].id = 100; },
    ({ page }) => { page.artifacts[4].expired = true; },
    ({ page }) => { page.artifacts[4].digest = ""; },
    ({ page }) => { page.artifacts.pop(); },
    ({ page }) => { page.artifacts[0] = page.artifacts[2]; },
  ]) {
    const fixture = windowsEvidence();
    invalidate(fixture);
    assert.throws(() => coverageArtifacts("windows", fixture.evidence, fixture.page));
  }
});

test("coverage importer binds bytes to the executed receipt and reads only checked data members", () => {
  execFileSync(process.platform === "win32" ? "python" : "python3",
    ["-B", "-m", "unittest", "discover", "-s", "scripts/ci", "-p", "test_import_rust_coverage.py"]);
});
