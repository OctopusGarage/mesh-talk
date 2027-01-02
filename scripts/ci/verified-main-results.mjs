// The caller supplies the trusted main push identity. Query only GitHub metadata.
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const sha = /^[a-f0-9]{40}$/;
const calledWorkflows = {
  "ci.yml": ["dependency-acceptance.yml", "linux-workspace-consumer.yml", "windows-build.yml", "windows-workspace.yml"],
  "e2e-backend.yml": ["ci-scope.yml", "hidden-contacts-native.yml", "verified-platform-results.yml"],
  "e2e-ui.yml": ["check-health.yml", "ui-shards.yml", "verified-platform-results.yml"],
  "sanitizers.yml": ["ci-scope.yml"],
};

export async function candidateEvidence({ repo, before, after, read, now = Date.now, sleep = delay }, { file, gate, label }) {
  const workflow = `.github/workflows/${file}`;
  assert.ok(sha.test(before) && sha.test(after), "invalid push identity");
  const main = await read(`git/commits/${after}`);
  assert.deepEqual(main.parents.map(p => p.sha), [before], "expected one squash commit");
  assert.ok(main.sha === after && sha.test(main.tree.sha), "invalid main tree");
  // The comparison API caps its changed-file list at 300. An ambiguous list
  // must select fresh work, including when a guarded file was renamed away.
  const comparison = await read(`compare/${before}...${after}`);
  assert.ok(Array.isArray(comparison.files) && comparison.files.length < 300, "incomplete changed-file list");
  const owned = [file, ...calledWorkflows[file]].map(name => `.github/workflows/${name}`);
  const policyChanged = path =>
    owned.includes(path) || (file === "e2e-backend.yml" && path === "scripts/validation/native-build.mjs") ||
    path.startsWith(".github/actions/") || path.startsWith("scripts/ci/");
  for (const file of comparison.files) {
    assert.ok(typeof file.filename === "string" &&
      (file.status !== "renamed" || typeof file.previous_filename === "string"), "invalid changed path");
    assert.ok(!policyChanged(file.filename) && !policyChanged(file.previous_filename ?? ""),
      `CI implementation changed: ${file.filename}`);
  }
  const pulls = await read(`commits/${after}/pulls?per_page=100`);
  assert.equal(pulls.length, 1, "expected one associated PR");
  const [pr] = pulls;
  assert.ok(pr.merged_at && pr.merge_commit_sha === after && pr.base.ref === "main" &&
    pr.base.repo.full_name === repo && pr.head.repo.full_name === repo &&
    Number.isSafeInteger(pr.number) && sha.test(pr.head.sha), "unverified PR provenance");

  const latest = `actions/workflows/${file}/runs?event=pull_request&head_sha=${pr.head.sha}&per_page=1`;
  const maxWaits = file === "e2e-ui.yml" ? 6 : 3;
  let run;
  for (let observation = 0; observation <= maxWaits; observation++) {
    const [current] = (await read(latest)).workflow_runs;
    assert.ok(current && Number.isSafeInteger(current.id) && current.path === workflow &&
      current.repository.full_name === repo && current.head_repository.full_name === repo &&
      current.event === "pull_request" && current.head_sha === pr.head.sha, "unverified PR run");
    if (run) assert.ok(current.id === run.id && current.run_attempt === run.run_attempt, "PR run replaced while waiting");
    run = current;
    const age = now() - Date.parse(run.created_at);
    assert.ok(age >= 0 && age <= 86400000, "PR evidence outside 24-hour window");
    if (run.status !== "in_progress" || observation === maxWaits) break;
    await sleep(15000);
  }
  assert.ok(run.status === "completed" && run.conclusion === "success", "latest PR run is not successful");
  const page = await read(`actions/runs/${run.id}/jobs?filter=latest&per_page=100`);
  assert.equal(page.jobs.length, page.total_count, "incomplete jobs response");
  const gates = page.jobs.filter(job => job.name === gate);
  assert.ok(gates.length === 1 && gates[0].conclusion === "success" &&
    gates[0].run_attempt === run.run_attempt, "missing current attempt candidate gate");
  const prefix = `Verified ${label} for PR ${pr.number} at `;
  const receipts = gates[0].steps.filter(step => step.name.startsWith(prefix) && step.conclusion === "success");
  assert.equal(receipts.length, 1, "missing full candidate receipt");
  const candidate = receipts[0].name.slice(prefix.length);
  assert.ok(sha.test(candidate), "invalid candidate SHA");
  const commit = await read(`git/commits/${candidate}`);
  assert.deepEqual(commit.parents.map(p => p.sha), [before, pr.head.sha], "candidate base or head changed");
  assert.ok(commit.sha === candidate && commit.tree.sha === main.tree.sha, "candidate tree differs");
  // GitHub copies successful jobs into partial reruns under new IDs and
  // attempt numbers. The original execution interval survives that copy.
  let firstJobs;
  if (file === "ci.yml" && run.run_attempt > 1) {
    const first = await read(`actions/runs/${run.id}/attempts/1/jobs?per_page=100`);
    assert.equal(first.jobs.length, first.total_count, "incomplete first attempt");
    firstJobs = first.jobs;
  }
  return { jobs: page.jobs, firstJobs, files: comparison.files, run, pr, candidate, url: `https://github.com/${repo}/actions/runs/${run.id}/attempts/${run.run_attempt}` };
}

