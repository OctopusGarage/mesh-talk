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
});

test("collector uses attempt endpoint and bounds historical records while keeping raw evidence", async () => {
  const requests = [];
  const current = run({ run_attempt: 2 });
  const report = await collectReport("o/r", run().head_sha, { history: 3, get: async endpoint => {
    requests.push(endpoint);
    if (endpoint.includes("/attempts/2/jobs")) return { total_count: 1, jobs: [job(1, 100, 110, 120)] };
    if (endpoint.includes("/workflows/10/runs")) return { workflow_runs: [run({ id: 2 })] };
    if (endpoint.includes("/actions/runs?")) return { total_count: 1, workflow_runs: [current, current] };
    if (endpoint.includes("/check-runs?")) return { total_count: 0, check_runs: [] };
    if (endpoint.includes("/statuses?")) return [];
    throw new Error(endpoint);
  } });
  assert.equal(requests.filter(value => value.includes("/attempts/")).length, 1);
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
