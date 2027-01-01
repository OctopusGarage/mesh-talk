import { archiveProfile } from "./windows-coverage.mjs";

export const allocationMessage = "The job was not acquired by Runner of type hosted even after multiple attempts";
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

export function confirmedRunnerError(notes, expected, job) {
  const errors = notes.filter(note => note.annotation_level === "failure");
  if (errors.length !== 1 || errors[0].message !== expected) return false;
  const requireProviderPath = job.name === macArchive || expected !== allocationMessage;
  if (requireProviderPath && errors[0].path !== ".github") return false;
  return notes.every(note => ["failure", "notice"].includes(note.annotation_level));
}
