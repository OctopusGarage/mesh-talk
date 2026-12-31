// Advisory only. The host owns subscriptions, GitHub owns merge eligibility.
import assert from "node:assert/strict";

const failures = new Set(["failure", "timed_out", "startup_failure", "action_required", "stale"]);
const finished = new Set(["success", "skipped", "neutral"]);

export const rustExecutionSteps = new Set([
  "Execute the exact archive cohort",
  "Test + coverage (macOS)",
  "Run native remaining cases alongside Host",
  "Execute validated four-worker partition",
  "Test serial ASan partition",
  "Run validated serial shard and export partial coverage",
]);

export function stepArea(step) {
  if (rustExecutionSteps.has(step)) return "tests";
  if (/clippy|eslint|lint|format|prettier|typecheck/i.test(step)) return "static";
  if (/coverage/i.test(step)) return "coverage";
  if (/playwright|browser|e2e|native scenario|Run real React portable workflows/i.test(step)) return "scenario";
  if (/checkout|install|setup|download|upload|restore|cache/i.test(step)) return "environment";
  if (/build|compile|archive/i.test(step)) return "build";
  if (/test|validated .*partition/i.test(step)) return "tests";
  return "unknown";
}

export function triage(report, number) {
  const issues = [];
  const unrelatedJobs = new Set();
  let pending = false, interrupted = false, observed = false;
  for (const run of report.raw.runs) {
    if (run.event !== "pull_request") continue;
    if (run.pull_requests?.length && !run.pull_requests.some(pr => pr.number === number)) {
      for (const job of run.jobs) unrelatedJobs.add(job.id);
      continue;
    }
    observed ||= run.conclusion === "success" && run.jobs.some(job => job.conclusion === "success");
    pending ||= run.status !== "completed" || !run.jobs.length;
    interrupted ||= run.conclusion === "cancelled";
    const before = issues.length;
    for (const job of run.jobs) {
      pending ||= job.status !== "completed";
      interrupted ||= job.conclusion === "cancelled";
      if (!failures.has(job.conclusion)) continue;
      const step = job.steps?.find(item => failures.has(item.conclusion));
      const elapsed = Date.parse(step?.completed_at ?? job.completed_at) - Date.parse(run.run_started_at ?? run.created_at);
      issues.push({ run: run.id, attempt: run.run_attempt, job: job.id, name: job.name,
        step: step?.name ?? null, area: stepArea(step?.name ?? ""), conclusion: job.conclusion,
        secondsFromAttempt: Number.isFinite(elapsed) && elapsed >= 0 && (run.run_started_at || run.run_attempt === 1) ? elapsed / 1000 : null });
    }
    if (issues.length === before && failures.has(run.conclusion))
      issues.push({ run: run.id, attempt: run.run_attempt, name: run.name, area: "workflow", conclusion: run.conclusion });
  }
  for (const check of report.finalChecks) {
    if (unrelatedJobs.has(check.id)) continue;
    if (check.status !== "completed") pending = true;
    else if (check.conclusion === "cancelled") interrupted = true;
    else if (!finished.has(check.conclusion) && !issues.some(issue => issue.job === check.id))
      issues.push({ check: check.id, name: check.name, area: "check", conclusion: check.conclusion });
  }
  for (const status of report.finalStatuses) {
    if (status.state === "pending") pending = true;
    else if (status.state !== "success")
      issues.push({ status: status.id, name: status.context, area: "status", conclusion: status.state });
  }
  const times = issues.map(issue => issue.secondsFromAttempt).filter(Number.isFinite);
  return { action: issues.length ? "diagnose" : interrupted ? "inspect-cancellation" :
    pending || !observed || !report.finalChecks.length ? "await-evidence" : "review-required-checks",
    pending, interrupted, issues, earliestFailureSecondsFromAttempt: times.length ? Math.min(...times) : null };
}