export function requireJob(jobs, name, step) {
  const matches = jobs.filter(job => job.name === name);
  assert.equal(matches.length, 1, `expected one job: ${name}`);
  const [job] = matches;
  assert.equal(job.conclusion, "success", `unsuccessful job: ${name}`);
  if (step) {
    const steps = job.steps.filter(entry => entry.name === step);
    assert.ok(steps.length === 1 && steps[0].conclusion === "success", `missing execution: ${step}`);
  }
  return job;
}

// A successful final gate can qualify an untouched platform after another
// platform retried. Never accept a job which failed, was skipped or ran again.
export function requireFirstExecution(evidence, name, step) {
  const { jobs, firstJobs, run } = evidence;
  const current = requireJob(jobs, name, step);
  if (run.run_attempt === 1) {
    assert.equal(current.run_attempt, 1, "retried job");
    return;
  }
  assert.ok(Number.isSafeInteger(run.run_attempt) && run.run_attempt > 1 && Array.isArray(firstJobs), "missing first attempt");
  const first = requireJob(firstJobs, name, step);
  assert.equal(first.run_attempt, 1);
  assert.ok(current.run_attempt === 1 || current.run_attempt === run.run_attempt);
  for (const job of [first, current]) {
    assert.ok(job.run_id === run.id && job.head_sha === run.head_sha && job.status === "completed", "different job source");
    assert.ok(Date.parse(job.completed_at) >= Date.parse(job.started_at), "invalid execution interval");
  }
  assert.ok(first.started_at === current.started_at && first.completed_at === current.completed_at, "platform job reran");
}

export function githubReader(repo, token) {
  return async path => {
    const response = await fetch(`https://api.github.com/repos/${repo}/${path}`, {
      headers: { Authorization: `Bearer ${token}`, "User-Agent": "mesh-talk-ci" },
      signal: AbortSignal.timeout(8000),
    });
    assert.ok(response.ok, `GitHub returned HTTP ${response.status}`);
    return response.json();
  };
}

// Only the immediate predecessor is eligible. Require successful, first-pass
// platform evidence even if an unrelated platform made the whole run fail.
export async function versionParent({ repo, before, after, read, now = Date.now }, file) {
  const pulls = await read(`commits/${after}/pulls?per_page=100`);
  const [pr] = pulls;
  assert.ok(pulls.length === 1 && pr.merged_at && pr.merge_commit_sha === after &&
    pr.base.ref === "main" && pr.base.repo.full_name === repo && pr.head.repo.full_name === repo &&
    sha.test(pr.head.sha), "unverified development PR");
  const [run] = (await read(`actions/workflows/${file}/runs?event=push&branch=main&head_sha=${before}&per_page=1`)).workflow_runs;
  assert.ok(run && Number.isSafeInteger(run.id) && run.id > 0 && run.path === `.github/workflows/${file}` &&
    run.repository.full_name === repo && run.head_repository.full_name === repo &&
    run.head_sha === before && run.head_branch === "main" && run.event === "push" &&
    run.status === "completed" && ["success", "failure"].includes(run.conclusion) &&
    Number.isSafeInteger(run.run_attempt) && run.run_attempt > 0, "unverified parent run");
  const age = now() - Date.parse(run.created_at);
  assert.ok(age >= 0 && age <= 86400000, "parent outside 24-hour window");
  const load = async path => {
    const page = await read(`actions/runs/${run.id}/${path}`);
    assert.equal(page.jobs.length, page.total_count, "incomplete parent jobs");
    for (const job of page.jobs) assert.ok(job.run_id === run.id && job.head_sha === before &&
      job.status === "completed", "different parent job source");
    return page.jobs;
  };
  const jobs = await load("jobs?filter=latest&per_page=100");
  const firstJobs = run.run_attempt > 1 ? await load("attempts/1/jobs?per_page=100") : undefined;
  return { run, jobs, firstJobs, candidate: before, url: `https://github.com/${repo}/actions/runs/${run.id}/attempts/${run.run_attempt}` };
}

