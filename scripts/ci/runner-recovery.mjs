import { execFileSync } from "node:child_process";
import { archiveProfile } from "./windows-coverage.mjs";

export const allocationMessage = "The job was not acquired by Runner of type hosted even after multiple attempts";
export const disconnectMessage = "The hosted runner lost communication with the server. Anything in your workflow that terminates the runner process, starves it for CPU/Memory, or blocks its network access can cause this error.";
export const macArchive = "macOS remaining archive";
export const macNativeGuard = "Accept native-only macOS validation when remaining archive is unnecessary";
export const macMatrix = "macOS remaining tests (${{ matrix.shard }}/" + archiveProfile("macos-remaining").partitions.length + ")";

export function unallocated(job) {
  return ["failure", "cancelled"].includes(job.conclusion) &&
    job.runner_id === 0 && job.runner_name === "" && Array.isArray(job.steps) && job.steps.length === 0;
}

export function failedOnlyAt(job, stepName) {
  if (job.conclusion !== "failure" || !Array.isArray(job.steps)) return false;
  const errors = job.steps.filter(step => !["success", "skipped"].includes(step.conclusion));
  return errors.length === 1 && errors[0].conclusion === "failure" && errors[0].name === stepName;
}

// Each caller verifies its own event, source and complete first-attempt inventory.
// A lost producer leaves a single unexpanded matrix with no execution history.
export function isolatedMacArchiveLoss(run, job, jobs, other) {
  const unique = (name, conclusion) => {
    const matches = jobs.filter(item => item.name === name);
    return matches.length === 1 && matches[0].conclusion === conclusion;
  };
  const shards = jobs.filter(item => item.name.startsWith("macOS remaining tests"));
  const [matrix] = shards;
  return run.name === "CI" && run.conclusion === "failure" &&
    job.name === macArchive && unique(macArchive, job.conclusion) && unallocated(job) &&
    job.labels?.length === 1 && job.labels[0] === "macos-latest" &&
    unique("scope", "success") && unique("macOS native Host", "success") &&
    shards.length === 1 && matrix.name === macMatrix && matrix.conclusion === "skipped" &&
    matrix.runner_id === null && matrix.runner_name === null &&
    Array.isArray(matrix.steps) && matrix.steps.length === 0 &&
    other.length === 1 && unique("checks (macos-latest)", "failure") &&
    failedOnlyAt(other[0], "Require every actual macOS lane before collection");
}

export function confirmedRunnerError(notes, expected, job, { requireProviderPath = false } = {}) {
  const errors = notes.filter(note => note.annotation_level === "failure");
  if (errors.length !== 1 || errors[0].message !== expected) return false;
  if ((requireProviderPath || job.name === macArchive || expected !== allocationMessage) && errors[0].path !== ".github") return false;
  return notes.every(note => ["failure", "notice"].includes(note.annotation_level));
}

const maxJobLogBytes = 8 * 1024 * 1024;
export function readJobLog(id) {
  return execFileSync("gh", ["api", `repos/${process.env.GITHUB_REPOSITORY}/actions/jobs/${id}/logs`], {
    encoding: "utf8",
    maxBuffer: maxJobLogBytes,
    timeout: 15_000,
    stdio: ["ignore", "pipe", "ignore"],
  });
}

// Diagnostic input only. Neither test names nor captured output authorize a retry.
export function* failedNextestCases(log, failedSteps) {
  if (typeof log !== "string" || Buffer.byteLength(log) > maxJobLogBytes) return;
  // GitHub rounds step boundaries to seconds. Adjacent steps can emit output
  // in either boundary second, so only attribute records strictly inside.
  const windows = failedSteps.map((step) => [Date.parse(step.started_at) + 1000, Date.parse(step.completed_at)]);
  for (const match of log.matchAll(/^(\d{4}-\d{2}-\d{2}T[\d:.]+Z) (\{[^\r\n]*\})\r?$/gm)) {
    if (Buffer.byteLength(match[2]) > 256 * 1024 || !match[2].includes('"failed"')) continue;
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
    yield record;
  }
}
