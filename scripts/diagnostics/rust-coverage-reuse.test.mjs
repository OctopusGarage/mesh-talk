import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";
import { readFileSync } from "node:fs";
import { coverageArtifacts } from "../ci/verified-rust-coverage.mjs";

const job = (name, ...steps) => ({
  name, conclusion: "success", run_attempt: 1,
  steps: steps.map(name => ({ name, conclusion: "success" })),
});
const frontend = () => job("Shared workspace frontend", "Build frontend", "Check built JavaScript for macOS 12 WKWebView", "Publish workspace frontend");

function windowsEvidence() {
  const jobs = [job("windows / Windows workspace build", "Validate Windows native build dependencies", "Validate archive and coverage contracts",
    "Restore workspace frontend", "Build one instrumented workspace archive", "Upload sealed workspace archive")];
  const artifacts = [];
  for (let shard = 1; shard <= 8; shard++) {
    jobs.push(job(`windows / Windows workspace tests (${shard}/8)`, "Run validated serial shard and export partial coverage",
      "Preserve inventory, execution receipt and coverage", "Upload validated partial coverage to Codecov", `Sealed Rust coverage artifact ${shard}`));
    artifacts.push({ name: `windows-workspace-results-${shard}-1`, id: shard, expired: false,
      size_in_bytes: 100, digest: `sha256:${"a".repeat(64)}` });
  }
  jobs.push(frontend());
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

function linuxEvidence() {
  const candidate = "b".repeat(40);
  const jobs = [frontend(),
    job("Linux native archive producer", "Verify Foundation registry pins and lock sources",
      "Verify coverage accumulation with the actual tool", "Restore workspace frontend",
      "Produce sealed Linux workspace archive"),
    job("Linux static quality checks", "Build headless node for current Linux measurements", "Restore workspace frontend", "Clippy", "Workspace doctests (Linux)"),
    job("checks (ubuntu-latest)", "Collect exact Linux default and ignored execution", "Upload coverage to Codecov", "Require Linux idle measurement and evidence"),
  ];
  const artifacts = [1, 2, 0].map(shard => {
    const id = shard + 10;
    jobs.push(job(shard ? `Linux default tests (${shard}/2) / execute` : "Linux ignored acceptance / execute",
      "Execute the exact archive cohort", shard ? "Preserve default execution evidence" : "Preserve Linux backend evaluation evidence",
      `Sealed Rust coverage artifact ${id}`));
    return { name: shard ? `linux-default-results-${shard}-${candidate}-1234-1` : "backend-core-ubuntu-24.04-1",
      id, expired: false, size_in_bytes: 100, digest: `sha256:${"a".repeat(64)}` };
  });
  return { evidence: { jobs, run: { id: 1234, run_attempt: 1 }, candidate }, page: { total_count: artifacts.length, artifacts } };
}

test("Linux reuse requires each actual job and rejects missing or skipped steps at its owner", () => {
  const { evidence, page } = linuxEvidence();
  assert.deepEqual(coverageArtifacts("linux", evidence, page).map(r => r.shard), [1,2,0]);
  for (const lane of evidence.jobs) {
    for (const step of lane.steps) {
      step.conclusion = "skipped";
      assert.throws(() => coverageArtifacts("linux", evidence, page), /missing execution/);
      step.conclusion = "success";
    }
  }
  const quality = evidence.jobs.splice(2, 1)[0];
  evidence.jobs[1].steps.push(...quality.steps.filter(step => step.name !== "Restore workspace frontend"));
  assert.throws(() => coverageArtifacts("linux", evidence, page), /Linux static quality/);
});

for (const [platform, fixture] of [["linux", linuxEvidence], ["windows", windowsEvidence]]) {
  test(`${platform} accepts an unrelated retry only with preserved first-pass jobs`, () => {
    const { evidence, page } = fixture();
    const run = evidence.run;
    run.head_sha = "a".repeat(40);
    run.run_attempt = 2;
    for (const lane of evidence.jobs) Object.assign(lane, { run_id: run.id, head_sha: run.head_sha,
      status: "completed", started_at: "2026-01-01T01:00:00Z", completed_at: "2026-01-01T01:05:00Z" });
    evidence.firstJobs = structuredClone(evidence.jobs);
    evidence.firstJobs.push({ name: "other platform", conclusion: "failure" });
    for (const lane of evidence.jobs) lane.run_attempt = 2;
    assert.equal(coverageArtifacts(platform, evidence, page).length, page.total_count);
    for (const change of [{ run_attempt: 2 }, { head_sha: "c".repeat(40) }, { run_id: 1 },
      { conclusion: "failure" }, { started_at: null }, { completed_at: "2026-01-01T01:06:00Z" }]) {
      const bad = structuredClone(evidence);
      Object.assign(bad.firstJobs[1], change);
      assert.throws(() => coverageArtifacts(platform, bad, page));
    }
    evidence.jobs[1].steps.pop();
    assert.throws(() => coverageArtifacts(platform, evidence, page));
  });
}

// Keep the positive fixture tied to the real owner. A mock alone can continue
// proving a deleted step long after it has moved to another job.
test("the Linux coverage proofs still exist in their producing workflow jobs", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const { evidence } = linuxEvidence();
  for (const [index, id] of ["frontend", "checks", "linux-static-quality", "checks-linux"].entries()) {
    const lane = evidence.jobs[index];
    const block = workflow.split(`  ${id}:\n`)[1].split(/^  [a-z][\w-]*:\n/mu)[0];
    const suffix = id === "checks-linux"
      ? "${{ github.event_name == 'pull_request' && github.base_ref == 'main' && github.event.pull_request.draft && ' (draft)' || '' }}"
      : "";
    assert.equal(block.match(/^    name: (.*)$/mu)?.[1], lane.name + suffix, id);
    for (const step of lane.steps) assert.ok(block.includes(`      - name: ${step.name}\n`), `${id} missing ${step.name}`);
  }
});

test("a scoped Windows PR run cannot be imported as complete main execution", () => {
  const { evidence, page } = windowsEvidence();
  const marker = { name: "Restore the Linux inventory for native tests", conclusion: "skipped" };
  evidence.jobs.find(job => job.name.endsWith("(5/8)")).steps.push(marker);
  assert.equal(coverageArtifacts("windows", evidence, page).length, 8);
  marker.conclusion = "success";
  assert.throws(() => coverageArtifacts("windows", evidence, page), /native shard/);
});
