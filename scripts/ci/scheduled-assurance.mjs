// Workflow observations only. Never dispatch work or supply an acceptance decision.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { readPages } from "./timing-report.mjs";

const commit = value => typeof value === "string" && /^[0-9a-f]{40}$/u.test(value);
const positive = value => Number.isSafeInteger(value) && value > 0;

// Follow the checkout's workflow declarations. Branch pruning is repository
// maintenance, outside the verification and release inventory.
function schedules() {
  const root = new URL("../../.github/workflows/", import.meta.url);
  const entries = [];
  for (const file of readdirSync(root).sort()) {
    if (!/^[\w.-]+\.ya?ml$/u.test(file) || file === "prune-integrated-branches.yml") continue;
    const source = readFileSync(new URL(file, root), "utf8");
    if (!/^  schedule:/mu.test(source)) continue;
    const events = ["schedule"];
    if (/^  workflow_dispatch:/mu.test(source)) events.push("workflow_dispatch");
    entries.push([file, events]);
  }
  assert.ok(entries.length, "No scheduled verification workflows in checkout");
  return entries;
}

// An unmerged branch can descend from the reference commit too. Require
// each observed descendant to be an ancestor of the pinned main head.
async function mainHistory(repo, sha, get) {
  const base = "repos/" + repo;
  const info = await get(base);
  assert.ok(info.full_name === repo && info.default_branch === "main", "Expected main as the repository default branch");
  const branch = await get(base + "/branches/main");
  const main = branch.commit?.sha;
  assert.ok(branch.name === "main" && commit(main), "Invalid main branch");
  const comparisons = new Map();
  async function compare(from, to) {
    if (from === to) return "identical";
    const range = from + "..." + to;
    if (comparisons.has(range)) return comparisons.get(range);
    const data = await get(base + "/compare/" + range + "?per_page=1");
    const merge = data.merge_base_commit?.sha;
    assert.ok(data.base_commit?.sha === from && commit(merge) &&
      ((data.status === "ahead" && merge === from) || (data.status === "behind" && merge === to) ||
      (data.status === "diverged" && merge !== from && merge !== to)), "Invalid main comparison");
    comparisons.set(range, data.status);
    return data.status;
  }
  assert.ok(["identical", "ahead"].includes(await compare(sha, main)), "Reference commit is outside main");
  return { main, async source(head) {
    const status = await compare(sha, head);
    if (status === "identical") return "exact";
    if (status === "behind") return "prior";
    if (status === "diverged") return "unrelated";
    assert.ok(["identical", "ahead"].includes(await compare(head, main)), "Run is outside pinned main");
    return "descendant";
  } };
}

function checkRun(run, repo, file, event) {
  assert.ok(positive(run.id) && positive(run.run_attempt) && commit(run.head_sha) &&
    run.event === event && run.head_branch === "main" && run.path === ".github/workflows/" + file &&
    run.repository?.full_name === repo && run.head_repository?.full_name === repo);
  assert.ok(run.status === "completed" ? Boolean(run.conclusion) :
    ["queued", "in_progress", "waiting", "requested", "pending"].includes(run.status) && run.conclusion === null);
}

