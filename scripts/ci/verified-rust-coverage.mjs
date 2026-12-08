// The full candidate gate proves the tree. Bind each coverage report to an
// executed first-attempt lane before touching its data on the main runner.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { candidateEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

export function coverageArtifacts(platform, evidence, page) {
  const { run, jobs, candidate } = evidence;
  assert.equal(run.run_attempt, 1, "retried Rust candidate");
  assert.equal(page.total_count, page.artifacts.length, "incomplete artifact inventory");
  const prove = (name, ...steps) => {
    for (const step of steps) assert.equal(requireJob(jobs, name, step).run_attempt, 1);
  };
  const reports = [];
  function add(name, shard, job) {
    const matches = page.artifacts.filter(a => a.name === name);
    assert.equal(matches.length, 1, "missing or ambiguous coverage artifact");
    const [a] = matches;
    assert.ok(a.expired === false && Number.isSafeInteger(a.id) && a.id > 0 &&
      Number.isSafeInteger(a.size_in_bytes) && a.size_in_bytes > 0 && a.size_in_bytes <= 32 * 1024 ** 2 &&
      /^sha256:[0-9a-f]{64}$/u.test(a.digest), "unusable coverage artifact");
    prove(job, `Sealed Rust coverage artifact ${a.id}`);
    reports.push({ id: a.id, digest: a.digest.slice(7), size: a.size_in_bytes, platform, shard });
  }
  if (platform === "linux") {
    prove("Linux native archive producer", "Verify Foundation registry pins and lock sources",
      "Verify coverage accumulation with the actual tool", "Check built JavaScript for macOS 12 WKWebView",
      "Clippy", "Build workspace", "Workspace doctests (Linux)", "Produce sealed Linux workspace archive");
    prove("checks (ubuntu-latest)", "Collect exact Linux default and ignored execution", "Upload coverage to Codecov", "Require Linux idle measurement and evidence");
    for (const shard of [1, 2]) {
      const job = `Linux default tests (${shard}/2) / execute`;
      prove(job, "Execute the exact archive cohort", "Preserve default execution evidence");
      add(`linux-default-results-${shard}-${candidate}-${run.id}-1`, shard, job);
    }
    const ignored = "Linux ignored acceptance / execute";
    prove(ignored, "Execute the exact archive cohort", "Preserve Linux backend evaluation evidence");
    add("backend-core-ubuntu-24.04-1", 0, ignored);
  } else {
    assert.equal(platform, "windows");
    prove("windows / Windows workspace build", "Validate Windows native build dependencies",
      "Validate archive and coverage contracts", "Build frontend", "Clippy", "Build production workspace",
      "Workspace doctests", "Build one instrumented workspace archive", "Upload sealed workspace archive");
    for (let shard = 1; shard <= 8; shard++) {
      const job = `windows / Windows workspace tests (${shard}/8)`;
      prove(job, "Run validated serial shard and export partial coverage",
        "Preserve inventory, execution receipt and coverage", "Upload validated partial coverage to Codecov");
      add(`windows-workspace-results-${shard}-1`, shard, job);
    }
  }
  return reports;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE } = process.env;
  try {
    assert.ok(["", "enabled", "observe"].includes(REUSE_MODE ?? ""));
    const read = githubReader(repo, GH_TOKEN);
    const evidence = await candidateEvidence({ repo, before, after, read }, { file: "ci.yml", gate: "Full Rust CI candidate", label: "ci" });
    const page = await read(`actions/runs/${evidence.run.id}/artifacts?per_page=100`);
    for (const platform of ["linux", "windows"]) {
      try {
        const reports = coverageArtifacts(platform, evidence, page);
        execFileSync("python3", ["-B", "scripts/ci/import-rust-coverage.py", join(process.env.RUNNER_TEMP, `verified-${platform}-coverage`)], {
          input: JSON.stringify({ repo, candidate: evidence.candidate, run: String(evidence.run.id), reports }), stdio: ["pipe", "inherit", "inherit"],
        });
        if (REUSE_MODE !== "observe") appendFileSync(process.env.GITHUB_OUTPUT, `${platform}=${evidence.url}\n`);
        appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Validated ${reports.length} ${platform} Rust coverage reports from ${evidence.url}.\n`);
      } catch (error) {
        console.log(`Running fresh ${platform} coverage:`, error.message);
      }
    }
  } catch (error) {
    console.log("Running fresh Rust coverage:", error.message);
  }
}
