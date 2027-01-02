import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { coordinate, prFeedback, stepArea, triage } from "../ci/pr-feedback.mjs";
import test from "node:test";
import { percentile, summarizeRun, buildReport, readPages, collectReport, mainPushHistory } from "../ci/timing-report.mjs";
import { collectMainWindow, collectPullRequestCost, collectWindow, summarizeWindow } from "../ci/timing-window.mjs";

const stamp = seconds => new Date(Date.UTC(2026, 0, 1) + seconds * 1000).toISOString();
const run = (overrides = {}) => ({ id: 1, workflow_id: 10, name: "CI", event: "pull_request", head_sha: "a".repeat(40), run_attempt: 1, status: "completed", conclusion: "success", created_at: stamp(0), updated_at: stamp(120), ...overrides });
const job = (id, created, started, completed, extra = {}) => ({ id, runner_id: 3, name: `job-${id}`, status: "completed", conclusion: "success", created_at: stamp(created), started_at: stamp(started), completed_at: stamp(completed), ...extra });

test("nearest-rank percentiles require samples and do not manufacture zeros", () => {
  assert.equal(percentile([], 0.95), null);
  assert.equal(percentile([10, 1, 2, 3], 0.5), 2);
  assert.equal(percentile([10, 1, 2, 3], 0.95), 10);
  assert.throws(() => percentile([NaN], 0.5), /finite/);
});

test("dispatch intervals, summed execution, workflow span and latest-finishing tail remain distinct", () => {
  const result = summarizeRun({ ...run(), jobs: [job(1, 0, 20, 100), job(2, 0, 5, 60), job(3, 100, 110, 120)] });
  assert.equal(result.dispatchSeconds, 35);
  assert.equal(result.executionSeconds, 145);
  assert.equal(result.runnerMinutes, 145 / 60);
  assert.equal(result.observedJobSpanSeconds, 120);
  assert.equal(result.apiRunSpanSeconds, 120);
  assert.equal(result.tail.name, "job-3");
  assert.equal(result.tail.executionSeconds, 10);
});

test("skipped, queued, invalid timestamps and reruns are never zero-duration successes", () => {
  const result = summarizeRun({ ...run({ run_attempt: 2, status: "in_progress", conclusion: null }), jobs: [
    job(1, 0, 0, 0, { conclusion: "skipped" }),
    job(2, 20, 30, 40, { status: "queued", conclusion: null, started_at: null, completed_at: null }),
    job(3, 50, 40, 30),
  ] });
  assert.equal(result.complete, false);
  assert.equal(result.counts.skipped, 1);
  assert.equal(result.counts.incomplete, 1);
  assert.equal(result.runnerMinutes, 0);
  assert.equal(result.missingExecution, 1);
  assert.equal(result.observedJobSpanSeconds, null);
  assert.equal(result.tail, null);
});

test("duplicate run attempts are counted once and historical failures/skips/reruns remain visible", () => {
  const current = { ...run({ run_attempt: 2 }), jobs: [job(1, 100, 110, 120)] };
  const history = [run({ id: 2 }), run({ id: 3, conclusion: "failure", updated_at: stamp(30) }), run({ id: 4, conclusion: "skipped" }), run({ id: 5, run_attempt: 2 })];
  const report = buildReport({ repo: "o/r", sha: run().head_sha, runs: [run(), current], checks: [], statuses: [], histories: [{ workflowId: 10, event: "pull_request", runs: history }] });
  assert.equal(report.runs.length, 1);
  assert.equal(report.runs[0].attempt, 2);
  assert.equal(report.history[0].counts.failure, 1);
  assert.equal(report.history[0].counts.skipped, 1);
  assert.equal(report.history[0].excludedReruns, 1);
  assert.equal(report.history[0].durationSamples, 2);
  assert.equal(report.history[0].apiSpanP50Seconds, 30);
  assert.equal(report.history[0].apiSpanP95Seconds, 120);
});

test("pagination exhausts all pages, deduplicates IDs later and rejects API truncation", async () => {
  const calls = [];
  const rows = await readPages(async endpoint => { calls.push(endpoint); return { total_count: 101, jobs: calls.length === 1 ? Array.from({ length: 100 }, (_, id) => ({ id })) : [{ id: 100 }] }; }, "repos/o/r/jobs", "jobs");
  assert.equal(rows.length, 101);
  assert.match(calls[1], /page=2/);
  await assert.rejects(readPages(async () => ({ total_count: 101, jobs: [] }), "jobs", "jobs"), /incomplete/);
  const overlaps = [[{ id: 1 }], [{ id: 1 }, { id: 2 }], [{ id: 3 }]];
  const inventory = await readPages(() => ({ total_count: 3, jobs: overlaps.shift() }), "jobs", "jobs");
  assert.deepEqual([...new Set(inventory.map(item => item.id))], [1, 2, 3]);
  await assert.rejects(readPages(() => ({ total_count: 2, jobs: [{ id: 1 }] }), "jobs", "jobs"), /incomplete/);
});

test("collector uses attempt endpoint and bounds historical records while keeping raw evidence", async () => {
  const requests = [];
  const current = run({ run_attempt: 2, run_started_at: stamp(100) });
  const report = await collectReport("o/r", run().head_sha, { history: 3, get: async endpoint => {
    requests.push(endpoint);
    if (endpoint.endsWith("/attempts/1")) return run({ conclusion: "failure" });
    if (endpoint.includes("/attempts/1/jobs")) return { total_count: 1, jobs: [job(9, 0, 10, 90, { conclusion: "failure" })] };
    if (endpoint.endsWith("/actions/runs/1")) return current;
    if (endpoint.includes("/attempts/2/jobs")) return { total_count: 1, jobs: [job(1, 100, 110, 120)] };
    if (endpoint.includes("/workflows/10/runs")) return { workflow_runs: [run({ id: 2 })] };
    if (endpoint.includes("/actions/runs?")) return { total_count: 1, workflow_runs: [current, current] };
    if (endpoint.includes("/check-runs?")) return { total_count: 0, check_runs: [] };
    if (endpoint.includes("/statuses?")) return [];
    throw new Error(endpoint);
  } });
  assert.deepEqual(requests.filter(value => value.includes("/jobs?")).map(value => value.split("/attempts/")[1][0]), ["1", "2"]);
  assert.equal(report.raw.runs[0].previousAttempts[0].jobs[0].id, 9);
  assert.equal(report.knownRunnerMinutes, 90 / 60);
  assert.equal(report.rerunRunnerMinutes, 10 / 60);
  assert.ok(requests.some(value => value.includes("per_page=3") && value.includes("status=completed")));
  assert.equal(report.raw.runs[0].jobs.length, 1);
  assert.equal(report.runs[0].attempt, 2);
  assert.match(report.definitions.dispatch, /needs/);
});

test("real API skipped-only timestamp anomalies never produce negative workflow spans", () => {
  const skipped = summarizeRun({ ...run({ conclusion: "skipped" }), jobs: [job(1, 8, 0, 0, { conclusion: "skipped" })] });
  assert.equal(skipped.observedJobSpanSeconds, null);
  assert.equal(skipped.tail, null);
  const invalid = summarizeRun({ ...run(), jobs: [job(1, 80, 10, 20)] });
  assert.equal(invalid.observedJobSpanSeconds, null);
});

test("a cancelled job with no runner or steps contributes dispatch time only", () => {
  const queued = job(2, 10, 10, 1437, { conclusion: "cancelled", runner_id: 0, runner_name: "", steps: [] });
  const observed = summarizeRun({ ...run(), jobs: [job(1, 0, 0, 60), queued] });
  assert.equal(observed.dispatchSeconds, 1427);
  assert.equal(observed.runnerMinutes, 1);
  assert.equal(observed.counts.failure, 1);
  assert.equal(observed.complete, true);
  assert.equal(observed.tail.name, "job-1");
  const assigned = summarizeRun({ ...run(), jobs: [{ ...queued, runner_id: 12, runner_name: "runner" }] });
  assert.equal(assigned.executionSeconds, 1427);
});

