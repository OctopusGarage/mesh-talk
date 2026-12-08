import assert from "node:assert/strict";
import test from "node:test";
import { coreEvidence, firefoxEvidence, findEvidence } from "../ci/verified-desktop-ui.mjs";

const repo = "OctopusGarage/mesh-talk";
const [before, after, head, candidate, tree] = "abcde".split("").map(key => key.repeat(40));
const now = Date.now();
function fixture() {
  const run = { id: 42, run_attempt: 2, status: "completed", conclusion: "success",
    repository: { full_name: repo }, head_repository: { full_name: repo },
    head_sha: head, event: "pull_request", path: ".github/workflows/e2e-ui.yml", created_at: new Date(now).toISOString() };
  const receipt = { name: `Verified desktop UI for PR 10 at ${candidate}`, conclusion: "success" };
  const pr = { number: 10, merged_at: run.created_at, merge_commit_sha: after,
    head: { sha: head, repo: run.head_repository }, base: { ref: "main", repo: run.repository } };
  const jobs = { total_count: 2, jobs: [
    { name: "Playwright UI E2E", run_attempt: 2, conclusion: "success", steps: [receipt] },
    { name: "Chromium portable evidence", run_attempt: 1, conclusion: "success" },
  ] };
  const commit = { sha: candidate, parents: [{ sha: before }, { sha: head }], tree: { sha: tree } };
  const artifact = { name: "chromium-portable-validated-1", expired: false };
  const api = new Map([
    [`git/commits/${after}`, { sha: after, parents: [{ sha: before }], tree: { sha: tree } }],
    [`commits/${after}/pulls?per_page=100`, [pr]],
    [`actions/workflows/e2e-ui.yml/runs?event=pull_request&head_sha=${head}&per_page=1`, { workflow_runs: [run] }],
    ["actions/runs/42/jobs?filter=latest&per_page=100", jobs],
    [`git/commits/${candidate}`, commit],
    ["actions/runs/42/artifacts?name=chromium-portable-validated-1", { total_count: 1, artifacts: [artifact] }],
  ]);
  return { pr, run, receipt, jobs, commit, artifact, resolve: (sleep) => findEvidence({ sleep, repo, before, after, now: () => now,
    read: path => { assert.ok(api.has(path), path); return structuredClone(api.get(path)); } }) };
}
test("same-tree squash retains the PR run and the actual collector attempt", async () => {
  assert.equal(await fixture().resolve(), `https://github.com/${repo}/actions/runs/42/attempts/2`);
});
for (const [reason, invalidate] of Object.entries({
  "wrong base": f => { f.commit.parents[0].sha = after; },
  "wrong head": f => { f.commit.parents[1].sha = before; },
  "different tree": f => { f.commit.tree.sha = head; },
  "fork": f => { f.pr.head.repo = { full_name: "fork/repo" }; },
  "different merge": f => { f.pr.merge_commit_sha = head; },
  "stale run": f => { f.run.created_at = new Date(now - 86400001).toISOString(); },
  "new run pending": f => { f.run.status = "queued"; },
  "failed workflow": f => { f.run.conclusion = "failure"; },
  "unrelated workflow": f => { f.run.path = "other"; },
  "skipped receipt": f => { f.receipt.conclusion = "skipped"; },
  "other PR": f => { f.pr.number++; },
  "older gate": f => { f.jobs.jobs[0].run_attempt--; },
  "truncated listing": f => { f.jobs.total_count++; },
  "expired evidence": f => { f.artifact.expired = true; },
})) {
  test(`rejects ${reason}`, async () => {
    const f = fixture();
    invalidate(f);
    await assert.rejects(f.resolve());
  });
}

test("allows a finishing PR workflow to settle before validating its evidence", async () => {
  const f = fixture();
  f.run.status = "in_progress";
  const waits = [];
  await f.resolve(async ms => {
    waits.push(ms);
    if (waits.length === 4) f.run.status = "completed";
  });
  assert.deepEqual(waits, Array(4).fill(15000));
});
test("an unfinished workflow exhausts its bounded wait and selects fresh tests", async () => {
  const f = fixture();
  f.run.status = "in_progress";
  const waits = [];
  await assert.rejects(f.resolve(async ms => { waits.push(ms); }), /not successful/);
  assert.deepEqual(waits, Array(6).fill(15000));
});

