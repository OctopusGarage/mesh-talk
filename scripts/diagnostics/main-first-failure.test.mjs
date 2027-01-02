import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { dispatchedRun, inspectFailure } from "../ci/main-first-failure.mjs";
import { archiveProfile } from "../ci/windows-coverage.mjs";

const repository = "example/repo";
const macShards = archiveProfile("macos-remaining").partitions;
const run = {
  name: "CI",
  event: "push",
  path: ".github/workflows/ci.yml",
  head_branch: "main",
  head_repository: { full_name: repository },
  id: 25,
  head_sha: "a".repeat(40),
  status: "completed",
  run_attempt: 1,
  conclusion: "failure",
};
const allocation = {
  id: 60,
  name: `macOS remaining tests (${macShards[0]}/${macShards.length})`,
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
const assertion = {
  ...allocation,
  id: 61,
  conclusion: "failure",
  runner_id: 123,
  runner_name: "host",
  steps: [{ name: "Run workspace tests", conclusion: "failure", number: 5 }],
};

function inspect(jobs = [allocation], notes = [annotation], source = run, readLog) {
  return inspectFailure({
    run: source,
    repository,
    readLog,
    pages(route) {
      if (route === `repos/${repository}/actions/runs/25/attempts/1/jobs`) {
        return jobs.map((job) => ({ total_count: jobs.length, jobs: [job] }));
      }
      assert.equal(route, `repos/${repository}/check-runs/60/annotations`);
      return [notes];
    },
  });
}

test("targets exactly one provider-confirmed allocation loss and retains the original attempt link", () => {
  const { rerunJob, summary } = inspect(
    [allocation, { ...assertion, conclusion: "success" }],
    [annotation, { annotation_level: "notice", message: "capacity" }],
  );
  assert.equal(rerunJob, allocation.id);
  assert.match(summary, /actions\/runs\/25\/attempts\/1/);
  assert.match(summary, new RegExp(`macOS remaining tests \\(${macShards[0]}\\/${macShards.length}\\)`));
});

test("manual main recovery targets only an isolated macOS archive lost before allocation", () => {
  const archive = { ...allocation, name: "macOS remaining archive", labels: ["macos-latest"] };
  const done = { ...assertion, conclusion: "success", steps: [] };
  const scope = { ...done, name: "scope" };
  const host = { ...done, id: 62, name: "macOS native Host" };
  const matrix = {
    ...archive, id: 63, name: "macOS remaining tests (${{ matrix.shard }}/" + macShards.length + ")",
    conclusion: "skipped", runner_id: null, runner_name: null,
  };
  const guard = {
    ...assertion, id: 64, name: "checks (macos-latest)",
    steps: [{ number: 6, name: "Require every actual macOS lane before collection", conclusion: "failure" }],
  };
  const jobs = [archive, scope, host, matrix, guard];
  const problem = { ...annotation, path: ".github" };
  const notice = { annotation_level: "notice", path: ".github", message: "capacity" };
  const result = inspect(jobs, [problem, notice]);
  assert.equal(result.rerunJob, archive.id);
  assert.match(result.summary, /actions\/runs\/25\/attempts\/1/);
  assert.match(result.summary, /Require every actual macOS lane before collection/);
  for (const notes of [[notice], [annotation], [problem, problem], [{ ...problem, path: "test.rs" }]])
    assert.equal(inspect(jobs, notes).rerunJob, undefined);
  for (const invalid of [
    ...jobs.map(missing => jobs.filter(job => job !== missing)),
    [...jobs, { ...assertion, id: 80, name: "Linux static quality checks" }],
    [...jobs, { ...allocation, id: 81, conclusion: "success" }],
    [{ ...archive, steps: assertion.steps }, scope, host, matrix, guard],
    [archive, scope, { ...host, conclusion: "cancelled" }, matrix, guard],
    [archive, scope, host, { ...matrix, runner_id: 42 }, guard],
    [archive, scope, host, matrix, { ...guard, steps: assertion.steps }],
  ]) assert.equal(inspect(invalid, [problem]).rerunJob, undefined);
  assert.equal(inspect(jobs, [problem], { ...run, conclusion: "cancelled" }).rerunJob, undefined);
});

test("links each failed job and step, preserving assertions and manual cancellations", () => {
  const response = inspect([assertion, allocation]);
  assert.match(
    response.summary,
    /Run workspace tests\]\(https:\/\/github.com\/example\/repo\/actions\/runs\/25\/job\/61#step:5:1\)/,
  );
  assert.equal(response.rerunJob, undefined);
  for (const job of [
    assertion,
    { ...allocation, runner_id: 5 },
    { ...allocation, steps: undefined },
    { ...allocation, steps: [{ name: "Set up", conclusion: "cancelled", number: 1 }] },
    { ...allocation, conclusion: "timed_out" },
  ])
    assert.equal(inspect([job]).rerunJob, undefined);
  for (const notes of [
    [],
    [{ ...annotation, message: "Cancelled by operator" }],
    [{ ...annotation, message: "prefix " + message }],
    [annotation, annotation],
    [annotation, { ...annotation, message: "another failure" }],
  ])
    assert.equal(inspect([allocation], notes).rerunJob, undefined);
});

test("main first-failure response stays scoped to recoverable workflow owners", () => {
  for (const file of ["ci"]) {
    const source = { ...run, path: `.github/workflows/${file}.yml` };
    const response = inspect([{ ...allocation, name: "unknown job" }], [annotation], source);
    assert.match(response.summary, /unknown job/);
    assert.equal(response.rerunJob, undefined);
  }
});

test("rejects wrong source, attempts, incomplete and duplicate inventory", () => {
  for (const extra of [
    { event: "pull_request" },
    { head_branch: "topic" },
    { head_repository: { full_name: "fork/repo" } },
    { path: ".github/workflows/release.yml" },
    { run_attempt: 2 },
  ]) {
    assert.throws(() => inspect([allocation], [], { ...run, ...extra }), /main push/);
  }
  for (const jobs of [
    [{ ...allocation, head_sha: "b".repeat(40) }],
    [{ ...allocation, run_id: 26 }],
    [{ ...allocation, run_attempt: 2 }],
    [allocation, allocation],
  ])
    assert.throws(() => inspect(jobs), /inventory/);
  assert.throws(
    () => inspectFailure({ run, repository, pages: () => [{ total_count: 2, jobs: [allocation] }] }),
    /inventory/,
  );
});

test("write job checks the live attempt and uses only the targeted endpoint", (t) => {
  const workflow = readFileSync(new URL("../../.github/workflows/main-first-failure.yml", import.meta.url), "utf8");
  const recovery = workflow.split("\n  recover:\n")[1];
  assert.match(recovery, /if: github.run_attempt == 1 && needs.inspect.outputs.job != ''/);
  assert.doesNotMatch(recovery, /uses:|checkout|contents:|secrets\./);
  assert.equal(workflow.match(/actions: write/g).length, 1);
  const shell = recovery.split("run: |\n")[1].replace(/^          /gm, "");
  const root = mkdtempSync(path.join(tmpdir(), "first-failure-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const mock = 'gh() { if [[ "$2" = --method ]]; then echo "$@" >&2; else echo "$STATE"; fi; }\n';
  for (const [state, sent] of [
    ["completed\t1", true],
    ["in_progress\t2", false],
    ["completed\t2", false],
  ]) {
    const result = spawnSync("bash", ["--noprofile", "--norc", "-e", "-c", mock + shell], {
      encoding: "utf8",
      env: {
        PATH: process.env.PATH,
        GITHUB_REPOSITORY: repository,
        JOB_ID: "60",
        RUN_ID: "25",
        STATE: state,
        GITHUB_STEP_SUMMARY: path.join(root, "summary"),
        GITHUB_SERVER_URL: "https://github.com",
      },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr.trim(), sent ? "api --method POST repos/example/repo/actions/jobs/60/rerun" : "");
  }
});

test("allows only the matching prerequisite guard when a qualified CI shard loses its runner", () => {
  for (const mac of [true, false]) {
    const names = mac
      ? [
          "macOS native Host",
          "macOS remaining archive",
          ...macShards.filter((shard) => shard !== macShards[0]).map(
            (shard) => `macOS remaining tests (${shard}/${macShards.length})`,
          ),
        ]
      : ["Linux native archive producer", "Linux default tests (2/2) / execute", "Linux ignored acceptance / execute"];
    const siblings = names.map((name, i) => ({
      ...allocation,
      id: 100 + i,
      name,
      conclusion: "success",
      steps: [{ name: "Require producer validation tool metadata", conclusion: "success" }],
    }));
    const lost = { ...allocation, name: mac ? allocation.name : "Linux default tests (1/2) / execute" };
    const guard = {
      ...assertion,
      name: mac ? "checks (macos-latest)" : "checks (ubuntu-latest)",
      steps: [
        { name: "Checkout", conclusion: "success" },
        {
          name: `Require every actual ${mac ? "macOS" : "Linux"} lane before collection`,
          conclusion: "failure",
          number: 4,
        },
      ],
    };
    assert.equal(inspect([lost, ...siblings, guard]).rerunJob, lost.id);
    for (const mixed of [
      [lost, guard],
      [lost, ...siblings, guard, { ...assertion, id: 200 }],
      [lost, ...siblings, { ...guard, steps: assertion.steps }],
      [lost, ...siblings, { ...guard, steps: [...guard.steps, ...assertion.steps] }],
      [lost, ...siblings, { ...guard, name: "unrelated collector" }],
      [lost, ...siblings, { ...guard, steps: [{ ...guard.steps[1], conclusion: "cancelled" }] }],
    ])
      assert.equal(inspect(mixed).rerunJob, undefined);
    if (!mac)
      assert.equal(inspect([lost, ...siblings.slice(0, 2), { ...siblings[2], steps: [] }, guard]).rerunJob, undefined);
  }
});

test("reports only bounded, structured failed Rust case identifiers and keeps the log link on read failure", () => {
  const rust = {
    ...assertion,
    steps: [
      {
        number: 8,
        name: "Execute validated four-worker partition",
        conclusion: "failure",
        started_at: "2026-12-06T21:11:18Z",
        completed_at: "2026-12-06T21:13:52Z",
      },
    ],
  };
  const name = "mesh-talk-core::mesh_talk_core$node::tests::restores_state";
  const line = (obj) => "2026-12-06T21:12:00.0000000Z " + JSON.stringify(obj);
  const failure = { type: "test", event: "failed", name, stdout: "private captured output" };
  const log = [
    line({ ...failure, name: name + "_intentional_asan_error" }).replace("21:12:00.0000000", "21:11:18.5736975"),
    line({ ...failure, name: name + "_earlier" }).replace("21:12:00", "21:10:30"),
    line({ ...failure, name: name + "_later" }).replace("21:12:00", "21:13:52"),
    line(failure),
    line(failure),
    line({ ...failure, event: "ok", name: name + "_passing" }),
    line({ ...failure, name: "private text" }),
    line({ ...failure, name: name + "_huge", stdout: "x".repeat(262145) }),
    line({ ...failure, type: "suite", name: name + "_suite" }),
  ].join("\n");
  const result = inspect([rust], [], run, () => log);
  assert.equal(result.summary.split(name).length, 2);
  assert.doesNotMatch(result.summary, /private|_passing|_huge|_suite|_earlier|_later|intentional_asan_error/);
  for (const step of ["Run native remaining cases alongside Host", "Test + coverage (macOS)"]) {
    const host = { ...rust, name: "macOS native Host", steps: [{ ...rust.steps[0], name: step }] };
    const native = inspect([host], [], run, () => log);
    assert.equal(native.summary.split(name).length, 2, step);
    assert.doesNotMatch(native.summary, /private|_passing|_huge|_earlier|_later/);
    assert.equal(native.rerunJob, undefined);
  }
  const missing = inspect([rust], [], run, () => {
    throw new Error("sensitive API output");
  });
  assert.match(missing.summary, /#step:8:1/);
  assert.match(missing.summary, /identifiers unavailable/);
  assert.doesNotMatch(missing.summary, /sensitive/);
  const jobs = Array.from({ length: 9 }, (_, n) => ({ ...rust, id: 200 + n }));
  let reads = 0;
  const many = Array.from({ length: 21 }, (_, n) => line({ ...failure, name: name + "_" + n })).join("\n");
  const bounded = inspect(jobs, [], run, () => {
    reads++;
    return many;
  });
  assert.equal(reads, 8);
  assert.doesNotMatch(bounded.summary, /restores_state_20/);
  assert.match(bounded.summary, /first 20 distinct/);
  assert.match(bounded.summary, /job\/208#step:8:1/);
});

test("manual recovery reads the requested run independently of the dispatch payload", t => {
  const workflow = readFileSync(new URL("../../.github/workflows/main-first-failure.yml", import.meta.url), "utf8");
  assert.doesNotMatch(workflow, /GITHUB_EVENT_PATH:/);
  assert.ok(workflow.includes("MESH_FAILED_RUN: ${{ runner.temp }}/run.json"));
  assert.ok(workflow.includes("MESH_FAILED_RUN_ID: ${{ steps.run.outputs.run_id }}"));
  const root = mkdtempSync(path.join(tmpdir(), "dispatch-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { GITHUB_EVENT_PATH: path.join(root, "dispatch.json"), MESH_FAILED_RUN: path.join(root, "run.json"), MESH_FAILED_RUN_ID: "25" };
  writeFileSync(env.GITHUB_EVENT_PATH, JSON.stringify({ inputs: { run_id: "25" } }));
  writeFileSync(env.MESH_FAILED_RUN, JSON.stringify(run));
  assert.deepEqual(dispatchedRun(env), run);
  assert.throws(() => dispatchedRun({ ...env, MESH_FAILED_RUN_ID: "26" }), /mismatch/);
  writeFileSync(env.MESH_FAILED_RUN, "{}");
  assert.throws(() => dispatchedRun(env), /mismatch/);
});
