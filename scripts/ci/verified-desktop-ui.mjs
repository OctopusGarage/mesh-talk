// The caller supplies the trusted main push identity. Query only GitHub metadata.
import { setTimeout as delay } from "node:timers/promises";
import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const sha = /^[a-f0-9]{40}$/;
const workflow = ".github/workflows/e2e-ui.yml";

export async function findEvidence({ repo, before, after, read, now = Date.now, sleep = delay }) {
  assert.ok(sha.test(before) && sha.test(after), "invalid push identity");
  const main = await read(`git/commits/${after}`);
  assert.deepEqual(main.parents.map(p => p.sha), [before], "expected one squash commit");
  assert.ok(main.sha === after && sha.test(main.tree.sha), "invalid main tree");
  const pulls = await read(`commits/${after}/pulls?per_page=100`);
  assert.equal(pulls.length, 1, "expected one associated PR");
  const [pr] = pulls;
  assert.ok(pr.merged_at && pr.merge_commit_sha === after && pr.base.ref === "main" &&
    pr.base.repo.full_name === repo && pr.head.repo.full_name === repo &&
    Number.isSafeInteger(pr.number) && sha.test(pr.head.sha), "unverified PR provenance");

  const latest = `actions/workflows/e2e-ui.yml/runs?event=pull_request&head_sha=${pr.head.sha}&per_page=1`;
  let run;
  for (let observation = 0; observation <= 3; observation++) {
    const [current] = (await read(latest)).workflow_runs;
    assert.ok(current && Number.isSafeInteger(current.id) && current.path === workflow &&
      current.repository.full_name === repo && current.head_repository.full_name === repo &&
      current.event === "pull_request" && current.head_sha === pr.head.sha, "unverified PR UI run");
    if (run) assert.ok(current.id === run.id && current.run_attempt === run.run_attempt, "PR run replaced while waiting");
    run = current;
    const age = now() - Date.parse(run.created_at);
    assert.ok(age >= 0 && age <= 86400000, "PR evidence outside 24-hour window");
    if (run.status !== "in_progress" || observation === 3) break;
    await sleep(15000);
  }
  assert.ok(run.status === "completed" && run.conclusion === "success", "latest PR UI run is not successful");
  const page = await read(`actions/runs/${run.id}/jobs?filter=latest&per_page=100`);
  assert.equal(page.jobs.length, page.total_count, "incomplete jobs response");
  const gates = page.jobs.filter(job => job.name === "Playwright UI E2E");
  assert.ok(gates.length === 1 && gates[0].conclusion === "success" &&
    gates[0].run_attempt === run.run_attempt, "missing current attempt UI gate");
  const prefix = `Verified desktop UI for PR ${pr.number} at `;
  const receipts = gates[0].steps.filter(step => step.name.startsWith(prefix) && step.conclusion === "success");
  assert.equal(receipts.length, 1, "missing full candidate receipt");
  const candidate = receipts[0].name.slice(prefix.length);
  assert.ok(sha.test(candidate), "invalid candidate SHA");
  const commit = await read(`git/commits/${candidate}`);
  assert.deepEqual(commit.parents.map(p => p.sha), [before, pr.head.sha], "candidate base or head changed");
  assert.ok(commit.sha === candidate && commit.tree.sha === main.tree.sha, "candidate tree differs");
  // A partial rerun may retain the successful collector from an earlier attempt.
  const collectors = page.jobs.filter(job => job.name === "Chromium portable evidence");
  assert.ok(collectors.length === 1 && collectors[0].conclusion === "success" &&
    Number.isSafeInteger(collectors[0].run_attempt), "missing Chromium collector");
  const name = `chromium-portable-validated-${collectors[0].run_attempt}`;
  const artifacts = await read(`actions/runs/${run.id}/artifacts?name=${name}`);
  assert.ok(artifacts.total_count === 1 && artifacts.artifacts.length === 1 &&
    artifacts.artifacts[0].name === name && artifacts.artifacts[0].expired === false,
    "validated Chromium report unavailable");
  return `https://github.com/${repo}/actions/runs/${run.id}/attempts/${run.run_attempt}`;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE } = process.env;
  let evidence;
  try {
    evidence = await findEvidence({ repo, before, after, read: async path => {
      const response = await fetch(`https://api.github.com/repos/${repo}/${path}`, {
        headers: { Authorization: `Bearer ${GH_TOKEN}`, "User-Agent": "mesh-talk-ui-ci" },
        signal: AbortSignal.timeout(8000),
      });
      assert.ok(response.ok, `GitHub returned HTTP ${response.status}`);
      return response.json();
    } });
  } catch (error) {
    console.log("Running fresh desktop tests:", error.message);
  }
  const reuse = evidence && REUSE_MODE === "enabled";
  appendFileSync(process.env.GITHUB_OUTPUT, `source=${reuse ? evidence : ""}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Desktop Chromium: ${reuse ? "reused" : "running fresh"}. PR evidence: ${evidence ?? "unavailable"}.\n`);
}