// When main imported a PR report, revalidate the original full candidate
// against that parent tree. Never follow another version-only substitution.
export async function platformEvidence(options, policy, parent, name, accepted) {
  if (!parent) return candidateEvidence(options, policy);
  requireFirstExecution(parent, name);
  if (!requireJob(parent.jobs, name).steps.some(s => s.name === accepted && s.conclusion === "success")) return parent;
  const commit = await options.read(`git/commits/${options.before}`);
  assert.ok(commit.sha === options.before && commit.parents.length === 1, "ambiguous parent history");
  return candidateEvidence({ ...options, before: commit.parents[0].sha, after: options.before }, policy);
}

export async function developmentEvidence(options, file) {
  const { developmentPush } = await import("./docs-scope.mjs");
  if (!await developmentPush(options.before, options.after)) return null;
  return versionParent(options, file);
}

const profiles = {
  ci: {
    file: "ci.yml", gate: "Full Rust CI candidate", label: "ci",
    jobs: [
      ["macOS native Host", "Restore the Linux inventory for native tests"],
      ["macOS native Host", "Run native remaining cases alongside Host"],
      ["macOS native Host", "Preserve native inventory and events"],
      ["checks (ubuntu-latest)", "Collect exact Linux default and ignored execution"],
      ["checks (macos-latest)", "Accept native-only macOS validation when remaining archive is unnecessary"],
    ],
  },
  backend: {
    file: "e2e-backend.yml", gate: "Full backend candidate", label: "backend",
    jobs: ["Backend core (backend-a)", "Backend core (backend-b)"].flatMap(name =>
      ["Run multi-process E2E", "Run large-folder enqueue regression", "Preserve backend evaluation evidence"].map(step => [name, step])),
  },
};

export async function findMainResults(profile, options) {
  const policy = profiles[profile];
  assert.ok(policy, "unknown main CI profile");
  const parent = profile === "ci" && options.mainPush ? await developmentEvidence(options, policy.file) : null;
  const evidence = await platformEvidence(options, policy, parent, "checks (macos-latest)",
    "Accept verified PR partitions and require fresh native coverage");
  if (profile !== "ci") assert.equal(evidence.run.run_attempt, 1, "retried PR requires fresh main tests");
  for (const [name, step] of policy.jobs) requireFirstExecution(evidence, name, step);
  const { run, candidate } = evidence;
  const names = profile === "backend"
    ? ["backend-core-windows-2022-1", "backend-core-macos-26-intel-1"]
    : [`macos-native-results-${candidate}-${run.id}-1`];
  for (const name of names) {
    const page = await options.read(`actions/runs/${run.id}/artifacts?name=${name}`);
    assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
      page.artifacts[0].name === name && page.artifacts[0].expired === false, `missing receipt: ${name}`);
  }
  return evidence.url;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE } = process.env;
  let source = "";
  let summary = "fresh execution";
  const mode = REUSE_MODE || "enabled";
  if (mode === "enabled" || mode === "observe") {
    try {
      const url = await findMainResults(process.argv[2], { repo, before, after, read: githubReader(repo, GH_TOKEN), mainPush: true });
      if (mode === "enabled") source = url;
      summary = source ? `reusing ${source}` : `eligible ${url}, running fresh`;
    } catch (error) {
      console.log("Running fresh:", error.message);
    }
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `source=${source}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Main ${process.argv[2]}: ${summary}.\n`);
}
