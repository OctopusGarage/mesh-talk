// Read-only, bounded observations. No acceptance result or recovery authority.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";
import { attemptExecutions, collectAttempts, jobTiming, percentile, readPages } from "./timing-report.mjs";
import { stepArea } from "./pr-feedback.mjs";
import { releaseSourceChecks, uiPrerequisites } from "./required-checks.mjs";
import { allocationMessage, confirmedRunnerError, disconnectMessage, failedOnlyAt, macNativeGuard } from "./runner-recovery.mjs";

const positive = n => Number.isSafeInteger(n) && n > 0;
const time = s => typeof s === "string" && Number.isFinite(Date.parse(s)) ? Date.parse(s) / 1000 : null;
const delta = (a, b) => a !== null && b !== null && b >= a ? b - a : null;
const earliest = times => times.filter(Number.isFinite).sort((a, b) => a - b)[0] ?? null;
const total = times => times.reduce((sum, seconds) => sum + (seconds ?? 0), 0);
export function stats(samples) {
  const values = samples.filter(Number.isFinite);
  return { n: values.length, missing: samples.length - values.length,
    missingFraction: samples.length ? 1 - values.length / samples.length : null,
    total: total(values), p50: percentile(values, 0.5), p95: percentile(values, 0.95), max: percentile(values, 1) };
}
const group = (rows, key, summarize) => Object.fromEntries(
  [...Map.groupBy(rows, key)].map(([name, items]) => [name, summarize(items)]),
);
function peak(rows) {
  const events = rows.filter(row => row.duration > 0).flatMap(row => [[row.begin, 1], [row.end, -1]]);
  let current = 0, maximum = 0;
  for (const [, change] of events.sort(([a, x], [b, y]) => a - b || x - y)) {
    current += change;
    maximum = Math.max(current, maximum);
  }
  return maximum;
}
function platform(labels = []) {
  const label = labels.join(" ").toLowerCase();
  return ["macos", "windows", "linux"].find(os => label.includes(os)) ?? (label.includes("ubuntu") ? "linux" : "unknown");
}
function phase(name) {
  if (/upload|publish|save .*cache/i.test(name)) return "upload";
  if (/download|restore|checkout|setup|install/i.test(name)) return "setup";
  return stepArea(name);
}
function nativeRejection(job, run) {
  if (run.path !== ".github/workflows/ci.yml" || job.name !== "checks (macos-latest)" ||
      !failedOnlyAt(job, macNativeGuard)) return false;
  const hosts = run.jobs.filter(item => item.name === "macOS native Host");
  return hosts.length === 1 && ["failure", "timed_out", "cancelled"].includes(hosts[0].conclusion);
}
// Only collapse the exact guard in an attempt with a failed prerequisite.
// Keep all job intervals, including the work done by a rejecting collector.
function downstreamRejection(job, run) {
  const rejected = (name, step, producers) => job.name === name && failedOnlyAt(job, step) &&
    run.jobs.some(peer => producers.test(peer.name) && ["failure", "timed_out", "cancelled"].includes(peer.conclusion));
  switch (run.path) {
    case ".github/workflows/ci.yml":
      return nativeRejection(job, run) ||
        rejected("checks (ubuntu-latest)", "Require every actual Linux lane before collection",
          /^Linux (?:native archive producer|static quality checks|default tests \([12]\/2\) \/ execute|ignored acceptance \/ execute)$/u) ||
        rejected("checks (macos-latest)", "Require every actual macOS lane before collection",
          /^macOS (?:native Host|remaining archive|remaining tests \([1-4]\/4\))$/u);
    case ".github/workflows/sanitizers.yml":
      return rejected("ASan + LeakSanitizer (core)", "Verify every actual shard and complete exact-source union",
        /^(?:Build ASan test archive|ASan core shard \([1-8]\/8\))$/u);
    case ".github/workflows/mutants.yml":
      return rejected("mutants", "Require all planned work and runner contracts",
        /^(?:runner-contract|Plan complete rotating mutation sample|Complete unmutated workspace baseline|Workspace mutation sample \(\d+\))$/u);
    case ".github/workflows/e2e-ui.yml": {
      const shards = /^ui-lane-a \/ Full UI regression \(shard \d+\/\d+\)$/u;
      return rejected("WebKit portable evidence", "Require both WebKit partitions", /^WebKit portable partition \([12]\/2\)$/u) ||
        rejected("Full Linux UI regression", "Require all browser shards", shards) ||
        rejected("Chromium portable evidence", "Require all full Chromium shards", shards) ||
        rejected("Playwright UI E2E", "Require complete selected UI matrices",
          /^(?:Full Linux UI regression|Chromium portable evidence|WebKit portable evidence|Firefox portable UI|Optional pack UI and asset check|Extended Chromium portable \(.+\))$/u);
    }
    default: return false;
  }
}
// Advisory labels only. A generic cancellation may accompany either a job
// deadline or a superseded candidate. Never export the raw concurrency key.
function cancellationReason(notes, elapsed) {
  const errors = notes.filter(note => note.annotation_level === "failure" &&
    !(note.path === ".github" && note.message === "The operation was canceled."));
  if (errors.length !== 1 || errors[0].path !== ".github") return "unknown";
  const { message } = errors[0];
  if (typeof message !== "string") return "unknown";
  if (message === disconnectMessage) return "disconnected";
  if (/^The run was canceled by [a-zA-Z0-9-]+(?:\[bot\])?\.?$/u.test(message)) return "actor";
  if (/^Canceling since a higher priority waiting request for .+ exists$/u.test(message)) return "superseded";
  const limit = /^The job has exceeded the maximum execution time of (?:(\d{1,2})h)?(\d{1,3})m([0-5]?\d)s$/u.exec(message);
  if (limit) {
    const seconds = Number(limit[1] ?? 0) * 3600 + Number(limit[2]) * 60 + Number(limit[3]);
    if (seconds > 0 && elapsed >= seconds) return "timeout";
  }
  return "unknown";
}

