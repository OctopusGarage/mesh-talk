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

function inspect(jobs, notes = [annotation], source = run, options = {}) {
  return inspectPrFailure({
    run: source,
    repository,
    advisoryOnly: options.advisoryOnly,
    readLog: options.readLog,
    pages(route) {
      options.routes?.push(route);
      if (route === `repos/${repository}/actions/runs/25/attempts/1/jobs`) {
        return jobs.map((job) => ({ total_count: jobs.length, jobs: [job] }));
      }
      if (route === `repos/${repository}/commits/${run.head_sha}/check-runs?filter=all`) {
        const checks = [...jobs, ...(options.peers ?? [])];
        return options.pages ?? [{ total_count: checks.length, check_runs: checks }];
      }
      assert.equal(route, `repos/${repository}/check-runs/60/annotations`);
      return [notes];
    },
  });
}

const archive = { ...allocation, labels: ["macos-latest"] };
const completed = { ...allocation, runner_id: 123, runner_name: "hosted", conclusion: "success" };
const scope = { ...completed, id: 61, name: "scope" };
const host = { ...completed, id: 62, name: "macOS native Host" };
const skippedMatrix = {
  ...archive, id: 63, name: "macOS remaining tests (${{ matrix.shard }}/" + macShards.length + ")",
  conclusion: "skipped", runner_id: null, runner_name: null,
};
const macGuard = {
  ...completed, id: 64, name: "checks (macos-latest)", conclusion: "failure",
  steps: [{ name: "Require every actual macOS lane before collection", conclusion: "failure", number: 6 }],
};
const archiveLoss = [archive, scope, host, skippedMatrix, macGuard];
const allocationFailure = { ...annotation, path: ".github" };
const capacityNotice = { annotation_level: "notice", path: ".github", message: "macOS arm64 capacity constraints" };

test("a second workflow failure or incomplete head evidence vetoes otherwise eligible recovery", () => {
  const peer = { ...completed, id: 101, name: "ASan core shard (5/8)" };
  const check = options => inspect(archiveLoss, [allocationFailure], run, options);
  assert.equal(check({ peers: [peer] }).rerunJob, archive.id);
  for (const bad of [
    { conclusion: "failure" }, { conclusion: "cancelled" }, { status: "queued", conclusion: null },
    { head_sha: "c".repeat(40) }, { id: archive.id }, { conclusion: "unknown" },
  ]) {
    assert.equal(check({ peers: [{ ...peer, ...bad }] }).rerunJob, undefined);
  }
  assert.match(check({ peers: [{ ...peer, conclusion: "failure" }] }).summary, /ASan core shard/);
  for (const pages of [[], [{ total_count: 1, check_runs: [peer] }],
    [{ total_count: 6, check_runs: archiveLoss }], [{ total_count: 5, check_runs: [peer, ...archiveLoss.slice(1)] }]]) {
    assert.equal(check({ pages }).rerunJob, undefined);
  }
});

test("fork failures produce trusted job links and manual instructions with no actionable output", () => {
  const fork = { ...run, head_repository: { full_name: "outside/repo" } };
  const result = inspect(archiveLoss, [allocationFailure], fork, { advisoryOnly: true });
  assert.equal(result.rerunJob, undefined);
  assert.match(result.summary, /example\/repo\/actions\/runs\/25\/job\/60/);
  assert.match(result.summary, /[Mm]aintainer.*job 60/);
  assert.doesNotMatch(result.summary, /outside|Requesting/);
  assert.doesNotMatch(inspect(archiveLoss, [capacityNotice], fork, { advisoryOnly: true }).summary, /retry job 60/);
});

test("#487 keeps executed Linux and ASan assertions distinct from unallocated macOS and ignores log text", () => {
  const mac = { ...allocation, name: "macOS native Host" };
  for (const [name, step, error] of [
    ["Linux default tests (2/2) / execute", "Execute the exact archive cohort", "peer socket capacity busy"],
    ["ASan core shard (5/8)", "Test serial ASan partition", "UnexpectedEof"],
  ]) {
    const executed = { ...completed, id: 99, name, conclusion: "failure",
      steps: [{ number: 4, name: step, conclusion: "failure", log: error + message }] };
    const source = name.startsWith("ASan") ? { ...run, name: "Sanitizers", path: ".github/workflows/sanitizers.yml" } : run;
    const result = inspect(source === run ? [mac, executed] : [executed], [allocationFailure], source);
    assert.equal(result.rerunJob, undefined);
    assert.ok(result.summary.includes("tests [" + step));
    assert.ok(!result.summary.includes(error));
    if (source === run) assert.match(result.summary, /no runner or steps/);
  }
});

