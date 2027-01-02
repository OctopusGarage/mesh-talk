import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import test from "node:test";
import { chromiumShardCount } from "../evals/chromium-evidence.mjs";
import { coreEvidence, desktopReuseMode, firefoxEvidence, findEvidence, linuxEvidence, verifiedBrowserCoverage } from "../ci/verified-desktop-ui.mjs";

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
    [`compare/${before}...${after}`, { files: [{ filename: "crates/core/src/lib.rs", status: "modified" }] }],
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

test("desktop reuse defaults to enabled unless explicitly overridden", () => {
  assert.equal(desktopReuseMode(undefined), "enabled");
  assert.equal(desktopReuseMode(""), "enabled");
  assert.equal(desktopReuseMode("enabled"), "enabled");
  assert.equal(desktopReuseMode("observe"), "observe");
  assert.equal(desktopReuseMode("off"), "off");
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
    ["WebKit portable evidence", "Validate complete WebKit evidence union"],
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

function linuxFixture(total = chromiumShardCount("linux")) {
  const { evidence } = coreFixture();
  evidence.run.head_sha = head;
  const complete = (name, ...steps) => ({ name, run_attempt: 1, conclusion: "success",
    steps: steps.map(name => ({ name, conclusion: "success" })) });
  for (let shard = 1; shard <= total; shard++) {
    evidence.jobs.push(complete(`ui-lane-a / Full UI regression (shard ${shard}/${total})`,
      "Run UI E2E", "Validate portable evidence from this full-suite shard", "Upload portable shard evidence",
      "Upload Linux coverage parts", "Upload UI evidence"));
  }
  evidence.jobs.push(complete("Chromium portable evidence", "Validate every OS and the complete portable inventory"),
    complete("Frontend unit coverage", "Frontend unit tests and coverage", "Seal browser unit line map from this run",
      "Upload browser unit line map", "Publish frontend coverage"),
    complete("Full Linux UI regression", "Validate and collect all coverage parts", "Validate unit coverage provenance and restore line map",
      "Merge browser coverage", "Preserve candidate browser line coverage", "Upload browser coverage"),
    complete("Merged UI reports", "Render each OS report from its raw blobs", "Preserve merged UI reports"));
  evidence.jobs.find(job => job.name === "Full Linux UI regression").steps.push({
    name: "Candidate browser LCOV artifact 18 at " + "f".repeat(64), conclusion: "success" });
  evidence.jobs.find(job => job.name === "Merged UI reports").steps.push({
    name: "Candidate merged UI artifact 17 at " + "f".repeat(64), conclusion: "success" });
  const names = ["merged-ui-1", `browser-lcov-${candidate}-42-1`];
  const artifacts = names.map((name, index) => ({ name, id: index + 17, size_in_bytes: 512,
    workflow_run: { id: 42, head_sha: head }, digest: "sha256:" + "f".repeat(64), expired: false }));
  const read = async path => {
    const rows = artifacts.filter(item => path === `actions/runs/42/artifacts?name=${item.name}`);
    return { total_count: rows.length, artifacts: rows };
  };
  return { evidence, artifacts, run: () => linuxEvidence(evidence, read) };
}

test("Linux reuse binds every successful shard and collector to attempt-one coverage and merged reports", async () => {
  await assert.rejects(linuxFixture(5).run(), /Full UI regression/);
  const f = linuxFixture();
  assert.deepEqual(await f.run(), { coverage: f.artifacts[1], reportUrl: `https://github.com/${repo}/actions/runs/42/artifacts/17` });
  for (const job of f.evidence.jobs.filter(job => /ui-lane-a \/|Frontend unit|Full Linux|Merged UI|Chromium portable|Playwright UI/.test(job.name))) {
    job.run_attempt = 2;
    await assert.rejects(f.run(), undefined, job.name);
    job.run_attempt = 1;
    for (const step of job.steps) {
      step.conclusion = "skipped";
      await assert.rejects(f.run(), undefined, step.name);
      step.conclusion = "success";
    }
  }
  for (const index of [0, 1]) {
    for (const invalid of [{ expired: true }, { id: 0 }, { id: 64 }, { digest: "sha256:" + "e".repeat(64) }, { digest: "" }, { size_in_bytes: 0 },
      { name: "unrelated" }, { workflow_run: { id: 41, head_sha: head } }, { workflow_run: { id: 42, head_sha: before } }]) {
      const changed = linuxFixture();
      Object.assign(changed.artifacts[index], invalid);
      await assert.rejects(changed.run());
    }
  }
  f.evidence.run.run_attempt = 2;
  await assert.rejects(f.run());
});

// The archive reader only runs on the Ubuntu push scope runner.
test("coverage transfer rejects changed archive bytes, paths, payloads and invalid LCOV totals", { skip: process.platform === "win32" }, () => {
  const lcov = "TN:browser\nSF:src/lib/case.ts\nDA:12,1\nLF:1\nLH:1\nend_of_record\n";
  const unit = "TN:\nSF:src/lib/case.ts\nDA:12,3\nLF:1\nLH:1\nBRDA:12,0,0,-2\nBRF:1\nBRH:0\nend_of_record\n";
  const archive = (name, contents, extra = "", baseline = unit) => execFileSync("python3", ["-c",
    "import io, sys, zipfile; b=io.BytesIO(); z=zipfile.ZipFile(b,'w'); z.writestr(sys.argv[1],sys.argv[2]); " +
    "sys.argv[4] and z.writestr('lcov.info',sys.argv[4]); sys.argv[3] and z.writestr(sys.argv[3],'extra'); z.close(); sys.stdout.buffer.write(b.getvalue())", name, contents, extra, baseline]);
  const proof = bytes => ({ size_in_bytes: bytes.length, digest: "sha256:" + createHash("sha256").update(bytes).digest("hex") });
  const valid = archive("e2e.lcov", lcov);
  assert.deepEqual(verifiedBrowserCoverage(proof(valid), valid), { browser: lcov, unit });
  for (const invalid of ["", unit.replace("TN:", "TN:browser"), unit.replace("src/lib", "src/.."),
    unit.replace("case.ts", "other.ts"), unit.replace("LH:1", "LH:0"), unit.replace("DA:12", "DA:13"),
    unit.replace("DA:12,3", "DA:12,3\nDA:12,0"), unit + unit]) {
    const bytes = archive("e2e.lcov", lcov, "", invalid);
    assert.throws(() => verifiedBrowserCoverage(proof(bytes), bytes));
  }
  assert.throws(() => verifiedBrowserCoverage({ ...proof(valid), digest: "sha256:" + "0".repeat(64) }, valid));
  assert.throws(() => verifiedBrowserCoverage({ ...proof(valid), size_in_bytes: valid.length + 1 }, valid));
  for (const bytes of [archive("../e2e.lcov", lcov), archive("e2e.lcov", lcov, "other"), archive("e2e.lcov", ""),
    archive("e2e.lcov", lcov.replace("src/lib", "src/..")), archive("e2e.lcov", lcov.replace("LH:1", "LH:0")),
    archive("e2e.lcov", lcov.replace("DA:12,1", "DA:12,bad")), archive("e2e.lcov", lcov + "junk")]) {
    assert.throws(() => verifiedBrowserCoverage(proof(bytes), bytes));
  }
});

test("fresh main browser evidence requires all Linux tests and sealed coverage without PR reports", async () => {
  const f = linuxFixture();
  f.evidence.run.event = "push";
  f.evidence.jobs = f.evidence.jobs.filter(j => /ui-lane-a|Full Linux|Frontend unit/.test(j.name));
  assert.equal((await f.run()).coverage.id, 18);
  f.evidence.jobs.find(j => j.name.includes("shard 6")).conclusion = "failure";
  await assert.rejects(f.run(), /unsuccessful job/);
});