test("main push history records the first failure and retry even if the third attempt passes", async () => {
  const sha = "a".repeat(40);
  const parent = "b".repeat(40);
  const base = run({ head_sha: sha, head_branch: "main", event: "push" });
  const latest = { ...base, run_attempt: 3, updated_at: stamp(1200) };
  const get = async endpoint => {
    if (endpoint.includes("head_sha=" + sha)) return { total_count: 1, workflow_runs: [latest] };
    if (endpoint.endsWith("/attempts/1")) return { ...base, conclusion: "failure" };
    if (endpoint.endsWith("/attempts/2")) return { ...base, run_attempt: 2, run_started_at: stamp(900) };
    if (endpoint.endsWith("/git/commits/" + sha)) return { sha, parents: [{ sha: parent }] };
    if (endpoint.includes("head_sha=" + parent)) return { total_count: 0, workflow_runs: [] };
    assert.fail(endpoint);
  };
  const [retried, missing] = await mainPushHistory("o/r", sha, 2, get);
  assert.equal(retried.retryDelaySeconds, 780);
  assert.equal(retried.firstPass, false);
  assert.equal(retried.timeToGreenSeconds, 1200);
  assert.equal(missing.firstPass, null);
  assert.equal(missing.timeToGreenSeconds, null);
  const pending = { ...base, status: "queued", conclusion: null };
  const [partial] = await mainPushHistory("o/r", sha, 1, async () => ({
    total_count: 2, workflow_runs: [pending, { ...base, id: 2, conclusion: "failure" }],
  }));
  assert.equal(partial.firstPass, false);
  assert.equal(partial.retryDelaySeconds, null);
  assert.equal(partial.timeToGreenSeconds, null);
});


const inspect = (runs, checks = [], statuses = []) => triage(buildReport({ runs, checks, statuses }), 7);
test("PR feedback surfaces failed steps during other work and never infers a retry", () => {
  const failed = job(2, 0, 10, 41, { conclusion: "failure", steps: [
    { name: "Run Playwright", conclusion: "failure", completed_at: stamp(38) },
  ] });
  const result = inspect([run({ run_attempt: 2, run_started_at: stamp(8), status: "in_progress", conclusion: null, jobs: [failed] })]);
  assert.equal(result.action, "diagnose");
  assert.equal(result.pending, true);
  assert.equal(result.issues[0].area, "scenario");
  assert.equal(result.earliestFailureSecondsFromAttempt, 30);
  assert.equal(inspect([run({ run_attempt: 2, jobs: [failed] })]).earliestFailureSecondsFromAttempt, null);
});

test("PR feedback distinguishes absent, cancelled, failed external and completed evidence", () => {
  const good = run({ jobs: [job(1, 0, 10, 20)] });
  const check = { id: 1, name: "check", status: "completed", conclusion: "success" };
  assert.equal(inspect([]).action, "await-evidence");
  assert.equal(inspect([good]).action, "await-evidence");
  assert.equal(inspect([good], [check]).action, "review-required-checks");
  assert.equal(inspect([{ ...good, conclusion: "cancelled" }], [check]).action, "inspect-cancellation");
  assert.equal(inspect([good], [check], [{ id: 3, context: "external", state: "error" }]).action, "diagnose");
  assert.equal(inspect([{ ...good, pull_requests: [{ number: 8 }] }], [check]).action, "await-evidence");
  assert.equal(inspect([good], [{ ...check, status: "queued" }]).action, "await-evidence");
});

test("PR event feedback drops closed or replaced heads before and after collection", async () => {
  const sha = run().head_sha;
  const pr = { number: 7, state: "open", head: { sha } };
  const read = async (rows) => prFeedback("o/r", 7, sha, () => rows.shift(), async () => {
    assert.ok(rows.length);
    return buildReport({ runs: [], checks: [], statuses: [] });
  });
  assert.equal((await read([{ ...pr, state: "closed" }])).action, "discard-stale");
  assert.equal((await read([pr, { ...pr, head: { sha: "b".repeat(40) } }])).action, "discard-stale");
  assert.equal((await read([pr, pr])).candidateReady, false);
});

test("same-head rerun invalidates a failure while collecting the report", async () => {
  const sha = run().head_sha;
  const get = endpoint => endpoint.endsWith("/pulls/7")
    ? { number: 7, state: "open", head: { sha } }
    : run({ run_attempt: 2 });
  const result = await prFeedback("o/r", 7, sha, get, collect);
  async function collect() {
    return buildReport({ runs: [run({ conclusion: "failure", jobs: [] })], checks: [], statuses: [] });
  }
  assert.equal(result.action, "refresh-snapshot");
  assert.equal(result.issues, undefined);
});

test("classify the operation and exclude jobs associated with another PR on the same SHA", () => {
  assert.equal(stepArea("Execute the exact archive cohort"), "tests");
  assert.equal(stepArea("Run validated serial shard and export partial coverage"), "tests");
  assert.equal(stepArea("Test + coverage (macOS)"), "tests");
  assert.equal(stepArea("Run native remaining cases alongside Host"), "tests");
  assert.equal(stepArea("Install nextest"), "environment");
  assert.equal(stepArea("Build test archive"), "build");
  assert.equal(stepArea("Run ESLint"), "static");
  assert.equal(stepArea("Upload coverage"), "coverage");
  assert.equal(stepArea("Unknown operation"), "unknown");
  const unrelated = run({ pull_requests: [{ number: 9 }], conclusion: "failure",
    jobs: [job(20, 0, 10, 20, { conclusion: "failure" })] });
  const result = inspect([unrelated], [{ id: 20, name: "test", status: "completed", conclusion: "failure" }]);
  assert.equal(result.action, "await-evidence");
  assert.deepEqual(result.issues, []);
});

test("a copied skip keeps its original completion when GitHub replaces the start time", () => {
  const skipped = job(1, 8, 8, 8, {
    name: "verified-workspace", conclusion: "skipped", runner_id: null, runner_name: null,
    labels: ["ubuntu-latest"], steps: [],
  });
  const copy = { ...skipped, id: 11, created_at: stamp(102), started_at: stamp(102) };
  const earlier = run({ jobs: [skipped, job(2, 0, 10, 80)] });
  const reportFor = item => buildReport({ checks: [], statuses: [], runs: [run({
    run_attempt: 2, run_started_at: stamp(100), previousAttempts: [earlier],
    jobs: [item, job(12, 100, 105, 115)],
  })] });
  const report = reportFor(copy);
  assert.equal(report.complete, true);
  assert.equal(report.attempts[1].copiedJobs, 1);
  assert.equal(report.attempts[1].unknownJobs, 0);
  assert.equal(report.runs[0].counts.skipped, 1);
  assert.equal(report.knownRunnerMinutes, 80 / 60);
  const fresh = reportFor({ ...copy, completed_at: stamp(102) });
  assert.equal(fresh.attempts[1].copiedJobs, 0);
  assert.equal(fresh.attempts[1].counts.skipped, 1);
  for (const change of [
    { name: "another" }, { labels: ["macos-latest"] }, { completed_at: stamp(9) },
    { runner_id: 17 }, { runner_name: "runner" }, { steps: [{ name: "setup" }] },
    { conclusion: "success" },
  ]) {
    const ambiguous = reportFor({ ...copy, ...change });
    assert.equal(ambiguous.complete, false);
    assert.equal(ambiguous.attempts[1].unknownJobs, 1);
  }
});

test("partial reruns retain earlier verdicts but only charge each actual execution once", () => {
  const measured = { runner_id: 19, labels: ["macos-latest"], steps: [
    { name: "Run tests", started_at: stamp(15), completed_at: stamp(50), conclusion: "success" },
  ] };
  const first = job(1, 0, 10, 60, measured);
  const blocked = job(2, 5, 6, 90, { runner_id: 0, runner_name: "", steps: [], conclusion: "cancelled" });
  const retry = job(12, 100, 105, 120, { ...measured, name: blocked.name, conclusion: "failure" });
  const latest = run({ run_attempt: 3, run_started_at: stamp(130), conclusion: "failure",
    previousAttempts: [
      run({ jobs: [first, blocked], conclusion: "failure" }),
      run({ run_attempt: 2, run_started_at: stamp(100), jobs: [{ ...first, id: 11 }, retry], conclusion: "failure" }),
    ],
    jobs: [{ ...first, id: 21 }, { ...retry, id: 22 }, job(23, 130, 135, 145, { ...measured, name: first.name })],
  });
  const report = buildReport({ runs: [latest], checks: [], statuses: [] });
  assert.equal(report.knownRunnerMinutes, 75 / 60);
  assert.equal(report.rerunRunnerMinutes, 25 / 60);
  assert.equal(report.unallocatedWaitSeconds, 85);
  assert.deepEqual(report.attempts.map(row => row.copiedJobs), [0, 1, 2]);
  assert.equal(report.raw.runs[0].jobs.length, 3);
  assert.equal(report.runs[0].counts.failure, 1);
  assert.equal(triage(report, 7).issues[0].job, 22);

  latest.jobs[0] = { ...first, id: 24, steps: [] };
  const uncertain = buildReport({ runs: [latest], checks: [], statuses: [] });
  assert.equal(uncertain.knownRunnerMinutes, 75 / 60);
  assert.equal(uncertain.complete, false);
  assert.equal(uncertain.attempts[2].unknownJobs, 1);
});