const sanitizers = { ...run, name: "Sanitizers", path: ".github/workflows/sanitizers.yml" };
const smokeStep = { number: 3, name: "Prove actual AddressSanitizer instrumentation", conclusion: "success" };
const partition = {
  number: 4, name: "Test serial ASan partition", conclusion: "failure",
  started_at: "2026-12-10T11:20:00Z", completed_at: "2026-12-10T11:21:00Z",
};
const shard = { ...completed, id: 99, name: "ASan core shard (5/8)", conclusion: "failure", steps: [smokeStep, partition] };
const record = (stdout, fields = {}, time = "11:20:20.0000000") =>
  "2026-12-10T" + time + "Z " + JSON.stringify({
    type: "test", event: "failed", name: "mesh-talk-core::mesh_talk_core$node::tests::private_case", stdout, ...fields,
  });

test("an unallocated Mac and a Linux assertion both retain evidence without granting recovery", () => {
  const mac = { ...archive, name: "macOS native Host" };
  const linux = { ...shard, name: "Linux default tests (2/2) / execute",
    steps: [{ ...partition, name: "Execute the exact archive cohort" }] };
  for (const advisoryOnly of [false, true]) {
    const source = advisoryOnly ? { ...run, head_repository: { full_name: "outside/repo" } } : run;
    const routes = [], logs = [];
    const result = inspect([mac, linux], [capacityNotice, allocationFailure], source, {
      advisoryOnly, routes, readLog: id => {
        logs.push(id);
        return record("peer socket capacity busy\nprivate output " + message);
      },
    });
    assert.deepEqual(logs, [linux.id]);
    assert.deepEqual(routes, ["repos/example/repo/actions/runs/25/attempts/1/jobs", "repos/example/repo/check-runs/60/annotations"]);
    assert.equal(result.rerunJob, undefined);
    assert.match(result.summary, /job\/60\).*GitHub confirmed allocation failure/);
    assert.match(result.summary, /job\/99#step:4:1/);
    assert.match(result.summary, /transport assertion .*socket capacity/);
    assert.doesNotMatch(result.summary, /private|outside|peer socket capacity busy|retry job|awaiting provider/);
  }
  for (const notes of [[capacityNotice], [annotation], [allocationFailure, allocationFailure],
    [{ ...allocationFailure, path: "src/test.rs" }], [null]]) {
    const result = inspect([mac, linux], notes);
    assert.equal(result.rerunJob, undefined);
    assert.match(result.summary, /job\/60\).*allocation unconfirmed/);
    assert.doesNotMatch(result.summary, /GitHub confirmed/);
  }
});

