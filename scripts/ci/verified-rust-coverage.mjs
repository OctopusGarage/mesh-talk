// The full candidate gate proves the tree. Bind each coverage report to an
// executed first-attempt lane before touching its data on the main runner.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { developmentEvidence, platformEvidence, githubReader, requireFirstExecution } from "./verified-main-results.mjs";

export function coverageArtifacts(platform, evidence, page) {
  const { run, candidate } = evidence;
  assert.equal(page.total_count, page.artifacts.length, "incomplete artifact inventory");
  const prove = (name, ...steps) => {
    for (const step of steps) requireFirstExecution(evidence, name, step);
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
  prove("Shared workspace frontend", "Build frontend", "Check built JavaScript for macOS 12 WKWebView", "Publish workspace frontend");
  if (platform === "linux") {
    prove("Linux native archive producer", "Verify Foundation registry pins and lock sources",
      "Verify coverage accumulation with the actual tool", "Restore workspace frontend",
      "Produce sealed Linux workspace archive");
    prove("Linux static quality checks", "Build headless node for current Linux measurements", "Restore workspace frontend", "Clippy", "Workspace doctests (Linux)");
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
      "Validate archive and coverage contracts", "Restore workspace frontend", "Build one instrumented workspace archive",
      "Upload sealed workspace archive");
    for (let shard = 1; shard <= 8; shard++) {
      const job = `windows / Windows workspace tests (${shard}/8)`;
      assert.ok(!evidence.jobs.some(item => item.name === job && item.steps?.some(step =>
        step.name === "Restore the Linux inventory for native tests" && step.conclusion !== "skipped")),
      "native shard cannot replace full Windows coverage");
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
    const options = { repo, before, after, read };
    const policy = { file: "ci.yml", gate: "Full Rust CI candidate", label: "ci" };
    const parent = await developmentEvidence(options, policy.file);
    const ordinary = parent ? null : await platformEvidence(options, policy, null);
    const inventories = new Map();
    for (const platform of ["linux", "windows"]) {
      try {
        const [gate, step] = platform === "linux"
          ? ["checks (ubuntu-latest)", "Accept verified Linux execution with the current resource build"]
          : ["windows / Windows workspace build", "Accept verified Windows execution and main coverage publication"];
        if (parent && platform === "windows") {
          for (let shard = 1; shard <= 8; shard++) requireFirstExecution(parent, `windows / Windows workspace tests (${shard}/8)`);
        }
        const evidence = ordinary ?? await platformEvidence(options, policy, parent, gate, step);
        if (!inventories.has(evidence.run.id)) inventories.set(evidence.run.id,
          await read(`actions/runs/${evidence.run.id}/artifacts?per_page=100`));
        const reports = coverageArtifacts(platform, evidence, inventories.get(evidence.run.id));
        execFileSync("python3", ["-B", "scripts/ci/import-rust-coverage.py", join(process.env.RUNNER_TEMP, `verified-${platform}-coverage`)], {
          input: JSON.stringify({ repo, candidate: evidence.candidate, run: String(evidence.run.id), reports }), stdio: ["pipe", "inherit", "inherit"],
        });
        if (platform === "linux" && REUSE_MODE !== "observe") {
          const data = readFileSync(join(process.env.RUNNER_TEMP, "verified-linux-coverage", "inventory-0.json"));
          appendFileSync(process.env.GITHUB_OUTPUT, "inventory=" + createHash("sha256").update(data).digest("hex") + "\n");
        }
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