test("a job ending at the rerun boundary is charged once and evidence is scoped to the run", () => {
  const first = job(1, 0, 5, 60, { runner_id: 12 });
  const previous = run({ jobs: [first] });
  const current = run({ run_attempt: 2, run_started_at: stamp(60), previousAttempts: [previous],
    jobs: [{ ...first, id: 8 }, job(9, 60, 60, 65, { runner_id: 12 })] });
  const report = buildReport({ runs: [current, { ...previous, id: 2 }], checks: [], statuses: [] });
  assert.equal(report.knownRunnerMinutes, 115 / 60);
  assert.equal(report.rerunRunnerMinutes, 5 / 60);
  assert.deepEqual(report.attempts.map(row => row.copiedJobs).sort(), [0, 0, 1]);
  for (const earlier of [{ ...previous, id: 2 }, { ...previous, run_attempt: 2 }, { ...previous, head_sha: "b".repeat(40) }]) {
    assert.throws(() => buildReport({ runs: [{ ...current, previousAttempts: [earlier] }], checks: [], statuses: [] }), /attempt source/i);
  }
  const gap = buildReport({ runs: [{ ...current, previousAttempts: [{ ...previous, jobs: [] }] }], checks: [], statuses: [] });
  assert.equal(gap.complete, false);
  assert.equal(gap.attempts[1].unknownJobs, 1);
  const missingStart = buildReport({ runs: [{ ...current, run_started_at: null }], checks: [], statuses: [] });
  assert.equal(missingStart.complete, false);
  assert.equal(missingStart.attempts[1].unknownJobs, 2);
  assert.equal(missingStart.rerunRunnerMinutes, 0);
});

test("an unallocated cancellation remains visible alongside independent test failures", () => {
  const cancelled = job(1, 0, 1, 200, { conclusion: "cancelled", runner_id: 0, runner_name: "", steps: [] });
  const failed = job(2, 0, 20, 30, { conclusion: "failure",
    steps: [{ name: "Execute the exact archive cohort", conclusion: "failure" }] });
  const report = buildReport({ runs: [run({ conclusion: "failure", jobs: [cancelled, failed] })], checks: [], statuses: [] });
  const diagnosis = triage(report, 7);
  assert.equal(diagnosis.action, "diagnose");
  assert.equal(diagnosis.interrupted, true);
  assert.equal(diagnosis.issues[0].area, "tests");
  assert.equal(report.unallocatedWaitSeconds, 200);
  assert.equal(report.knownRunnerMinutes, 10 / 60);
});

test("a changed attempt during cost collection invalidates the measurement", async () => {
  const current = run({ run_attempt: 2, run_started_at: stamp(100) });
  const get = endpoint => {
    if (endpoint.includes("/actions/runs?")) return { workflow_runs: [current] };
    if (endpoint.endsWith("/attempts/1")) return run();
    if (endpoint.includes("/jobs?")) return { jobs: [job(1, 0, 10, 40)] };
    if (endpoint.endsWith("/actions/runs/1")) return run({ run_attempt: 3 });
    throw Error(endpoint);
  };
  await assert.rejects(collectReport("o/r", current.head_sha, { get }), /attempt changed/);
});

test("event coordination reserves overlapping paths, respects dependencies and routes repairs to the originating PR", async () => {
  const sha = run().head_sha;
  const active = [{ id: "network", paths: ["core/node"], number: 7, sha }];
  const tasks = ["core", "CORE/node/send.rs", "ui", "core/nodes"].map((path, i) =>
    ({ id: "task-" + i, paths: [path], state: "ready", dependsOn: i === 2 ? ["network"] : [] }));
  const get = () => ({ number: 7, state: "open", head: { sha } });
  let checks = [];
  const next = () => coordinate("o/r", { active, tasks }, get, async () => buildReport({ runs: [], checks, statuses: [] }));
  assert.equal((await next()).task, "task-3");
  tasks[0].state = "working";
  assert.equal((await next()).action, "resolve-conflict");
  tasks[0].state = "ready";
  tasks[3].state = "working";
  assert.equal((await next()).action, "continue");
  checks = [{ id: 1, name: "external", status: "completed", conclusion: "failure" }];
  const repair = await next();
  assert.equal(repair.action, "repair");
  assert.equal(repair.number, 7);
  assert.equal(repair.sha, sha);
  active[0].corrections = 2;
  assert.equal((await next()).action, "isolate-failure");
  assert.equal((await coordinate("o/r", { active, tasks, mainBlocked: true })).action, "restore-main");
  active[0].sha = "b".repeat(40);
  assert.equal((await next()).action, "discard-stale");
  tasks[1].paths = ["../escape"];
  await assert.rejects(next, /literal/);
});

test("a broken API or oversized queue cannot silently admit new work", async () => {
  const active = [{ id: "one", number: 1, paths: ["docs"], sha: run().head_sha }];
  await assert.rejects(coordinate("o/r", { active, tasks: [] }, () => { throw Error("offline"); }), /offline/);
  await assert.rejects(coordinate("o/r", { active: Array(3).fill(active[0]), tasks: [] }), /two/);
  assert.equal((await coordinate("o/r", { active: [], tasks: [] })).action, "idle");
});

const assigned = { runner_id: 3, runner_name: "hosted", labels: ["ubuntu-latest"], steps: [] };
const sampleJob = (id, begin, end, extra = {}) => job(id, 0, begin, end, { ...assigned, ...extra });
const prRun = (id, jobs, extra = {}) => run({ id, jobs, pull_requests: [{ number: 493 }], ...extra });
const policy = { strict: true, checks: [{ context: "CodeQL", app_id: 57789 }, { context: "scan", app_id: 15368 }] };
const bound = (id, name, appId, end, extra = {}) => ({ id, name, app: { id: appId },
  head_sha: run().head_sha, status: "completed", conclusion: "success", completed_at: stamp(end), ...extra });

test("cancelled dependencies with a null runner and no execution interval leave lifetime cost usable", () => {
  const abandoned = sampleJob(1, 0, 9, { created_at: stamp(10), started_at: stamp(10),
    conclusion: "cancelled", runner_id: null, runner_name: null, runner_group_id: null, runner_group_name: null });
  const inspect = item => summarizeWindow({ runs: [prRun(1, [item, sampleJob(2, 0, 60)])], allocations: new Set([1]) });
  for (const end of [9, 10]) {
    const item = { ...abandoned, completed_at: stamp(end) };
    const view = inspect(item);
    assert.equal(view.jobs.cancelledBeforeStart, 1);
    assert.equal(view.jobs.unknown, 0);
    assert.equal(view.jobs.unallocated, 0);
    assert.equal(view.jobs.confirmedAllocationFailures, 0);
    assert.equal(view.jobs.dispatch.n, 1);
    assert.equal(view.candidates[0].incomplete, false);
    assert.equal(view.candidates[0].runnerMinutes, 1);
    assert.equal(summarizeRun(prRun(1, [item])).missingExecution, 0);
  }
  for (const change of [{ runner_name: "runner" }, { runner_group_id: 9 }, { runner_id: undefined },
    { steps: [{ name: "Set up job" }] }, { status: "queued" }, { conclusion: "failure" },
    { completed_at: stamp(11) }, { completed_at: stamp(7) }, { started_at: null }, { created_at: stamp(9) }]) {
    const view = inspect({ ...abandoned, ...change });
    assert.equal(view.jobs.unknown, 1);
    assert.equal(view.candidates[0].incomplete, true);
  }
});

test("single-run and window reports require runner evidence even when the timestamps look usable", () => {
  for (const runner_id of [null, undefined, 0, -1]) {
    const sample = prRun(1, [sampleJob(1, 0, 60, { runner_id })]);
    assert.equal(summarizeRun(sample).missingExecution, 1);
    assert.equal(summarizeWindow({ runs: [sample] }).jobs.unknown, 1);
  }
  const lost = sampleJob(1, 0, 60, { conclusion: "failure", runner_id: 0, runner_name: "" });
  const result = summarizeRun(prRun(1, [lost]));
  assert.equal(result.runnerMinutes, 0);
  assert.equal(result.dispatchSeconds, 60);
  assert.equal(result.jobs[0].unallocated, true);
});

test("an ambiguous copy excludes only its own candidate from demand estimates", () => {
  const original = prRun(1, [sampleJob(1, 0, 60)]);
  const retry = prRun(1, [sampleJob(2, 1, 61), sampleJob(3, 120, 180)], {
    run_attempt: 2, run_started_at: stamp(120), previousAttempts: [original],
  });
  const other = prRun(2, [sampleJob(4, 0, 180)], { head_sha: "b".repeat(40) });
  const view = summarizeWindow({ runs: [retry, other] });
  assert.equal(view.jobs.ambiguousCopies, 1);
  assert.equal(view.jobs.runnerMinutes, 5);
  assert.equal(view.candidates[0].incomplete, true);
  assert.equal(view.events.pull_request.runnerMinutesPerCandidate.missing, 1);
  assert.equal(view.events.pull_request.platformMinutesPerCandidate.linux.mean, 3);
});