function measure(job, run, allocations, cancellations) {
  const begin = time(job.started_at), end = time(job.completed_at);
  const skipped = job.conclusion === "skipped";
  const { unallocated: missing, cancelledBeforeStart: notStarted, executionSeconds: duration, dispatchSeconds: dispatch } = jobTiming(job);
  const steps = job.steps ?? [];
  const failed = steps.find(step => ["failure", "timed_out"].includes(step.conclusion));
  const cancellation = job.conclusion === "cancelled" && duration !== null ? cancellations.get(job.id) ?? "unknown" : null;
  const interrupted = cancellation === "timeout" || cancellation === "disconnected";
  const guard = job.conclusion === "failure" && downstreamRejection(job, run);
  return { id: job.id, name: job.name, attempt: run.run_attempt, run: run.id, event: run.event,
    head: run.head_sha, path: run.path, platform: platform(job.labels ?? []), conclusion: job.conclusion,
    begin, end, duration, skipped, missing, notStarted, allocation: missing && allocations.has(job.id),
    dispatch, cancellation,
    failure: interrupted || (!guard && !missing && ["failure", "timed_out"].includes(job.conclusion)),
    failureAt: interrupted ? end : time(failed?.completed_at) ?? end,
    area: interrupted ? "infrastructure" : stepArea(failed?.name ?? ""),
    steps: duration === null ? [] : steps.filter(step => step.conclusion !== "skipped").map(step =>
      ({ phase: phase(step.name), seconds: delta(time(step.started_at), time(step.completed_at)) })) };
}
function usage(rows) {
  const knownSeconds = total(rows.map(row => row.duration));
  const usable = rows.filter(row => !row.skipped && !row.missing && !row.notStarted);
  return { count: rows.length, knownSeconds, runnerMinutes: knownSeconds / 60, peak: peak(rows),
    skipped: rows.filter(row => row.skipped).length, unallocated: rows.filter(row => row.missing).length,
    cancelledBeforeStart: rows.filter(row => row.notStarted).length,
    confirmedAllocationFailures: rows.filter(row => row.allocation).length,
    unknown: usable.filter(row => row.duration === null).length,
    cancelledSeconds: total(rows.filter(row => row.conclusion === "cancelled").map(row => row.duration)),
    retrySeconds: total(rows.filter(row => row.attempt > 1).map(row => row.duration)),
    duration: stats(usable.map(row => row.duration)), dispatch: stats(rows.filter(row => !row.skipped && !row.notStarted).map(row => row.dispatch)) };
}

