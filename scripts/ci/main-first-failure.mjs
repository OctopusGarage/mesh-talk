// Read-only classification. Only the separate recovery job has Actions write access.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { archiveProfile } from "./windows-coverage.mjs";

const allocationMessage = "The job was not acquired by Runner of type hosted even after multiple attempts";
const macShards = archiveProfile("macos-remaining").partitions;
const macShardPattern = macShards.join("|");
const responsePaths = new Set(
  ["ci"].map(
    (name) => `.github/workflows/${name}.yml`,
  ),
);
// Restrict recovery to known independent jobs or consumers with qualified partial-rerun contracts.
const recoverableJobs = new Map([
  [
    ".github/workflows/ci.yml",
    new RegExp(
      `^(Linux default tests \\([12]\\/2\\) \\/ execute|Linux ignored acceptance \\/ execute|macOS remaining tests \\((?:${macShardPattern})\\/${macShards.length}\\))$`,
    ),
  ],
]);
const unsuccessful = new Set(["failure", "cancelled", "timed_out", "startup_failure", "action_required"]);
const positiveId = (id) => Number.isSafeInteger(id) && id > 0;
const label = (value) =>
  String(value)
    .replace(/[\r\n]/g, " ")
    .replace(/[\\[\]<>&`*_]/g, (char) => `&#${char.charCodeAt(0)};`);

const rustExecutionSteps = new Set([
  "Execute the exact archive cohort",
  "Execute validated four-worker partition",
  "Test serial ASan partition",
  "Run validated serial shard and export partial coverage",
]);

export function nextestFailures(log, failedSteps) {
  // GitHub rounds step boundaries to seconds. Adjacent steps can emit output
  // in either boundary second, so only attribute records strictly inside.
  const windows = failedSteps.map((step) => [Date.parse(step.started_at) + 1000, Date.parse(step.completed_at)]);
  const names = new Set();
  for (const match of log.matchAll(/^(\d{4}-\d{2}-\d{2}T[\d:.]+Z) (\{[^\r\n]*\})\r?$/gm)) {
    if (match[2].length > 256 * 1024 || !match[2].includes('"failed"')) continue;
    const time = Date.parse(match[1]);
    if (!windows.some(([start, end]) => time >= start && time < end)) continue;
    let record;
    try {
      record = JSON.parse(match[2]);
    } catch {
      continue;
    }
    if (
      record?.type !== "test" ||
      record.event !== "failed" ||
      typeof record.name !== "string" ||
      record.name.length > 512 ||
      !/^[A-Za-z0-9_-]+::[A-Za-z0-9_-]+\$[A-Za-z0-9_]+(?:::[A-Za-z0-9_]+)*$/.test(record.name)
    )
      continue;
    names.add(record.name);
    if (names.size === 20) break;
  }
  return [...names];
}

function isDependentGuard(run, lost, collector, jobs) {
  if (run.path !== ".github/workflows/ci.yml" || collector.conclusion !== "failure") return false;
  const mac = lost.name.startsWith("macOS remaining tests");
  const platform = mac ? "macOS" : "Linux";
  const expectedCollector = mac ? "checks (macos-latest)" : "checks (ubuntu-latest)";
  const guard = `Require every actual ${platform} lane before collection`;
  if (collector.name !== expectedCollector || !Array.isArray(collector.steps)) return false;
  const unsuccessfulSteps = collector.steps.filter((step) => !["success", "skipped"].includes(step.conclusion));
  if (
    unsuccessfulSteps.length !== 1 ||
    unsuccessfulSteps[0].name !== guard ||
    unsuccessfulSteps[0].conclusion !== "failure"
  )
    return false;

  // The guard checks the sibling outcomes; Linux also checks the immutable producer metadata ID.
  // Successful Linux consumers explicitly validate that same ID before reading their archives.
  const siblings = mac
    ? [
        "macOS native Host",
        "macOS remaining archive",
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
    .every((name) => {
      const matches = jobs.filter((job) => job.name === name && job.conclusion === "success");
      if (matches.length !== 1) return false;
      if (mac || name === "Linux native archive producer") return true;
      return matches[0].steps?.some(
        (step) => step.name === "Require producer validation tool metadata" && step.conclusion === "success",
      );
    });
}

export function inspectFailure({ run, repository, server = "https://github.com", pages, readLog }) {
  assert.ok(
    run.event === "push" &&
      run.head_branch === "main" &&
      run.head_repository?.full_name === repository &&
      responsePaths.has(run.path) &&
      run.status === "completed" &&
      run.run_attempt === 1 &&
      unsuccessful.has(run.conclusion) &&
      positiveId(run.id) &&
      /^[0-9a-f]{40}$/.test(run.head_sha),
    "expected a completed first-attempt main push",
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
  let logsRead = 0;
  for (const job of failed) {
    const jobUrl = `${url}/job/${job.id}`;
    const steps = (job.steps ?? []).filter((step) => unsuccessful.has(step.conclusion) && positiveId(step.number));
    const links = steps.map((step) => `[${label(step.name)}](${jobUrl}#step:${step.number}:1)`);
    lines.push(
      `- [${label(job.name)}](${jobUrl}) (${label(job.conclusion)})${links.length ? " — " + links.join(", ") : ""}`,
    );
    const failedRustSteps = steps.filter((step) => step.conclusion === "failure" && rustExecutionSteps.has(step.name));
    if (readLog && failedRustSteps.length) {
      let names = [];
      if (logsRead < 8) {
        logsRead++;
        // A missing/oversize log cannot erase the job and step links or change recovery eligibility.
        try {
          names = nextestFailures(readLog(job.id), failedRustSteps);
        } catch {
          /* retain links */
        }
      }
      if (names.length) {
        for (const name of names) lines.push(`  - \`${name}\``);
        if (names.length === 20) lines.push("  - Showing the first 20 distinct failing cases.");
      } else lines.push("  - Test identifiers unavailable in the bounded log scan. See the failed step.");
    }
  }

  const candidates = failed.filter(
    (job) =>
      recoverableJobs.get(run.path)?.test(job.name) &&
      ["failure", "cancelled"].includes(job.conclusion) &&
      job.runner_id === 0 &&
      job.runner_name === "" &&
      Array.isArray(job.steps) &&
      job.steps.length === 0,
  );
  const job = candidates.length === 1 ? candidates[0] : undefined;
  const other = failed.filter((item) => item !== job);
  let rerunJob;
  if (job && (other.length === 0 || (other.length === 1 && isDependentGuard(run, job, other[0], jobs)))) {
    let notes = [];
    try {
      notes = pages(`repos/${repository}/check-runs/${job.id}/annotations`).flat();
    } catch {
      lines.push("", "GitHub annotations were unavailable. Inspect the original job.");
    }
    const errors = notes.filter((note) => note.annotation_level === "failure");
    if (
      errors.length === 1 &&
      errors[0].message === allocationMessage &&
      notes.every((note) => ["failure", "notice"].includes(note.annotation_level))
    )
      rerunJob = job.id;
  }
  lines.push(
    "",
    rerunJob
      ? "GitHub confirmed a hosted runner acquisition failure before execution. The recovery job checks whether attempt 1 is still current."
      : "Operator review required. Automatic recovery requires an eligible job and a provider-confirmed hosted runner acquisition failure with no independent failure.",
  );
  return { summary: lines.join("\n") + "\n", rerunJob };
}

// workflow_dispatch owns GITHUB_EVENT_PATH. Read the API response separately.
export function dispatchedRun({ MESH_FAILED_RUN, MESH_FAILED_RUN_ID }) {
  assert.ok(MESH_FAILED_RUN, "missing failed run file");
  const run = JSON.parse(readFileSync(MESH_FAILED_RUN, "utf8"));
  assert.ok(positiveId(run?.id) && String(run.id) === MESH_FAILED_RUN_ID, "failed run ID mismatch");
  return run;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const run = dispatchedRun(process.env);
  try {
    const { summary, rerunJob } = inspectFailure({
      run,
      repository: process.env.GITHUB_REPOSITORY,
      server: process.env.GITHUB_SERVER_URL,
      readLog: (id) =>
        execFileSync("gh", ["api", `repos/${process.env.GITHUB_REPOSITORY}/actions/jobs/${id}/logs`], {
          encoding: "utf8",
          maxBuffer: 8 * 1024 * 1024,
          timeout: 15_000,
          stdio: ["ignore", "pipe", "ignore"],
        }),
      pages: (route) =>
        JSON.parse(
          execFileSync("gh", ["api", "--paginate", "--slurp", route + "?per_page=100"], {
            encoding: "utf8",
            maxBuffer: 16 * 1024 * 1024,
          }),
        ),
    });
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    if (rerunJob) appendFileSync(process.env.GITHUB_OUTPUT, `job=${rerunJob}\n`);
  } catch {
    const url = `${process.env.GITHUB_SERVER_URL}/${process.env.GITHUB_REPOSITORY}/actions/runs/${run.id}/attempts/1`;
    appendFileSync(
      process.env.GITHUB_STEP_SUMMARY,
      `Inspect the [original attempt](${url}). Complete job inventory could not be verified.\n`,
    );
    throw new Error("First-attempt response could not verify complete job evidence");
  }
}