test("scheduled runs on one commit are separate arrivals and demand includes only measurable candidates", () => {
  const schedule = (id, jobs) => run({ id, jobs, event: "schedule", created_at: stamp(id * 600) });
  const view = summarizeWindow({ runs: [
    schedule(1, [sampleJob(1, 600, 660), sampleJob(2, 610, 730, { labels: ["macos-latest"] })]),
    schedule(2, [sampleJob(3, 1200, 1380)]),
    schedule(3, [sampleJob(4, 1800, 1810, { runner_id: null })]),
  ] });
  const event = view.events.schedule;
  assert.equal(event.candidates, 3);
  assert.equal(event.runnerMinutesPerCandidate.n, 2);
  assert.equal(event.runnerMinutesPerCandidate.missing, 1);
  assert.equal(event.runnerMinutesPerCandidate.mean, 3);
  assert.equal(event.platformMinutesPerCandidate.linux.mean, 2);
  assert.equal(event.platformMinutesPerCandidate.macos.mean, 1);
  assert.equal(event.platformMinutesPerCandidate.macos.p95, 2);
  assert.equal(event.platformMinutesPerCandidate.macos.n, 2);
  assert.equal(event.platformMinutesPerCandidate.macos.missing, 1);
});

test("WebKit and mutation collectors do not double count a proven same-attempt prerequisite failure", () => {
  for (const [path, producer, consumer, step] of [
    [".github/workflows/e2e-ui.yml", "WebKit portable partition (2/2)", "WebKit portable evidence", "Require both WebKit partitions"],
    [".github/workflows/mutants.yml", "Complete unmutated workspace baseline", "mutants", "Require all planned work and runner contracts"],
  ]) {
    const source = sampleJob(1, 0, 20, { name: producer, conclusion: "failure", steps: [
      { name: producer.startsWith("WebKit") ? "Run real React portable workflows (mocked IPC boundary)" : "Execute and seal complete baseline", conclusion: "failure", completed_at: stamp(17) },
    ] });
    const guard = sampleJob(2, 21, 23, { name: consumer, conclusion: "failure", steps: [{ name: step, conclusion: "failure" }] });
    const inspect = jobs => summarizeWindow({ runs: [prRun(3, jobs, { path })] });
    assert.deepEqual(inspect([source, guard]).rankings.failures, [{ name: producer, value: 1 }]);
    assert.equal(inspect([source, guard]).jobs.knownSeconds, 22);
    if (producer.startsWith("WebKit")) assert.equal(inspect([source, guard]).candidates[0].firstTestFailure, 17);
    for (const jobs of [[guard], [{ ...source, conclusion: "success" }, guard],
      [source, { ...guard, steps: [...guard.steps, { name: "Upload", conclusion: "failure" }] }]]) {
      assert.ok(inspect(jobs).rankings.failures.some(row => row.name === consumer));
    }
    const split = summarizeWindow({ runs: [prRun(3, [source], { path }), prRun(4, [guard], { path })] });
    assert.equal(split.rankings.failures.length, 2);
  }
});

test("window counts actual intervals once, with half-open peaks, job phases and observed PR history", () => {
  const original = sampleJob(15, 0, 60, { name: "build", steps: [{ name: "Compile archive", started_at: stamp(1), completed_at: stamp(58) }] });
  const failure = sampleJob(16, 60, 120, { name: "Linux default tests (2/2) / execute", conclusion: "failure",
    steps: [{ name: "Execute the exact archive cohort", conclusion: "failure", started_at: stamp(60), completed_at: stamp(117) }] });
  const guard = sampleJob(17, 120, 123, { name: "checks (ubuntu-latest)", conclusion: "failure",
    steps: [{ name: "Require every actual Linux lane before collection", conclusion: "failure", completed_at: stamp(122) }] });
  const runs = [
    prRun(1, [{ ...original, id: 25 }, sampleJob(26, 130, 160, { name: failure.name })],
      { run_attempt: 2, run_started_at: stamp(130), previousAttempts: [prRun(1, [original, failure, guard], { path: ".github/workflows/ci.yml", conclusion: "failure" })] }),
    prRun(2, [sampleJob(30, 58, 65, { conclusion: "cancelled", labels: ["windows-2022"] })], { head_sha: "b".repeat(40), conclusion: "cancelled" }),
    prRun(3, [sampleJob(31, 120, 130, { labels: ["macos-latest"] })], { event: "merge_group" }),
  ];
  const report = summarizeWindow({ runs });
  assert.equal(report.peak, 2);
  assert.equal(report.jobs.knownSeconds, 170);
  assert.equal(report.jobs.cancelledSeconds, 7);
  assert.equal(report.jobs.retrySeconds, 30);
  assert.equal(report.jobs.copies, 1);
  assert.equal(report.jobs.steps.build.total, 57);
  assert.equal(report.events.merge_group.knownSeconds, 10);
  assert.equal(report.platforms.linux.peak, 1);
  assert.equal(report.prs[493].heads, 2);
  assert.equal(report.prs[493].knownSeconds, 160);
  assert.equal(report.candidates[0].firstTestFailure, 117);
  assert.equal(report.candidates[0].requiredGreen, null);
  assert.equal(report.rankings.failures.length, 1);
  assert.equal(report.rankings.retry[0].name, failure.name);
  assert.deepEqual(report.rankings.failuresBeforeRerun, [{ name: failure.name, value: 1 }]);
  assert.equal(report.reliability.firstFailures, 1);
  assert.equal(report.reliability.recovered, 1);
});

test("inline macOS counts the upstream failure once, retaining unrelated collector errors", () => {
  const path = ".github/workflows/ci.yml";
  const lost = sampleJob(77, 922, 922, { name: "macOS native Host", labels: ["macos-latest"],
    runner_id: 0, runner_name: "", conclusion: "cancelled" });
  const guard = sampleJob(78, 923, 930, { name: "checks (macos-latest)", conclusion: "failure", steps: [
    { name: "Accept native-only macOS validation when remaining archive is unnecessary", conclusion: "failure" },
  ] });
  const report = jobs => summarizeWindow({ runs: [prRun(8, jobs, { path, conclusion: "failure" })], allocations: new Set([77]) });
  const allocation = report([lost, guard]);
  assert.equal(allocation.candidates[0].firstAllocationFailure, 922);
  assert.equal(allocation.candidates[0].firstFailure, null);
  assert.deepEqual(allocation.rankings.failures, [{ name: lost.name, value: 1 }]);
  assert.equal(allocation.jobs.knownSeconds, 7);

  const failed = sampleJob(79, 10, 922, { name: lost.name, conclusion: "failure", steps: [
    { name: "Run native remaining cases alongside Host", conclusion: "failure", completed_at: stamp(880) },
  ] });
  const executed = report([failed, guard]);
  assert.equal(executed.candidates[0].firstTestFailure, 880);
  assert.equal(report([lost, failed]).candidates[0].firstActionableFailure, 880);
  assert.equal(allocation.events.pull_request.feedback.firstActionableFailure.p50, 922);
  assert.deepEqual(executed.rankings.failures, [{ name: lost.name, value: 1 }]);
  for (const jobs of [
    [guard], [sampleJob(80, 10, 922, { name: lost.name }), guard],
    [lost, { ...guard, steps: [...guard.steps, { name: "Write receipt", conclusion: "failure" }] }],
    [lost, { ...guard, steps: [{ name: "Write receipt", conclusion: "failure" }] }],
    [lost, { ...guard, name: "other job" }],
  ]) assert.equal(report(jobs).candidates[0].firstFailure, 930);
  const split = summarizeWindow({ runs: [prRun(8, [lost], { path }), prRun(9, [guard], { path })] });
  assert.equal(split.candidates[0].firstFailure, 930);
});

test("missing runner, skipped and malformed timing stay separate from provider-confirmed 922s dispatch", () => {
  const lost = sampleJob(77, 922, 922, { name: "macOS native Host", labels: ["macos-latest"],
    runner_id: 0, runner_name: "", conclusion: "cancelled" });
  const cases = [prRun(8, [lost, sampleJob(78, 2, 3, { conclusion: "skipped" }),
    sampleJob(79, 7, 6), sampleJob(80, 2, 4, { runner_id: null })])];
  const observed = summarizeWindow({ runs: cases, allocations: new Set([77]) });
  assert.equal(observed.jobs.knownSeconds, 0);
  assert.equal(observed.jobs.skipped, 1);
  assert.equal(observed.jobs.unknown, 2);
  assert.equal(observed.jobs.unallocated, 1);
  assert.equal(observed.jobs.dispatch.p95, 922);
  assert.equal(observed.candidates[0].firstAllocationFailure, 922);
  assert.equal(summarizeWindow({ runs: cases }).candidates[0].firstAllocationFailure, null);
  assert.equal(observed.jobs.duration.p50, null);
  assert.equal(observed.peak, 0);
  assert.equal(observed.prScopes.unknown.runnerMinutes.n, 0);
  const queued = summarizeWindow({ runs: [prRun(13, [], { status: "queued", conclusion: null })] });
  assert.equal(queued.prScopes.unknown.runnerMinutes.missing, 1);
});

