#!/usr/bin/env node
// Read-only GitHub Actions timing observations. No workflow dispatches or writes.
import { readFileSync, statSync } from "node:fs";
import { coordinate, prFeedback } from "./pr-feedback.mjs";
import { unallocated } from "./runner-recovery.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const timestamp = value => typeof value === "string" && Number.isFinite(Date.parse(value)) ? Date.parse(value) : null;
const seconds = (start, end) => {
  const a = timestamp(start), b = timestamp(end);
  return a !== null && b !== null && b >= a ? (b - a) / 1000 : null;
};
const unique = rows => [...new Map([...rows].sort((a, b) => (a.run_attempt ?? 0) - (b.run_attempt ?? 0) || (a.id ?? 0) - (b.id ?? 0)).map(row => [row.id, row])).values()];
const sum = rows => rows.reduce((total, value) => total + (value ?? 0), 0);

export function percentile(values, fraction) {
  assert.ok(fraction > 0 && fraction <= 1, "percentile fraction must be in (0, 1]");
  assert.ok(values.every(Number.isFinite), "percentile samples must be finite");
  return values.length ? [...values].sort((a, b) => a - b)[Math.ceil(values.length * fraction) - 1] : null;
}

// GitHub can materialize cancelled dependencies at workflow teardown. Only
// recognize the observed zero/one-second clock inversion with every runner
// field explicitly null. This is accounting evidence only, never a retry hint.
function cancelledBeforeStart(job) {
  const created = timestamp(job.created_at), end = timestamp(job.completed_at);
  return job.status === "completed" && job.conclusion === "cancelled" &&
    job.runner_id === null && job.runner_name === null &&
    job.runner_group_id === null && job.runner_group_name === null &&
    Array.isArray(job.steps) && job.steps.length === 0 &&
    created !== null && end !== null && job.started_at === job.created_at &&
    (created === end || created - end === 1000);
}

// All three read-only reports use the same evidence for chargeable time.
// A synthetic started_at by itself is not evidence of an assigned runner.
export function jobTiming(job) {
  const waiting = unallocated(job), notStarted = cancelledBeforeStart(job);
  const assigned = Number.isSafeInteger(job.runner_id) && job.runner_id > 0 && job.conclusion !== "skipped";
  return {
    unallocated: waiting, cancelledBeforeStart: notStarted,
    dispatchSeconds: waiting ? seconds(job.created_at, job.completed_at) :
      assigned ? seconds(job.created_at, job.started_at) : null,
    executionSeconds: assigned && job.status === "completed" ? seconds(job.started_at, job.completed_at) : null,
  };
}

// On a partial rerun GitHub can give untouched jobs new IDs. Compare only
// within one run. Neither a repeated job name nor an old clock alone proves reuse.
function executionKey(job) {
  // A copied skip can get a new creation/start pair after its original
  // completion. There is no execution interval if no runner or steps existed.
  if (job.status === "completed" && job.conclusion === "skipped" &&
      job.runner_id === null && job.runner_name === null &&
      Array.isArray(job.steps) && !job.steps.length &&
      job.started_at === job.created_at && timestamp(job.created_at) !== null)
    return JSON.stringify(["skipped", job.name, job.labels, job.completed_at]);
  return JSON.stringify([job.name, job.runner_id, job.labels, job.started_at, job.completed_at,
    job.conclusion, job.steps?.map(step => [step.name, step.started_at, step.completed_at, step.conclusion])]);
}

export function attemptExecutions(run) {
  const prior = new Set();
  const previous = run.previousAttempts ?? [];
  assert.ok(Array.isArray(previous), "Previous attempts must be an array");
  return [...previous, run].map((row, index) => {
    if (index < previous.length)
      assert.ok(row.id === run.id && row.head_sha === run.head_sha && row.run_attempt === index + 1 &&
        row.run_attempt < run.run_attempt, "Wrong attempt source");
    assert.ok(Array.isArray(row.jobs ?? []), "Run jobs must be an array");
    const start = timestamp(row.run_started_at);
    const fresh = [];
    let copiedJobs = 0, unknownJobs = 0;
    for (const job of row.jobs ?? []) {
      if (row.run_attempt > 1 && job.status === "completed") {
        const begin = timestamp(job.started_at);
        const end = timestamp(job.completed_at);
        // API timestamps have second precision. A copy can finish exactly at
        // the start of the next attempt. A new job can also start that second.
        if (start !== null && end !== null && end <= start && prior.has(executionKey(job))) {
          copiedJobs++;
          continue;
        }
        if (start === null || (end !== null && end < start) || (begin !== null && begin < start)) {
          unknownJobs++;
          continue;
        }
      }
      fresh.push(job);
    }
    for (const job of fresh) prior.add(executionKey(job));
    return { ...row, jobs: fresh, copiedJobs, unknownJobs };
  });
}