export async function prFeedback(repo, number, expected, get, collect) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  assert.ok(Number.isSafeInteger(number) && number > 0);
  assert.match(expected, /^[a-f0-9]{40}$/u);
  const endpoint = `repos/${repo}/pulls/${number}`;
  const current = async () => {
    const pr = await get(endpoint);
    assert.equal(pr.number, number);
    return pr.state === "open" && pr.head.sha === expected;
  };
  const identity = { schema: 1, repo, number, sha: expected, candidateReady: false };
  if (!await current()) return { ...identity, action: "discard-stale" };
  const report = await collect(repo, expected, { get });
  // A rerun can replace the observed attempt without changing the PR SHA.
  for (const run of report.raw.runs) {
    if (run.event !== "pull_request") continue;
    const latest = await get(`repos/${repo}/actions/runs/${run.id}`);
    if (latest.head_sha !== expected || latest.id !== run.id ||
        latest.run_attempt !== run.run_attempt || latest.status !== run.status ||
        latest.conclusion !== run.conclusion)
      return { ...identity, action: "refresh-snapshot" };
  }
  const result = triage(report, number);
  if (!await current()) return { ...identity, action: "discard-stale" };
  return { ...identity, ...result, capturedAt: report.capturedAt, knownRunnerMinutes: report.knownRunnerMinutes };
}

// The host invokes this once per event or handoff. The task owner supplies the
// inventory. Never execute commands or grant merge authority from queue data.
export async function coordinate(repo, queue, get, collect) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  const { active, tasks } = queue;
  assert.ok(Array.isArray(active) && active.length <= 2, "At most two observed PRs");
  assert.ok(Array.isArray(tasks) && tasks.length <= 100, "Expected at most 100 tasks");
  const identity = { repo, candidateReady: false };
  const items = [...active, ...tasks];
  assert.equal(new Set(items.map(item => item.id)).size, items.length, "Duplicate task ID");
  assert.equal(new Set(active.map(item => item.number)).size, active.length, "Duplicate PR");
  for (const item of items) {
    assert.match(item.id, /^[a-z0-9][a-z0-9-]{0,79}$/u);
    assert.ok(Array.isArray(item.paths) && item.paths.length > 0 && item.paths.length <= 100);
    for (const entry of item.paths) {
      assert.match(entry, /^[\w./-]+$/u);
      assert.ok(entry.split("/").every(part => part && part !== "." && part !== ".."), "Use literal repository paths");
    }
  }
  const executing = tasks.filter(item => item.state === "working");
  assert.ok(executing.length <= 1, "Only one implementation may be in progress");
  for (const item of tasks) {
    assert.ok(["working", "ready"].includes(item.state));
    assert.ok(Array.isArray(item.dependsOn) && item.dependsOn.every(id => typeof id === "string"));
  }
  if (queue.mainBlocked === true) return { ...identity, action: "restore-main" };
  const observations = [];
  for (const item of active) {
    const row = await prFeedback(repo, item.number, item.sha, get, collect);
    observations.push({ ...row, id: item.id });
  }
  const result = { ...identity, observations };
  const repair = observations.find(row => row.action === "diagnose");
  if (repair) {
    const owner = active.find(item => item.id === repair.id);
    return { ...result, action: owner.corrections >= 2 ? "isolate-failure" : "repair",
      task: owner.id, number: owner.number, sha: owner.sha };
  }
  const blocked = observations.find(row => !["review-required-checks", "await-evidence"].includes(row.action));
  if (blocked) return { ...result, action: blocked.action, task: blocked.id };
  const reserved = active.flatMap(item => item.paths.map(entry => entry.toLowerCase()));
  const available = item => item.dependsOn.length === 0 && item.paths.every(entry => {
    const path = entry.toLowerCase();
    return !reserved.some(other => path === other || path.startsWith(other + "/") || other.startsWith(path + "/"));
  });
  if (executing.length) return { ...result, action: available(executing[0]) ? "continue" : "resolve-conflict", task: executing[0].id };
  const next = tasks.find(available);
  return next ? { ...result, action: "start", task: next.id } : { ...result, action: "idle" };
}
