import assert from "node:assert/strict";
import test from "node:test";
import { collectScheduledAssurance } from "../ci/scheduled-assurance.mjs";

const sha = "a".repeat(40), main = "b".repeat(40);
const past = "c".repeat(40), unrelated = "d".repeat(40), later = "e".repeat(40);
const repo = "org/project";
function run(file, changes = {}) {
  return { id: 41, run_attempt: 1, path: ".github/workflows/" + file,
    status: "completed", conclusion: "success", event: "schedule", head_branch: "main",
    repository: { full_name: repo }, head_repository: { full_name: repo }, head_sha: sha,
    created_at: "2026-09-03T01:00:00Z", updated_at: "2026-09-03T01:10:00Z", ...changes };
}
const job = (run, name, conclusion, steps = []) => ({
  id: run.id * 100 + name.length, run_id: run.id, run_attempt: run.run_attempt,
  head_sha: run.head_sha, name, status: "completed", conclusion, steps,
});

function fixture(runs = [], jobs = []) {
  const calls = [];
  const get = async route => {
    calls.push(route);
    const { pathname, searchParams } = new URL("https://example.invalid/" + route);
    const suffix = pathname.slice(("/repos/" + repo).length);
    if (!suffix) return { full_name: repo, default_branch: "main" };
    if (suffix === "/branches/main") return { name: "main", commit: { sha: main } };
    if (suffix.startsWith("/compare/")) {
      const [base, head] = suffix.slice(9).split("...");
      const status = head === past ? "behind" : head === unrelated ? "diverged" : "ahead";
      return { status, base_commit: { sha: base }, merge_base_commit: { sha: status === "ahead" ? base : past } };
    }
    const file = suffix.match(/^\/actions\/workflows\/([\w.-]+)\/runs$/u)?.[1];
    if (file) {
      const selected = runs.filter(row => row.path === ".github/workflows/" + file && row.event === searchParams.get("event"));
      return { total_count: selected.length, workflow_runs: selected.slice(0, 1) };
    }
    const id = Number(suffix.split("/")[3]);
    const row = runs.find(r => r.id === id);
    if (row && suffix.endsWith("/attempts/1")) return { ...row, run_attempt: 1, conclusion: "failure" };
    if (row && suffix.endsWith("/jobs")) {
      const items = jobs.filter(item => item.run_id === row.id);
      return { total_count: items.length, jobs: items };
    }
    throw Error("unexpected API route " + route);
  };
  return { calls, get };
}

test("the checkout's assurance schedules remain visible when no run is indexed", async () => {
  const { calls, get } = fixture();
  const { workflows } = await collectScheduledAssurance(repo, sha, get);
  assert.deepEqual(Object.keys(workflows), ["ai-eval.yml", "check-health.yml", "ci.yml", "codeql.yml",
    "e2e-backend.yml", "e2e-ui.yml", "fuzz.yml", "glib-0.20-watch.yml", "mutants.yml",
    "release.yml", "sanitizers.yml", "scorecard.yml"]);
  for (const entry of Object.values(workflows)) assert.equal(entry.schedule.observation, "missing");
  assert.equal(workflows["codeql.yml"].workflow_dispatch, undefined);
  assert.equal(workflows["fuzz.yml"].workflow_dispatch.observation, "missing");
  assert.ok(calls.length <= 26);
  assert.ok(calls.filter(route => route.includes("/actions/")).every(route =>
    /\/runs\?branch=main&event=(schedule|workflow_dispatch)&per_page=1$/u.test(route)));
});