export function summarizeRun(run) {
  const jobs = unique(run.jobs ?? []).map(job => ({
    id: job.id, name: job.name, status: job.status, conclusion: job.conclusion,
    createdAt: job.created_at, startedAt: job.started_at, completedAt: job.completed_at,
    ...jobTiming(job),
  }));
  const counts = { success: 0, failure: 0, skipped: 0, incomplete: 0, other: 0 };
  for (const job of jobs) {
    if (job.status !== "completed") counts.incomplete++;
    else if (job.conclusion === "success") counts.success++;
    else if (job.conclusion === "skipped") counts.skipped++;
    else if (["failure", "timed_out", "cancelled", "action_required", "startup_failure"].includes(job.conclusion)) counts.failure++;
    else counts.other++;
  }
  const missingExecution = jobs.filter(job => job.status === "completed" && job.conclusion !== "skipped" && !job.unallocated && !job.cancelledBeforeStart && job.executionSeconds === null).length;
  const complete = run.status === "completed" && counts.incomplete === 0 && missingExecution === 0 && jobs.length > 0;
  const executed = jobs.filter(job => job.executionSeconds !== null);
  const tail = complete ? [...executed].sort((a, b) => timestamp(b.completedAt) - timestamp(a.completedAt))[0] ?? null : null;
  const starts = jobs.map(job => timestamp(job.createdAt) ?? timestamp(job.startedAt)).filter(value => value !== null);
  const ends = jobs.map(job => timestamp(job.completedAt)).filter(value => value !== null);
  const observedSpan = complete && executed.length && starts.length && ends.length ? (Math.max(...ends) - Math.min(...starts)) / 1000 : null;
  const span = observedSpan !== null && observedSpan >= 0 ? observedSpan : null;
  return {
    id: run.id, workflowId: run.workflow_id, name: run.name, event: run.event,
    attempt: run.run_attempt, status: run.status, conclusion: run.conclusion, url: run.html_url,
    complete, counts, missingExecution,
    missingDispatch: jobs.filter(job => job.conclusion !== "skipped" && !job.cancelledBeforeStart && job.dispatchSeconds === null).length,
    dispatchSeconds: sum(jobs.map(job => job.dispatchSeconds)),
    executionSeconds: sum(jobs.map(job => job.executionSeconds)),
    runnerMinutes: sum(jobs.map(job => job.executionSeconds)) / 60,
    observedJobSpanSeconds: span,
    apiRunSpanSeconds: run.status === "completed" ? seconds(run.created_at, run.updated_at) : null,
    tail, jobs,
  };
}

function historySummary(history, currentIds) {
  const runs = unique(history.runs).filter(run => !currentIds.has(run.id));
  const eligible = runs.filter(run => run.status === "completed" && run.run_attempt === 1 && !["skipped", "neutral"].includes(run.conclusion));
  const durations = eligible.map(run => seconds(run.created_at, run.updated_at)).filter(value => value !== null);
  const counts = {};
  for (const run of runs) counts[run.conclusion ?? run.status] = (counts[run.conclusion ?? run.status] ?? 0) + 1;
  return {
    workflowId: history.workflowId, event: history.event, sampledRuns: runs.length, counts,
    excludedReruns: runs.filter(run => run.run_attempt > 1).length,
    durationSamples: durations.length, apiSpanP50Seconds: percentile(durations, 0.5), apiSpanP95Seconds: percentile(durations, 0.95),
  };
}

