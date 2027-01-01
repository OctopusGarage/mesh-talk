// Read-only observation. This command cannot supply a release or merge receipt.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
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

function squash(mainSha) {
  assert.match(mainSha, sha);
  const main = api(`git/commits/${mainSha}`);
  assert.equal(main.parents.length, 1, "not a single-parent main commit");
  const pulls = api(`commits/${mainSha}/pulls?per_page=100`);
  assert.equal(pulls.length, 1, "ambiguous or missing PR");
  const [pr] = pulls;
  assert.ok(pr.base.ref === "main" && pr.merged_at && pr.merge_commit_sha === mainSha &&
    pr.base.repo.full_name === repository && pr.head.repo?.full_name === repository, "unverified squash");
  const pushRuns = complete(api(`actions/runs?event=push&branch=main&head_sha=${mainSha}&per_page=100`), "workflow_runs");
  return { main, pr, pushRuns };
}

function observe(mainSha) {
  const { main, pr, pushRuns } = squash(mainSha);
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
  const firstJobs = complete(api(`actions/runs/${push.id}/attempts/1/jobs?per_page=100`), "jobs");
  const latestJobs = push.run_attempt === 1 ? firstJobs :
    complete(api(`actions/runs/${push.id}/jobs?filter=latest&per_page=100`), "jobs");
  for (const jobs of [firstJobs, latestJobs]) {
    assert.ok(jobs.some(j => j.name === "Build ASan test archive" &&
      ["success", "failure", "cancelled", "in_progress"].includes(j.conclusion ?? j.status)),
      "no independent main ASan producer for comparison");
    assert.ok(!jobs.some(j => j.name === "ASan + LeakSanitizer (core)" && j.steps.some(
      step => step.name === "Accept verified PR sanitizer results" && step.conclusion === "success")),
      "main accepted PR evidence without an independent ASan result");
  }
  return { pr: pr.number, candidate: evidence.candidate, prAttempt: run.run_attempt,
    prFirstConclusion: run.run_attempt === 1 ? run.conclusion : api(`actions/runs/${run.id}/attempts/1`).conclusion,
    prShardRunnerMinutes: evidence.shardRunnerMinutes, mainFirstConclusion: first.conclusion,
    mainLatestConclusion: push.conclusion, finalTailMinutes: finalTailMinutes(pushRuns, push) };
}

// Only inspect archived metadata. Never download or execute a PR test binary.
function single(rows, description) {
  assert.equal(rows.length, 1, `missing or ambiguous ${description}`);
  return rows[0];
}

function bytes(path) {
  return execFileSync("gh", ["api", `repos/${repository}/${path}`], { maxBuffer: 16 * 1024 * 1024 });
}