test("scheduled attempts on main descendants, independent manual success and older failures remain distinct", async () => {
  const scheduled = run("mutants.yml", { run_attempt: 2, head_sha: later });
  const manual = run("fuzz.yml", { id: 42, event: "workflow_dispatch" });
  const older = run("fuzz.yml", { id: 43, head_sha: past, conclusion: "failure" });
  const other = run("ai-eval.yml", { id: 44, head_sha: unrelated });
  const pending = run("ci.yml", { id: 45, head_sha: main, status: "queued", conclusion: null });
  const { calls, get } = fixture([scheduled, manual, older, other, pending], [
    job(scheduled, "mutants", "success"), job(scheduled, "Complete unmutated workspace baseline", "skipped"),
    job(manual, "fuzz", "success")]);
  const { workflows } = await collectScheduledAssurance(repo, sha, get);
  const observed = workflows["mutants.yml"].schedule;
  assert.equal(observed.source, "descendant");
  assert.equal(observed.firstConclusion, "failure");
  assert.equal(observed.workflowConclusion, "success");
  assert.deepEqual(observed.jobs.skipped, ["Complete unmutated workspace baseline"]);
  assert.equal(observed.mutationBaselineStep, "skipped");
  assert.equal(observed.mutationPlanStep, null);
  assert.deepEqual(observed.mutationWorkerSteps, []);
  assert.ok(calls.some(route => route.includes("/compare/" + later + "..." + main)));
  assert.equal(workflows["fuzz.yml"].schedule.source, "prior");
  assert.equal(workflows["fuzz.yml"].schedule.workflowConclusion, "failure");
  assert.equal(workflows["fuzz.yml"].workflow_dispatch.source, "exact");
  assert.equal(workflows["fuzz.yml"].workflow_dispatch.workflowConclusion, "success");
  assert.equal(workflows["fuzz.yml"].workflow_dispatch.fuzzStep, null);
  assert.equal(workflows["ai-eval.yml"].schedule.source, "unrelated");
  assert.equal(workflows["ci.yml"].schedule.observation, "pending");
});

test("scheduled reporting separates actual fuzz, mutation and tag steps from a successful workflow", async () => {
  const fuzz = run("fuzz.yml"), mutation = run("mutants.yml", { id: 42 }), release = run("release.yml", { id: 43 });
  const step = (name, conclusion = "success") => ({ name, status: "completed", conclusion });
  const { get } = fixture([fuzz, mutation, release], [
    job(fuzz, "fuzz", "success", [step("Fuzz every target", "skipped")]),
    job(mutation, "Plan complete rotating mutation sample", "success", [step("Select mutation sample")]),
    job(mutation, "Complete unmutated workspace baseline", "success", [step("Execute and seal complete baseline")]),
    { ...job(mutation, "Workspace mutation sample (2)", "success"), id: 200 },
    job(mutation, "Workspace mutation sample (0)", "success", [step("Mutants (workspace sample)")]),
    job(release, "pin-nightly", "success", [step("Pin immutable Nightly tag to the verified main source")]),
  ]);
  const { workflows } = await collectScheduledAssurance(repo, sha, get);
  assert.equal(workflows["fuzz.yml"].schedule.fuzzStep, "skipped");
  const report = workflows["mutants.yml"].schedule;
  assert.equal(report.mutationPlanStep, "success");
  assert.equal(report.mutationBaselineStep, "success");
  assert.deepEqual(report.mutationWorkerSteps, [{ worker: 0, outcome: "success" }, { worker: 2, outcome: null }]);
  assert.equal(workflows["release.yml"].schedule.nightlyPinStep, "success");
  assert.equal(workflows["release.yml"].schedule.nightlyPublicationStep, null);
});

test("workflow success preserves skipped model, product and publication steps", async () => {
  const ai = run("ai-eval.yml", { event: "workflow_dispatch" });
  const release = run("release.yml", { id: 42 });
  const { get } = fixture([ai, release], [
    job(ai, "Product regression evidence", "skipped"),
    job(ai, "Real model-backed AI eval", "skipped"),
    job(release, "verify-release", "success", [
      { name: "Recheck source and publish the verified Nightly draft", status: "completed", conclusion: "skipped" },
    ]),
  ]);
  const { workflows } = await collectScheduledAssurance(repo, sha, get);
  assert.equal(workflows["ai-eval.yml"].schedule.observation, "missing");
  const manual = workflows["ai-eval.yml"].workflow_dispatch;
  assert.deepEqual(manual.jobs.skipped, ["Product regression evidence", "Real model-backed AI eval"]);
  assert.equal(manual.workflowConclusion, "success");
  assert.equal(manual.productStep, "skipped");
  assert.equal(manual.modelStep, "skipped");
  assert.equal(workflows["release.yml"].schedule.nightlyPublicationStep, "skipped");
});

test("AI workflow success cannot supply missing product or skipped model execution", async () => {
  const ai = run("ai-eval.yml");
  const { get } = fixture([ai], [
    job(ai, "Product regression evidence", "success"),
    job(ai, "Real model-backed AI eval", "success", [
      { name: "Run real AI eval when provider is configured", status: "completed", conclusion: "skipped" },
    ]),
  ]);
  const { workflows } = await collectScheduledAssurance(repo, sha, get);
  assert.equal(workflows["ai-eval.yml"].schedule.productStep, null);
  assert.equal(workflows["ai-eval.yml"].schedule.modelStep, "skipped");
});