// The current strict configuration is a reference for the sample, not a
// reconstruction of historical branch rules. Ignore similarly named apps.
function strictBindings(policy) {
  const bindings = policy?.checks;
  if (policy?.strict !== true || !Array.isArray(bindings) || !bindings.length ||
      !bindings.every(item => positive(item?.app_id) && typeof item.context === "string" && item.context.trim()) ||
      new Set(bindings.map(item => item.context)).size !== bindings.length) return null;
  return bindings;
}

function required(policy, checks, head, start, runs) {
  const empty = { requiredTerminal: null, requiredGreen: null };
  const bindings = strictBindings(policy);
  if (!bindings || !checks) return empty;
  const actions = new Set(runs.flatMap(run => run.jobs.map(job => job.id)));
  const selected = [];
  for (const { context, app_id } of bindings) {
    const check = checks.filter(c => c.head_sha === head && c.name === context && c.app?.id === app_id)
      .sort((a, b) => b.id - a.id)[0];
    if (!positive(check?.id) || check.status !== "completed" || !check.conclusion ||
        (app_id === 15368 && !actions.has(check.id)) || delta(start, time(check.completed_at)) === null) return empty;
    selected.push(check);
  }
  const terminal = Math.max(...selected.map(check => time(check.completed_at))) - start;
  return { requiredTerminal: terminal, requiredGreen: selected.every(check => check.conclusion === "success") ? terminal : null };
}

function association(run) {
  const prs = run.pull_requests ?? [];
  return prs.length === 1 && positive(prs[0].number) ? prs[0].number : null;
}
function observedScope(rows) {
  const active = rows.filter(row => row.duration !== null);
  if (active.some(row => row.name.endsWith(" (draft)"))) return "draft";
  if (active.some(row => row.name.startsWith("windows / Windows workspace tests (")) &&
      active.some(row => row.name.startsWith("ASan core shard ("))) return "cross-platform";
  return "unknown";
}
// Translate one intact Windows lane without changing its execution times or
// claiming a scheduling improvement. A retry invalidates this simple model.
function projectWindows(rows, start, quick, green) {
  if (quick === null || green === null || rows.some(row => row.attempt > 1)) return null;
  const jobs = releaseSourceChecks.filter(name => name.startsWith("windows / ")).map(name =>
    rows.filter(row => row.path === ".github/workflows/ci.yml" && row.name === name));
  if (!jobs.length || jobs.some(matches => matches.length !== 1 || matches[0].duration === null ||
      matches[0].conclusion !== "success")) return null;
  const begin = jobs.find(([job]) => job.name === "windows / Windows workspace build")?.[0].begin;
  const end = Math.max(...jobs.map(([job]) => job.end));
  if (!Number.isFinite(begin) || begin < start || end > start + green) return null;
  const delayedStart = Math.max(0, start + quick - begin);
  return { delayedStart, addedTail: Math.max(0, end + delayedStart - start - green) };
}
// Elapsed since the producer finished includes matrix throttling and dispatch.
// A partial or repeated matrix has no single first-pass schedule.
function asanTiming(runs, rows) {
  const sources = runs.filter(run => run.path === ".github/workflows/sanitizers.yml");
  if (sources.length !== 1 || sources[0].run_attempt !== 1) return null;
  const jobs = rows.filter(row => row.run === sources[0].id);
  const builds = jobs.filter(row => row.name === "Build ASan test archive");
  const shards = jobs.filter(row => row.name.startsWith("ASan core shard "));
  if (builds.length !== 1 || builds[0].conclusion !== "success" || builds[0].duration === null ||
      shards.length !== 8 || new Set(shards.map(row => row.name)).size !== shards.length ||
      shards.some(row => !/^ASan core shard \([1-8]\/8\)$/u.test(row.name) ||
        row.conclusion !== "success" || row.duration === null || row.begin < builds[0].end)) return null;
  const start = builds[0].end;
  return { peak: peak(shards), runnerSeconds: total(shards.map(row => row.duration)),
    firstStartSeconds: Math.min(...shards.map(row => row.begin)) - start,
    lastStartSeconds: Math.max(...shards.map(row => row.begin)) - start,
    wallSeconds: Math.max(...shards.map(row => row.end)) - start };
}

