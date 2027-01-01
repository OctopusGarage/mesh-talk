import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { stepArea } from "./pr-feedback.mjs";
import { archiveProfile } from "./windows-coverage.mjs";
import {
  allocationMessage, confirmedRunnerError, failedNextestCases, failedOnlyAt, isolatedMacArchiveLoss,
  macArchive, macMatrix, macNativeGuard, readJobLog, unallocated,
} from "./runner-recovery.mjs";

const macShards = archiveProfile("macos-remaining").partitions;
const macShardPattern = macShards.join("|");
const responsePaths = new Map([["CI", ".github/workflows/ci.yml"], ["Sanitizers", ".github/workflows/sanitizers.yml"]]);
const unsuccessful = new Set(["failure", "cancelled", "timed_out", "startup_failure", "action_required"]);
const positiveId = (id) => Number.isSafeInteger(id) && id > 0;
const label = (value) =>
  String(value)
    .replace(/[\r\n]/g, " ")
    .replace(/[\\[\]<>&`*_]/g, (char) => `&#${char.charCodeAt(0)};`);

const recoverable = new RegExp(
  `^(macOS remaining tests \\((?:${macShardPattern})\\/${macShards.length}\\)|Linux default tests \\([12]\\/2\\) \\/ execute|Linux ignored acceptance \\/ execute)$`,
);

const disconnectMessage = "The hosted runner lost communication with the server. Anything in your workflow that terminates the runner process, starves it for CPU/Memory, or blocks its network access can cause this error.";
const windowsShards = archiveProfile("windows").partitions;
const windowsTests = windowsShards.map(i => `windows / Windows workspace tests (${i}/${windowsShards.length})`);
const asanBuild = "Build ASan test archive";
const asanSmoke = "Prove actual AddressSanitizer instrumentation";

// Only fixed advisory labels leave this function. Test output, including a
// forged workflow command or a runner error, has no recovery authority.
function testEvidence(run, job, steps, readLog) {
  if (job.conclusion !== "failure") return;
  const asan = run.name === "Sanitizers" && /^ASan core shard \([1-8]\/8\)$/.test(job.name);
  const linux = run.name === "CI" && job.name.startsWith("Linux default tests ") && recoverable.test(job.name);
  if (!asan && !linux) return;
  const errors = steps.filter(step => step.conclusion === "failure");
  if (asan && errors.some(step => step.name === asanSmoke))
    return "ASan smoke control failed. Check both the clean and intentional error cases.";
  const execution = errors.filter(step => step.name === (asan ? "Test serial ASan partition" : "Execute the exact archive cohort"));
  if (!execution.length) return;
  const [step] = execution;
  const findings = new Set();
  if (execution.length === 1 && positiveId(job.runner_id) && Date.parse(step.started_at) + 1000 < Date.parse(step.completed_at)) {
    try {
      for (const { name, stdout } of failedNextestCases(readLog(job.id), execution)) {
        // The deliberate smoke failure is from a different harness, even if
        // GitHub delivers a buffered line during the partition.
        if (typeof stdout !== "string" || (asan && !name.startsWith("mesh-talk-core::mesh_talk_core$"))) continue;
        if (asan && /^(?:==\d+==)?ERROR: LeakSanitizer: \S/m.test(stdout)) findings.add("LeakSanitizer report");
        else if (asan && /^(?:==\d+==)?ERROR: AddressSanitizer: \S/m.test(stdout)) findings.add("AddressSanitizer report");
        else if (/\bUnexpectedEof\b/.test(stdout)) findings.add("transport assertion (unexpected EOF)");
        else if (/\bpeer socket capacity busy\b/.test(stdout)) findings.add("transport assertion (socket capacity)");
        else if (/\b(?:panicked at|assertion failed)\b/.test(stdout)) findings.add("test assertion or panic");
        else findings.add("unknown cause");
      }
    } catch { /* Retain job and step links even when the log is unavailable. */ }
  }
  const smokePassed = asan && job.steps.some(s => s.name === asanSmoke && s.conclusion === "success" &&
    positiveId(s.number) && s.number < step.number);
  return (smokePassed ? "The intentional ASan smoke check passed. " : "") +
    "Advisory evidence — " + ([...findings].join(", ") || "unknown cause") + ". Inspect the failed step.";
}

function knownAllocation(run, job) {
  if (run.name === "Sanitizers") return job.name === asanBuild;
  return job.name === macArchive || job.name === "macOS native Host" || windowsTests.includes(job.name) || recoverable.test(job.name);
}

function providerConfirmed(pages, repository, job, expected, options) {
  try {
    const notes = pages(`repos/${repository}/check-runs/${job.id}/annotations`).flat();
    return confirmedRunnerError(notes, expected, job, options);
  } catch { return undefined; }
}

// A provider disconnect can leave one unfinished step. Never treat a completed
// test failure, a timeout or a log string as a runner interruption.
function interrupted(job, label, stepName) {
  if (job.conclusion !== "failure" || !positiveId(job.runner_id) || !job.runner_name ||
      job.labels?.length !== 1 || job.labels[0] !== label) return false;
  const index = job.steps.findIndex(step => step.status === "in_progress");
  return index > 0 && job.steps[index].name === stepName && job.steps[index].conclusion === null &&
    job.steps.slice(0, index).every(step => step.status === "completed" && ["success", "skipped"].includes(step.conclusion)) &&
    job.steps.slice(index + 1).every(step => step.status === "pending" && step.conclusion === null);
}

function recoveryEvidence(run, job, jobs, other) {
  if (!Array.isArray(job.steps) || !["failure", "cancelled"].includes(job.conclusion)) return;
  const unique = (name, conclusion) => {
    const matches = jobs.filter(item => item.name === name);
    return matches.length === 1 && matches[0].conclusion === conclusion;
  };
  if (!unique(job.name, job.conclusion)) return;
  if (run.name === "Sanitizers") {
    // Only the producer can regenerate the entire attempt-bound evidence chain.
    const shards = jobs.filter(item => item.name.startsWith("ASan core shard "));
    if (!unique("scope", "success") || job.name !== asanBuild ||
        shards.length !== 1 || shards[0].name !== "ASan core shard (${{ matrix.shard }}/8)" ||
        shards[0].conclusion !== "skipped" || other.length !== 1 ||
        other[0].name !== "ASan + LeakSanitizer (core)" ||
        !failedOnlyAt(other[0], "Verify every actual shard and complete exact-source union")) return;
    if (unallocated(job)) return allocationMessage;
    if (interrupted(job, "ubuntu-latest", "Compile and seal the ASan core archive once")) return disconnectMessage;
    return;
  }
  if (job.name === macArchive)
    return isolatedMacArchiveLoss(run, job, jobs, other) ? allocationMessage : undefined;
  if (job.name === "macOS native Host") {
    if (!unallocated(job) || !unique("scope", "success") || other.length !== 1) return;
    if (isDependentGuard(job, other[0], jobs)) return allocationMessage;
    // The inline PR has no archive allocations. Only recover a lost Host,
    // never a failed native command, a partial matrix or an absent producer.
    const peers = jobs.filter(item => item.name.startsWith("macOS remaining "));
    if (job.labels?.length === 1 && job.labels[0] === "macos-latest" &&
        unique("Linux native archive producer", "success") && unique("Shared workspace frontend", "success") &&
        peers.length === 2 && unique(macArchive, "skipped") && unique(macMatrix, "skipped") &&
        peers.every(item => item.runner_id === null && item.runner_name === null && item.steps?.length === 0) &&
        unique("checks (macos-latest)", "failure") &&
        failedOnlyAt(other[0], macNativeGuard))
      return allocationMessage;
    return;
  }
  if (job.name === "Linux native archive producer") {
    // Before archive publication GitHub reports the unexpanded matrix as one
    // skipped job. Any actual consumer execution excludes producer recovery.
    const consumers = jobs.filter(item => item.name.startsWith("Linux default tests ") ||
      item.name.startsWith("Linux ignored acceptance"));
    if (!unique("scope", "success") || !unique("Shared workspace frontend", "success") ||
        !unique("Linux static quality checks", "success") || consumers.length !== 2 ||
        !unique("Linux default tests (${{ matrix.shard }}/2)", "skipped") ||
        !unique("Linux ignored acceptance", "skipped") ||
        other.length !== 1 || !unique("checks (ubuntu-latest)", "failure") ||
        !failedOnlyAt(other[0], "Require every actual Linux lane before collection")) return;
    if (interrupted(job, "ubuntu-latest", "Produce sealed Linux workspace archive")) return disconnectMessage;
    return;
  }
  if (windowsTests.includes(job.name)) {
    if (other.length || !unique("windows / Windows workspace build", "success") ||
        !windowsTests.every(name => name === job.name || unique(name, "success"))) return;
    if (unallocated(job)) return allocationMessage;
    if (interrupted(job, "windows-latest", "Run validated serial shard and export partial coverage")) return disconnectMessage;
    return;
  }
  if (unallocated(job) && recoverable.test(job.name) &&
      (!other.length || (other.length === 1 && isDependentGuard(job, other[0], jobs)))) return allocationMessage;
}

function isDependentGuard(lost, collector, jobs) {
  const mac = lost.name.startsWith("macOS ");
  const expectedCollector = mac ? "checks (macos-latest)" : "checks (ubuntu-latest)";
  const guard = `Require every actual ${mac ? "macOS" : "Linux"} lane before collection`;
  if (collector.name !== expectedCollector || !failedOnlyAt(collector, guard)) return false;

  const siblings = mac
    ? [
        "macOS native Host",
        macArchive,
        ...macShards.map((shard) => `macOS remaining tests (${shard}/${macShards.length})`),
      ]
    : [
        "Linux native archive producer",
        "Linux default tests (1/2) / execute",
        "Linux default tests (2/2) / execute",
        "Linux ignored acceptance / execute",
      ];
  return siblings
    .filter((name) => name !== lost.name)
    .every((name) => jobs.filter((job) => job.name === name && job.conclusion === "success").length === 1);
}

// The source workflow alone cannot establish isolation. A different workflow
// may have already executed a failing test on this very same candidate.
function isolatedHead(pages, repository, run, failed, lines) {
  try {
    const inventory = pages(`repos/${repository}/commits/${run.head_sha}/check-runs?filter=all`);
    const checks = inventory.flatMap(page => page.check_runs);
    const byId = new Map(checks.map(check => [check.id, check]));
    if (!inventory.length || byId.size !== checks.length || !inventory.every(page => page.total_count === checks.length) ||
        !checks.every(check => positiveId(check.id) && check.head_sha === run.head_sha) ||
        !failed.every(job => byId.get(job.id)?.conclusion === job.conclusion)) {
      lines.push("", "Missing or inconsistent head check inventory. Inspect all workflows.");
      return false;
    }
    const source = new Set(failed.map(job => job.id));
    const blockers = checks.filter(check => check.status !== "completed" ||
      (!source.has(check.id) && !["success", "neutral", "skipped"].includes(check.conclusion)));
    if (blockers.length) {
      lines.push("", "Other failed or unfinished checks prevent recovery:",
        ...blockers.slice(0, 12).map(check => `- ${label(check.name)} (check ${check.id})`));
      return false;
    }
    return true;
  } catch {
    lines.push("", "Head checks unavailable. Inspect all workflows.");
    return false;
  }
}

export function inspectPrFailure({ run, repository, server = "https://github.com", pages, readLog, advisoryOnly = false }) {
  assert.ok(
    run.event === "pull_request" &&
      (run.head_repository?.full_name === repository ||
        (advisoryOnly === true && /^[\w.-]+\/[\w.-]+$/.test(run.head_repository?.full_name))) &&
      responsePaths.has(run.name) && responsePaths.get(run.name) === run.path &&
      run.status === "completed" &&
      run.run_attempt === 1 &&
      unsuccessful.has(run.conclusion) &&
      positiveId(run.id) &&
      /^[0-9a-f]{40}$/.test(run.head_sha),
    "expected a completed first-attempt PR run",
  );
  const route = `repos/${repository}/actions/runs/${run.id}/attempts/1/jobs`;
  const jobPages = pages(route);
  const jobs = jobPages.flatMap((page) => page.jobs);
  assert.ok(
    jobs.length > 0 &&
      jobPages.every((page) => page.total_count === jobs.length) &&
      new Set(jobs.map((job) => job.id)).size === jobs.length &&
      jobs.every(
        (job) =>
          positiveId(job.id) &&
          job.run_id === run.id &&
          job.run_attempt === 1 &&
          job.head_sha === run.head_sha &&
          job.status === "completed",
      ),
    "incomplete or mismatched original job inventory",
  );

  const failed = jobs
    .filter((job) => !["success", "skipped"].includes(job.conclusion))
    .sort((a, b) => String(a.completed_at).localeCompare(String(b.completed_at)) || a.id - b.id);
  const candidates = failed.map(job => ({
    job, expected: recoveryEvidence(run, job, jobs, failed.filter(item => item !== job)),
  })).filter(candidate => candidate.expected);
  const url = `${server}/${repository}/actions/runs/${run.id}`;
  let logsRead = 0, mixedReads = 0;
  const boundedLog = id => {
    if (!readLog || logsRead >= 8) return;
    logsRead++;
    return readLog(id);
  };
  const lines = [`[Original ${label(run.name)} attempt](${url}/attempts/1) at \`${run.head_sha}\`.`, ""];
  for (const job of failed) {
    const jobUrl = `${url}/job/${job.id}`;
    const steps = (job.steps ?? []).filter((step) => unsuccessful.has(step.conclusion) && positiveId(step.number));
    const links = steps.map((step) => `${stepArea(step.name)} [${label(step.name)}](${jobUrl}#step:${step.number}:1)`);
    let observation = "";
    if (unallocated(job)) {
      observation = " — no runner or steps";
      // Mixed failures are never retry candidates. Report provider evidence
      // independently and leave the isolated recovery path below unchanged.
      if (candidates.length !== 1 && failed.length > 1 && knownAllocation(run, job) && mixedReads < 4) {
        mixedReads++;
        observation += providerConfirmed(pages, repository, job, allocationMessage, { requireProviderPath: true })
          ? ", GitHub confirmed allocation failure" : ", allocation unconfirmed";
      }
    }
    lines.push(`- [${label(job.name)}](${jobUrl}) (${label(job.conclusion)})${observation}${links.length ? " — " + links.join(", ") : ""}`);
    const evidence = testEvidence(run, job, steps, boundedLog);
    if (evidence) lines.push("  - " + evidence);
  }

  let rerunJob;
  if (candidates.length === 1) {
    const { job, expected } = candidates[0];
    const confirmed = providerConfirmed(pages, repository, job, expected);
    if (confirmed === undefined) lines.push("", "GitHub annotations were unavailable. Inspect the original job.");
    if ((expected !== disconnectMessage || run.conclusion === "failure") && confirmed) {
      lines.push("", `GitHub confirmed ${expected === allocationMessage ? "allocation failure" : "hosted runner disconnect"} for job ${job.id}.`);
      if (isolatedHead(pages, repository, run, failed, lines)) {
        if (advisoryOnly) {
          lines.push("", `Read-only evidence. Maintainers may retry job ${job.id} with dependents once after verifying the current PR head and first attempt.`);
          return { summary: lines.join("\n") + "\n" };
        }
        rerunJob = job.id;
      }
    }
  }
  lines.push(
    "",
    rerunJob
      ? "An isolated hosted runner interruption qualifies for a live PR and workflow recheck."
      : "Operator review required. Automatic recovery requires a single eligible runner interruption and no independent failures.",
  );
  return { summary: lines.join("\n") + "\n", rerunJob };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const run = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, "utf8")).workflow_run;
  try {
    const { summary, rerunJob } = inspectPrFailure({
      run,
      repository: process.env.GITHUB_REPOSITORY,
      advisoryOnly: run.head_repository?.full_name !== process.env.GITHUB_REPOSITORY,
      server: process.env.GITHUB_SERVER_URL,
      readLog: readJobLog,
      pages: (route) =>
        JSON.parse(
          execFileSync("gh", ["api", "--paginate", "--slurp", `${route}${route.includes("?") ? "&" : "?"}per_page=100`], {
            encoding: "utf8",
            timeout: 30_000,
            maxBuffer: 16 * 1024 * 1024,
            stdio: ["ignore", "pipe", "ignore"],
          }),
        ),
    });
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    if (rerunJob) appendFileSync(process.env.GITHUB_OUTPUT, `job=${rerunJob}\n`);
  } catch {
    const url = `${process.env.GITHUB_SERVER_URL}/${process.env.GITHUB_REPOSITORY}/actions/runs/${run.id}/attempts/1`;
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Inspect the [original attempt](${url}). Complete job inventory could not be verified.\n`);
    throw new Error("First-attempt PR response could not verify complete job evidence");
  }
}
