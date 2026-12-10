import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { candidateEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

export const desktopReuseMode = mode => mode || "enabled";

async function desktopEvidence(options) {
  const { read } = options;
  const evidence = await candidateEvidence(options, { file: "e2e-ui.yml", gate: "Playwright UI E2E", label: "desktop UI" });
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
  const job = requireJob(jobs, "Portable UI (macos-26-intel, webkit)", "Validate complete WebKit evidence union");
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
  firstPass("Playwright UI E2E", `Verified core UI for PR ${pr.number} at ${candidate}`);
  for (let shard = 1; shard <= 4; shard++) {
    const name = `linux / Full UI regression (ubuntu-24.04, shard ${shard}/4)`;
    for (const step of ["Run UI E2E", "Validate portable evidence from this full-suite shard",
      "Upload portable shard evidence", "Upload Linux coverage parts", "Upload UI evidence"]) firstPass(name, step);
  }
  for (const step of ["Validate and collect all coverage parts", "Validate unit coverage provenance and restore line map",
    "Merge browser coverage", "Preserve candidate browser line coverage", "Upload browser coverage"]) {
    firstPass("Full Linux UI regression", step);
  }
  firstPass("Chromium portable evidence", "Validate every OS and the complete portable inventory");
  firstPass("Merged UI reports", "Render each OS report from its raw blobs");
  firstPass("Merged UI reports", "Preserve merged UI reports");
  const report = await retainedArtifact(read, run, "merged-ui-1");
  const coverage = await retainedArtifact(read, run, `browser-lcov-${candidate}-${run.id}-1`);
  // Bind each immutable artifact ID and digest to the uploading job, even if
  // another job in the run later overwrites an artifact with the same name.
  firstPass("Merged UI reports", `Candidate merged UI artifact ${report.id} at ${report.digest.slice(7)}`);
  firstPass("Full Linux UI regression", `Candidate browser LCOV artifact ${coverage.id} at ${coverage.digest.slice(7)}`);
  return { coverage, reportUrl: `${url.split("/attempts/")[0]}/artifacts/${report.id}` };
}

// Read a single bounded line report into memory. Never extract PR paths or HTML.
export function verifiedBrowserCoverage(artifact, zip) {
  assert.ok(zip.length === artifact.size_in_bytes && zip.length <= 8 * 1024 * 1024, "invalid coverage archive size");
  assert.equal(`sha256:${createHash("sha256").update(zip).digest("hex")}`, artifact.digest);
  const directory = mkdtempSync(join(tmpdir(), "browser-lcov-"));
  try {
    const file = join(directory, "coverage.zip");
    writeFileSync(file, zip);
    assert.equal(execFileSync("unzip", ["-Z1", file], { encoding: "utf8", maxBuffer: 4096 }), "e2e.lcov\n");
    const data = execFileSync("unzip", ["-p", file, "e2e.lcov"], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
    const records = data.split("end_of_record\n");
    assert.equal(records.pop(), "");
    assert.ok(records.length > 0 && data.includes("\nDA:"), "empty browser coverage");
    for (const record of records) {
      const rows = record.trimEnd().split("\n");
      assert.equal(rows[0], "TN:browser");
      assert.match(rows[1], /^SF:src\/(?:[a-zA-Z0-9_-][a-zA-Z0-9_.-]*\/)*[a-zA-Z0-9_-][a-zA-Z0-9_.-]*$/);
      const measured = rows.slice(2, -2);
      for (const row of measured) assert.match(row, /^DA:[1-9]\d{0,8},[01]$/);
      assert.equal(rows.at(-2), `LF:${measured.length}`);
      assert.equal(rows.at(-1), `LH:${measured.filter(row => row.endsWith(",1")).length}`);
    }
    return data;
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE, MAIN_CI_REUSE } = process.env;
  const read = githubReader(repo, GH_TOKEN);
  const mode = desktopReuseMode(REUSE_MODE);
  let linux = "", reportUrl = "", firefox = "", desktop = "", core = "", observedDesktop = "", observedCore = "";
  try {
    const evidence = await desktopEvidence({ repo, before, after, read });
    observedDesktop = evidence.url;
    if (mode === "enabled") desktop = evidence.url;
    if (["", "enabled", "observe"].includes(MAIN_CI_REUSE ?? "")) {
      try {
        const source = await firefoxEvidence(evidence, read);
        if (desktop && MAIN_CI_REUSE !== "observe") firefox = source;
      } catch (error) {
        console.log("Fresh Firefox execution:", error.message);
      }
      try {
        const proof = await linuxEvidence(evidence, read);
        assert.ok(proof.coverage.size_in_bytes <= 8 * 1024 * 1024, "oversized coverage archive");
        const zip = execFileSync("gh", ["api", `repos/${repo}/actions/artifacts/${proof.coverage.id}/zip`],
          { timeout: 30000, maxBuffer: 8 * 1024 * 1024 });
        const data = verifiedBrowserCoverage(proof.coverage, zip);
        if (desktop && MAIN_CI_REUSE !== "observe") {
          mkdirSync("target/reused-browser", { recursive: true });
          writeFileSync("target/reused-browser/e2e.lcov", data);
          linux = evidence.url;
          reportUrl = proof.reportUrl;
        }
        console.log("Verified Linux Chromium evidence:", evidence.url);
      } catch (error) {
        console.log("Fresh Linux Chromium execution:", error.message);
      }
      observedCore = await coreEvidence(evidence, read);
      if (desktop && MAIN_CI_REUSE !== "observe") core = observedCore;
    }
  } catch (error) {
    console.log("Fresh execution for unverified UI lanes:", error.message);
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `source=${desktop}\nlinux_source=${linux}\nreport_url=${reportUrl}\ncore_source=${core}\nfirefox_source=${firefox}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Desktop Chromium: ${desktop ? "reused" : "fresh"}, evidence: ${observedDesktop || "unavailable"}. Firefox: ${firefox || "fresh"}. WebKit and packs: ${core ? "reused" : "fresh"}, evidence: ${observedCore || "unavailable"}.\n`);
}