export function buildReport(snapshot) {
  const raw = { ...snapshot, runs: unique(snapshot.runs) };
  const runs = raw.runs.map(summarizeRun);
  const latestChecks = new Map();
  for (const check of [...raw.checks].sort((a, b) => a.id - b.id)) latestChecks.set(`${check.app?.id}:${check.name}`, check);
  const latestStatuses = new Map();
  for (const status of [...raw.statuses].sort((a, b) => a.id - b.id)) latestStatuses.set(status.context, status);
  const attempts = raw.runs.flatMap(attemptExecutions).map(row => {
    const { jobs, ...summary } = summarizeRun(row);
    return { ...summary, copiedJobs: row.copiedJobs, unknownJobs: row.unknownJobs,
      unallocatedWaitSeconds: sum(jobs.filter(job => job.unallocated).map(job => job.dispatchSeconds)) };
  });
  return {
    schemaVersion: 1, capturedAt: snapshot.capturedAt ?? new Date().toISOString(), repo: snapshot.repo, sha: snapshot.sha,
    definitions: {
      dispatch: "Job created_at → started_at. Jobs that ended without allocation use created_at → completed_at. Includes waits for upstream needs and dispatch. Exact runnable queue time is unknown.",
      execution: "Runner minutes sum known execution across attempts. The latest jobs retain their reported verdicts. Earlier executions copied into a rerun count once. Skipped and unallocated jobs consume no observed runner minutes. Missing intervals and ambiguous copies stay unknown.",
      workflowSpan: "observedJobSpanSeconds spans first current-attempt job creation to last completion only when all observed jobs complete. apiRunSpanSeconds is created_at → updated_at metadata span, including previous attempts and finalization updates.",
      tail: "Latest-finishing executed job in a complete observed workflow, not a reconstructed DAG critical path.",
      history: "Bounded most-recent completed records per workflow and event; current run IDs excluded. Nearest-rank P50/P95 of API created→updated spans for first-attempt, non-skipped/non-neutral runs, including failures. Configuration/runner changes are not controlled; historical job execution/queue is not inferred.",
      snapshot: "API reads are not atomic; attempts/status can change during collection. No acceptance verdict is inferred from timing.",
    },
    complete: runs.length > 0 && runs.every(run => run.complete) &&
      attempts.length === sum(runs.map(run => run.attempt)) &&
      attempts.every(row => row.complete && !row.unknownJobs),
    knownRunnerMinutes: sum(attempts.map(row => row.executionSeconds)) / 60,
    rerunRunnerMinutes: sum(attempts.filter(row => row.attempt > 1).map(row => row.executionSeconds)) / 60,
    unallocatedWaitSeconds: sum(attempts.map(row => row.unallocatedWaitSeconds)),
    attempts,
    runs,
    history: (raw.histories ?? []).map(history => historySummary(history, new Set(raw.runs.map(run => run.id)))),
    finalChecks: [...latestChecks.values()].map(check => ({ id: check.id, name: check.name, app: check.app?.slug, status: check.status, conclusion: check.conclusion })),
    finalStatuses: [...latestStatuses.values()].map(status => ({ id: status.id, context: status.context, state: status.state })),
    raw,
  };
}

export async function readPages(get, endpoint, key) {
  const rows = [];
  const seen = new Set();
  let expected;
  for (let page = 1; ; page++) {
    const result = await get(`${endpoint}${endpoint.includes("?") ? "&" : "?"}per_page=100&page=${page}`);
    const values = key ? result[key] : result;
    assert.ok(Array.isArray(values), `Invalid GitHub page for ${endpoint}`);
    if (Number.isInteger(result.total_count)) {
      assert.ok(expected === undefined || expected === result.total_count, `GitHub collection changed: ${endpoint}`);
      expected = result.total_count;
    }
    const before = seen.size;
    for (const row of values) seen.add(row.id);
    rows.push(...values);
    if (expected === undefined ? values.length < 100 : seen.size === expected) break;
    assert.ok(seen.size > before && page < 100, `GitHub pagination incomplete or search capped: ${endpoint}`);
  }
  return rows;
}

export async function collectAttempts(get, base, run) {
  assert.ok(Number.isSafeInteger(run.id) && run.id > 0 && Number.isSafeInteger(run.run_attempt) &&
    run.run_attempt > 0, "Missing run identity or attempt");
  const path = base + "/actions/runs/" + run.id;
  const previousAttempts = [];
  for (let n = 1; n <= run.run_attempt; n++) {
    const attemptPath = path + "/attempts/" + n;
    const row = n === run.run_attempt ? run : await get(attemptPath);
    assert.ok(row.id === run.id && row.head_sha === run.head_sha && row.run_attempt === n, "Wrong attempt source");
    const jobs = unique(await readPages(get, attemptPath + "/jobs", "jobs"));
    for (const job of jobs) {
      assert.ok((job.run_id == null || job.run_id === run.id) &&
        (job.run_attempt == null || job.run_attempt === n) &&
        (job.head_sha == null || job.head_sha === run.head_sha), "Wrong job source");
    }
    if (n < run.run_attempt) previousAttempts.push({ ...row, jobs });
    else {
      if (previousAttempts.length) {
        const current = await get(path);
        assert.ok(current.id === run.id && current.head_sha === run.head_sha &&
          current.run_attempt === n, "Workflow attempt changed during collection");
      }
      return { ...run, jobs, previousAttempts };
    }
  }
}

function githubGet(endpoint) {
  return JSON.parse(execFileSync("gh", ["api", "--method", "GET", endpoint], {
    encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  }));
}

