import assert from "node:assert/strict";
import { coordinate, prFeedback, stepArea, triage } from "../ci/pr-feedback.mjs";
import test from "node:test";
import { percentile, summarizeRun, buildReport, readPages, collectReport, mainPushHistory } from "../ci/timing-report.mjs";

const stamp = seconds => new Date(Date.UTC(2026, 0, 1) + seconds * 1000).toISOString();
const run = (overrides = {}) => ({ id: 1, workflow_id: 10, name: "CI", event: "pull_request", head_sha: "a".repeat(40), run_attempt: 1, status: "completed", conclusion: "success", created_at: stamp(0), updated_at: stamp(120), ...overrides });
const job = (id, created, started, completed, extra = {}) => ({ id, name: `job-${id}`, status: "completed", conclusion: "success", created_at: stamp(created), started_at: stamp(started), completed_at: stamp(completed), ...extra });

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