test("required terminal and green times are strict, source-bound and independent of quick feedback", () => {
  const head = run().head_sha;
  const quick = ["health / Source and supply-chain checks", "health / Portable checks (portable-a)", "Frontend unit coverage", "scope"];
  const jobs = [...quick.map((name, i) => sampleJob(80 + i, 0, 20 + i, { name })), sampleJob(92, 10, 40, { name: "scan" })];
  const checks = [bound(91, "CodeQL", 57789, 69), bound(92, "scan", 15368, 40)];
  const candidate = (items, bindings = policy) =>
    summarizeWindow({ runs: [prRun(55, jobs, { path: ".github/workflows/e2e-ui.yml" })], policy: bindings, checks: { [head]: items } }).candidates[0];
  assert.equal(candidate(checks).firstQuickGreen, 23);
  assert.equal(candidate(checks).firstActionableFailure, null);
  assert.equal(candidate(checks).requiredGreen, 69);
  const red = candidate([...checks, bound(94, "CodeQL", 57789, 77, { conclusion: "failure" })]);
  assert.equal(red.requiredTerminal, 77);
  assert.equal(red.requiredGreen, null);
  for (const change of [{ head_sha: "d".repeat(40) }, { app: { id: 15368 } }, { status: "in_progress" }, { completed_at: null }])
    assert.equal(candidate([{ ...checks[0], ...change }, checks[1]]).requiredTerminal, null);
  assert.equal(candidate(checks.slice(0, 1)).requiredGreen, null);
  assert.equal(candidate(checks, { ...policy, strict: false }).requiredGreen, null);
  assert.equal(candidate(checks, { ...policy, checks: [...policy.checks, policy.checks[0]] }).requiredGreen, null);
});

