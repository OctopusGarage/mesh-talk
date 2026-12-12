import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { inspectPrFailure } from "../ci/pr-first-failure.mjs";
import { archiveProfile } from "../ci/windows-coverage.mjs";

const repository = "example/repo";
const macShards = archiveProfile("macos-remaining").partitions;
const run = {
  name: "CI",
  event: "pull_request",
  path: ".github/workflows/ci.yml",
  head_repository: { full_name: repository },
  id: 25,
  head_sha: "a".repeat(40),
  status: "completed",
  run_attempt: 1,
  conclusion: "failure",
};
const allocation = {
  id: 60,
  name: "macOS remaining archive",
  run_id: run.id,
  run_attempt: 1,
  head_sha: run.head_sha,
  status: "completed",
  conclusion: "cancelled",
  runner_id: 0,
  runner_name: "",
  steps: [],
};
const message = "The job was not acquired by Runner of type hosted even after multiple attempts";
const annotation = { annotation_level: "failure", message };

function inspect(jobs = [allocation], notes = [annotation], source = run) {
  return inspectPrFailure({
    run: source,
    repository,
    pages(route) {
      if (route === `repos/${repository}/actions/runs/25/attempts/1/jobs`) {
        return jobs.map((job) => ({ total_count: jobs.length, jobs: [job] }));
      }
      assert.equal(route, `repos/${repository}/check-runs/60/annotations`);
      return [notes];
    },
  });
}

test("targets one provider-confirmed PR allocation loss", () => {
  const { rerunJob, summary } = inspect();
  assert.equal(rerunJob, allocation.id);
  assert.match(summary, /actions\/runs\/25\/attempts\/1/);
  assert.match(summary, /macOS remaining archive/);
});

test("does not rerun when independent failures are present", () => {
  const failed = {
    ...allocation,
    id: 61,
    name: `macOS remaining tests (${macShards[0]}/${macShards.length})`,
    conclusion: "failure",
    runner_id: 12,
    runner_name: "hosted",
    steps: [{ name: "Execute validated four-worker partition", conclusion: "failure", number: 8 }],
  };
  assert.equal(inspect([allocation, failed]).rerunJob, undefined);
});

test("accepts only matching PR source constraints", () => {
  for (const extra of [
    { event: "push" },
    { path: ".github/workflows/release.yml" },
    { run_attempt: 2 },
    { head_repository: { full_name: "fork/repo" } },
  ]) {
    assert.throws(() => inspect([allocation], [annotation], { ...run, ...extra }), /first-attempt PR run/);
  }
});

test("workflow is PR-scoped and writes only via recovery job", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/pr-first-failure.yml", import.meta.url), "utf8");
  assert.match(workflow, /workflow_run:\n    workflows: \[CI\]\n    types: \[completed\]\n    branches-ignore: \[main\]/);
  assert.match(workflow, /github\.event\.workflow_run\.event == 'pull_request'/);
  assert.match(workflow, /github\.event\.workflow_run\.run_attempt == 1/);
  assert.match(workflow, /if: github\.run_attempt == 1 && needs\.inspect\.outputs\.job != ''/);
  assert.equal((workflow.match(/actions: write/g) || []).length, 1);
});