test("a different workflow attempt cannot complete the original wait", async () => {
  const f = fixture();
  f.run.status = "in_progress";
  await assert.rejects(f.resolve(async () => {
    f.run.run_attempt++;
    f.run.status = "completed";
  }), /replaced/);
});

function coreFixture() {
  const names = [
    ["Playwright UI E2E", `Verified core UI for PR 10 at ${candidate}`],
    ["WebKit portable partition (1/2)", "Seal source-pinned partition evidence"],
    ["WebKit portable partition (2/2)", "Seal source-pinned partition evidence"],
    ["Optional pack UI and asset check", "Verify desktop build has no bundled packs", "Check JavaScript for macOS 12 WKWebView"],
    ["Portable UI (macos-26-intel, webkit)", "Validate complete WebKit evidence union"],
  ];
  const jobs = names.map(([name, ...steps]) => ({ name, run_attempt: 1, conclusion: "success",
    steps: steps.map(name => ({ name, conclusion: "success" })) }));
  const evidence = { jobs, run: { id: 42, run_attempt: 1 }, pr: { number: 10 }, candidate,
    url: `https://github.com/${repo}/actions/runs/42/attempts/1` };
  const name = "portable-ui-macos-26-intel-webkit-1";
  const page = { total_count: 1, artifacts: [{ name, expired: false }] };
  return { evidence, page, resolve: () => coreEvidence(evidence, async path => {
    assert.equal(path, `actions/runs/42/artifacts?name=${name}`);
    return page;
  }) };
}

test("full UI reuse verifies first-pass WebKit and pack execution and retained WebKit reports", async () => {
  const f = coreFixture();
  assert.equal(await f.resolve(), f.evidence.url);
  f.evidence.run.run_attempt = 2;
  assert.equal(await f.resolve(), f.evidence.url);
  for (const [index, job] of f.evidence.jobs.entries()) {
    for (let step = 0; step < job.steps.length; step++) {
      const invalid = coreFixture();
      invalid.evidence.jobs[index].steps[step].conclusion = "skipped";
      await assert.rejects(invalid.resolve(), undefined, job.steps[step].name);
    }
    const missing = coreFixture();
    missing.evidence.jobs.splice(index, 1);
    await assert.rejects(missing.resolve(), undefined, job.name);
  }
  for (const invalidate of [
    f => { f.evidence.jobs[1].run_attempt = 2; },
    f => { f.evidence.jobs[3].run_attempt = 2; },
    f => { f.evidence.jobs[0].steps[0].name = `Verified desktop UI for PR 10 at ${candidate}`; },
    f => { f.page.total_count = 0; f.page.artifacts = []; },
    f => { f.page.artifacts[0].expired = true; },
    f => { f.page.artifacts[0].name = "portable-ui-macos-26-intel-webkit-2"; },
  ]) {
    const invalid = coreFixture();
    invalidate(invalid);
    await assert.rejects(invalid.resolve());
  }
});

test("Firefox accepts intact first-pass producers across unrelated retries", async () => {
  const { evidence } = coreFixture();
  evidence.run.run_attempt = 2;
  const job = { name: "Firefox portable UI", run_attempt: 1, conclusion: "success",
    steps: ["Run validated portable Firefox core", "Validate complete Firefox evidence", "Upload Firefox evidence"]
      .map(name => ({ name, conclusion: "success" })) };
  evidence.jobs.push(job);
  const artifact = { name: "portable-ui-linux-firefox-1", expired: false };
  const read = async () => ({ total_count: 1, artifacts: [artifact] });
  assert.equal(await firefoxEvidence(evidence, read), evidence.url);
  artifact.expired = true;
  await assert.rejects(firefoxEvidence(evidence, read));
  artifact.expired = false;
  job.run_attempt = 2;
  await assert.rejects(firefoxEvidence(evidence, read));
  job.run_attempt = 1;
  job.steps.pop();
  await assert.rejects(firefoxEvidence(evidence, read));
});