test("window verifies attempts against a stable index and strips untrusted metadata", async () => {
  const source = prRun(12, [], { pull_requests: [], head_branch: "not-in-report", head_repository: { full_name: "fork/repo" } });
  const lost = sampleJob(77, 922, 922, { run_id: 12, run_attempt: 1, head_sha: source.head_sha, runner_id: 0,
    runner_name: "", conclusion: "cancelled", check_run_url: "https://api.github.com/repos/example/repo/check-runs/77" });
  let drift = null, reads = 0;
  const get = async route => {
    assert.match(route, /^repos\/example\/repo\//);
    if (route.endsWith("actions/runs?per_page=50")) return { workflow_runs: [drift && ++reads > 1 ? { ...source, ...drift } : source] };
    if (route.endsWith("/actions/runs/12")) return source;
    if (route.includes("attempts/1/jobs?")) return { jobs: [lost], total_count: 1 };
    if (route.includes("check-runs/77/annotations?")) return [{ id: 8, path: ".github", annotation_level: "failure",
      message: "The job was not acquired by Runner of type hosted even after multiple attempts" }];
    if (route.includes("/commits/") && route.includes("/pulls?")) return [];
    if (route.includes("/pulls?state=all&head=fork%3Anot-in-report&")) return [
      { id: 9, number: 450, head: { sha: "f".repeat(40), repo: source.head_repository, ref: source.head_branch } },
      { id: 10, number: 487, head: { sha: source.head_sha, repo: source.head_repository, ref: source.head_branch } },
    ];
    if (route.endsWith("required_status_checks")) return policy;
    if (route.includes("/check-runs?")) return { total_count: 0, check_runs: [] };
    throw Error("unexpected endpoint " + route);
  };
  const report = await collectWindow("example/repo", 50, get);
  assert.equal(report.repo, "example/repo");
  assert.equal(report.candidates[0].firstAllocationFailure, 922);
  assert.equal(report.prs[487].heads, 1);
  assert.ok(!JSON.stringify(report).includes("not-in-report"));
  drift = { id: 120 };
  assert.equal((await collectWindow("example/repo", 50, get)).runs, 1);
  reads = 0;
  drift = { status: "in_progress" };
  const changing = await collectWindow("example/repo", 50, get);
  assert.equal(changing.runs, 0);
  assert.equal(changing.sampled, 1);
  assert.equal(changing.gaps.length, 1);
  reads = 0;
  drift = { run_attempt: 2 };
  await assert.rejects(collectWindow("example/repo", 50, get), /changed during collection/);
  await assert.rejects(collectWindow("example/repo", 101, get), /1 to 100/);
});

test("historical main observations bind the interval and reject partial or drifting run sets", async () => {
  const repo = "example/repo", from = "2026-01-01T00:00:00Z", to = "2026-01-01T02:00:00Z";
  const source = run({ event: "push", head_branch: "main" });
  const observe = (overrides = {}, total = 1, drift = false) => {
    let reads = 0;
    return collectMainWindow(repo, from, to, async route => {
      if (route.includes("/actions/runs?")) {
        const query = new URLSearchParams(route.split("?")[1]);
        assert.deepEqual(Object.fromEntries(query), { event: "push", branch: "main", created: from + ".." + to, per_page: "100" });
        const id = drift && reads++ ? 2 : 1;
        return { total_count: total, workflow_runs: [{ ...source, id, ...overrides }] };
      }
      if (route.includes("attempts/1/jobs?")) return { jobs: [job(1, 0, 1, 61, { run_id: 1, run_attempt: 1, head_sha: source.head_sha })] };
      if (route.endsWith("required_status_checks")) return policy;
      if (route.includes("/check-runs?")) return { check_runs: [] };
      throw Error("unexpected main request");
    });
  };
  assert.equal((await observe()).candidates[0].runnerMinutes, 1);
  for (const bad of [{ head_branch: "feature" }, { event: "schedule" }, { created_at: stamp(7201) }, { created_at: null }])
    await assert.rejects(observe(bad), /main push/);
  await assert.rejects(observe({}, 101), /incomplete/);
  await assert.rejects(observe({}, 1, true), /membership/);
  await assert.rejects(collectMainWindow(repo, to, from), /interval/);
  await assert.rejects(collectMainWindow(repo, "2026-02-30T00:00:00Z", "2026-04-01T00:00:00Z"), /interval/);
});

test("cache observations bind to original jobs and cannot turn unknown or copied work into hits", () => {
  const head = run().head_sha;
  const runs = [prRun(1, [sampleJob(1, 1, 11), sampleJob(2, 0, 20)])];
  const entry = { head, run: 1, job: 2, attempt: 1, state: "cold" };
  const report = summarizeWindow({ runs, cache: [entry] });
  assert.deepEqual(report.candidates[0].cacheStates, ["cold"]);
  assert.equal(report.cache.cold.knownSeconds, 20);
  assert.equal(report.cache.unknown.knownSeconds, 10);
  for (const patch of [{ job: 9 }, { run: 8 }, { head: "b".repeat(40) }, { attempt: 2 }, { state: "inferred" }])
    assert.throws(() => summarizeWindow({ runs, cache: [{ ...entry, ...patch }] }), /cache/);
  assert.throws(() => summarizeWindow({ runs, cache: [entry, entry] }), /cache/);
});

test("Windows admission projection charges overlap to a passing candidate without rewriting observed time", () => {
  const names = ["windows / Windows workspace build", ...Array.from({ length: 8 }, (_, i) => "windows / Windows workspace tests (" + (i + 1) + "/8)")];
  const windows = names.map((name, i) => sampleJob(100 + i, i ? 60 : 10, i ? 100 : 60, { name }));
  const ui = ["scope", "health / Source and supply-chain checks", "health / Portable checks (portable-a)", "Frontend unit coverage"];
  const quick = ui.map((name, i) => sampleJob(1 + i, 0, 27 + i, { name }));
  const checks = { [run().head_sha]: [bound(99, "CodeQL", 57789, 105)] };
  const evaluate = jobs => summarizeWindow({ policy: { strict: true, checks: policy.checks.slice(0, 1) }, checks, runs: [
    prRun(1, quick, { path: ".github/workflows/e2e-ui.yml" }), prRun(2, jobs, { path: ".github/workflows/ci.yml" }),
  ] }).candidates[0];
  assert.equal(evaluate(windows).requiredGreen, 105);
  assert.deepEqual(evaluate(windows).windowsAfterQuick, { delayedStart: 20, addedTail: 15 });
  assert.equal(evaluate(windows.slice(1)).windowsAfterQuick, null);
  assert.equal(evaluate([...windows, windows[0]]).windowsAfterQuick, null);
  assert.equal(evaluate([{ ...windows[0], conclusion: "failure" }, ...windows.slice(1)]).windowsAfterQuick, null);
});

test("merged PR cost binds the whole branch window and rejects unprovable heads and changing membership", async () => {
  const repo = "example/repo", branch = "fix/trial&event=push", last = "b".repeat(40);
  const pr = { number: 81, state: "closed", created_at: stamp(0), merged_at: stamp(200), commits: 2, merge_commit_sha: "e".repeat(40),
    head: { repo: { full_name: repo }, ref: branch, sha: last }, base: { ref: "main" } };
  const source = [run({ id: 1, pull_requests: [] }), run({ id: 2, head_sha: last, pull_requests: [{ number: 81 }] })]
    .map(item => ({ ...item, head_branch: branch, head_repository: pr.head.repo }));
  const foreign = { ...source[0], id: 3, head_repository: { full_name: "other/repo" } };
  let reads = 0, change = {}, incomplete = false, late = false, committed = source;
  const get = async route => {
    if (route.endsWith("/pulls/81")) return pr;
    if (route.includes("/pulls/81/commits?")) return committed.map(row => ({ sha: row.head_sha }));
    if (route.includes("/actions/runs?")) {
      const query = new URL(route, "https://api.github.com").searchParams;
      assert.equal(query.get("branch"), branch);
      assert.equal(query.get("event"), "pull_request");
      assert.equal(query.get("created"), pr.created_at + ".." + pr.merged_at);
      const items = [{ ...source[0], ...change }, source[1], foreign];
      if (late && ++reads > 1) items.push({ ...source[1], id: 4 });
      return { workflow_runs: items, total_count: items.length };
    }
    const match = route.match(/runs\/(1|2)\/attempts\/1\/jobs/u);
    if (match) {
      const id = Number(match[1]);
      return { total_count: 1, jobs: [sampleJob(id, 1, 61, { run_id: id, run_attempt: 1,
        head_sha: source[id - 1].head_sha, runner_id: incomplete ? null : 5, name: "scan" })] };
    }
    if (route.endsWith("/required_status_checks")) return { ...policy, checks: policy.checks.slice(1) };
    if (route.includes("/check-runs?")) {
      const row = source.find(item => route.includes(item.head_sha));
      return { total_count: 1, check_runs: [bound(row.id, "scan", 15368, 61, { head_sha: row.head_sha })] };
    }
    throw Error("unexpected API read");
  };
  const inspect = () => collectPullRequestCost(repo, 81, get);
  const sample = await inspect();
  assert.equal(sample.prs[81].heads, 2);
  assert.equal(sample.prCost.runnerMinutes, 2);
  assert.equal(sample.prCost.mergeCommit, pr.merge_commit_sha);
  assert.equal(sample.prCost.elapsedSeconds, 200);
  assert.ok(!JSON.stringify(sample).includes(branch));
  incomplete = true;
  assert.equal((await inspect()).prCost.runnerMinutes, null);
  incomplete = false;
  for (change of [{ head_sha: "c".repeat(40) }, { pull_requests: [{ number: 12 }] }])
    await assert.rejects(inspect, /association/);
  change = {};
  for (committed of [source.slice(1), [...source, source[1]], [{ head_sha: "invalid" }, source[1]]])
    await assert.rejects(inspect, /commit inventory/);
  committed = source;
  const large = { ...pr, commits: 251, base: { ...pr.base, sha: "d".repeat(40) } };
  const history = [source[0].head_sha, ...Array.from({ length: 249 }, (_, i) => i.toString(16).padStart(40, "0")), last];
  const compare = (override = {}) => collectPullRequestCost(repo, 81, async route => {
    if (route.endsWith("/pulls/81")) return large;
    if (!route.includes("/compare/")) return get(route);
    assert.ok(route.includes("/compare/" + large.base.sha + "..." + last + "?per_page=100&page="));
    const offset = (Number(route.split("page=").pop()) - 1) * 100;
    return { base_commit: { sha: large.base.sha }, total_commits: history.length,
      commits: history.slice(offset, offset + 100).map(sha => ({ sha })), ...(offset === 200 ? override : {}) };
  });
  assert.equal((await compare()).prCost.runnerMinutes, 2);
  for (const invalid of [{ base_commit: { sha: last } }, { total_commits: 250 }, { commits: [] },
    { commits: history.slice(200).map(sha => ({ sha: sha === last ? source[0].head_sha : sha })) }])
    await assert.rejects(compare(invalid), /commit inventory/);
  late = true;
  await assert.rejects(inspect, /membership/);
  pr.merged_at = null;
  await assert.rejects(inspect, /merged/);
});

test("ASan timing separates waiting after archive publication from shard execution", () => {
  const build = sampleJob(50, 0, 100, { name: "Build ASan test archive" });
  const shards = Array.from({ length: 8 }, (_, i) => {
    const t = 105 + Math.floor(i / 2) * 10;
    return sampleJob(51 + i, t, t + 10, { name: "ASan core shard (" + (i + 1) + "/8)" });
  });
  const measure = jobs => summarizeWindow({ runs: [prRun(81, [build, ...jobs],
    { path: ".github/workflows/sanitizers.yml" })] }).candidates[0].asan;
  const result = measure(shards);
  assert.equal(result.peak, 2);
  assert.equal(result.firstStartSeconds, 5);
  assert.equal(result.lastStartSeconds, 35);
  assert.equal(result.wallSeconds, 45);
  assert.equal(result.runnerSeconds, 80);
  for (const invalid of [shards.slice(1), [...shards, shards[0]], [{ ...shards[0], conclusion: "cancelled" }, ...shards.slice(1)],
    [{ ...shards[0], started_at: stamp(99) }, ...shards.slice(1)]]) assert.equal(measure(invalid), null);
});

test("window distinguishes main pushes and reports the actual platform and intact first-attempt matrices", () => {
  const pushes = ["main", "private-feature-name"].map((head_branch, i) =>
    run({ id: 90 + i, event: "push", head_branch, jobs: [sampleJob(90 + i, 1 + i, 10)] }));
  const shards = Array.from({ length: 8 }, (_, i) =>
    sampleJob(10 + i, 10 * Math.floor(i / 2), 10 * Math.floor(i / 2) + 10, { name: "ASan core shard (" + (i + 1) + "/8)" }));
  const measure = jobs => summarizeWindow({ runs: [...pushes, prRun(80, jobs, { path: ".github/workflows/sanitizers.yml" })] });
  const sample = measure(shards);
  assert.deepEqual(sample.candidates.map(row => row.mainPush), [true, false, false]);
  assert.ok(!JSON.stringify(sample).includes("private-feature-name"));
  assert.deepEqual(sample.candidates[2].matrices.asan, { platform: "linux", shards: 8, peak: 2,
    runnerMinutes: 80 / 60, maxDispatchSeconds: 30, completionSeconds: 40, firstActionableFailure: null });
  for (const jobs of [shards.slice(1), [...shards, shards[0]]])
    assert.equal(measure(jobs).candidates[2].matrices.asan, undefined);
  for (const change of [{ labels: ["windows-2022"] }, { conclusion: "skipped" },
    { runner_id: null }, { conclusion: "cancelled" }]) {
    const first = { ...shards[0], ...change };
    assert.equal(measure([first, ...shards.slice(1)]).candidates[2].matrices.asan, undefined);
  }
});

test("only a strict policy with unique app-bound contexts can identify comparable windows", () => {
  const check = { context: "CodeQL", app_id: 57789 };
  const fingerprint = checks => summarizeWindow({ runs: [], policy: { strict: true, checks } }).policyFingerprint;
  assert.match(fingerprint([check]), /^[a-f0-9]{64}$/);
  for (const checks of [[], [check, check], [{ ...check, app_id: null }], [{ ...check, context: "" }]])
    assert.equal(fingerprint(checks), null);
});

test("window fingerprint ignores binding order and distinguishes the app and context under strict policy", () => {
  const fingerprint = (checks, strict = true) => summarizeWindow({ runs: [], policy: { strict, checks } }).policyFingerprint;
  const value = fingerprint(policy.checks);
  assert.match(value, /^[0-9a-f]{64}$/u);
  assert.equal(fingerprint([...policy.checks].reverse()), value);
  assert.equal(fingerprint(policy.checks, false), null);
  for (const change of [{ context: "other" }, { app_id: 123 }])
    assert.notEqual(fingerprint([{ ...policy.checks[0], ...change }, policy.checks[1]]), value);
});

const trialRepo = "example/repo";
const trialCli = (...args) => spawnSync(process.execPath, [
  fileURLToPath(new URL("../ci/timing-report.mjs", import.meta.url)), trialRepo, "--compare-trial", ...args,
], { encoding: "utf8", env: { ...process.env, PATH: "" } });

test("offline trial CLI requires exactly one local evidence file", () => {
  for (const args of [[], ["one.json", "two.json"]]) {
    const result = trialCli(...args);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /--compare-trial FILE/);
  }
});

