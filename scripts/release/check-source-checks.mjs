import assert from "node:assert/strict";
import { pendingSuccessfulChecks, releaseSourceChecks, releaseSourceWorkflows } from "../ci/required-checks.mjs";
import { candidateEvidence, githubReader, requireJob } from "../ci/verified-main-results.mjs";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { setTimeout as sleep } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const candidateProfiles = new Map([
  ["e2e-ui.yml", ["Playwright UI E2E", "desktop UI"]],
  ["e2e-backend.yml", ["Full backend candidate", "backend"]],
  ["sanitizers.yml", ["ASan + LeakSanitizer (core)", "asan"]],
  ["mutants.yml", ["mutants", "mutation contracts"]],
].map(([file, [gate, label]]) => [`.github/workflows/${file}`, { file, gate, label }]));

function trustedMainRun(run, path, repo, sha) {
  return run.path === path && run.head_branch === "main" && run.head_sha === sha &&
    run.repository?.full_name === repo && run.head_repository?.full_name === repo &&
    (run.event === "push" || (candidateProfiles.has(path) && run.event === "workflow_dispatch"));
}

export async function verifiedCandidatePaths({ repo, sha, runs }, read) {
  const verified = new Set();
  const missing = [...candidateProfiles].filter(([path]) =>
    !runs.some(run => trustedMainRun(run, path, repo, sha)));
  if (!missing.length) return verified;
  const main = await read(`git/commits/${sha}`);
  if (main.parents.length !== 1) return verified;
  for (const [path, profile] of missing) {
    try {
      const { jobs, run } = await candidateEvidence({ repo, after: sha, before: main.parents[0].sha, read }, profile);
      assert.equal(run.run_attempt, 1, "retried candidate");
      for (const [name, owner] of Object.entries(releaseSourceWorkflows)) {
        if (owner === path) assert.equal(requireJob(jobs, name).run_attempt, 1);
      }
      verified.add(path);
    } catch (error) {
      console.log(`Release needs exact-source main verification for ${path}: ${error.message}`);
    }
  }
  return verified;
}

export function pendingSourceChecks(
  checks,
  openAlerts,
  { repo, sha, runs, candidates = new Set() } = {},
  { allowUnsuccessful = false } = {},
) {
  assert.ok(Array.isArray(openAlerts) && openAlerts.length === 0, "main has unresolved code scanning alerts");
  assert.match(repo ?? "", /^[\w.-]+\/[\w.-]+$/, "source repository is required");
  assert.match(sha ?? "", /^[a-f\d]{40}$/, "source SHA is required");
  assert.ok(Array.isArray(runs), "source workflow runs are required");
  assert.ok(Array.isArray(checks), "source checks must be an array");
  // Preserve the latest same-source check veto across all suites. Trusted main
  // provenance adds evidence requirements; it never hides a newer failure.
  const pending = pendingSuccessfulChecks(
    checks,
    releaseSourceChecks.filter(name => !candidates.has(releaseSourceWorkflows[name]) || checks.some(check => check.name === name && check.app?.slug === "github-actions")),
    "github-actions",
    { allowUnsuccessful },
  );
  for (const path of new Set(Object.values(releaseSourceWorkflows))) {
    const latest = runs.filter(run => trustedMainRun(run, path, repo, sha))
      .sort((a, b) => b.id - a.id || b.run_attempt - a.run_attempt)[0];
    const names = releaseSourceChecks.filter(name => releaseSourceWorkflows[name] === path);
    if (!latest && candidateProfiles.has(path) && candidates.has(path)) continue;
    if (!latest || latest.status !== "completed") {
      pending.push(...names);
      continue;
    }
    assert.ok(Number.isSafeInteger(latest.id) && latest.id > 0
      && Number.isSafeInteger(latest.run_attempt) && latest.run_attempt > 0
      && Number.isSafeInteger(latest.check_suite_id) && latest.check_suite_id > 0, "invalid source workflow identity");
    if (latest.conclusion !== "success") {
      if (allowUnsuccessful) {
        pending.push(...names);
        continue;
      }
      assert.equal(latest.conclusion, "success", `required source workflow not successful: ${path}`);
    }
    // A successful failed-jobs-only rerun retains earlier successful jobs in this
    // suite. The completed latest attempt attests the suite without requiring
    // every successful job to execute again.
    pending.push(
      ...pendingSuccessfulChecks(
        checks.filter(check => check.check_suite?.id === latest.check_suite_id),
        names,
        "github-actions",
        { allowUnsuccessful },
      ),
    );
  }
  return [...new Set(pending)];
}

export function requireSourceChecks(checks, openAlerts, provenance) {
  const pending = pendingSourceChecks(checks, openAlerts, provenance);
  assert.equal(pending.length, 0, `required source check not successful: ${pending.join(", ")}`);
}

// Only Nightly preflight waits. Final publication and Stable callers remain strict.
export async function waitForSourceChecks(readState, { timeoutMs = 4 * 60 * 60 * 1000, intervalMs = 60_000, now = Date.now, sleep: pause = sleep, log = console.log } = {}) {
  const deadline = now() + timeoutMs;
  for (;;) {
    const state = await readState();
    const pending = pendingSourceChecks(state.checks, state.openAlerts, state, { allowUnsuccessful: true });
    if (pending.length === 0) return;
    const remaining = deadline - now();
    assert.ok(remaining > 0, `Timed out waiting for required source checks: ${pending.join(", ")}`);
    log(`Waiting for required source checks: ${pending.join(", ")} (${Math.ceil(remaining / 60_000)} minutes remaining)`);
    await pause(Math.min(intervalMs, remaining));
  }
}

async function readPages(endpoint) {
  const gh = spawn("gh", ["api", "--paginate", "--slurp", endpoint], { stdio: ["ignore", "pipe", "inherit"] });
  const chunks = [];
  gh.stdout.on("data", chunk => chunks.push(chunk));
  const [status] = await once(gh, "close");
  assert.equal(status, 0, "GitHub evidence query failed");
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

async function main() {
  const [repo, sha, mode, ...extra] = process.argv.slice(2);
  assert.ok((mode === undefined || mode === "--wait") && extra.length === 0, "usage: check-source-checks.mjs REPO SHA [--wait]");
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/);
  assert.match(sha, /^[a-f\d]{40}$/);
  const readState = async () => {
    const pages = await readPages(`repos/${repo}/commits/${sha}/check-runs?per_page=100&filter=all`);
    const alerts = await readPages(`repos/${repo}/code-scanning/alerts?state=open&ref=refs%2Fheads%2Fmain&per_page=100`);
    const runPages = await readPages(`repos/${repo}/actions/runs?head_sha=${sha}&per_page=100`);
    const state = { repo, sha, runs: runPages.flatMap(page => page.workflow_runs), checks: pages.flatMap(page => page.check_runs), openAlerts: alerts.flat() };
    if (!state.openAlerts.length && state.runs.some(run => trustedMainRun(run, ".github/workflows/ci.yml", repo, sha))) {
      state.candidates = await verifiedCandidatePaths(state, githubReader(repo, process.env.GH_TOKEN));
    }
    return state;
  };
  if (mode === "--wait") await waitForSourceChecks(readState);
  else {
    const state = await readState();
    requireSourceChecks(state.checks, state.openAlerts, state);
  }
  console.log("Current-source CI, health, E2E and security checks passed; main has no open scanning alerts.");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();