async function execution(get, path, run, file) {
  let pages = 0;
  const jobs = await readPages(async route => {
    assert.ok(++pages <= 3);
    const page = await get(route);
    assert.ok(positive(page.total_count) && page.total_count <= 300 && page.jobs.length <= 100);
    return page;
  }, path + "/attempts/" + run.run_attempt + "/jobs", "jobs");
  assert.ok(new Set(jobs.map(job => job.id)).size === jobs.length && jobs.every(job =>
    positive(job.id) && job.run_id === run.id && job.run_attempt === run.run_attempt &&
    job.head_sha === run.head_sha && job.status === "completed" && job.conclusion && job.name));
  const result = { jobs: Object.fromEntries([...Map.groupBy(jobs, job => job.conclusion)]
    .map(([status, rows]) => [status, rows.map(job => job.name)])) };
  // A provider can be unavailable and a release can build artifacts without
  // publishing. Distinguish disabled work from missing step evidence.
  function step(owner, name) {
    const matches = jobs.filter(job => job.name === owner);
    if (matches.length !== 1) return null;
    if (matches[0].conclusion === "skipped") return "skipped";
    const steps = matches[0].steps?.filter(item => item.name === name);
    return steps?.length === 1 && steps[0].status === "completed" ? steps[0].conclusion ?? null : null;
  }
  if (file === "ai-eval.yml") {
    result.productStep = step("Product regression evidence", "Evaluate both browsers and native probes");
    result.modelStep = step("Real model-backed AI eval", "Run real AI eval when provider is configured");
  }
  if (file === "release.yml") {
    result.nightlyPinStep = step("pin-nightly", "Pin immutable Nightly tag to the verified main source");
    result.nightlyPublicationStep = step("verify-release", "Recheck source and publish the verified Nightly draft");
  }
  if (file === "fuzz.yml") result.fuzzStep = step("fuzz", "Fuzz every target");
  if (file === "mutants.yml") {
    result.mutationPlanStep = step("Plan complete rotating mutation sample", "Select mutation sample");
    result.mutationBaselineStep = step("Complete unmutated workspace baseline", "Execute and seal complete baseline");
    // A failed-only rerun may contain a subset. Keep actual indices and missing
    // step evidence visible. The sealed plan owns the expected inventory.
    result.mutationWorkerSteps = jobs.flatMap(job => {
      const match = /^Workspace mutation sample \((0|[1-9]\d{0,2})\)$/u.exec(job.name);
      return match ? [{ worker: Number(match[1]), outcome: step(job.name, "Mutants (workspace sample)") }] : [];
    }).sort((a, b) => a.worker - b.worker);
  }
  return result;
}

async function observe(repo, file, event, get, history) {
  const base = "repos/" + repo + "/actions";
  const index = base + "/workflows/" + file + "/runs?branch=main&event=" + event + "&per_page=1";
  let stage = "workflow index";
  try {
    const { total_count: count, workflow_runs: runs } = await get(index);
    assert.ok(Number.isSafeInteger(count) && count >= 0 && Array.isArray(runs) && runs.length === Math.min(count, 1));
    if (!count) return { observation: "missing" };
    const [run] = runs;
    checkRun(run, repo, file, event);
    stage = "source ancestry";
    const source = await history.source(run.head_sha);
    const path = base + "/runs/" + run.id;
    stage = "first attempt";
    const first = run.run_attempt === 1 ? run : await get(path + "/attempts/1");
    checkRun(first, repo, file, event);
    assert.ok(first.id === run.id && first.head_sha === run.head_sha && first.run_attempt === 1 &&
      (run.run_attempt === 1 || first.status === "completed"));
    const completed = run.status === "completed";
    const result = { observation: completed ? "completed" : "pending", source, url: "https://github.com/" + repo + "/actions/runs/" + run.id,
      head: run.head_sha, run: run.id, attempt: run.run_attempt, createdAt: run.created_at,
      firstConclusion: first.conclusion, workflowConclusion: run.conclusion };
    if (completed && ["exact", "descendant"].includes(source)) {
      stage = "job inventory";
      Object.assign(result, await execution(get, path, run, file));
    }
    stage = "workflow changed during collection";
    const [after] = (await get(index)).workflow_runs;
    checkRun(after, repo, file, event);
    for (const key of ["id", "run_attempt", "head_sha", "status", "conclusion", "updated_at"])
      assert.equal(after[key], run[key]);
    return result;
  } catch {
    return { observation: "incomplete", gap: stage };
  }
}

export async function collectScheduledAssurance(repo, sha, get) {
  assert.ok(/^[\w-][\w.-]*\/[\w.-]+$/u.test(repo) && !repo.includes("..") && commit(sha), "Expected OWNER/REPO and full main SHA");
  const history = await mainHistory(repo, sha, get);
  const workflows = {};
  for (const [file, events] of schedules()) {
    workflows[file] = {};
    for (const event of events) workflows[file][event] = await observe(repo, file, event, get, history);
  }
  return { repo, sha, main: history.main, observedAt: new Date().toISOString(), workflows,
    limits: "Latest main run per checkout workflow and trigger. Dispatch is separate. Workflow conclusions do not establish product, model, publication or release evidence." };
}