// Exercise both real collectors. The earlier draft belongs only to the lifetime
// report, while a feature push shares the main SHA and has a much longer wait.
async function trialArm(number, width, failure, required, wait, draftSeconds) {
  const offset = number * 10000, base = number * 100;
  const sha = index => (base + index).toString(16).padStart(40, "0");
  const source = { head_repository: { full_name: trialRepo }, head_branch: "feature", pull_requests: [{ number }] };
  const task = (id, name, start, end, extra = {}) =>
    job(base + id, offset, offset + start, offset + end, { ...assigned, name, ...extra });
  const suite = (id, event, head, workflow, jobs, extra = {}) => run({
    id: base + id, event, head_sha: sha(head), created_at: stamp(offset), updated_at: stamp(offset + 1000),
    path: ".github/workflows/" + workflow + ".yml", jobs, ...extra,
  });
  const quick = ["scope", "health / Source and supply-chain checks", "health / Portable checks (portable-a)", "Frontend unit coverage"];
  const shards = Array.from({ length: 8 }, (_, i) => {
    const end = failure + 10 * Math.floor(i / width);
    return task(i, "ASan core shard (" + (i + 1) + "/8)", end - 10, end, { conclusion: i ? "success" : "failure" });
  });
  const current = [
    suite(1, "pull_request", 1, "sanitizers", shards, { ...source, conclusion: "failure" }),
    suite(2, "pull_request", 1, "e2e-ui", quick.map((name, i) => task(10 + i, name, 0, 10)), source),
    suite(3, "pull_request", 1, "ci", [task(20, "windows / Windows workspace tests (1/8)", 0, 60, { labels: ["windows-2022"] })], source),
  ];
  const windowRuns = [...current,
    suite(4, "push", 2, "ci", [task(21, "build", 1, 61), task(22, "checks", wait, wait + 60)], { head_branch: "main" }),
    suite(5, "push", 2, "ci", [task(23, "feature", 900, 960)], { head_branch: "feature" }),
    suite(6, "merge_group", 3, "ci", [task(24, "queued", 0, 180)]),
  ];
  const draft = suite(7, "pull_request", 4, "ci", [task(25, "preview (draft)", 0, draftSeconds)], source);
  const costRuns = [...current, draft];
  const get = async path => {
    if (path.endsWith("/pulls/" + number)) return { number, created_at: stamp(offset), merged_at: stamp(offset + 1500),
      state: "closed", base: { ref: "main" }, head: { repo: source.head_repository, ref: source.head_branch, sha: sha(1) },
      commits: 2, merge_commit_sha: sha(2) };
    if (path.includes("/commits?")) return [{ sha: sha(1) }, { sha: sha(4) }];
    if (path.includes("/actions/runs?")) return { workflow_runs: path.includes("event=pull_request") ? costRuns : windowRuns };
    if (path.endsWith("/required_status_checks")) return { strict: true, checks: policy.checks.slice(0, 1) };
    if (path.includes("/check-runs?")) return { check_runs: [bound(base, "CodeQL", 57789, offset + required, { head_sha: sha(1), conclusion: "failure" })] };
    const item = [...windowRuns, draft].find(row => path.includes("/runs/" + row.id + "/attempts/1/jobs?"));
    assert.ok(item, path);
    return { jobs: item.jobs.map(job => ({ ...job, run_id: item.id, run_attempt: 1, head_sha: item.head_sha })) };
  };
  const cache = rows => rows.map(row => ({ head: row.head_sha, run: row.id, attempt: 1, job: row.jobs[0].id, state: "warm" }));
  return { scope: "cross-platform", cacheLayer: "rust", cacheState: "warm",
    window: await collectWindow(trialRepo, 50, get, cache(windowRuns)),
    prCosts: [await collectPullRequestCost(trialRepo, number, get, cache(costRuns)), null] };
}
const trialInput = async () => ({
  change: { platform: "linux", matrix: "asan", parameter: "max-parallel", before: 2, after: 3 },
  minimumSamples: 1, prRequiredToleranceSeconds: 14, mainDispatchToleranceSeconds: 5,
  baseline: await trialArm(10, 2, 510, 900, 100, 420), trial: await trialArm(20, 3, 480, 914, 105, 300),
});