// Observe complete first-attempt shard sets. Overlap is evidence of actual
// execution, never proof of the configured max-parallel value.
export const trialMatrices = {
  asan: { platform: "linux", workflow: "sanitizers", pattern: /^ASan core shard \((\d+)\/(\d+)\)$/u },
  chromium: { platform: "linux", workflow: "e2e-ui", pattern: /^ui-lane-a \/ Full UI regression \(shard (\d+)\/(\d+)\)$/u },
  windows: { platform: "windows", workflow: "ci", pattern: /^windows \/ Windows workspace tests \((\d+)\/(\d+)\)$/u },
  macos: { platform: "macos", workflow: "ci", pattern: /^macOS remaining tests \((\d+)\/(\d+)\)$/u },
};
function matrixTimings(first, start) {
  const result = {};
  for (const [name, { platform, workflow, pattern }] of Object.entries(trialMatrices)) {
    const jobs = first.filter(row => row.path === ".github/workflows/" + workflow + ".yml" && pattern.test(row.name));
    if (!jobs.length || jobs.some(row => row.platform !== platform || row.run !== jobs[0].run ||
        row.duration === null || !["success", "failure", "timed_out"].includes(row.conclusion))) continue;
    const shards = jobs.map(row => row.name.match(pattern));
    if (shards.some(([, index, count]) => Number(count) !== jobs.length || Number(index) < 1 || Number(index) > jobs.length) ||
        new Set(shards.map(([, index]) => Number(index))).size !== jobs.length) continue;
    result[name] = { platform, shards: jobs.length, peak: peak(jobs), runnerMinutes: total(jobs.map(row => row.duration)) / 60,
      maxDispatchSeconds: jobs.some(row => row.dispatch === null) ? null : Math.max(...jobs.map(row => row.dispatch)),
      completionSeconds: delta(start, Math.max(...jobs.map(row => row.end))),
      firstActionableFailure: delta(start, earliest(jobs.filter(row => row.failure).map(row => row.failureAt))) };
  }
  return result;
}

