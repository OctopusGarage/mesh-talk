import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { stepArea } from "./pr-feedback.mjs";
import { archiveProfile } from "./windows-coverage.mjs";

const allocationMessage = "The job was not acquired by Runner of type hosted even after multiple attempts";
const macArchive = "macOS remaining archive";
const macShards = archiveProfile("macos-remaining").partitions;
const macMatrix = "macOS remaining tests (${{ matrix.shard }}/" + macShards.length + ")";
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

function failedOnlyAt(job, stepName) {
  if (job.conclusion !== "failure" || !Array.isArray(job.steps)) return false;
  const errors = job.steps.filter(step => !["success", "skipped"].includes(step.conclusion));
  return errors.length === 1 && errors[0].conclusion === "failure" && errors[0].name === stepName;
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
  const unallocated = job.runner_id === 0 && job.runner_name === "" && job.steps.length === 0;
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
    if (unallocated) return allocationMessage;
    if (interrupted(job, "ubuntu-latest", "Compile and seal the ASan core archive once")) return disconnectMessage;
    return;
  }
  if (job.name === macArchive) {
    // An unallocated producer cannot have executed consumers. GitHub records
    // the unexpanded matrix once, with no runner or steps.
    const shards = jobs.filter(item => item.name.startsWith("macOS remaining tests"));
    const [matrix] = shards;
    if (run.conclusion !== "failure" || !unallocated ||
        job.labels?.length !== 1 || job.labels[0] !== "macos-latest" ||
        !unique("scope", "success") || !unique("macOS native Host", "success") ||
        shards.length !== 1 || matrix.name !== macMatrix || matrix.conclusion !== "skipped" ||
        matrix.runner_id !== null || matrix.runner_name !== null ||
        !Array.isArray(matrix.steps) || matrix.steps.length !== 0 ||
        other.length !== 1 || !unique("checks (macos-latest)", "failure") ||
        !failedOnlyAt(other[0], "Require every actual macOS lane before collection")) return;
    return allocationMessage;
  }
  if (job.name === "macOS native Host") {
    if (unallocated && unique("scope", "success") && other.length === 1 &&
        isDependentGuard(job, other[0], jobs)) return allocationMessage;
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
    if (unallocated) return allocationMessage;
    if (interrupted(job, "windows-latest", "Run validated serial shard and export partial coverage")) return disconnectMessage;
    return;
  }
  if (unallocated && recoverable.test(job.name) &&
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

export function inspectPrFailure({ run, repository, server = "https://github.com", pages }) {
  assert.ok(
    run.event === "pull_request" &&
      run.head_repository?.full_name === repository &&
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
  const url = `${server}/${repository}/actions/runs/${run.id}`;
  const lines = [`[Original ${label(run.name)} attempt](${url}/attempts/1) at \`${run.head_sha}\`.`, ""];
  for (const job of failed) {
    const jobUrl = `${url}/job/${job.id}`;
    const steps = (job.steps ?? []).filter((step) => unsuccessful.has(step.conclusion) && positiveId(step.number));
    const links = steps.map((step) => `${stepArea(step.name)} [${label(step.name)}](${jobUrl}#step:${step.number}:1)`);
    lines.push(`- [${label(job.name)}](${jobUrl}) (${label(job.conclusion)})${links.length ? " — " + links.join(", ") : ""}`);
  }

  const candidates = failed.map(job => ({
    job, expected: recoveryEvidence(run, job, jobs, failed.filter(item => item !== job)),
  })).filter(candidate => candidate.expected);
  let rerunJob;
  if (candidates.length === 1) {
    const { job, expected } = candidates[0];
    let notes = [];
    try {
      notes = pages(`repos/${repository}/check-runs/${job.id}/annotations`).flat();
    } catch {
      lines.push("", "GitHub annotations were unavailable. Inspect the original job.");
    }
    const errors = notes.filter((note) => note.annotation_level === "failure");
    if (
      errors.length === 1 &&
      errors[0].message === expected &&
      (job.name !== macArchive || errors[0].path === ".github") &&
      (expected !== disconnectMessage || (run.conclusion === "failure" && errors[0].path === ".github")) &&
      notes.every((note) => ["failure", "notice"].includes(note.annotation_level))
    ) rerunJob = job.id;
  }
  lines.push(
    "",
    rerunJob
      ? "GitHub reported an isolated hosted runner interruption. Requesting one failed job and its dependents."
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
      server: process.env.GITHUB_SERVER_URL,
      pages: (route) =>
        JSON.parse(
          execFileSync("gh", ["api", "--paginate", "--slurp", `${route}?per_page=100`], {
            encoding: "utf8",
            maxBuffer: 16 * 1024 * 1024,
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
