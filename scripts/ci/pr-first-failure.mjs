import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { archiveProfile } from "./windows-coverage.mjs";

const allocationMessage = "The job was not acquired by Runner of type hosted even after multiple attempts";
const macShards = archiveProfile("macos-remaining").partitions;
const macShardPattern = macShards.join("|");
const responsePaths = new Set([".github/workflows/ci.yml"]);
const unsuccessful = new Set(["failure", "cancelled", "timed_out", "startup_failure", "action_required"]);
const positiveId = (id) => Number.isSafeInteger(id) && id > 0;
const label = (value) =>
  String(value)
    .replace(/[\r\n]/g, " ")
    .replace(/[\\[\]<>&`*_]/g, (char) => `&#${char.charCodeAt(0)};`);

const recoverable = new RegExp(
  `^(macOS remaining archive|macOS remaining tests \\((?:${macShardPattern})\\/${macShards.length}\\)|Linux default tests \\([12]\\/2\\) \\/ execute|Linux ignored acceptance \\/ execute)$`,
);

function isDependentGuard(lost, collector, jobs) {
  const mac = lost.name.startsWith("macOS remaining");
  const expectedCollector = mac ? "checks (macos-latest)" : "checks (ubuntu-latest)";
  const guard = `Require every actual ${mac ? "macOS" : "Linux"} lane before collection`;
  if (collector.name !== expectedCollector || collector.conclusion !== "failure" || !Array.isArray(collector.steps)) return false;
  const unsuccessfulSteps = collector.steps.filter((step) => !["success", "skipped"].includes(step.conclusion));
  if (
    unsuccessfulSteps.length !== 1 ||
    unsuccessfulSteps[0].name !== guard ||
    unsuccessfulSteps[0].conclusion !== "failure"
  ) return false;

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
    .every((name) => jobs.filter((job) => job.name === name && job.conclusion === "success").length === 1);
}

export function inspectPrFailure({ run, repository, server = "https://github.com", pages }) {
  assert.ok(
    run.event === "pull_request" &&
      run.head_repository?.full_name === repository &&
      responsePaths.has(run.path) &&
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
    const links = steps.map((step) => `[${label(step.name)}](${jobUrl}#step:${step.number}:1)`);
    lines.push(`- [${label(job.name)}](${jobUrl}) (${label(job.conclusion)})${links.length ? " — " + links.join(", ") : ""}`);
  }

  const candidates = failed.filter(
    (job) =>
      recoverable.test(job.name) &&
      ["failure", "cancelled"].includes(job.conclusion) &&
      job.runner_id === 0 &&
      job.runner_name === "" &&
      Array.isArray(job.steps) &&
      job.steps.length === 0,
  );
  const job = candidates.length === 1 ? candidates[0] : undefined;
  const other = failed.filter((item) => item !== job);
  let rerunJob;
  if (job && (other.length === 0 || (other.length === 1 && isDependentGuard(job, other[0], jobs)))) {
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
    ) rerunJob = job.id;
  }
  lines.push(
    "",
    rerunJob
      ? "GitHub confirmed a hosted runner acquisition failure before execution. Requesting one failed job and its dependents."
      : "Operator review required. Automatic recovery requires a single eligible acquisition failure and no independent failures.",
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
