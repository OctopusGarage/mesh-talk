// Read-only observation. This command cannot supply a release or merge receipt.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const workflow = ".github/workflows/sanitizers.yml";
const repository = process.env.GITHUB_REPOSITORY || "OctopusGarage/mesh-talk";
const sha = /^[a-f0-9]{40}$/;
const api = path => JSON.parse(execFileSync("gh", ["api", `repos/${repository}/${path}`], {
  encoding: "utf8", maxBuffer: 8 * 1024 * 1024,
}));
function complete(page, field) {
  assert.equal(page[field].length, page.total_count, `incomplete ${field} listing`);
  return page[field];
}

export function shardEvidence(run, jobs, artifacts) {
  const gate = jobs.filter(j => j.name === "ASan + LeakSanitizer (core)");
  assert.ok(run.conclusion === "success" && gate.length === 1 &&
    gate[0].run_attempt === run.run_attempt && gate[0].conclusion === "success" &&
    gate[0].steps.some(s => s.name === "Verify every actual shard and complete exact-source union" &&
      s.conclusion === "success"), "missing successful full union");
  const sources = new Set();
  let minutes = 0;
  for (let index = 1; index <= 8; index++) {
    const matches = jobs.filter(j => j.name === `ASan core shard (${index}/8)`);
    assert.equal(matches.length, 1, "missing or ambiguous shard");
    const [job] = matches;
    assert.ok(job.conclusion === "success" && Number.isSafeInteger(job.run_attempt) &&
      job.run_attempt >= 1 && job.run_attempt <= run.run_attempt, "unsuccessful shard");
    const pattern = new RegExp(`^asan-([a-f0-9]{40})-${run.id}-${job.run_attempt}-shard-${index}$`);
    const reports = artifacts.filter(a => pattern.test(a.name) && !a.expired && a.size_in_bytes > 0);
    assert.equal(reports.length, 1, "missing or ambiguous retained shard report");
    sources.add(reports[0].name.match(pattern)[1]);
    minutes += (Date.parse(job.completed_at) - Date.parse(job.started_at)) / 60000;
  }
  assert.equal(sources.size, 1, "shards disagree on tested commit");
  return { candidate: [...sources][0], shardRunnerMinutes: Math.round(minutes * 10) / 10 };
}

export function finalTailMinutes(runs, sanitizer) {
  if (runs.length < 2 || runs.some(r => r.status !== "completed")) return null;
  const others = runs.filter(r => r.id !== sanitizer.id);
  if (!others.length) return null;
  return Math.max(0, Math.round((Date.parse(sanitizer.updated_at) -
    Math.max(...others.map(r => Date.parse(r.updated_at)))) / 6000) / 10);
}

function observe(mainSha) {
  assert.match(mainSha, sha);
  const main = api(`git/commits/${mainSha}`);
  assert.equal(main.parents.length, 1, "not a single-parent main commit");
  const pulls = api(`commits/${mainSha}/pulls?per_page=100`);
  assert.equal(pulls.length, 1, "ambiguous or missing PR");
  const [pr] = pulls;
  assert.ok(pr.base.ref === "main" && pr.merged_at && pr.merge_commit_sha === mainSha &&
    pr.base.repo.full_name === repository && pr.head.repo?.full_name === repository, "unverified squash");
  const pushRuns = complete(api(`actions/runs?event=push&branch=main&head_sha=${mainSha}&per_page=100`), "workflow_runs");
  const matches = pushRuns.filter(r => r.path === workflow);
  assert.equal(matches.length, 1, "missing or ambiguous main sanitizer run");
  const [push] = matches;
  const prRuns = complete(api(`actions/workflows/sanitizers.yml/runs?event=pull_request&head_sha=${pr.head.sha}&per_page=100`), "workflow_runs");
  const run = prRuns[0];
  assert.ok(run?.path === workflow && run.head_repository?.full_name === repository &&
    run.repository.full_name === repository && run.head_sha === pr.head.sha, "missing PR sanitizer run");
  // Do not credit evidence that only became available after the push.
  assert.ok(Date.parse(run.updated_at) <= Date.parse(push.created_at), "PR result unavailable at push");
  assert.ok(Date.parse(push.created_at) - Date.parse(run.created_at) <= 86400000, "PR evidence older than 24 hours");
  const jobs = complete(api(`actions/runs/${run.id}/jobs?filter=latest&per_page=100`), "jobs");
  const artifacts = complete(api(`actions/runs/${run.id}/artifacts?per_page=100`), "artifacts");
  const evidence = shardEvidence(run, jobs, artifacts);
  const candidate = api(`git/commits/${evidence.candidate}`);
  assert.deepEqual(candidate.parents.map(p => p.sha), [main.parents[0].sha, pr.head.sha]);
  assert.equal(candidate.tree.sha, main.tree.sha, "different tested tree");
  const first = push.run_attempt === 1 ? push : api(`actions/runs/${push.id}/attempts/1`);
  return { pr: pr.number, candidate: evidence.candidate, prAttempt: run.run_attempt,
    prFirstConclusion: run.run_attempt === 1 ? run.conclusion : api(`actions/runs/${run.id}/attempts/1`).conclusion,
    prShardRunnerMinutes: evidence.shardRunnerMinutes, mainFirstConclusion: first.conclusion,
    mainLatestConclusion: push.conclusion, finalTailMinutes: finalTailMinutes(pushRuns, push) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const inputs = process.argv.slice(2);
  const commits = inputs.length ? inputs : api("actions/workflows/sanitizers.yml/runs?event=push&branch=main&per_page=5").workflow_runs.map(r => r.head_sha);
  for (const main of new Set(commits)) {
    try {
      console.log(JSON.stringify({ main, ...observe(main) }));
    } catch (error) {
      console.log(JSON.stringify({ main, unverified: error.message.split("\n")[0] }));
    }
  }
}