test("a failed later page is visible and oversized inventories remain incomplete", async () => {
  const mutation = run("mutants.yml", { conclusion: "failure" });
  const { get } = fixture([mutation]);
  const jobs = Array.from({ length: 101 }, (_, index) => ({
    ...job(mutation, "sample " + index, index === 100 ? "failure" : "success"), id: index + 1,
  }));
  for (const count of [101, 301]) {
    const { workflows } = await collectScheduledAssurance(repo, sha, route => {
      if (!route.includes("/attempts/1/jobs?")) return get(route);
      return { total_count: count, jobs: route.endsWith("page=1") ? jobs.slice(0, 100) : jobs.slice(100) };
    });
    const row = workflows["mutants.yml"].schedule;
    if (count === 101) {
      assert.equal(row.firstConclusion, "failure");
      assert.deepEqual(row.jobs.failure, ["sample 100"]);
    } else assert.equal(row.observation, "incomplete");
  }
});

test("the reference must belong to the repository's main default branch", async () => {
  const { get } = fixture();
  await assert.rejects(collectScheduledAssurance(repo, sha, route =>
    route === "repos/" + repo ? { full_name: repo, default_branch: "dev" } : get(route)), /default branch/u);
  await assert.rejects(collectScheduledAssurance(repo, sha, route => route.includes("/compare/")
    ? { status: "diverged", base_commit: { sha }, merge_base_commit: { sha: past } } : get(route)), /main/u);
  await assert.rejects(collectScheduledAssurance("../repos", sha, get));
  await assert.rejects(collectScheduledAssurance(repo, "HEAD", get));
});

test("reject wrong repository, source, inventory and moving attempts without losing other observations", async () => {
  const fuzz = run("fuzz.yml", { run_attempt: 2, head_sha: later });
  const manual = run("fuzz.yml", { id: 42, event: "workflow_dispatch" });
  const { get } = fixture([fuzz, manual], [job(fuzz, "fuzz", "success"), job(manual, "fuzz", "success")]);
  for (const change of [
    { head_repository: { full_name: "fork/project" } }, { repository: { full_name: "other/project" } },
    { head_branch: "dev" }, { event: "workflow_dispatch" }, { path: ".github/workflows/ci.yml" },
    { head_sha: "unverified" }, { run_attempt: 0 },
  ]) {
    const report = await collectScheduledAssurance(repo, sha, route =>
      route.includes("fuzz.yml/runs?branch=main&event=schedule") ?
        { total_count: 1, workflow_runs: [{ ...fuzz, ...change }] } : get(route));
    assert.equal(report.workflows["fuzz.yml"].schedule.observation, "incomplete");
    assert.equal(report.workflows["fuzz.yml"].workflow_dispatch.observation, "completed");
  }
  const index = "fuzz.yml/runs?branch=main&event=schedule";
  for (const [part, bad] of [
    [index, { total_count: 10, workflow_runs: [] }],
    ["/compare/" + later, { status: "diverged", base_commit: { sha: later }, merge_base_commit: { sha: past } }],
    ["/compare/" + sha + "..." + later, { status: "ahead", base_commit: { sha }, merge_base_commit: { sha: past } }],
    ["/41/attempts/1", { ...fuzz, id: 42, run_attempt: 1 }],
    ["/41/attempts/2/jobs", { total_count: 2, jobs: [job(fuzz, "fuzz", "success")] }],
    ["/41/attempts/2/jobs", { total_count: 1, jobs: [job(manual, "fuzz", "success")] }],
    ["/41/attempts/2/jobs", { total_count: 0, jobs: [] }],
  ]) {
    const report = await collectScheduledAssurance(repo, sha, route => route.includes(part) ? bad : get(route));
    assert.equal(report.workflows["fuzz.yml"].schedule.observation, "incomplete", part);
  }
  let seen = false;
  const report = await collectScheduledAssurance(repo, sha, route => {
    if (route.includes(index)) {
      if (seen) return { total_count: 1, workflow_runs: [{ ...fuzz, run_attempt: 3 }] };
      seen = true;
    }
    return get(route);
  });
  assert.equal(report.workflows["fuzz.yml"].schedule.observation, "incomplete");
});