// Walk first parents so commits introduced by a multi-parent merge aren't
// counted as separate main pushes. Missing push evidence stays unknown.
export async function mainPushHistory(repo, head, count, get = githubGet) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  assert.match(head, /^[a-f0-9]{40}$/u);
  assert.ok(Number.isInteger(count) && count > 0 && count <= 100);
  const base = `repos/${repo}`;
  const rows = [];
  let sha = head;
  while (sha && rows.length < count) {
    const runs = await readPages(get, `${base}/actions/runs?branch=main&event=push&head_sha=${sha}`, "workflow_runs");
    const attempts = [];
    for (const run of runs) {
      assert.ok(run.head_sha === sha && run.event === "push" && run.head_branch === "main");
      assert.ok(Number.isSafeInteger(run.run_attempt) && run.run_attempt > 0);
      const first = run.run_attempt === 1 ? run : await get(`${base}/actions/runs/${run.id}/attempts/1`);
      assert.ok(first.id === run.id && first.head_sha === sha && first.run_attempt === 1);
      attempts.push({ first, run });
    }
    const failures = attempts.filter(({ first }) => first.status === "completed" && first.conclusion !== "success")
      .sort((a, b) => Date.parse(a.first.updated_at) - Date.parse(b.first.updated_at));
    const firstFailure = failures[0];
    let retryDelaySeconds = null;
    if (firstFailure?.run.run_attempt >= 2) {
      const { first, run } = firstFailure;
      const retry = run.run_attempt === 2 ? run : await get(`${base}/actions/runs/${run.id}/attempts/2`);
      assert.ok(retry.id === run.id && retry.head_sha === sha && retry.run_attempt === 2);
      retryDelaySeconds = seconds(first.updated_at, retry.run_started_at);
    }
    const firstComplete = runs.length > 0 && attempts.every(({ first }) => first.status === "completed");
    const green = runs.length > 0 && runs.every(run => run.status === "completed" && run.conclusion === "success");
    const start = runs.map(run => run.created_at).sort()[0];
    const end = runs.map(run => run.updated_at).sort().at(-1);
    rows.push({ sha, workflows: runs.length, firstPass: failures.length ? false : firstComplete ? true : null,
      firstFailedWorkflow: firstFailure?.run.name ?? null, retryDelaySeconds,
      finalStatus: green ? "success" : runs.length && runs.every(run => run.status === "completed") ? "unsuccessful" : "unknown",
      timeToGreenSeconds: green ? seconds(start, end) : null });
    if (rows.length < count) {
      const commit = await get(`${base}/git/commits/${sha}`);
      assert.equal(commit.sha, sha);
      sha = commit.parents[0]?.sha;
    }
  }
  return rows;
}

export async function collectReport(repo, sha, { get, history = 0 } = {}) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  assert.match(sha, /^[a-f0-9]{40}$/u);
  assert.ok(Number.isInteger(history) && history >= 0 && history <= 100, "history must be 0..100");
  get ??= githubGet;
  const base = `repos/${repo}`;
  const runs = [];
  for (const run of unique(await readPages(get, `${base}/actions/runs?head_sha=${sha}`, "workflow_runs"))) {
    assert.equal(run.head_sha, sha, "GitHub returned another source revision");
    runs.push(await collectAttempts(get, base, run));
  }
  const checks = await readPages(get, `${base}/commits/${sha}/check-runs?filter=all`, "check_runs");
  const statuses = await readPages(get, `${base}/commits/${sha}/statuses`);
  const histories = [];
  const groups = new Map(runs.map(run => [`${run.workflow_id}:${run.event}`, run]));
  if (history) for (const run of groups.values()) {
    const result = await get(`${base}/actions/workflows/${run.workflow_id}/runs?event=${encodeURIComponent(run.event)}&status=completed&per_page=${history}`);
    assert.ok(Array.isArray(result.workflow_runs), "Invalid history page");
    histories.push({ workflowId: run.workflow_id, event: run.event, runs: result.workflow_runs.slice(0, history) });
  }
  return buildReport({ repo, sha, capturedAt: new Date().toISOString(), runs, checks, statuses, histories });
}

