import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { platformSources } from "../ci/verified-platform-results.mjs";
import { findMainResults } from "../ci/verified-main-results.mjs";

import { eligibleMacosDiff, eligibleMacosInputs } from "../ci/macos-reuse-inputs.mjs";

const repo = "example/project";
const [before, after, head, candidate, tree] = [..."abcde"].map(char => char.repeat(40));
const url = `https://github.com/${repo}/actions/runs/42/attempts/1`;
const now = Date.now();
const cli = fileURLToPath(new URL("../ci/verified-main-results.mjs", import.meta.url));

function job(name, ...steps) {
  return { name, run_attempt: 1, conclusion: "success", steps: steps.map(name => ({ name, conclusion: "success" })) };
}

function fixture(profile) {
  const backend = profile === "backend";
  const file = backend ? "e2e-backend.yml" : "ci.yml";
  const gate = job(backend ? "Full backend candidate" : "Full Rust CI candidate", `Verified ${profile} for PR 19 at ${candidate}`);
  const cases = ["Run multi-process E2E", "Run large-folder enqueue regression", "Preserve backend evaluation evidence"];
  const lanes = backend ? [
    job("Backend core (backend-a)", ...cases),
    job("Backend core (backend-b)", ...cases),
  ] : [
    job("macOS native Host", "Restore the Linux inventory for native tests",
      "Run native remaining cases alongside Host", "Preserve native inventory and events"),
    job("checks (ubuntu-latest)", "Collect exact Linux default and ignored execution"),
    job("checks (macos-latest)", "Accept native-only macOS validation when remaining archive is unnecessary"),
  ];
  const artifacts = (backend ? ["backend-core-windows-2022-1", "backend-core-macos-26-intel-1"] : [
    `macos-native-results-${candidate}-42-1`,
  ]).map(name => ({ name, expired: false }));
  const run = {
    id: 42, run_attempt: 1, status: "completed", conclusion: "success", event: "pull_request",
    head_sha: head, path: `.github/workflows/${file}`, created_at: new Date(now).toISOString(),
    repository: { full_name: repo }, head_repository: { full_name: repo },
  };
  const pull = { number: 19, merged_at: run.created_at, merge_commit_sha: after,
    head: { repo: { full_name: repo }, sha: head }, base: { repo: { full_name: repo }, ref: "main" } };
  const jobs = { jobs: [gate, ...lanes], total_count: lanes.length + 1 };
  const merge = { sha: candidate, tree: { sha: tree }, parents: [{ sha: before }, { sha: head }] };
  const responses = new Map([
    [`compare/${before}...${after}`, { files: [{ filename: "crates/core/src/lib.rs", status: "modified" }] }],
    [`git/commits/${after}`, { sha: after, tree: { sha: tree }, parents: [{ sha: before }] }],
    [`commits/${after}/pulls?per_page=100`, [pull]],
    [`actions/workflows/${file}/runs?event=pull_request&head_sha=${head}&per_page=1`, { workflow_runs: [run] }],
    ["actions/runs/42/jobs?filter=latest&per_page=100", jobs],
    [`git/commits/${candidate}`, merge],
    ...artifacts.map(artifact => [`actions/runs/42/artifacts?name=${artifact.name}`, { artifacts: [artifact], total_count: 1 }]),
  ]);
  const read = path => {
    assert.ok(responses.has(path), path);
    return structuredClone(responses.get(path));
  };
  return { gate, lanes, artifacts, jobs, merge, run, responses,
    resolve: () => findMainResults(profile, { repo, before, after, now: () => now, read }) };
}

for (const profile of ["ci", "backend"]) {
  test(`${profile} requires each first-pass execution, merge candidate and retained artifact`, async () => {
    assert.equal(await fixture(profile).resolve(), url);
    for (const [index, lane] of fixture(profile).lanes.entries()) {
      for (const [stepIndex, step] of lane.steps.entries()) {
        const f = fixture(profile);
        f.lanes[index].steps[stepIndex].conclusion = "skipped";
        await assert.rejects(f.resolve(), /missing execution/, step.name);
      }
      const f = fixture(profile);
      f.lanes[index].run_attempt = 2;
      await assert.rejects(f.resolve(), undefined, lane.name);
    }
    for (const [index] of fixture(profile).artifacts.entries()) {
      for (const edit of [{ expired: true }, { name: "a-receipt-from-another-execution" }]) {
        const f = fixture(profile);
        Object.assign(f.artifacts[index], edit);
        await assert.rejects(f.resolve(), /missing receipt/);
      }
    }
    for (const mutate of [
      f => { f.jobs.jobs.push(f.lanes[0]); f.jobs.total_count++; },
      f => { f.gate.steps[0].conclusion = "skipped"; },
      f => { f.gate.run_attempt = f.run.run_attempt = 2; },
      f => { f.merge.tree.sha = head; },
      f => { f.merge.parents[0].sha = head; },
    ]) {
      const f = fixture(profile);
      mutate(f);
      await assert.rejects(f.resolve());
    }
  });
}