function summarizeCandidate(runs, rows, policy, checks, uncertainRuns) {
  const { event, head_sha: head } = runs[0];
  const starts = runs.map(run => time(run.created_at));
  const start = starts.includes(null) ? null : earliest(starts);
  const first = rows.filter(row => row.attempt === 1);
  const earliestResult = (predicate, field) => delta(start, earliest(first.filter(predicate).map(row => row[field])));
  const quick = uiPrerequisites.map(name => first.filter(row =>
    row.path === ".github/workflows/e2e-ui.yml" && row.name === name));
  const options = new Set(runs.map(association).filter(positive));
  const ambiguous = event === "pull_request" && (options.size > 1 || runs.some(run => run.pull_requests?.length > 1));
  const firstQuickGreen = quick.every(matches => matches.length === 1 && matches[0].conclusion === "success" && matches[0].duration !== null)
    ? delta(start, Math.max(...quick.map(([row]) => row.end))) : null;
  const costs = usage(rows);
  const incomplete = costs.unknown > 0 || runs.some(run => uncertainRuns.has(run.id) || run.status !== "completed" || !run.jobs.length ||
    run.jobs.some(job => job.status !== "completed"));
  const gate = required(ambiguous ? null : policy, checks[head], head, start, runs);
  const firstFailure = earliestResult(row => row.failure && row.duration !== null, "failureAt");
  const firstAllocationFailure = earliestResult(row => row.allocation, "end");
  return { head, event, scope: observedScope(rows), asan: asanTiming(runs, rows),
    mainPush: event === "push" && runs[0].head_branch === "main", matrices: matrixTimings(first, start),
    pr: event === "pull_request" && !ambiguous && options.size === 1 ? [...options][0] : null,
    runs: runs.map(run => run.id), incomplete, ...costs,
    platformMinutes: group(rows, row => row.platform, items => total(items.map(row => row.duration)) / 60),
    firstTestFailure: earliestResult(row => row.failure && row.duration !== null && ["tests", "scenario"].includes(row.area), "failureAt"),
    firstFailure, firstAllocationFailure, firstActionableFailure: earliest([firstFailure, firstAllocationFailure]),
    firstQuickGreen, ...gate,
    windowsAfterQuick: !incomplete && event === "pull_request" ? projectWindows(rows, start, firstQuickGreen, gate.requiredGreen) : null };
}
function ranking(rows, amount) {
  return [...Map.groupBy(rows, row => row.name)].map(([name, items]) => ({ name, value: total(items.map(amount)) }))
    .filter(item => item.value > 0).sort((a, b) => b.value - a.value || a.name.localeCompare(b.name)).slice(0, 12);
}
function reliability(runs, interruptions) {
  const first = runs.map(run => run.previousAttempts?.[0] ?? run);
  const failed = row => ["failure", "timed_out", "startup_failure", "action_required"].includes(row.conclusion) ||
    (row.conclusion === "cancelled" && row.jobs.some(job => interruptions.has(job.id)));
  const retries = runs.filter(run => run.run_attempt > 1);
  const firstFailures = first.filter(failed).length;
  const retriedFailures = retries.filter(run => failed(run.previousAttempts[0])).length;
  const repeated = retries.filter(run => failed(run.previousAttempts[1] ?? run)).length;
  const complete = first.filter(run => run.status === "completed" && run.conclusion !== "skipped");
  const passed = complete.filter(run => run.conclusion === "success").length;
  return { workflows: runs.length, firstFailures, firstPassRate: complete.length ? passed / complete.length : null,
    firstCancelled: first.filter(run => run.conclusion === "cancelled").length,
    retries: retries.length, retriedFailureRate: firstFailures ? retriedFailures / firstFailures : null,
    repeatedFailureRate: retries.length ? repeated / retries.length : null,
    recovered: retries.filter(run => run.conclusion === "success" && run.previousAttempts[0].conclusion !== "success").length };
}
function cacheGroups(jobs, cache) {
  assert.ok(Array.isArray(cache), "expected cache observations");
  const states = new Map();
  const original = new Map(jobs.map(job => [job.id, job]));
  for (const entry of cache) {
    const job = original.get(entry.job);
    assert.ok(job && job.duration !== null && !states.has(job.id) && job.run === entry.run &&
      job.head === entry.head && job.attempt === entry.attempt && ["cold", "partial", "warm"].includes(entry.state),
      "unbound or duplicate cache observation");
    states.set(job.id, entry.state);
  }
  return group(jobs, job => states.get(job.id) ?? "unknown", usage);
}
function candidateKey(run) {
  // Each scheduled or manual invocation is new work even on an unchanged tree.
  if (run.event === "push") return JSON.stringify([run.event, run.head_sha, run.head_branch]);
  if (["pull_request", "merge_group"].includes(run.event)) return JSON.stringify([run.event, run.head_sha]);
  return JSON.stringify([run.event, run.id]);
}
function workload(candidates) {
  const summarize = minutes => {
    const sample = stats(candidates.map(item => item.incomplete ? null : minutes(item)));
    return { ...sample, mean: sample.n ? sample.total / sample.n : null };
  };
  const platforms = new Set(candidates.flatMap(item => Object.keys(item.platformMinutes)));
  return { runnerMinutesPerCandidate: summarize(item => item.runnerMinutes),
    platformMinutesPerCandidate: Object.fromEntries([...platforms].map(platform => [platform,
      summarize(item => item.platformMinutes[platform] ?? 0)])) };
}
export function summarizeWindow({ runs, checks = {}, policy, allocations = new Set(), cancellations = new Map(), cache = [] }) {
  const attempts = runs.flatMap(attemptExecutions);
  const uncertainRuns = new Set(attempts.filter(row => row.unknownJobs > 0).map(row => row.id));
  const jobs = attempts.flatMap(run => run.jobs.map(job => measure(job, run, allocations, cancellations)));
  const interruptions = new Set(jobs.filter(row => row.cancellation && row.failure).map(row => row.id));
  const cacheUsage = cacheGroups(jobs, cache);
  const candidates = [...Map.groupBy(runs, candidateKey).values()].map(items => {
    const ids = new Set(items.map(item => item.id));
    const cacheStates = [...new Set(cache.filter(item => ids.has(item.run)).map(item => item.state))].sort();
    return { ...summarizeCandidate(items, jobs.filter(job => ids.has(job.run)), policy, checks, uncertainRuns), cacheStates };
  });
  const keys = ["firstTestFailure", "firstFailure", "firstAllocationFailure", "firstActionableFailure", "firstQuickGreen", "requiredTerminal", "requiredGreen"];
  const observed = candidates.filter(row => row.pr !== null);
  const finalAttempts = new Map(runs.map(run => [run.id, run.run_attempt]));
  const bindings = strictBindings(policy)?.map(item => JSON.stringify([item.context, item.app_id])).sort();
  return { runs: runs.length, attempts: attempts.length, peak: peak(jobs), reliability: reliability(runs, interruptions),
    from: runs.map(run => run.created_at).sort()[0] ?? null, policyBindings: policy?.checks?.length ?? null,
    policyFingerprint: bindings
      ? createHash("sha256").update(JSON.stringify(bindings)).digest("hex") : null,
    jobs: { ...usage(jobs), copies: total(attempts.map(run => run.copiedJobs)),
      cancellations: group(jobs.filter(row => row.cancellation), row => row.cancellation, usage),
      ambiguousCopies: total(attempts.map(run => run.unknownJobs)),
      steps: group(jobs.flatMap(row => row.steps), step => step.phase, items => stats(items.map(item => item.seconds))) },
    platforms: group(jobs, job => job.platform, usage), cache: cacheUsage,
    events: group(runs, run => run.event, items => {
      const groups = candidates.filter(row => row.event === items[0].event);
      return { ...usage(jobs.filter(row => row.event === items[0].event)), candidates: groups.length, ...workload(groups), reliability: reliability(items, interruptions),
        feedback: Object.fromEntries(keys.map(key => [key, stats(groups.map(item => item[key]))])) };
    }),
    prScopes: group(candidates.filter(row => row.event === "pull_request"), item => item.scope, items => ({
      candidates: items.length, runnerMinutes: stats(items.map(row => row.incomplete ? null : row.runnerMinutes)),
      feedback: Object.fromEntries(keys.map(key => [key, stats(items.map(item => item[key]))])),
    })),
    executions: group(jobs, row => row.attempt === 1 ? "first" : "retry", usage),
    rankings: { execution: ranking(jobs, row => row.duration), dispatch: ranking(jobs, row => row.dispatch),
      retry: ranking(jobs, row => row.attempt > 1 ? row.duration : 0),
      failuresBeforeRerun: ranking(jobs, row => Number((row.failure || row.allocation) && row.attempt < finalAttempts.get(row.run))),
      waste: ranking(jobs, row => row.conclusion === "cancelled" || row.attempt > 1 ? row.duration : 0),
      failures: ranking(jobs, row => Number(row.failure || row.allocation)) },
    prs: group(observed, item => item.pr, items => {
      const ids = new Set(items.flatMap(item => item.runs));
      return { heads: items.length, ...usage(jobs.filter(row => ids.has(row.run))) };
    }),
    candidates,
    limits: "Observed window only. PR totals may be partial. Seconds are independent of billing. Dispatch includes dependencies. Approval timing is unknown. Cache evidence is operator supplied. Failure counts omit known upstream guards and cannot establish causality." };
}