test("cohort observations use complete PR histories and matched main pushes without declaring trial acceptance", async t => {
  const { compareCohorts } = await import("../ci/timing-trial.mjs");
  const { baseline, trial } = await trialInput();
  const input = { baseline, trial };
  mkdirSync("tmp", { recursive: true });
  const work = mkdtempSync("tmp/ci-timing-cohorts-");
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const file = work + "/cohorts.json";
  writeFileSync(file, JSON.stringify(input));
  const result = spawnSync(process.execPath, ["scripts/ci/timing-report.mjs", trialRepo, "--compare-cohorts", file], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  const view = JSON.parse(result.stdout);
  assert.equal(view.outcome, undefined);
  assert.equal(view.observedReductionPercent, 20);
  assert.equal(view.baseline.lifetimeRunnerMinutes.mean, 10);
  assert.equal(view.baseline.lifetimeRunnerMinutes.missing, 1);
  assert.equal(view.trial.firstActionableFailure.p50, 480);
  assert.equal(view.trial.firstFailure.p50, 480);
  assert.equal(view.trial.firstAllocationFailure.n, 0);
  assert.equal(view.trial.firstQuickGreen.p50, 10);
  assert.equal(view.trial.requiredTerminal.p95, 914);
  assert.equal(view.trial.requiredGreen.n, 0);
  assert.equal(view.trial.matchedMainRunnerMinutes.mean, 2);
  assert.equal(view.trial.mainDispatchSeconds.p95, 105);
  assert.equal(view.trial.mergeGroupRunnerMinutes.mean, 3);
  assert.equal(view.trial.ordinaryCandidates, 1);
  trial.window.sampled++;
  assert.equal(compareCohorts(trialRepo, input).trial.matchedMainRunnerMinutes.n, 0);
  trial.window.sampled--;
  const cost = trial.prCosts[0];
  cost.prCost.mergeCommit = "f".repeat(40);
  assert.equal(compareCohorts(trialRepo, input).trial.matchedMainRunnerMinutes.missing, 1);
  cost.candidates[1].incomplete = true;
  assert.equal(compareCohorts(trialRepo, input).observedReductionPercent, null);
  cost.candidates[1].incomplete = false;
  cost.gaps.push("failed collection");
  assert.equal(compareCohorts(trialRepo, input).trial.lifetimeRunnerMinutes.n, 0);
  trial.prCosts.push(cost);
  assert.throws(() => compareCohorts(trialRepo, input), /duplicate/);
});

test("offline trial compares complete lifetimes, first failures, PR terminals and per-main-push dispatch separately", async t => {
  mkdirSync("tmp", { recursive: true });
  const work = mkdtempSync("tmp/ci-timing-trial-");
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const input = await trialInput();
  writeFileSync(work + "/trial.json", JSON.stringify(input));
  const result = trialCli(work + "/trial.json");
  assert.equal(result.status, 0, result.stderr);
  const view = JSON.parse(result.stdout);
  assert.equal(view.outcome, "met");
  assert.equal(view.baseline.lifetimeRunnerMinutes.mean, 10);
  assert.equal(view.trial.lifetimeRunnerMinutes.mean, 8);
  assert.equal(view.trial.lifetimeRunnerMinutes.missing, 1);
  assert.equal(view.runnerMinuteReductionPercent, 20);
  assert.equal(view.trial.firstQuickGreen.p50, 10);
  assert.equal(view.trial.firstActionableFailure.p50, 480);
  assert.equal(view.trial.requiredTerminal.p95, 914);
  assert.equal(view.trial.mainDispatchSeconds.p95, 105);
  assert.equal(view.trial.mainDispatchSeconds.n, 1);
  assert.equal(view.trial.mainRunnerMinutes.total, 2);
  assert.equal(view.trial.matchedMainPushes, 1);
  assert.equal(view.trial.matchedMainRunnerMinutes.total, 2);
  assert.equal(view.trial.mergeGroupRunnerMinutes.total, 3);
  assert.equal(view.trial.matrix.peak.max, 3);
  assert.equal(view.trial.matrix.firstActionableFailure.p50, 480);
});

test("a rapid pass cannot rescue a late failure, a cost increase or a P95 regression", async () => {
  const { compareTrial } = await import("../ci/timing-trial.mjs");
  const input = await trialInput();
  input.trial = await trialArm(20, 3, 481, 915, 106, 480);
  const view = compareTrial(trialRepo, input);
  assert.equal(view.outcome, "missed");
  assert.equal(view.runnerMinuteReductionPercent, -10);
  assert.deepEqual(view.targets, { lifetimeRunnerMinutes: "missed", firstActionableFailure: "missed",
    requiredTerminal: "missed", mainDispatchSeconds: "missed" });
});

test("an exact 20 percent saving survives fractional runner minutes", async () => {
  const { compareTrial } = await import("../ci/timing-trial.mjs");
  const input = await trialInput();
  input.baseline = await trialArm(10, 2, 510, 900, 100, 355);
  input.trial = await trialArm(20, 3, 480, 914, 105, 248);
  const view = compareTrial(trialRepo, input);
  assert.equal(view.targets.lifetimeRunnerMinutes, "met");
  assert.equal(view.runnerMinuteReductionPercent, 20);
});

test("missing tolerances, weak samples, unverified cache and incomplete observations leave trial goals open", async () => {
  const { compareTrial } = await import("../ci/timing-trial.mjs");
  const original = await trialInput();
  for (const alter of [
    data => delete data.minimumSamples,
    data => delete data.mainDispatchToleranceSeconds,
    data => delete data.prRequiredToleranceSeconds,
    data => data.minimumSamples++,
    data => { data.baseline.cacheState = data.trial.cacheState = "unknown"; },
    data => { data.trial.window.candidates[0].cacheStates = []; },
    data => { data.trial.window.candidates[0].cacheStates.push("cold"); },
    data => { data.trial.window.candidates[0].incomplete = true; },
    data => { data.trial.window.candidates[0].firstActionableFailure = null; },
    data => { data.trial.window.candidates[0].requiredTerminal = null; },
    data => { data.trial.window.candidates[1].dispatch.missing = 1; },
    data => { data.trial.window.candidates[0].matrices = {}; },
    data => { data.trial.window.candidates[0].matrices.asan.peak = 4; },
    data => { data.trial.window.gaps.push("missing checks"); },
    data => { data.trial.window.policyFingerprint = "f".repeat(64); },
    data => { data.trial.window.candidates[0].knownSeconds++; },
    data => { data.trial.prCosts[0].prCost.runnerMinutes = null; },
    data => { data.trial.prCosts[0].candidates[0].scope = "draft"; },
    data => { data.trial.prCosts[0].candidates[0].incomplete = true; },
    data => { data.trial.window.candidates[0].head = "f".repeat(40); },
  ]) {
    const input = structuredClone(original);
    alter(input);
    assert.equal(compareTrial(trialRepo, input).outcome, "insufficient", String(alter));
  }
  original.baseline.cacheState = original.trial.cacheState = "unknown";
  const view = compareTrial(trialRepo, original);
  assert.equal(view.runnerMinuteReductionPercent, null);
  assert.equal(view.trial.firstQuickGreen.n, 1);
  assert.equal(view.trial.lifetimeRunnerMinutes.mean, 8);
});

test("unrelated main traffic cannot certify overhead for merged PRs", async () => {
  const { compareTrial } = await import("../ci/timing-trial.mjs");
  for (const merge of [null, "e".repeat(40)]) {
    const input = await trialInput();
    input.trial.prCosts[0].prCost.mergeCommit = merge;
    const report = compareTrial(trialRepo, input);
    assert.equal(report.trial.mainRunnerMinutes.total, 2);
    assert.equal(report.trial.matchedMainPushes, 0);
    assert.equal(report.trial.matchedMainRunnerMinutes.missing, 1);
    assert.equal(report.trial.lifetimeRunnerMinutes.mean, 8);
    assert.equal(report.runnerMinuteReductionPercent, null);
    assert.equal(report.outcome, "insufficient");
  }
});

test("trial input rejects mixed conditions, multiple changes, duplicate records and foreign or missing reports", async () => {
  const { compareTrial } = await import("../ci/timing-trial.mjs");
  const original = await trialInput();
  for (const [alter, message] of [
    [data => delete data.trial.window, /window/],
    [data => data.trial.window = data.trial.prCosts[0], /window/],
    [data => data.trial.window.repo = "other/repo", /window/],
    [data => data.trial.window.runs++, /window/],
    [data => data.trial.window = data.baseline.window, /duplicate/],
    [data => data.trial.prCosts.push(data.trial.prCosts[0]), /duplicate/],
    [data => data.trial.prCosts = data.baseline.prCosts, /duplicate/],
    [data => data.trial.prCosts = [data.trial.window], /pr-cost/],
    [data => data.trial.cacheLayer = "npm", /cache/],
    [data => data.trial.cacheState = "partial", /cache/],
    [data => data.trial.scope = "draft", /scope/],
    [data => data.change.after = data.change.before, /change/],
    [data => data.change.parallelism = 9, /change/],
    [data => data.change.platform = "macos", /change/],
    [data => data.minimumSamples = 0, /minimum/],
    [data => data.prRequiredToleranceSeconds = -1, /tolerance/],
  ]) {
    const input = structuredClone(original);
    alter(input);
    assert.throws(() => compareTrial(trialRepo, input), message);
  }
});

test("assigned job cancellations retain provider causes without inferring test failures or retry authority", async () => {
  const path = ".github/workflows/e2e-ui.yml";
  const name = "Extended Chromium portable (extended-a)";
  const source = prRun(12, [], { path, event: "schedule", run_attempt: 2, run_started_at: stamp(1244), updated_at: stamp(2450) });
  const url = "https://api.github.com/repos/example/repo/check-runs/77";
  const timeout = "The job has exceeded the maximum execution time of 20m0s";
  const priority = "Canceling since a higher priority waiting request for private-group exists";
  const error = message => ({ path: ".github", annotation_level: "failure", message });
  const observe = (notes, patch = {}) => collectWindow("example/repo", 1, async route => {
    if (route.endsWith("actions/runs?per_page=1")) return { workflow_runs: [source] };
    if (route.endsWith("/actions/runs/12")) return source;
    if (route.endsWith("required_status_checks")) return policy;
    if (route.endsWith("/attempts/1")) return { ...source, run_attempt: 1, conclusion: "cancelled" };
    const meta = { name, run_id: 12, head_sha: source.head_sha };
    if (route.includes("/attempts/1/jobs?")) return { jobs: [
      sampleJob(77, 30, 1237, { ...meta, run_attempt: 1, check_run_url: url, conclusion: "cancelled",
        steps: [{ name: "Run tests", conclusion: "success" }], ...patch }),
      sampleJob(78, 1237, 1240, { ...meta, name: "Playwright UI E2E", run_attempt: 1, conclusion: "failure",
        steps: [{ name: "Require complete selected UI matrices", conclusion: "failure" }] }),
    ] };
    if (route.includes("/attempts/2/jobs?")) return { jobs: [sampleJob(79, 1250, 2442, { ...meta, run_attempt: 2 })] };
    if (route.includes("/check-runs/77/annotations?") && notes) return notes;
    throw Error("unavailable");
  });
  const report = await observe([error(timeout), { annotation_level: "warning", path: ".github" },
    error("The operation was canceled.")]);
  assert.deepEqual(report.gaps, []);
  assert.equal(report.jobs.cancellations.timeout.knownSeconds, 1207);
  assert.equal(report.jobs.cancelledSeconds, 1207);
  assert.equal(report.jobs.retrySeconds, 1192);
  assert.equal(report.jobs.knownSeconds, 2402);
  assert.equal(report.candidates[0].firstActionableFailure, 1237);
  assert.equal(report.candidates[0].firstTestFailure, null);
  assert.equal(report.reliability.firstFailures, 1);
  assert.equal(report.reliability.recovered, 1);
  assert.deepEqual(report.rankings.failuresBeforeRerun, [{ name, value: 1 }]);
  const { disconnectMessage } = await import("../ci/runner-recovery.mjs");
  const disconnected = await observe([error(disconnectMessage)]);
  assert.equal(disconnected.jobs.cancellations.disconnected.count, 1);
  assert.equal(disconnected.candidates[0].firstActionableFailure, 1237);
  assert.equal(disconnected.candidates[0].firstTestFailure, null);
  const stale = await observe([error(priority), error("The operation was canceled.")]);
  assert.equal(stale.jobs.cancellations.superseded.count, 1);
  assert.equal(stale.candidates[0].firstActionableFailure, null);
  assert.ok(!JSON.stringify(stale).includes("private-group"));
  const manual = await observe([error("The run was canceled by private-user.")]);
  assert.equal(manual.jobs.cancellations.actor.count, 1);
  assert.ok(!JSON.stringify(manual).includes("private-user"));
  assert.equal(manual.candidates[0].firstActionableFailure, null);
  for (const notes of [[], [error("The operation was canceled.")], [error(timeout), error(priority)],
    [error(timeout + " extra")], [{ ...error(timeout), path: "test.log" }], [error("The job has exceeded the maximum execution time of 40m0s")]]) {
    const unknown = await observe(notes);
    assert.equal(unknown.jobs.cancellations.unknown.count, 1);
    assert.deepEqual(unknown.rankings.failuresBeforeRerun, []);
  }
  for (const incomplete of [await observe(null), await observe([error(timeout)], { check_run_url: url + "0" })]) {
    assert.equal(incomplete.gaps.length, 1);
    assert.equal(incomplete.jobs.cancellations.unknown.count, 1);
    assert.equal(incomplete.jobs.knownSeconds, 2402);
  }
});