function manifestFromArtifact(artifact) {
  assert.ok(artifact.size_in_bytes <= 8 * 1024 * 1024, "oversized archive metadata");
  const zip = bytes(`actions/artifacts/${artifact.id}/zip`);
  assert.equal(zip.length, artifact.size_in_bytes);
  assert.equal(`sha256:${createHash("sha256").update(zip).digest("hex")}`, artifact.digest);
  const dir = mkdtempSync(join(tmpdir(), "macos-reuse-audit-"));
  try {
    const file = join(dir, "metadata.zip");
    writeFileSync(file, zip);
    return JSON.parse(execFileSync("unzip", ["-p", file, "manifest.json"], { maxBuffer: 2 * 1024 * 1024 }));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export function runnerImage(log) {
  // Only read setup records emitted before the first Actions step.
  const setup = log.split("Prepare workflow directory")[0].replace(/^.*?Z /gm, "");
  const os = setup.match(/##\[group\]Operating System\r?\nmacOS\r?\n([\d.]+)\r?\n(\w+)\r?\n##\[endgroup\]/);
  const image = setup.match(/##\[group\]Runner Image\r?\nImage: ([\w-]+)\r?\nVersion: ([\d.]+)/);
  assert.ok(os && image, "missing macOS runner image or OS build");
  return { macOS: os[1], build: os[2], image: image[1], version: image[2] };
}

export function archivePair(run, artifacts) {
  const pattern = new RegExp(`^macos-remaining-metadata-([a-f0-9]{40})-${run.id}-(\\d+)$`);
  const metadata = single(artifacts.filter(a => pattern.test(a.name)), "archive metadata producer");
  const [, source, attempt] = metadata.name.match(pattern);
  assert.ok(Number(attempt) >= 1 && Number(attempt) <= run.run_attempt, "invalid producer attempt");
  const binary = single(artifacts.filter(a => a.name === metadata.name.replace("-metadata-", "-binaries-")), "binary archive");
  for (const file of [metadata, binary]) {
    assert.ok(file.expired === false && file.size_in_bytes > 0 && /^sha256:[a-f0-9]{64}$/.test(file.digest) &&
      file.workflow_run?.id === run.id && file.workflow_run.head_sha === run.head_sha, "unverified archive artifact");
  }
  return { metadata, binary, source, attempt };
}

function producer(run) {
  assert.ok(run.path === ".github/workflows/ci.yml" && run.conclusion === "success" &&
    run.repository.full_name === repository && run.head_repository?.full_name === repository, "unverified CI run");
  const artifacts = complete(api(`actions/runs/${run.id}/artifacts?per_page=100`), "artifacts");
  const { metadata, binary, source, attempt } = archivePair(run, artifacts);
  const jobs = complete(api(`actions/runs/${run.id}/attempts/${attempt}/jobs?per_page=100`), "jobs");
  const job = single(jobs.filter(j => j.name === "macOS remaining archive"), "archive job");
  assert.ok(job.run_id === run.id && job.run_attempt === Number(attempt) && job.conclusion === "success", "unsuccessful producer");
  const step = single(job.steps.filter(s => s.name === "Produce sealed remaining workspace archive"), "build step");
  const buildSeconds = (Date.parse(step.completed_at) - Date.parse(step.started_at)) / 1000;
  assert.ok(step.conclusion === "success" && buildSeconds > 0, "missing successful build timing");
  const manifest = manifestFromArtifact(metadata);
  assert.equal(manifest.schema, 1);
  const { sourceSha, runId, runAttempt, ...identity } = manifest.identity;
  assert.deepEqual([sourceSha, runId, runAttempt], [source, String(run.id), attempt]);
  assert.equal(identity.archiveProfile, "macos-remaining");
  assert.equal(identity.platform, "darwin");
  for (const key of ["arch", "rustc", "cargo", "nextest"]) assert.ok(identity[key]?.trim(), `missing ${key}`);
  assert.deepEqual(Object.keys(manifest.inventoryFiles).sort(), ["inventory-0.json", "inventory-1.json", "inventory-2.json"]);
  for (const digest of Object.values(manifest.inventoryFiles)) assert.match(digest, /^[a-f0-9]{64}$/);
  assert.ok(Array.isArray(manifest.debugSymbols) && manifest.debugSymbols.length > 0, "missing debug symbols");
  assert.match(manifest.archiveSha256, /^[a-f0-9]{64}$/);
  return { source, runId, attempt, jobId: job.id, buildSeconds, archiveBytes: binary.size_in_bytes,
    image: runnerImage(bytes(`actions/jobs/${job.id}/logs`).toString()), manifest, identity };
}

export function compareMacArchives(pr, main) {
  return { imageMatches: isDeepStrictEqual(pr.image, main.image),
    buildIdentityMatches: isDeepStrictEqual(pr.identity, main.identity),
    inventoriesMatch: isDeepStrictEqual(pr.manifest.inventoryFiles, main.manifest.inventoryFiles),
    sealedArchiveDigestMatches: pr.manifest.archiveSha256 === main.manifest.archiveSha256,
    debugSymbolsMatch: isDeepStrictEqual(pr.manifest.debugSymbols, main.manifest.debugSymbols),
    decision: "fresh-main-build", reason: "PR artifacts have no trusted main producer attestation" };
}

function observeMac(mainSha) {
  const { main, pr, pushRuns } = squash(mainSha);
  const push = single(pushRuns.filter(r => r.path === ".github/workflows/ci.yml"), "main CI run");
  const runs = complete(api(`actions/workflows/ci.yml/runs?event=pull_request&head_sha=${pr.head.sha}&per_page=100`), "workflow_runs");
  const run = single(runs, "PR CI run");
  assert.ok(run.head_sha === pr.head.sha && Date.parse(run.updated_at) <= Date.parse(push.created_at) &&
    Date.parse(push.created_at) - Date.parse(run.created_at) <= 86400000, "PR evidence unavailable or stale at push");
  const before = producer(run);
  const after = producer(push);
  assert.equal(after.source, mainSha);
  const candidate = api(`git/commits/${before.source}`);
  assert.deepEqual(candidate.parents.map(p => p.sha), [main.parents[0].sha, pr.head.sha]);
  assert.equal(candidate.tree.sha, main.tree.sha);
  function summary({ manifest, identity, ...row }) {
    return { ...row, arch: identity.arch, rustc: identity.rustc.split("\n")[0],
      cargo: identity.cargo, nextest: identity.nextest.split("\n")[0], archiveSha256: manifest.archiveSha256 };
  }
  return { pr: pr.number, tree: main.tree.sha, prProducer: summary(before), mainProducer: summary(after),
    ...compareMacArchives(before, after) };
}

export function historicalPushSummary(commits) {
  return commits.length
    ? "Historical only. The Sanitizers workflow no longer runs on main pushes. Retained comparisons do not cover the current schedule."
    : "No retained main push comparisons. The Sanitizers workflow runs independently on schedule.";
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const inputs = process.argv.slice(2);
  const macos = inputs[0] === "--macos";
  if (macos) {
    inputs.shift();
    assert.ok(inputs.length, "--macos requires a full main squash SHA");
  }
  const commits = inputs.length ? inputs : api("actions/workflows/sanitizers.yml/runs?event=push&branch=main&per_page=5").workflow_runs.map(r => r.head_sha);
  if (!macos) console.error(historicalPushSummary(commits));
  for (const main of new Set(commits)) {
    try {
      console.log(JSON.stringify({ main, ...(macos ? observeMac(main) : observe(main)) }));
    } catch (error) {
      console.log(JSON.stringify({ main, ...(macos ? { decision: "fresh-main-build" } : {}), unverified: error.message.split("\n")[0] }));
    }
  }
}