export async function collectWindow(repo, count, get, cache = []) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  assert.ok(Number.isInteger(count) && count >= 1 && count <= 100, "Window must contain 1 to 100 workflows");
  return observe(repo, get, cache, async (read, base) => {
    const { workflow_runs: items } = await read(base + "/actions/runs?per_page=" + count);
    assert.ok(items.length <= count, "Oversized run window");
    return items;
  });
}

// An ordinary rolling window can split a historical push across the cutoff.
export async function collectMainWindow(repo, from, to, get) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  const utc = value => time(value) !== null && new Date(value).toISOString().slice(0, 19) + "Z" === value;
  assert.ok(utc(from) && utc(to) && time(from) < time(to), "Expected an increasing UTC interval");
  const query = new URLSearchParams({ event: "push", branch: "main", created: from + ".." + to, per_page: "100" });
  let membership;
  const report = await observe(repo, get, [], async (read, base) => {
    const { total_count, workflow_runs: items } = await read(base + "/actions/runs?" + query);
    assert.ok(Array.isArray(items) && items.length <= 100 && items.length === total_count,
      "Main window incomplete. Use a shorter interval.");
    assert.ok(items.every(row => row.event === "push" && row.head_branch === "main" &&
      time(row.created_at) !== null && time(row.created_at) >= time(from) && time(row.created_at) <= time(to)),
      "Expected a main push inside the interval");
    const ids = items.map(run => run.id).sort((a, b) => a - b);
    membership ??= ids;
    assert.deepEqual(ids, membership, "Main push membership changed");
    return items;
  });
  return { ...report, interval: { from, to } };
}

