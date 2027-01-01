import assert from "node:assert/strict";
import test from "node:test";
import { eligibleAsanInputs, verifyAsanResults } from "./verified-asan-results.mjs";
import { archivePair, compareMacArchives, finalTailMinutes, historicalPushSummary, runnerImage, shardEvidence } from "./asan-reuse-audit.mjs";

test("the manual metadata audit discloses empty and historical main push comparisons", () => {
  assert.match(historicalPushSummary([]), /no .*push comparisons/i);
  assert.match(historicalPushSummary(["a".repeat(40)]), /historical only/i);
});

function fixture() {
  const candidate = "a".repeat(40);
  const run = { id: 42, run_attempt: 2, conclusion: "success" };
  const jobs = [{ name: "ASan + LeakSanitizer (core)", run_attempt: 2, conclusion: "success",
    steps: [{ name: "Verify every actual shard and complete exact-source union", conclusion: "success" }] }];
  const artifacts = [];
  for (let i = 1; i <= 8; i++) {
    const attempt = i === 1 ? 2 : 1;
    jobs.push({ name: `ASan core shard (${i}/8)`, conclusion: "success", run_attempt: attempt,
      started_at: "2026-12-01T01:00:00Z", completed_at: "2026-12-01T01:01:00Z" });
    artifacts.push({ name: `asan-${candidate}-42-${attempt}-shard-${i}`, size_in_bytes: 100, expired: false });
  }
  return { run, jobs, artifacts, candidate };
}
test("partial rerun uses the successful producer attempt of every shard", () => {
  const { run, jobs, artifacts, candidate } = fixture();
  assert.deepEqual(shardEvidence(run, jobs, artifacts), { candidate, shardRunnerMinutes: 8 });
});
for (const [name, change] of Object.entries({
  skippedUnion: f => { f.jobs[0].steps[0].conclusion = "skipped"; },
  expiredReport: f => { f.artifacts[1].expired = true; },
  staleAttempt: f => { f.jobs[1].run_attempt = 1; },
  mixedSource: f => { f.artifacts[1].name = f.artifacts[1].name.replace(f.candidate, "b".repeat(40)); },
  missingShard: f => f.jobs.pop(),
})) {
  test(`rejects ${name}`, () => {
    const f = fixture();
    change(f);
    assert.throws(() => shardEvidence(f.run, f.jobs, f.artifacts));
  });
}
test("tail is pending while another workflow runs and zero when another finishes later", () => {
  const asan = { id: 1, status: "completed", updated_at: "2026-12-01T01:03:00Z" };
  const other = { id: 2, status: "in_progress", updated_at: "2026-12-01T01:01:00Z" };
  assert.equal(finalTailMinutes([asan, other], asan), null);
  other.status = "completed";
  assert.equal(finalTailMinutes([asan, other], asan), 2);
  other.updated_at = "2026-12-01T01:05:00Z";
  assert.equal(finalTailMinutes([asan, other], asan), 0);
});

function macFixture() {
  const source = "a".repeat(40);
  const run = { id: 42, head_sha: source, run_attempt: 2 };
  const artifacts = ["metadata", "binaries"].map(kind => ({
    name: `macos-remaining-${kind}-${source}-42-1`, expired: false,
    workflow_run: { id: 42, head_sha: source }, size_in_bytes: 100, digest: `sha256:${"b".repeat(64)}`,
  }));
  return { run, artifacts };
}

test("macOS metadata and binary use the original successful producer attempt", () => {
  const { run, artifacts } = macFixture();
  assert.equal(archivePair(run, artifacts).attempt, "1");
  for (const change of [
    rows => rows.pop(), rows => rows.push(rows[0]),
    rows => { rows[1].expired = true; }, rows => { rows[1].digest = ""; },
    rows => { rows[1].name = rows[1].name.replace(/-1$/, "-2"); },
    rows => { rows[1].workflow_run.id++; },
  ]) {
    const rows = structuredClone(artifacts);
    change(rows);
    assert.throws(() => archivePair(run, rows));
  }
});

test("runner label alone cannot prove macOS build and image", () => {
  assert.throws(() => runnerImage("macos-latest"));
  const setup = "##[group]Operating System\nmacOS\n26.7.2\n25G332\n##[endgroup]\n##[group]Runner Image\nImage: macos-26-arm64\nVersion: 20261130.0538.1\n";
  assert.equal(runnerImage(setup).build, "25G332");
  assert.throws(() => runnerImage("Prepare workflow directory\n" + setup));
});

