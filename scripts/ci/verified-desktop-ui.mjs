import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { candidateEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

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
  assert.equal(run.run_attempt, 1, "retried PR requires fresh portable tests");
  requireJob(jobs, "Playwright UI E2E", `Verified core UI for PR ${pr.number} at ${candidate}`);
  for (const shard of [1, 2]) {
    requireJob(jobs, `WebKit portable partition (${shard}/2)`, "Seal source-pinned partition evidence");
  }
  const packs = "Optional pack UI and asset check";
  requireJob(jobs, packs, "Check JavaScript for macOS 12 WKWebView");
  requireJob(jobs, packs, "Verify desktop build has no bundled packs");
  const job = requireJob(jobs, "Portable UI (macos-26-intel, webkit)", "Validate complete WebKit evidence union");
  assert.equal(job.run_attempt, 1);
  const artifact = `portable-ui-macos-26-intel-webkit-${job.run_attempt}`;
  const page = await read(`actions/runs/${run.id}/artifacts?name=${artifact}`);
  assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
    page.artifacts[0].name === artifact && page.artifacts[0].expired === false, `missing ${artifact}`);
  return url;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE, MAIN_CI_REUSE } = process.env;
  const read = githubReader(repo, GH_TOKEN);
  let desktop = "", core = "", observedDesktop = "", observedCore = "";
  try {
    const evidence = await desktopEvidence({ repo, before, after, read });
    observedDesktop = evidence.url;
    if (REUSE_MODE === "enabled") desktop = evidence.url;
    if (["", "enabled", "observe"].includes(MAIN_CI_REUSE ?? "")) {
      observedCore = await coreEvidence(evidence, read);
      if (desktop && MAIN_CI_REUSE !== "observe") core = observedCore;
    }
  } catch (error) {
    console.log("Fresh execution for unverified UI lanes:", error.message);
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `source=${desktop}\ncore_source=${core}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Desktop Chromium: ${desktop ? "reused" : "fresh"}, evidence: ${observedDesktop || "unavailable"}. WebKit and packs: ${core ? "reused" : "fresh"}, evidence: ${observedCore || "unavailable"}.\n`);
}