// A head window can cut off a PR's early pushes. For a merged PR bind both
// ends of the observation to its source, time range and final commit list.
export async function collectPullRequestCost(repo, number, get, cache = []) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  assert.ok(positive(number), "Invalid PR number");
  const path = "repos/" + repo + "/pulls/" + number;
  const pr = await get(path);
  const elapsedSeconds = delta(time(pr.created_at), time(pr.merged_at));
  const owner = pr.head?.repo?.full_name, branch = pr.head?.ref;
  assert.ok(pr.number === number && pr.base?.ref === "main" && pr.state === "closed" &&
    elapsedSeconds !== null && owner && branch && positive(pr.commits), "Expected a merged main PR with an identifiable source");
  // GitHub caps the PR commit endpoint at 250 even with pagination. For a
  // larger history walk the immutable base..head difference, never a branch.
  const large = pr.commits > 250;
  if (large) assert.ok(pr.commits <= 10000 && [pr.base.sha, pr.head.sha].every(value => typeof value === "string" && /^[0-9a-f]{40}$/u.test(value)),
    "Missing PR commit inventory endpoints");
  const endpoint = large ? "repos/" + repo + "/compare/" + pr.base.sha + "..." + pr.head.sha : path + "/commits";
  const heads = new Set();
  const commits = await readPages(async url => {
    const page = await get(url);
    if (large) assert.ok(page.base_commit?.sha === pr.base.sha && page.total_commits === pr.commits &&
      Array.isArray(page.commits) && page.commits.length === Math.min(100, pr.commits - heads.size),
      "Inconsistent PR commit inventory");
    const items = (large ? page.commits : page).map(commit => ({ id: commit.sha }));
    for (const { id } of items) {
      assert.ok(typeof id === "string" && /^[0-9a-f]{40}$/u.test(id) && !heads.has(id), "Invalid PR commit inventory");
      heads.add(id);
    }
    return large ? { total_count: pr.commits, items } : { items };
  }, endpoint, "items");
  assert.ok(commits.length === pr.commits && heads.has(pr.head.sha), "Incomplete PR commit inventory");
  const query = new URLSearchParams({ event: "pull_request", branch, created: pr.created_at + ".." + pr.merged_at });
  let membership;
  const report = await observe(repo, get, cache, async (read, base) => {
    const index = await readPages(read, base + "/actions/runs?" + query, "workflow_runs");
    assert.ok(index.length < 1000, "PR run search may be capped");
    const items = [];
    for (const run of index) {
      const created = time(run.created_at);
      assert.ok(run.head_repository?.full_name && run.head_branch === branch && run.event === "pull_request" &&
        created !== null && created >= time(pr.created_at) && created <= time(pr.merged_at), "Wrong PR run scope");
      if (run.head_repository.full_name !== owner) continue;
      assert.ok(run.pull_requests?.length ? association(run) === number : heads.has(run.head_sha),
        "Unproven PR association for run " + run.id);
      items.push({ ...run, pull_requests: [{ number }] });
    }
    const ids = items.map(run => run.id).sort((a, b) => a - b);
    membership ??= ids;
    assert.deepEqual(ids, membership, "PR run membership changed");
    return items;
  });
  const final = report.candidates.find(candidate => candidate.head === pr.head.sha);
  const complete = final && !report.gaps.length && !report.jobs.ambiguousCopies &&
    report.candidates.every(candidate => !candidate.incomplete && candidate.pr === number);
  return { ...report, prCost: { number, head: pr.head.sha, elapsedSeconds,
    mergeCommit: /^[0-9a-f]{40}$/u.test(pr.merge_commit_sha) ? pr.merge_commit_sha : null,
    runnerMinutes: complete ? report.jobs.runnerMinutes : null } };
}