test("matched observations cannot promote a PR executable into the main trust domain", () => {
  const before = { manifest: { archiveSha256: "a".repeat(64), inventoryFiles: {}, debugSymbols: [] },
    identity: { rustc: "rustc 1" }, image: { version: "1" } };
  const after = structuredClone(before);
  assert.equal(compareMacArchives(before, after).decision, "fresh-main-build");
  after.identity.rustc = "rustc 2";
  after.image.version = "2";
  after.manifest.archiveSha256 = "b".repeat(64);
  const row = compareMacArchives(before, after);
  assert.equal(row.imageMatches, false);
  assert.equal(row.buildIdentityMatches, false);
  assert.equal(row.sealedArchiveDigestMatches, false);
  assert.equal(row.decision, "fresh-main-build");
});

test("ASan accepts unrelated application inputs, preserving independent execution on uncertain changes", () => {
  const files = ["site/locales/en.json", "src-tauri/src/tray.rs", "frontend/e2e/chat.spec.ts", "docs/README.md",
    "docs/glossary.md", ".github/CONTRIBUTING.md", ".github/CODE_OF_CONDUCT.md"]
    .map(filename => ({ filename, status: "modified" }));
  assert.ok(eligibleAsanInputs(files));
  assert.ok(eligibleAsanInputs([".github/workflows/pages.yml", ".github/workflows/e2e-ui.yml",
    "scripts/diagnostics/ui-shard-orchestration.test.mjs"].map(filename => ({ filename, status: "modified" }))));
  for (const filename of ["crates/mesh-talk-protocol/src/lib.rs", "crates/mesh-talk-core/src/lib.rs",
    ".github/workflows/sanitizers.yml", "scripts/ci/asan.mjs", ".cargo/config.toml", "Cargo.lock",
    ".github/renovate.json", ".github/codecov.yml",
    ".config/nextest.toml", "src-tauri/Cargo.toml", ".gitleaks.toml", "new-config", "frontend/../Cargo.toml"]) {
    assert.equal(eligibleAsanInputs([...files, { filename, status: "modified" }]), false, filename);
    assert.equal(eligibleAsanInputs([{ filename: files[0].filename, status: "renamed", previous_filename: filename }]), false);
  }
  assert.equal(eligibleAsanInputs([]), false);
  assert.equal(eligibleAsanInputs(Array(300).fill(files[0])), false);
});

function acceptanceFixture() {
  const f = fixture();
  f.run.run_attempt = 1;
  f.run.head_sha = "b".repeat(40);
  f.files = [{ filename: "site/index.html", status: "modified" }];
  for (const job of f.jobs) {
    job.run_id = f.run.id;
    job.run_attempt = 1;
    if (!job.steps) {
      job.steps = ["Prove actual AddressSanitizer instrumentation", "Test serial ASan partition",
        "Preserve ASan inventory and raw execution evidence"].map(name => ({ name, conclusion: "success" }));
    }
  }
  f.jobs.push({ name: "Build ASan test archive", run_id: f.run.id, run_attempt: 1, conclusion: "success",
    steps: [{ name: "Compile and seal the ASan core archive once", conclusion: "success" }] });
  for (const [index, report] of f.artifacts.entries()) {
    report.name = `asan-${f.candidate}-42-1-shard-${index + 1}`;
    report.workflow_run = { id: f.run.id, head_sha: f.run.head_sha };
    report.digest = `sha256:${"c".repeat(64)}`;
  }
  f.page = { artifacts: f.artifacts, total_count: f.artifacts.length };
  f.read = path => { assert.equal(path, "actions/runs/42/artifacts?per_page=100"); return f.page; };
  return f;
}

test("post-merge ASan requires the full first-pass union, actual instrumentation and live source-bound reports", async () => {
  const good = acceptanceFixture();
  await verifyAsanResults(good, good.read);
  for (const mutate of [
    f => f.files.push({ filename: "Cargo.lock", status: "modified" }),
    f => f.run.run_attempt++,
    f => f.jobs[0].steps = [],
    f => f.jobs.pop(),
    f => f.jobs.splice(1, 1),
    f => f.jobs.push(f.jobs[2]),
    f => f.jobs[3].run_attempt++,
    f => f.jobs[4].steps[0].conclusion = "skipped",
    f => f.jobs[5].steps[1].conclusion = "failure",
    f => f.jobs[6].steps[2].conclusion = "cancelled",
    f => f.jobs[7].run_id++,
    f => f.artifacts[0].expired = true,
    f => f.artifacts[1].size_in_bytes = 0,
    f => f.artifacts[2].digest = "",
    f => f.artifacts[3].workflow_run.head_sha = f.candidate,
    f => f.artifacts[4].workflow_run.id++,
    f => f.artifacts[5].name += "-stale",
    f => f.artifacts[6] = f.artifacts[7],
    f => f.page.total_count++,
  ]) {
    const f = acceptanceFixture();
    mutate(f);
    await assert.rejects(verifyAsanResults(f, f.read));
  }
});