export function formatReport(report) {
  const number = value => value === null ? "unknown" : value.toFixed(1);
  const lines = [`${report.repo} @ ${report.sha}`, `Observed ${report.runs.length} workflows; known runner execution ${number(report.knownRunnerMinutes)} min (not billing); snapshot ${report.complete ? "complete" : "incomplete"}.`];
  lines.push(`Reruns used ${number(report.rerunRunnerMinutes)} min. Jobs that ended before assignment waited ${number(report.unallocatedWaitSeconds)}s in total.`);
  for (const row of report.attempts) lines.push(`${row.name} [${row.event}, attempt ${row.attempt}] ${row.status}/${row.conclusion ?? "pending"}: known dispatch ${number(row.dispatchSeconds)}s (${row.missingDispatch} unknown), execution ${number(row.runnerMinutes)} min, job span ${number(row.observedJobSpanSeconds)}s; tail ${row.tail?.name ?? "unknown"}; failed ${row.counts.failure}, skipped ${row.counts.skipped}, incomplete ${row.counts.incomplete}, copied ${row.copiedJobs}, unknown origin ${row.unknownJobs}.`);
  for (const sample of report.history) lines.push(`History workflow ${sample.workflowId} [${sample.event}]: n=${sample.durationSamples}, API span P50=${number(sample.apiSpanP50Seconds)}s P95=${number(sample.apiSpanP95Seconds)}s; conclusions ${JSON.stringify(sample.counts)}; excluded reruns=${sample.excludedReruns}.`);
  lines.push(`Checks: ${report.finalChecks.map(check => `${check.name}=${check.conclusion ?? check.status}`).join(", ") || "none observed"}`);
  lines.push(`Statuses: ${report.finalStatuses.map(status => `${status.context}=${status.state}`).join(", ") || "none observed"}`);
  lines.push(...Object.values(report.definitions));
  return `${lines.join("\n")}\n`;
}

async function main(args) {
  const [repo, sha, ...flags] = args;
  if (sha === "--compare-trial" || sha === "--compare-cohorts") {
    assert.equal(flags.length, 1, "Usage: timing-report.mjs OWNER/REPO " + sha + " FILE");
    const file = statSync(flags[0]);
    assert.ok(file.isFile() && file.size <= 64 * 1024 * 1024, "Expected a trial JSON file of at most 64 MiB");
    const { compareTrial, compareCohorts } = await import("./timing-trial.mjs");
    const compare = sha === "--compare-trial" ? compareTrial : compareCohorts;
    console.log(JSON.stringify(compare(repo, JSON.parse(readFileSync(flags[0], "utf8"))), null, 2));
    return;
  }
  if (sha === "--main-window") {
    assert.equal(flags.length, 2, "Usage: timing-report.mjs OWNER/REPO --main-window FROM TO");
    const { collectMainWindow } = await import("./timing-window.mjs");
    console.log(JSON.stringify(await collectMainWindow(repo, flags[0], flags[1], githubGet), null, 2));
    return;
  }
  if (["--window", "--pr-cost"].includes(sha)) {
    assert.ok(flags.length === 1 || (flags.length === 3 && flags[1] === "--cache-evidence"),
      "Usage: timing-report.mjs OWNER/REPO (--window COUNT | --pr-cost NUMBER) [--cache-evidence FILE]");
    const { collectWindow, collectPullRequestCost } = await import("./timing-window.mjs");
    const collect = sha === "--pr-cost" ? collectPullRequestCost : collectWindow;
    const cache = flags[2] ? JSON.parse(readFileSync(flags[2], "utf8")) : [];
    console.log(JSON.stringify(await collect(repo, Number(flags[0]), githubGet, cache), null, 2));
    return;
  }
  if (sha === "--queue" && flags.length === 1) {
    const queue = JSON.parse(readFileSync(flags[0], "utf8"));
    console.log(JSON.stringify(await coordinate(repo, queue, githubGet, collectReport), null, 2));
    return;
  }
  if (flags[0] === "--pr" && flags.length === 2) {
    console.log(JSON.stringify(await prFeedback(repo, Number(flags[1]), sha, githubGet, collectReport), null, 2));
    return;
  }
  if (flags[0] === "--scheduled" && flags.length === 1) {
    const { collectScheduledAssurance } = await import("./scheduled-assurance.mjs");
    console.log(JSON.stringify(await collectScheduledAssurance(repo, sha, githubGet), null, 2));
    return;
  }
  if (flags[0] === "--main-push-history" && flags.length === 2) {
    console.log(JSON.stringify(await mainPushHistory(repo, sha, Number(flags[1])), null, 2));
    return;
  }
  let history = 0, json = false;
  while (flags.length) {
    const flag = flags.shift();
    if (flag === "--json") json = true;
    else if (flag === "--history" && flags.length) history = Number(flags.shift());
    else throw new Error("Usage: timing-report.mjs OWNER/REPO SHA [--pr NUMBER | --scheduled | --history 0..100] [--json]");
  }
  const report = await collectReport(repo, sha, { history });
  process.stdout.write(json ? `${JSON.stringify(report, null, 2)}\n` : formatReport(report));
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