async function observe(repo, get, cache, loadIndex) {
  const base = "repos/" + repo;
  // Serial reads avoid competing with CI. Retry transient reads once, never
  // retry a consistency error by combining responses from different snapshots.
  const read = async route => {
    try { return await get(route); }
    catch (error) {
      if (!/\b(429|50[0234])\b|timed? ?out|ECONNRESET/i.test(error.message)) throw error;
      await delay(1500);
      return get(route);
    }
  };
  const index = async () => {
    const items = await loadIndex(read, base);
    assert.ok(new Set(items.map(item => item.id)).size === items.length &&
      items.every(item => /^[0-9a-f]{40}$/.test(item.head_sha)), "Invalid run window");
    return items;
  };
  const stamp = rows => rows.map(row => [row.id, row.head_sha, row.run_attempt]);
  const source = await index(), runs = [], checks = {}, allocations = new Set(), cancellations = new Map(), gaps = [];
  const inspect = async (reason, readEvidence) => {
    try { return await readEvidence(); }
    catch { gaps.push(reason); return null; }
  };
  const policy = await inspect("main policy", () => read(base + "/branches/main/protection/required_status_checks"));
  const associations = new Map();
  for (const item of source) {
    const run = await collectAttempts(read, base, item);
    runs.push(run);
    for (const row of attemptExecutions(run)) {
      for (const job of row.jobs) {
        assert.ok(positive(job.id) && job.run_id === run.id && job.run_attempt === row.run_attempt &&
          job.head_sha === row.head_sha, "Unbound job inventory");
        const { unallocated: missing, executionSeconds } = jobTiming(job);
        if (!missing && !(job.conclusion === "cancelled" && executionSeconds !== null)) continue;
        const suffix = base + "/check-runs/" + job.id;
        if (job.check_run_url !== "https://api.github.com/" + suffix) {
          gaps.push("unbound check " + job.id);
          continue;
        }
        const notes = await inspect("annotations " + job.id, () => readPages(read, suffix + "/annotations"));
        if (!notes) continue;
        if (!missing) cancellations.set(job.id, cancellationReason(notes, executionSeconds));
        else if (confirmedRunnerError(notes, allocationMessage, job)) allocations.add(job.id);
      }
    }
    const head = run.head_sha;
    const path = base + "/commits/" + head;
    if (run.event === "pull_request" && !run.pull_requests?.length && run.head_repository?.full_name && run.head_branch) {
      const owner = run.head_repository.full_name;
      const key = JSON.stringify([head, owner, run.head_branch]);
      if (!associations.has(key)) {
        const matches = pr => pr.head?.repo?.full_name === owner && pr.head.ref === run.head_branch;
        const related = await inspect("PR association " + head, () => readPages(read, path + "/pulls"));
        let prs = (related ?? []).filter(matches);
        // GitHub often omits the PR array on fork runs. A branch lookup is
        // weaker than a commit association, so also require its exact live SHA.
        if (!prs.length && owner !== repo) {
          const query = new URLSearchParams({ state: "all", head: owner.split("/")[0] + ":" + run.head_branch });
          const forks = await inspect("fork PR association " + head, () => readPages(read, base + "/pulls?" + query));
          prs = (forks ?? []).filter(pr => matches(pr) && pr.head.sha === head);
        }
        if (prs.length !== 1) gaps.push("ambiguous PR association " + head);
        associations.set(key, prs.map(pr => ({ number: pr.number })));
      }
      run.pull_requests = associations.get(key);
    }
    if (policy && ["pull_request", "merge_group", "push"].includes(run.event) && !(head in checks)) {
      checks[head] = await inspect("head checks " + head, () => readPages(read, path + "/check-runs?filter=all", "check_runs"));
    }
  }
  // Freeze membership at the first read. A newly submitted PR can displace
  // old rows without changing them. Recheck those specific runs individually.
  const current = new Map((await index()).map(row => [row.id, row]));
  const finalIndex = [];
  for (const row of source) finalIndex.push(current.get(row.id) ?? await read(base + "/actions/runs/" + row.id));
  assert.deepEqual(stamp(finalIndex), stamp(source), "Workflow index changed during collection");
  const stable = runs.filter((run, i) => {
    const after = finalIndex[i];
    if (run.status === after.status && run.updated_at === after.updated_at) return true;
    gaps.push("workflow changed state " + run.id);
    delete checks[run.head_sha];
    return false;
  });
  return { repo, observedAt: new Date().toISOString(), sampled: runs.length, gaps,
    ...summarizeWindow({ runs: stable, checks, policy, allocations, cancellations, cache }) };
}