test("failed ASan cases distinguish the intentional smoke control, sanitizer reports and assertions", () => {
  const asan = "==543==ERROR: AddressSanitizer: heap-use-after-free";
  const smoke = record(asan, { name: "mesh-asan-smoke::mesh_asan_smoke$intentional_asan_error" });
  for (const [output, category] of [
    ["Transport(Io(Kind(UnexpectedEof)))", /transport assertion .*unexpected EOF/],
    ["thread 'node' panicked at src/test.rs", /test assertion or panic/],
    ["assertion failed: actual == expected", /test assertion or panic/],
    [asan, /AddressSanitizer report/],
    ["==82==ERROR: LeakSanitizer: detected memory leaks", /LeakSanitizer report/],
  ]) {
    const result = inspect([shard], [], sanitizers, { readLog: () =>
      [smoke, record(asan, {}, "11:19:58"), record(output + "\nprivate [link](https://invalid)")].join("\n") });
    assert.equal(result.rerunJob, undefined);
    assert.match(result.summary, category);
    assert.match(result.summary, /intentional ASan smoke check passed/);
    assert.match(result.summary, /job\/99#step:4:1/);
    assert.doesNotMatch(result.summary, /ERROR:|private|invalid|intentional_asan_error|UnexpectedEof/);
    if (output !== asan) assert.doesNotMatch(result.summary, /AddressSanitizer report/);
  }
  const failedSmoke = { ...shard, steps: [{ ...smokeStep, conclusion: "failure" }, { ...partition, conclusion: "skipped" }] };
  let reads = 0;
  const result = inspect([failedSmoke], [], sanitizers, { readLog: () => { reads++; return smoke; } });
  assert.equal(reads, 0);
  assert.equal(result.rerunJob, undefined);
  assert.match(result.summary, /smoke control.*intentional/);
  assert.doesNotMatch(result.summary, /AddressSanitizer report/);
});

test("mixed case evidence is advisory and diagnostic reads stop at the per-run limits", () => {
  const jobs = Array.from({ length: 9 }, (_, i) => ({ ...shard, id: 101 + i, name: "ASan core shard (" + (i % 8 + 1) + "/8)" }));
  const logs = [];
  const result = inspect(jobs, [], sanitizers, { readLog(id) {
    logs.push(id);
    return [record("UnexpectedEof"), record("ERROR: AddressSanitizer: stack-overflow",
      { name: "mesh-talk-core::mesh_talk_core$other" })].join("\n");
  } });
  assert.equal(result.rerunJob, undefined);
  assert.deepEqual(logs, jobs.slice(0, 8).map(job => job.id));
  assert.match(result.summary, /unexpected EOF.*AddressSanitizer report/);
  assert.match(result.summary, /job\/109#step:4:1.*\n.*unknown cause/);

  const unallocated = archiveProfile("windows").partitions.map(i => ({
    ...allocation, id: 100 + i, name: "windows / Windows workspace tests (" + i + "/8)",
  }));
  const routes = [];
  const unavailable = inspectPrFailure({ run, repository, pages(route) {
    if (route.endsWith("/attempts/1/jobs")) return [{ total_count: unallocated.length, jobs: unallocated }];
    routes.push(route);
    throw new Error("private provider error");
  } });
  assert.deepEqual(routes, [101, 102, 103, 104].map(id => "repos/example/repo/check-runs/" + id + "/annotations"));
  assert.equal(unavailable.rerunJob, undefined);
  assert.match(unavailable.summary, /job\/108/);
  assert.doesNotMatch(unavailable.summary, /GitHub confirmed|private/);
});

test("malformed, out-of-step or unavailable evidence remains unknown and never erases links", () => {
  const report = "ERROR: AddressSanitizer: heap-use-after-free";
  for (const readLog of [
    () => { throw new Error("private API error"); },
    () => record(report) + "\n" + "x".repeat(8 * 1024 * 1024),
    () => [
      report, message, record(report, { event: "ok" }), record(report, { type: "suite" }),
      record(report, {}, "11:20:00.998"), record(report, {}, "11:21:00"),
      record(report, { name: "other::binary$test" }), record(report, { name: "bad" }),
      record(report + "x".repeat(262144)), record("private unrelated error"), record(report).slice(0, -1),
    ].join("\n"),
  ]) {
    const result = inspect([shard], [], sanitizers, { readLog });
    assert.equal(result.rerunJob, undefined);
    assert.match(result.summary, /unknown cause/);
    assert.match(result.summary, /job\/99#step:4:1/);
    assert.doesNotMatch(result.summary, /private|ERROR:|AddressSanitizer report|GitHub confirmed/);
  }
});

test("targets the unallocated macOS archive when the matrix never ran and only the upstream guard failed", () => {
  const { rerunJob, summary } = inspect(archiveLoss, [capacityNotice, allocationFailure]);
  assert.equal(rerunJob, archive.id);
  assert.match(summary, /actions\/runs\/25\/attempts\/1/);
  assert.match(summary, /macOS remaining archive/);
  assert.match(summary, /Require every actual macOS lane before collection/);
});

test("macOS archive recovery rejects ambiguous evidence, real execution and independent failures", () => {
  const check = (jobs, notes = [allocationFailure], source = run) =>
    assert.equal(inspect(jobs, notes, source).rerunJob, undefined);
  check([archive]);
  for (const missing of archiveLoss) {
    check(archiveLoss.filter(job => job !== missing));
    check([...archiveLoss, { ...missing, id: 70, conclusion: "skipped" }]);
  }
  for (const change of [
    { runner_id: 42 }, { runner_name: "hosted" }, { labels: ["self-hosted"] },
    { steps: [{ name: "Set up job", conclusion: "cancelled" }] },
  ]) check([{ ...archive, ...change }, ...archiveLoss.slice(1)]);
  for (const change of [
    { name: `macOS remaining tests (1/${macShards.length})` }, { conclusion: "success" },
    { runner_id: 42 }, { runner_name: "hosted" }, { steps: [{ name: "Run tests", conclusion: "skipped" }] },
  ]) check([archive, scope, host, { ...skippedMatrix, ...change }, macGuard]);
  const actual = macShards.map(i => ({
    ...completed, id: 70 + i, name: `macOS remaining tests (${i}/${macShards.length})`,
  }));
  check([archive, scope, host, ...actual, macGuard]);
  check([...archiveLoss, actual[0]]);
  check([archive, { ...scope, conclusion: "skipped" }, host, skippedMatrix, macGuard]);
  check([archive, scope, { ...host, conclusion: "skipped" }, skippedMatrix, macGuard]);
  check([archive, scope, { ...host, conclusion: "cancelled" }, skippedMatrix, macGuard]);
  check([...archiveLoss, { ...macGuard, id: 75, name: "Linux static quality checks" }]);
  check([...archiveLoss.slice(0, -1), { ...macGuard, steps: [{ name: "Upload coverage", conclusion: "failure" }] }]);
  check(archiveLoss, [allocationFailure], { ...run, conclusion: "cancelled" });
  for (const notes of [
    [], [capacityNotice], [allocationFailure, allocationFailure], [{ ...allocationFailure, path: "src/test.rs" }],
    [{ ...allocationFailure, message: message + " extra" }], [allocationFailure, { ...capacityNotice, annotation_level: "warning" }],
  ]) check(archiveLoss, notes);
});

test("an isolated unallocated Linux consumer can still request its own retry", () => {
  assert.equal(inspect([{ ...allocation, name: "Linux ignored acceptance / execute" }]).rerunJob, allocation.id);
});

test("an unallocated macOS test shard retries the consumer after a successful archive", () => {
  const [first, ...rest] = macShards.map(i => `macOS remaining tests (${i}/${macShards.length})`);
  const lost = { ...archive, name: first };
  const producer = { ...completed, id: 63, name: archive.name };
  const peers = rest.map((name, index) => ({ ...completed, name, id: 70 + index }));
  const jobs = [lost, scope, host, macGuard, ...peers];
  assert.equal(inspect([...jobs, producer], [allocationFailure]).rerunJob, lost.id);
  assert.equal(inspect(jobs, [allocationFailure]).rerunJob, undefined);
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
  const result = inspect([allocation, failed]);
  assert.equal(result.rerunJob, undefined);
  assert.match(result.summary, /tests \[Execute validated four-worker partition\]/u);
});

test("accepts only matching PR source constraints", () => {
  for (const extra of [
    { event: "push" },
    { name: "Sanitizers" },
    { path: ".github/workflows/sanitizers.yml" },
    { path: ".github/workflows/release.yml" },
    { run_attempt: 2 },
    { head_repository: { full_name: "fork/repo" } },
  ]) {
    assert.throws(() => inspect([allocation], [annotation], { ...run, ...extra }), /first-attempt PR run/);
  }
});

test("workflow is PR-scoped and writes only via recovery job", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/pr-first-failure.yml", import.meta.url), "utf8");
  assert.match(workflow, /workflow_run:\n    workflows: \[CI, Sanitizers\]\n    types: \[completed\]/);
  assert.doesNotMatch(workflow, /branches-ignore:/); // A fork may call its branch main.
  assert.match(workflow, /github\.event\.workflow_run\.event == 'pull_request'/);
  assert.match(workflow, /github\.event\.workflow_run\.run_attempt == 1/);
  assert.match(workflow, /if: github\.run_attempt == 1 && needs\.inspect\.outputs\.job != '' && github\.event\.workflow_run\.head_repository\.full_name == github\.repository/);
  const [reader, writer] = workflow.split("\n  recover:\n");
  assert.match(reader, /ref: \$\{\{ github.sha \}\}/);
  assert.doesNotMatch(reader, /: write|download-artifact/);
  assert.doesNotMatch(writer, /uses:|checkout|download-artifact/);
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
        repos/example/repo/actions/runs\?head_sha=*) echo "$PEERS_JSON" ;;
        repos/example/repo/pulls/445) jq -r "$4" <<< "$PR_JSON" ;;
        --method) echo "$3 $4" ;;
        *) exit 91 ;;
      esac
    }
  `;
  const source = { ...run, pull_requests: [{ number: 445 }] };
  const open = { state: "open", head: { sha: run.head_sha, repo: { full_name: repository } } };
  const other = { ...source, id: 26, conclusion: "success" };
  const execute = (result, pr, peers = [source, other], count = peers.length) => {
    const child = spawnSync("bash", ["-eo", "pipefail", "-c", stub + script], {
      encoding: "utf8",
      env: { PATH: process.env.PATH, GITHUB_STEP_SUMMARY: "/dev/null", GITHUB_REPOSITORY: repository,
        JOB_ID: "60", RUN_ID: "25", SOURCE_SHA: run.head_sha, RUN_JSON: JSON.stringify(result), PR_JSON: JSON.stringify(pr),
        PEERS_JSON: JSON.stringify({ total_count: count, workflow_runs: peers }) },
    });
    assert.equal(child.status, 0, child.stderr);
    return child.stdout.trim();
  };
  assert.equal(execute(source, open), "POST repos/example/repo/actions/jobs/60/rerun");
  assert.equal(execute(source, { ...open, head: { ...open.head, repo: { full_name: "fork/repo" } } }), "");
  assert.equal(execute(source, open, [source], 101), "");
  assert.equal(execute(source, open, [other]), "");
  assert.equal(execute(source, open, [source, source]), "");
  for (const change of [{ conclusion: "failure" }, { status: "in_progress" }, { run_attempt: 2 }, { head_sha: "b".repeat(40) }])
    assert.equal(execute(source, open, [source, { ...other, ...change }]), "");
  for (const change of [{ event: "push" }, { head_sha: "b".repeat(40) }, { status: "in_progress" }, { run_attempt: 2 }, { pull_requests: [] },
    { pull_requests: [{ number: 445 }, { number: 446 }] }]) {
    assert.equal(execute({ ...source, ...change }, open), "");
  }
  assert.equal(execute(source, { ...open, state: "closed" }), "");
  assert.equal(execute(source, { ...open, head: { sha: "b".repeat(40) } }), "");
});

const disconnected = {
  ...allocation,
  name: "windows / Windows workspace tests (4/8)",
  conclusion: "failure",
  runner_id: 123,
  runner_name: "GitHub Actions 123",
  labels: ["windows-latest"],
  steps: [
    { name: "Set up job", status: "completed", conclusion: "success" },
    { name: "Run validated serial shard and export partial coverage", status: "in_progress", conclusion: null },
    { name: "Preserve inventory, execution receipt and coverage", status: "pending", conclusion: null },
  ],
};
const lost = { ...annotation, path: ".github", message: "The hosted runner lost communication with the server. Anything in your workflow that terminates the runner process, starves it for CPU/Memory, or blocks its network access can cause this error." };
const windowsSiblings = ["windows / Windows workspace build", ...archiveProfile("windows").partitions
  .filter(i => i !== 4).map(i => `windows / Windows workspace tests (${i}/8)`)]
  .map((name, index) => ({ ...allocation, name, id: 100 + index, conclusion: "success" }));

test("Windows recovery requires isolated hosted loss during an unfinished shard with a successful archive and peers", () => {
  const jobs = [disconnected, ...windowsSiblings];
  assert.equal(inspect(jobs, [lost]).rerunJob, 60);
  assert.equal(inspect([{ ...allocation, name: disconnected.name }, ...windowsSiblings]).rerunJob, 60);
  for (const notes of [[], [annotation], [lost, lost], [{ ...lost, path: "test.rs" }], [{ ...lost, message: lost.message + " extra" }], [lost, { ...lost, annotation_level: "warning" }]]) {
    assert.equal(inspect(jobs, notes).rerunJob, undefined);
  }
  for (const change of [
    { runner_id: 0 }, { labels: ["self-hosted"] }, { conclusion: "cancelled" },
    { name: "windows / Windows workspace tests (9/8)" },
    { steps: [] }, { steps: disconnected.steps.slice(0, 1) },
    { steps: disconnected.steps.map(s => s.status === "in_progress" ? { ...s, name: "Upload coverage" } : s) },
    { steps: disconnected.steps.map(s => s.status === "completed" ? { ...s, conclusion: "failure" } : s) },
    { steps: disconnected.steps.map(s => s.status === "in_progress" ? { ...s, status: "completed", conclusion: "failure" } : s) },
  ]) assert.equal(inspect([{ ...disconnected, ...change }, ...windowsSiblings], [lost]).rerunJob, undefined);
  assert.equal(inspect(jobs.slice(0, -1), [lost]).rerunJob, undefined);
  assert.equal(inspect(jobs, [lost], { ...run, conclusion: "cancelled" }).rerunJob, undefined);
});

test("ASan recovery targets the producer only when no shard ran and the collector rejected missing upstream evidence", () => {
  const source = { ...run, name: "Sanitizers", path: ".github/workflows/sanitizers.yml" };
  const build = { ...disconnected, name: "Build ASan test archive", labels: ["ubuntu-latest"], steps: [
    disconnected.steps[0],
    { name: "Compile and seal the ASan core archive once", status: "in_progress", conclusion: null },
    { name: "Preserve ASan build diagnostics", status: "pending", conclusion: null },
  ] };
  const scope = { ...allocation, id: 61, name: "scope", conclusion: "success" };
  const shards = { ...allocation, id: 62, name: "ASan core shard (${{ matrix.shard }}/8)", conclusion: "skipped" };
  const guard = { ...allocation, id: 63, name: "ASan + LeakSanitizer (core)", conclusion: "failure",
    steps: [{ name: "Verify every actual shard and complete exact-source union", conclusion: "failure" }] };
  const jobs = [build, scope, shards, guard];
  assert.equal(inspect(jobs, [lost], source).rerunJob, 60);
  assert.equal(inspect([{ ...allocation, name: build.name }, scope, shards, guard], [annotation], source).rerunJob, 60);
  assert.equal(inspect(jobs, [lost]).rerunJob, undefined);
  for (const invalid of [
    [build, scope, guard], [build, scope, shards], [build, scope, { ...shards, conclusion: "success" }, guard],
    [build, scope, shards, { ...guard, steps: [{ name: "Download evidence", conclusion: "failure" }] }],
    [build, scope, shards, guard, { ...shards, id: 64, name: "ASan core shard (1/8)", conclusion: "failure" }],
    [{ ...build, steps: [{ ...build.steps[1], status: "completed", conclusion: "failure" }] }, scope, shards, guard],
  ]) assert.equal(inspect(invalid, [lost], source).rerunJob, undefined);
});

test("Linux archive loss requires skipped consumers and only their upstream guard failure", () => {
  const producer = { ...disconnected, name: "Linux native archive producer", labels: ["ubuntu-latest"],
    steps: [disconnected.steps[0],
      { name: "Produce sealed Linux workspace archive", status: "in_progress", conclusion: null },
      { name: "Stage pinned Linux validation tools", status: "pending", conclusion: null }] };
  const guard = { ...allocation, id: 61, name: "checks (ubuntu-latest)", conclusion: "failure",
    steps: [{ name: "Require every actual Linux lane before collection", conclusion: "failure" }] };
  const prerequisites = ["scope", "Shared workspace frontend", "Linux static quality checks"]
    .map((name, i) => ({ ...allocation, id: 62 + i, name, conclusion: "success" }));
  const consumers = ["Linux default tests (${{ matrix.shard }}/2)", "Linux ignored acceptance"]
    .map((name, i) => ({ ...allocation, id: 65 + i, name, conclusion: "skipped" }));
  const jobs = [producer, guard, ...prerequisites, ...consumers];
  assert.equal(inspect(jobs, [lost]).rerunJob, producer.id);
  for (const notes of [[], [annotation], [lost, lost]]) assert.equal(inspect(jobs, notes).rerunJob, undefined);
  for (const invalid of [
    ...jobs.map(job => jobs.filter(other => other !== job)),
    ...jobs.slice(2).map(job => jobs.map(other => other === job
      ? { ...job, conclusion: job.conclusion === "success" ? "skipped" : "success" } : other)),
    [...jobs, { ...consumers[0], id: 99, name: "Linux default tests (1/2) / execute", conclusion: "success" }],
    [...jobs, { ...guard, id: 99, name: "other failure" }],
    [producer, { ...guard, steps: [{ name: "Upload coverage to Codecov", conclusion: "failure" }] }, ...jobs.slice(2)],
    [{ ...producer, labels: ["self-hosted"] }, ...jobs.slice(1)],
    [{ ...producer, steps: producer.steps.map(s => s.status === "in_progress"
      ? { ...s, status: "completed", conclusion: "failure" } : s) }, ...jobs.slice(1)],
    [{ ...producer, steps: producer.steps.map(s => s.status === "in_progress"
      ? { ...s, name: "Prepare and verify Linux native crash evidence" } : s) }, ...jobs.slice(1)],
  ]) assert.equal(inspect(invalid, [lost]).rerunJob, undefined);
});

test("macOS Host allocation loss requires all archive peers and only the upstream guard failure", () => {
  const host = { ...allocation, name: "macOS native Host", labels: ["macos-latest"] };
  const peers = ["scope", "macOS remaining archive",
    ...macShards.map(i => `macOS remaining tests (${i}/${macShards.length})`)]
    .map((name, i) => ({ ...allocation, id: 70 + i, name, conclusion: "success" }));
  const guard = { ...allocation, id: 61, name: "checks (macos-latest)", conclusion: "failure",
    steps: [{ name: "Require every actual macOS lane before collection", conclusion: "failure" }] };
  const notes = [annotation, { annotation_level: "notice", message: "macOS arm64 capacity constraints" }];
  const jobs = [host, ...peers, guard];
  assert.equal(inspect(jobs, notes).rerunJob, host.id);
  assert.equal(inspect(jobs, notes.slice(1)).rerunJob, undefined);
  for (const invalid of [
    [host, ...peers],
    [host, ...peers.slice(0, -1), guard],
    [host, ...peers, { ...guard, steps: [{ name: "Upload coverage", conclusion: "failure" }] }],
    [{ ...host, runner_id: 1 }, ...peers, guard],
    [{ ...host, steps: [{ name: "Test + coverage (macOS)", conclusion: "failure" }] }, ...peers, guard],
    [...jobs, { ...guard, id: 90, name: "Linux static quality checks" }],
  ]) assert.equal(inspect(invalid, notes).rerunJob, undefined);
});

test("a Host allocation loss with the PR-only native selection needs both skipped archive jobs and a clean Linux producer", () => {
  const lost = { ...archive, name: "macOS native Host" };
  const producer = { ...skippedMatrix, id: 62, name: "macOS remaining archive" };
  const linux = { ...completed, id: 65, name: "Linux native archive producer" };
  const frontend = { ...completed, id: 66, name: "Shared workspace frontend" };
  const guard = { ...macGuard, steps: [{ name: "Accept native-only macOS validation when remaining archive is unnecessary", conclusion: "failure" }] };
  const jobs = [lost, scope, producer, skippedMatrix, guard, linux, frontend];
  assert.equal(inspect(jobs, [allocationFailure]).rerunJob, lost.id);
  assert.equal(inspect(jobs, [capacityNotice]).rerunJob, undefined);
  for (const change of [
    { ...lost, runner_id: 42 }, { ...lost, steps: [{ name: "native tests", conclusion: "failure" }] },
    { ...producer, runner_name: "hosted" }, { ...skippedMatrix, name: "macOS remaining tests (2/4)" },
    { ...linux, conclusion: "skipped" }, { ...guard, steps: [{ name: "Publish", conclusion: "failure" }] },
  ]) assert.equal(inspect(jobs.map(job => job.id === change.id ? change : job), [allocationFailure]).rerunJob, undefined);
});
