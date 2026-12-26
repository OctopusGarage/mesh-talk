import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { chromiumShardCount } from "../evals/chromium-evidence.mjs";
import { developmentEvidence, platformEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

export const desktopReuseMode = mode => mode || "enabled";

async function desktopEvidence(options) {
  const { read } = options;
  const policy = { file: "e2e-ui.yml", gate: "Playwright UI E2E", label: "desktop UI" };
  const parent = options.mainPush ? await developmentEvidence(options, policy.file) : null;
  const evidence = await platformEvidence(options, policy, parent, "Full Linux UI regression",
    "Restore verified browser coverage for main publication");
  if (parent) evidence.versionParent = parent.url;
  if (evidence === parent) return evidence;
  const { run } = evidence;
  const { jobs } = evidence;
  // A partial rerun may retain the successful collector from an earlier attempt.
  const collectors = jobs.filter(job => job.name === "Chromium portable evidence");
  assert.ok(collectors.length === 1 && collectors[0].conclusion === "success" &&
    Number.isSafeInteger(collectors[0].run_attempt), "missing Chromium collector");
  const name = `chromium-portable-validated-${collectors[0].run_attempt}`;
  const artifacts = await read(`actions/runs/${run.id}/artifacts?name=${name}`);
  assert.ok(artifacts.total_count === 1 && artifacts.artifacts.length === 1 &&
    artifacts.artifacts[0].name === name && artifacts.artifacts[0].expired === false,
    "validated Chromium report unavailable");
  return evidence;
}

export async function findEvidence(options) {
  return (await desktopEvidence(options)).url;
}

export async function coreEvidence({ jobs, run, pr, candidate, url }, read) {
  const firstPass = (name, step) => assert.equal(requireJob(jobs, name, step).run_attempt, 1, name);
  requireJob(jobs, "Playwright UI E2E", `Verified core UI for PR ${pr.number} at ${candidate}`);
  for (const shard of [1, 2]) {
    firstPass(`WebKit portable partition (${shard}/2)`, "Seal source-pinned partition evidence");
  }
  const packs = "Optional pack UI and asset check";
  firstPass(packs, "Check JavaScript for macOS 12 WKWebView");
  firstPass(packs, "Verify desktop build has no bundled packs");
  const job = requireJob(jobs, "WebKit portable evidence", "Validate complete WebKit evidence union");
  assert.equal(job.run_attempt, 1);
  const artifact = `portable-ui-macos-26-intel-webkit-${job.run_attempt}`;
  const page = await read(`actions/runs/${run.id}/artifacts?name=${artifact}`);
  assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
    page.artifacts[0].name === artifact && page.artifacts[0].expired === false, `missing ${artifact}`);
  return url;
}

export async function firefoxEvidence({ jobs, run, pr, candidate, url }, read) {
  requireJob(jobs, "Playwright UI E2E", `Verified core UI for PR ${pr.number} at ${candidate}`);
  for (const step of ["Run validated portable Firefox core", "Validate complete Firefox evidence", "Upload Firefox evidence"]) {
    assert.equal(requireJob(jobs, "Firefox portable UI", step).run_attempt, 1);
  }
  const name = "portable-ui-linux-firefox-1";
  const page = await read(`actions/runs/${run.id}/artifacts?name=${name}`);
  assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
    page.artifacts[0].name === name && page.artifacts[0].expired === false, "missing Firefox report");
  return url;
}

async function retainedArtifact(read, run, name) {
  const page = await read(`actions/runs/${run.id}/artifacts?name=${name}`);
  const [artifact] = page.artifacts;
  assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
    artifact.name === name && artifact.expired === false &&
    artifact.workflow_run?.id === run.id && artifact.workflow_run.head_sha === run.head_sha &&
    Number.isSafeInteger(artifact.id) && artifact.id > 0 &&
    Number.isSafeInteger(artifact.size_in_bytes) && artifact.size_in_bytes > 0 &&
    /^sha256:[a-f0-9]{64}$/.test(artifact.digest), `unverified artifact: ${name}`);
  return artifact;
}

export async function linuxEvidence({ jobs, run, pr, candidate, url }, read) {
  assert.equal(run.run_attempt, 1, "retried browser candidate");
  const firstPass = (name, step) => assert.equal(requireJob(jobs, name, step).run_attempt, 1);
  if (run.event !== "push") firstPass("Playwright UI E2E", `Verified core UI for PR ${pr.number} at ${candidate}`);
  for (const step of ["Frontend unit tests and coverage", "Seal browser unit line map from this run",
    "Upload browser unit line map", "Publish frontend coverage"]) firstPass("Frontend unit coverage", step);
  const total = chromiumShardCount("linux");
  for (let shard = 1; shard <= total; shard++) {
    const name = `ui-lane-a / Full UI regression (shard ${shard}/${total})`;
    for (const step of ["Run UI E2E", "Validate portable evidence from this full-suite shard",
      "Upload portable shard evidence", "Upload Linux coverage parts", "Upload UI evidence"]) firstPass(name, step);
  }
  for (const step of ["Validate and collect all coverage parts", "Validate unit coverage provenance and restore line map",
    "Merge browser coverage", "Preserve candidate browser line coverage", "Upload browser coverage"]) {
    firstPass("Full Linux UI regression", step);
  }
  const coverage = await retainedArtifact(read, run, `browser-lcov-${candidate}-${run.id}-1`);
  firstPass("Full Linux UI regression", `Candidate browser LCOV artifact ${coverage.id} at ${coverage.digest.slice(7)}`);
  // Main executes only the Linux browser suite, without the PR report matrix.
  if (run.event === "push") return { coverage, reportUrl: url };
  firstPass("Chromium portable evidence", "Validate every OS and the complete portable inventory");
  firstPass("Merged UI reports", "Render each OS report from its raw blobs");
  firstPass("Merged UI reports", "Preserve merged UI reports");
  const report = await retainedArtifact(read, run, "merged-ui-1");
  // Bind each immutable artifact ID and digest to the uploading job, even if
  // another job in the run later overwrites an artifact with the same name.
  firstPass("Merged UI reports", `Candidate merged UI artifact ${report.id} at ${report.digest.slice(7)}`);
  return { coverage, reportUrl: `${url.split("/attempts/")[0]}/artifacts/${report.id}` };
}

