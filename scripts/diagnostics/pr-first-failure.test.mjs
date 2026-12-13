import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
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

test("queued PR recovery requests only the still-open, current first attempt", { skip: process.platform === "win32" }, () => {
  const workflow = readFileSync(new URL("../../.github/workflows/pr-first-failure.yml", import.meta.url), "utf8");
  const recovery = workflow.split("\n  recover:\n")[1];
  assert.match(recovery, /pull-requests: read/);
  assert.ok(recovery.includes("SOURCE_SHA: ${{ github.event.workflow_run.head_sha }}"));
  const script = recovery.split("        run: |\n")[1].replace(/^          /gm, "");
  // Execute the workflow's actual filters against local API responses.
  const stub = `
    gh() {
      case "$2" in
        repos/example/repo/actions/runs/25) jq -r "$4" <<< "$RUN_JSON" ;;
        repos/example/repo/pulls/445) jq -r "$4" <<< "$PR_JSON" ;;
        --method) echo "$3 $4" ;;
        *) exit 91 ;;
      esac
    }
  `;
  const source = { status: "completed", run_attempt: 1, pull_requests: [{ number: 445 }] };
  const open = { state: "open", head: { sha: run.head_sha } };
  const execute = (result, pr) => {
    const child = spawnSync("bash", ["-eo", "pipefail", "-c", stub + script], {
      encoding: "utf8",
      env: { PATH: process.env.PATH, GITHUB_STEP_SUMMARY: "/dev/null", GITHUB_REPOSITORY: repository,
        JOB_ID: "60", RUN_ID: "25", SOURCE_SHA: run.head_sha, RUN_JSON: JSON.stringify(result), PR_JSON: JSON.stringify(pr) },
    });
    assert.equal(child.status, 0, child.stderr);
    return child.stdout.trim();
  };
  assert.equal(execute(source, open), "POST repos/example/repo/actions/jobs/60/rerun");
  for (const change of [{ status: "in_progress" }, { run_attempt: 2 }, { pull_requests: [] },
    { pull_requests: [{ number: 445 }, { number: 446 }] }]) {
    assert.equal(execute({ ...source, ...change }, open), "");
  }
  assert.equal(execute(source, { ...open, state: "closed" }), "");
  assert.equal(execute(source, { ...open, head: { sha: "b".repeat(40) } }), "");
});
