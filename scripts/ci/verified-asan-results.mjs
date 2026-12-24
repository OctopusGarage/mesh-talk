import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { candidateEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

const gate = "ASan + LeakSanitizer (core)";

// The instrumented target is mesh-talk-core --lib. Workspace manifests and
// unknown inputs retain independent main execution, even in a mixed change.
export function eligibleAsanInputs(files) {
  function eligible(path) {
    if (typeof path !== "string" || !/^[A-Za-z0-9_./@-]+$/u.test(path) ||
      path.split("/").some(part => !part || part === "." || part === "..")) return false;
    return /^(?:frontend|site)\//u.test(path) ||
      /^src-tauri\/(?:src|tests|icons|icons-src|capabilities|macos|wix)\//u.test(path) ||
      /^src-tauri\/(?:Info\.plist|entitlements\.plist|windows\.manifest|tauri(?:\.macos)?\.conf\.json|validation\.json)$/u.test(path) ||
      /^(?:README|CHANGELOG|CONTRIBUTING|GLOSSARY|PROJECT|CODE_OF_CONDUCT)\.md$/u.test(path) ||
      /^docs\/.+\.md$/u.test(path) ||
      [".github/workflows/e2e-ui.yml", ".github/workflows/pages.yml",
        "scripts/diagnostics/ui-shard-orchestration.test.mjs"].includes(path);
  }
  return Array.isArray(files) && files.length > 0 && files.length < 300 &&
    files.every(file => ["added", "removed", "modified", "renamed"].includes(file.status) &&
      eligible(file.filename) && (file.status !== "renamed" || eligible(file.previous_filename)));
}

export async function verifyAsanResults({ jobs, run, candidate, files }, read) {
  assert.ok(eligibleAsanInputs(files), "changed inputs require fresh main ASan");
  assert.equal(run.run_attempt, 1, "retried PR requires fresh ASan execution");
  function executed(name, step) {
    const job = requireJob(jobs, name, step);
    assert.equal(job.run_id, run.id, "job belongs to a different run");
    assert.equal(job.run_attempt, 1, "expected a first-pass job");
  }
  executed(gate, "Verify every actual shard and complete exact-source union");
  executed("Build ASan test archive", "Compile and seal the ASan core archive once");
  const page = await read(`actions/runs/${run.id}/artifacts?per_page=100`);
  assert.equal(page.artifacts.length, page.total_count, "incomplete ASan artifacts");
  for (let shard = 1; shard <= 8; shard++) {
    const name = `ASan core shard (${shard}/8)`;
    executed(name, "Prove actual AddressSanitizer instrumentation");
    executed(name, "Test serial ASan partition");
    executed(name, "Preserve ASan inventory and raw execution evidence");
    const reports = page.artifacts.filter(a => a.name === `asan-${candidate}-${run.id}-1-shard-${shard}`);
    assert.equal(reports.length, 1, "missing or ambiguous ASan report");
    const [report] = reports;
    assert.ok(report.expired === false && report.size_in_bytes > 0 &&
      report.workflow_run?.id === run.id && report.workflow_run.head_sha === run.head_sha &&
      /^sha256:[a-f0-9]{64}$/.test(report.digest), "unverified ASan report");
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE } = process.env;
  let source = "";
  let summary = "fresh execution";
  const mode = REUSE_MODE || "enabled";
  try {
    if (["enabled", "observe"].includes(mode)) {
      const read = githubReader(repo, GH_TOKEN);
      const evidence = await candidateEvidence({ repo, before, after, read }, {
        file: "sanitizers.yml", gate, label: "asan",
      });
      await verifyAsanResults(evidence, read);
      if (mode === "enabled") source = evidence.url;
      summary = source ? `reusing ${source}` : `eligible ${evidence.url}, running fresh`;
    }
  } catch (error) {
    console.log("Running fresh:", error.message);
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `source=${source}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `Main ASan: ${summary}.\n`);
}