// Browser instrumentation uses the unit line map and can add lines. Require
// the same files and every unit line, even where neither suite recorded a hit.
function lineMap(data, browser) {
  const records = data.split("end_of_record\n");
  assert.equal(records.pop(), "");
  assert.ok(records.length && data.includes("\nDA:"), "empty coverage");
  const files = new Map();
  for (const record of records) {
    const [tag, source, ...rows] = record.split("\n");
    assert.equal(tag, browser ? "TN:browser" : "TN:");
    assert.match(source, /^SF:src\/(?:[a-zA-Z0-9_-][a-zA-Z0-9_.-]*\/)*[a-zA-Z0-9_-][a-zA-Z0-9_.-]*$/);
    assert.ok(!files.has(source), "duplicate coverage source");
    const lines = new Set();
    files.set(source, lines);
    assert.equal(rows.pop(), "");
    let hits = 0;
    const totals = [];
    for (const row of rows) {
      if (/^L[FH]:/.test(row)) {
        totals.push(row);
        continue;
      }
      if (!browser && /^(?:FN(?:DA)?:\d+,[\w.$()-]+|(?:FN|BR)[FH]:\d+|BRDA:\d+,\d+,\d+,(?:-?\d+|-))$/.test(row)) continue;
      const [, line, count] = assertLine(row, browser);
      assert.ok(!lines.has(line), "duplicate line");
      lines.add(line);
      if (Number(count)) hits++;
    }
    assert.deepEqual(totals, [`LF:${lines.size}`, `LH:${hits}`]);
  }
  return files;
}

function assertLine(row, browser) {
  const match = /^DA:([1-9]\d{0,8}),(\d{1,15})$/.exec(row);
  assert.ok(match && (!browser || /^[01]$/.test(match[2])), "invalid coverage line");
  return match;
}

// Never extract candidate paths, code or HTML on main.
export function verifiedBrowserCoverage(artifact, zip) {
  assert.ok(zip.length === artifact.size_in_bytes && zip.length <= 8 * 1024 * 1024, "invalid coverage archive size");
  assert.equal(`sha256:${createHash("sha256").update(zip).digest("hex")}`, artifact.digest);
  const directory = mkdtempSync(join(tmpdir(), "browser-lcov-"));
  try {
    const file = join(directory, "coverage.zip");
    writeFileSync(file, zip);
    const entries = execFileSync("unzip", ["-Z1", file], { encoding: "utf8", maxBuffer: 4096 });
    assert.deepEqual(entries.split("\n").sort(), ["", "e2e.lcov", "lcov.info"]);
    const read = name => execFileSync("unzip", ["-p", file, name], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
    const browser = read("e2e.lcov"), unit = read("lcov.info");
    const baseline = lineMap(unit, false), measured = lineMap(browser, true);
    assert.equal(baseline.size, measured.size);
    for (const [source, lines] of baseline) {
      const actual = measured.get(source);
      assert.ok(actual && [...lines].every(line => actual.has(line)), "incomplete browser line map");
    }
    return { browser, unit };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE, MAIN_CI_REUSE } = process.env;
  const read = githubReader(repo, GH_TOKEN);
  const mode = desktopReuseMode(REUSE_MODE);
  let linux = "";
  try {
    const evidence = await desktopEvidence({ repo, before, after, read, mainPush: true });
    const proof = await linuxEvidence(evidence, read);
    assert.ok(proof.coverage.size_in_bytes <= 8 * 1024 * 1024, "oversized coverage archive");
    const zip = execFileSync("gh", ["api", `repos/${repo}/actions/artifacts/${proof.coverage.id}/zip`],
      { timeout: 30000, maxBuffer: 8 * 1024 * 1024 });
    const data = verifiedBrowserCoverage(proof.coverage, zip);
    if (mode === "enabled" && ["", "enabled"].includes(MAIN_CI_REUSE ?? "")) {
      mkdirSync("target/reused-browser", { recursive: true });
      writeFileSync("target/reused-browser/e2e.lcov", data.browser);
      writeFileSync("target/reused-browser/lcov.info", data.unit);
      if (evidence.versionParent) {
        appendFileSync(process.env.GITHUB_OUTPUT, "version_parent=true\n");
        appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Version-only parent: ${evidence.versionParent}.\n`);
      }
      linux = evidence.url;
    }
    console.log("Verified frontend unit and browser coverage:", proof.reportUrl);
  } catch (error) {
    console.log("Fresh frontend unit and Linux browser execution:", error.message);
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `linux_source=${linux}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Frontend coverage candidate: ${linux || "fresh execution"}. Both reports must stage successfully before reuse.\n`);
}