test("CLI emits a source only in enabled mode after successful verification", t => {
  const responses = fixture("ci").responses;
  for (const [mode, available, expected] of [
    ["", true, url], ["enabled", true, url], ["observe", true, ""], ["off", true, ""],
    ["unexpected", true, ""], ["enabled", false, ""],
  ]) {
    const dir = mkdtempSync(join(tmpdir(), "main-results-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const output = join(dir, "output");
    const summary = join(dir, "summary");
    const mock = `const responses = new Map(${JSON.stringify(available ? [...responses] : [])});
      globalThis.fetch = async url => {
        const path = new URL(url).pathname.split("/").slice(4).join("/") + new URL(url).search;
        return responses.has(path) ? Response.json(responses.get(path)) : new Response(null, { status: 503 });
      };`;
    const result = spawnSync(process.execPath, ["--import", "data:text/javascript," + encodeURIComponent(mock), cli, "ci"], {
      encoding: "utf8", env: { ...process.env, GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after,
        GH_TOKEN: "fixture", REUSE_MODE: mode, GITHUB_OUTPUT: output, GITHUB_STEP_SUMMARY: summary },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(output, "utf8"), `source=${expected}\n`, mode);
    if (mode === "observe") assert.ok(readFileSync(summary, "utf8").includes(url));
  }
});

test("the macOS filter examines both sides of actual Git changes and admits only eligible regular-file edits", t => {
  const cwd = mkdtempSync(join(tmpdir(), "macos-reuse-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (args, input) => execFileSync("git", args, { cwd, input, encoding: "utf8" }).trim();
  git(["init", "-q"]);
  const original = git(["hash-object", "-w", "--stdin"], "initial");
  const changed = git(["hash-object", "-w", "--stdin"], "updated");
  const stage = (file, mode = "100644", blob = changed) =>
    git(["update-index", "--add", "--cacheinfo", mode, blob, file]);
  stage("frontend/src/App.tsx", "100644", original);
  stage("crates/core/src/lib.rs", "100644", original);
  const isolatedFiles = [".github/workflows/pages.yml", ".github/workflows/e2e-ui.yml", "scripts/diagnostics/ui-shard-orchestration.test.mjs"];
  for (const file of isolatedFiles) stage(file, "100644", original);
  const base = git(["write-tree"]);
  const eligible = () => eligibleMacosInputs(base, git(["write-tree"]), cwd);
  assert.equal(eligible(), false, "empty change");
  for (const [file, accepted] of [
    ...isolatedFiles.map(file => [file, true]),
    ["README.md", true], ["docs/ARCHITECTURE.md", true], ["frontend/src/App.tsx", true],
    ["frontend/src/components/Panel.test.ts", true], ["frontend/src/index.css", true],
    ["frontend/e2e/chat.spec.ts", true], ["frontend/e2e/helpers/call-media-harness.ts", true],
    ["frontend/src/locales/en.json", true], ["site/architecture/live-calls.html", true],
    ["site/locales/en.json", true], ["site/landing.css", true], ["site/market/catalog.json", false],
    ["frontend/e2e/package.json", false], ["frontend/src/locales/.private.json", false],
    ["frontend/vite.config.ts", false], ["frontend/src/config.json", false],
    ["src-tauri/src/services/auth.rs", true], ["src-tauri/build.rs", false],
    ["crates/core/src/lib.rs", false], ["Cargo.lock", false], [".github/workflows/ci.yml", false],
    ["frontend/src/.hidden/test.ts", false],
    ["docs/help/index.md", false], ["docs/ci-maintenance.md", false],
  ]) {
    git(["read-tree", base]);
    stage(file);
    assert.equal(eligible(), accepted, file);
  }
  for (const mode of ["100755", "120000"]) {
    git(["read-tree", base]);
    stage("frontend/src/App.tsx", mode);
    assert.equal(eligible(), false, mode);
  }
  git(["read-tree", base]);
  git(["update-index", "--force-remove", "crates/core/src/lib.rs"]);
  stage("frontend/src/components/renamed.ts", "100644", original);
  assert.equal(eligible(), false, "renaming an excluded source to an allowed destination");
  assert.equal(eligibleMacosInputs("--help", base, cwd), false);
});

test("renderer paths containing line breaks require fresh execution", () => {
  // Git for Windows rejects these names before they reach the index.
  const added = `:000000 100644 ${"0".repeat(40)} ${head} A\0`;
  for (const name of ["regular.ts", "multiline\nname.ts", "multiline\rname.ts"]) {
    assert.equal(eligibleMacosDiff(`${added}frontend/src/${name}\0`), name === "regular.ts");
  }
});

test("changed verification code or an incomplete path list requires fresh work", async () => {
  const key = `compare/${before}...${after}`;
  const check = files => {
    const f = fixture("backend");
    f.responses.set(key, { files });
    return f.resolve();
  };
  for (const filename of ["scripts/ci/verified-main-results.mjs", ".github/actions/ci-scope/action.yml",
    ".github/workflows/e2e-backend.yml", ".github/workflows/hidden-contacts-native.yml", "scripts/validation/native-build.mjs"]) {
    await assert.rejects(check([{ filename }]), /CI implementation changed/);
    await assert.rejects(check([{ status: "renamed", filename: "README.md", previous_filename: filename }]));
  }
  await assert.rejects(check(Array(300).fill({ filename: "product.rs" })), /incomplete/);
  assert.equal(await check([{ filename: ".github/workflows/pages.yml" }]), url);
});

const digest = "c".repeat(64);
const upload = `Verified platform artifact 123 at ${digest}`;
const platformReport = (name, expired = false) => ({ name, expired, id: 123, digest: `sha256:${digest}`,
  workflow_run: { id: 42, head_sha: head }, size_in_bytes: 100 });

test("native reuse requires the OS-specific execution and a live report for each source", async () => {
  const linux = "ubuntu-24.04", windows = "windows-2022", mac = "macos-latest";
  const names = new Map([[linux, "native-core / Native UI checks (native-a)"], [windows, "native-core / Native UI checks (native-b)"], [mac, "native-core / Native UI checks (native-c)"]]);
  const jobs = [linux, windows, mac].map(os => job(names.get(os),
    ...(os === linux ? ["Verify source-pinned Linux native build"] :
      ["Require shared frontend proof", "Restore shared frontend", "Build production app, CLI and native driver with verified frontend"]),
    os === linux ? "Run native evaluation (Linux desktop session)" : "Run native evaluation (Windows and macOS desktop)",
    "Upload native evidence even on failure", upload));
  const evidence = { url, run: { id: 42, run_attempt: 1, head_sha: head }, jobs };
  const read = path => {
    const name = path.split("?name=")[1];
    return { total_count: 1, artifacts: [platformReport(name, name.includes(mac))] };
  };
  jobs.push(job("native-core / Linux native build", "Require shared frontend proof", "Restore shared frontend",
    "Build production app, CLI and native driver with verified frontend", "Bind native build manifest", "Upload Linux native build"));
  jobs.push(job("native-core / Shared native frontend", "Verify fail-closed evidence validator", "Build native frontend once",
    "Bind native frontend to source", "Upload native frontend"));
  assert.deepEqual(await platformSources("native", evidence, read, () => {}), { [linux]: url, [windows]: url });
  for (const step of jobs[4].steps) {
    step.conclusion = "skipped";
    assert.deepEqual(await platformSources("native", evidence, read, () => {}), {});
    step.conclusion = "success";
  }
  jobs[1].steps[2].conclusion = "skipped";
  const reasons = [];
  assert.deepEqual(await platformSources("native", evidence, read, message => reasons.push(message)), { [linux]: url });
  assert.equal(reasons.length, 2);
  for (const step of [...jobs[3].steps, ...jobs[0].steps]) {
    step.conclusion = "skipped";
    assert.deepEqual(await platformSources("native", evidence, read, () => {}), {});
    step.conclusion = "success";
  }
  evidence.run.run_attempt = 2;
  await assert.rejects(platformSources("native", evidence, read, () => {}), /retry/);
});

test("portable health reuse leaves Linux coverage and current supply-chain checks with main", async () => {
  const jobs = [];
  const evidence = { url, run: { id: 42, run_attempt: 1, head_sha: head }, jobs };
  const read = path => ({ total_count: 1, artifacts: [platformReport(path.split("?name=")[1])] });
  const resolve = () => platformSources("health", evidence, read, () => {});
  assert.deepEqual(await resolve(), {});
});

test("a successful unrelated partial retry preserves only unchanged macOS first executions", async () => {
  function retry() {
    const f = fixture("ci");
    f.run.run_attempt = f.gate.run_attempt = 2;
    for (const lane of f.lanes) Object.assign(lane, { run_id: f.run.id, head_sha: head, status: "completed",
      started_at: "2026-01-01T10:00:00Z", completed_at: "2026-01-01T10:05:00Z" });
    const jobs = [...structuredClone(f.lanes), { name: "windows / Windows workspace build", conclusion: "failure" }];
    const first = { jobs, total_count: jobs.length };
    f.responses.set("actions/runs/42/attempts/1/jobs?per_page=100", first);
    for (const lane of f.lanes) lane.run_attempt = 2;
    return { f, first };
  }
  assert.equal(await retry().f.resolve(), url.replace("attempts/1", "attempts/2"));
  for (const invalidate of [
    ({ first }) => { first.total_count++; },
    ({ first }) => { first.jobs[0].conclusion = "failure"; },
    ({ first }) => { first.jobs[1].steps[0].conclusion = "skipped"; },
    ({ f }) => { f.lanes[0].started_at = "2026-01-01T10:01:00Z"; },
    ({ f }) => { f.gate.conclusion = "skipped"; },
  ]) {
    const sample = retry();
    invalidate(sample);
    await assert.rejects(sample.f.resolve());
  }
});

test("development patch accepts independent parent platforms and rejects ambiguous provenance", async () => {
  const { versionParent, platformEvidence } = await import("../ci/verified-main-results.mjs");
  const file = "ci.yml";
  const f = fixture("ci");
  const run = { ...f.run, event: "push", head_branch: "main", head_sha: before, conclusion: "failure" };
  const jobs = [job("Linux"), { ...job("Windows"), conclusion: "failure" }].map(j => ({
    ...j, head_sha: before, run_id: 42, status: "completed",
  }));
  const page = { jobs, total_count: 2 };
  const pull = f.responses.get(`commits/${after}/pulls?per_page=100`)[0];
  const responses = {
    [`commits/${after}/pulls?per_page=100`]: [pull],
    [`actions/workflows/ci.yml/runs?event=push&branch=main&head_sha=${before}&per_page=1`]: { workflow_runs: [run] },
    "actions/runs/42/jobs?filter=latest&per_page=100": page,
  };
  const opts = { before, after, repo, read: key => structuredClone(responses[key]), now: () => now };
  const parent = await versionParent(opts, file);
  assert.equal(await platformEvidence(opts, { file }, parent, "Linux", "Imported"), parent);
  await assert.rejects(platformEvidence(opts, { file }, parent, "Windows", "Imported"), /unsuccessful job/);
  for (const [record, key, value] of [
    [run, "event", "pull_request"], [run, "head_sha", head], [run, "head_branch", "dev"],
    [run, "status", "in_progress"], [run, "path", ".github/workflows/other.yml"],
    [run, "created_at", new Date(now - 86400001).toISOString()], [page, "total_count", 101],
    [jobs[0], "run_id", 41], [jobs[0], "head_sha", after], [pull, "merged_at", null],
    [pull.head.repo, "full_name", "fork/project"],
  ]) {
    const original = record[key];
    record[key] = value;
    await assert.rejects(versionParent(opts, file), undefined, key);
    record[key] = original;
  }
});

test("imported parent results must resolve to a full same-tree PR, never a chain of scoped pushes", async () => {
  const { platformEvidence } = await import("../ci/verified-main-results.mjs");
  const f = fixture("ci");
  const parent = { run: { run_attempt: 1 }, jobs: [job("Linux", "Imported")] };
  const options = { repo, before: after, after: tree, read: path => f.responses.get(path), now: () => now };
  const resolve = () => platformEvidence(options, { file: "ci.yml", gate: "Full Rust CI candidate", label: "ci" }, parent, "Linux", "Imported");
  assert.equal((await resolve()).candidate, candidate);
  f.gate.steps = [];
  await assert.rejects(resolve(), /missing full candidate receipt/);
});

test("a Windows producer workflow change requires fresh main evidence", async () => {
  const f = fixture("ci");
  f.responses.get(`compare/${before}...${after}`).files = [{ filename: ".github/workflows/windows-build.yml" }];
  await assert.rejects(f.resolve(), /CI implementation changed/u);
});
