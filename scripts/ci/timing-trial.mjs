// Compare two operator-supplied observations offline. This cannot authorize
// a scheduling change or establish which configured limit ran on a worker.
import assert from "node:assert/strict";
import { stats, trialMatrices } from "./timing-window.mjs";

const positive = n => Number.isSafeInteger(n) && n > 0;
const measured = n => Number.isFinite(n) && n >= 0;
const sha = value => typeof value === "string" && /^[0-9a-f]{40}$/u.test(value);
function distribution(values) {
  const sample = stats(values.map(value => measured(value) ? value : null));
  return { ...sample, mean: sample.n ? sample.total / sample.n : null };
}
function unique(seen, id, kind) {
  assert.ok(!seen.has(id), "duplicate " + kind);
  seen.add(id);
}

function inventory(repo, report, cost = false) {
  const error = cost ? "Invalid --pr-cost report" : "Invalid --window report";
  assert.ok(report?.repo === repo && Number.isFinite(Date.parse(report.observedAt)) &&
    Array.isArray(report.gaps) && Array.isArray(report.candidates) &&
    Number.isSafeInteger(report.sampled) && report.sampled >= report.runs &&
    (cost ? positive(report.prCost?.number) && sha(report.prCost.head) && report.sampled < 1000 :
      !("prCost" in report) && positive(report.sampled) && report.sampled <= 100), error);
  const runs = new Set();
  for (const row of report.candidates) {
    assert.ok(sha(row.head) && typeof row.event === "string" && typeof row.mainPush === "boolean" &&
      typeof row.incomplete === "boolean" && Array.isArray(row.cacheStates) &&
      row.cacheStates.every(state => ["cold", "partial", "warm"].includes(state)) &&
      Array.isArray(row.runs) && row.runs.length && row.runs.every(positive), error);
    for (const id of row.runs) unique(runs, id, "report run");
  }
  assert.equal(runs.size, report.runs, error);
  return runs;
}

function summarizeArm(repo, arm, change, limit, seen, gaps) {
  const { window, prCosts, scope, cacheLayer, cacheState } = arm;
  for (const id of inventory(repo, window)) unique(seen.runs, id, "window run");
  assert.ok(Array.isArray(prCosts) && prCosts.length <= 100, "Expected at most 100 --pr-cost reports");
  if (window.gaps.length || window.sampled !== window.runs) gaps.add("window has gaps");
  const ordinary = window.candidates.filter(row => row.event === "pull_request" && row.scope === scope);
  const main = window.candidates.filter(row => row.event === "push" && row.mainPush);
  const groups = window.candidates.filter(row => row.event === "merge_group");
  for (const row of [...ordinary, ...main, ...groups]) unique(seen.heads, row.event + row.head, "candidate");
  const observedCache = {};
  for (const row of [...ordinary, ...main]) {
    const state = row.cacheStates.length > 1 ? "mixed" : row.cacheStates[0] ?? "unknown";
    observedCache[state] = (observedCache[state] ?? 0) + 1;
  }
  const matches = row => cacheState === "unknown" || (row.cacheStates.length === 1 && row.cacheStates[0] === cacheState);
  const prs = ordinary.map(row => !row.incomplete && positive(row.pr) && matches(row) ? row : null);
  const feedback = key => distribution(prs.map(row => row?.[key]));
  const matrices = prs.map(row => row?.matrices?.[change.matrix]);
  for (const matrix of matrices.filter(Boolean)) {
    seen.shards.add(matrix.shards);
    if (matrix.platform !== change.platform || !positive(matrix.shards) || matrix.shards < limit ||
        !positive(matrix.peak) || matrix.peak > limit) gaps.add("matrix conflicts with declaration");
  }
  const matrix = Object.fromEntries(["shards", "peak", "runnerMinutes", "maxDispatchSeconds", "completionSeconds", "firstActionableFailure"]
    .map(key => [key, distribution(matrices.map(row => row?.[key]))]));

  // Bind the final head to this window. Charge earlier draft, superseded and
  // retried work only through the lifetime collector's complete value.
  // An absent merge SHA gets a distinct, unmatchable key for that PR.
  const merges = new Set();
  const lifetimeRunnerMinutes = distribution(prCosts.map(report => {
    if (report === null) return null;
    inventory(repo, report, true);
    const { number, head, mergeCommit, runnerMinutes } = report.prCost;
    unique(seen.prs, number, "PR cost");
    const observed = prs.find(row => row?.pr === number && row.head === head);
    const final = report.candidates.find(row => row.head === head);
    if (!observed || final?.scope !== scope || observed.runs.length !== final.runs.length ||
        observed.knownSeconds !== final.knownSeconds || report.policyFingerprint !== window.policyFingerprint ||
        !final.runs.every(id => observed.runs.includes(id)) || report.gaps.length || report.sampled !== report.runs ||
        report.jobs?.ambiguousCopies !== 0 || !measured(runnerMinutes) || runnerMinutes !== report.jobs.runnerMinutes ||
        report.candidates.some(row => row.event !== "pull_request" || row.pr !== number || row.incomplete ||
          (row.runnerMinutes > 0 && !matches(row)))) return null;
    merges.add(sha(mergeCommit) ? mergeCommit : number);
    return runnerMinutes;
  }));
  // A busy main window may include unrelated pushes. Account for each
  // merged source once, keeping a missing push distinct from zero cost.
  const mainByHead = new Map(main.filter(row => !row.incomplete && matches(row)).map(row => [row.head, row]));
  const matchedMainRunnerMinutes = distribution([...merges].map(head => mainByHead.get(head)?.runnerMinutes));
  if (matchedMainRunnerMinutes.missing) gaps.add("missing matched main push cost");
  const overhead = rows => distribution(rows.map(row => row.incomplete ? null : row.runnerMinutes));
  return { from: window.from, observedAt: window.observedAt, sampled: window.sampled, gaps: window.gaps.length,
    scope, cacheLayer, cacheState, observedCache, ordinaryCandidates: ordinary.length, matrix, lifetimeRunnerMinutes,
    firstActionableFailure: feedback("firstActionableFailure"), firstQuickGreen: feedback("firstQuickGreen"),
    requiredTerminal: feedback("requiredTerminal"),
    mainDispatchSeconds: distribution(main.map(row => !row.incomplete && matches(row) && positive(row.dispatch?.n) &&
      row.dispatch.missing === 0 ? row.dispatch.max : null)),
    mainRunnerMinutes: overhead(main), matchedMainPushes: matchedMainRunnerMinutes.n, matchedMainRunnerMinutes,
    mergeGroupRunnerMinutes: overhead(groups) };
}

export function compareTrial(repo, input) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/u);
  const { change, minimumSamples = null, mainDispatchToleranceSeconds = null, prRequiredToleranceSeconds = null } = input;
  const a = input.baseline, b = input.trial;
  assert.ok(change && Object.keys(change).sort().join(",") === "after,before,matrix,parameter,platform" &&
    change.parameter === "max-parallel" && typeof change.matrix === "string" && Object.hasOwn(trialMatrices, change.matrix) &&
    trialMatrices[change.matrix].platform === change.platform &&
    positive(change.before) && positive(change.after) && change.before !== change.after, "Expected a single matrix change");
  assert.ok(a?.scope === "cross-platform" && a.scope === b?.scope, "Expected matching cross-platform scope");
  assert.ok(typeof a.cacheLayer === "string" && /^[\w.-]{1,64}$/u.test(a.cacheLayer) && a.cacheLayer === b.cacheLayer &&
    ["warm", "cold", "partial", "unknown"].includes(a.cacheState) && a.cacheState === b.cacheState, "Expected matching cache conditions");
  assert.ok(minimumSamples === null || positive(minimumSamples), "Expected a positive minimum sample");
  const tolerances = [mainDispatchToleranceSeconds, prRequiredToleranceSeconds];
  assert.ok(tolerances.every(n => n === null || measured(n)), "Expected a nonnegative tolerance");
  const seen = { runs: new Set(), heads: new Set(), prs: new Set(), shards: new Set() }, gaps = new Set();
  const baseline = summarizeArm(repo, a, change, change.before, seen, gaps);
  const trial = summarizeArm(repo, b, change, change.after, seen, gaps);
  if (!minimumSamples || tolerances.includes(null)) gaps.add("missing minimum sample or tolerance");
  if (a.cacheState === "unknown" || a.cacheLayer === "unknown") gaps.add("unknown cache conditions");
  if (!positive(a.window.policyBindings) || a.window.policyBindings !== b.window.policyBindings ||
      !/^[0-9a-f]{64}$/u.test(a.window.policyFingerprint) || a.window.policyFingerprint !== b.window.policyFingerprint)
    gaps.add("missing or changed check bindings");
  if (seen.shards.size !== 1 || [baseline, trial].some(arm => arm.matrix.peak.n < minimumSamples)) gaps.add("insufficient comparable matrices");

  const assess = (key, meets) => {
    if (gaps.size || baseline[key].n < minimumSamples || trial[key].n < minimumSamples) return "insufficient";
    return meets(trial[key], baseline[key]) ? "met" : "missed";
  };
  // Compare means in integer milliseconds so a 20% reduction such as
  // 535s to 428s remains exact after converting to fractional minutes.
  const before = Math.round(baseline.lifetimeRunnerMinutes.total * 60000) * trial.lifetimeRunnerMinutes.n;
  const after = Math.round(trial.lifetimeRunnerMinutes.total * 60000) * baseline.lifetimeRunnerMinutes.n;
  const reduction = positive(before) && Number.isSafeInteger(after) ? 100 * (before - after) / before : null;
  const targets = {
    lifetimeRunnerMinutes: reduction === null ? "insufficient" : assess("lifetimeRunnerMinutes", () => reduction >= 20),
    firstActionableFailure: assess("firstActionableFailure", sample => sample.p50 <= 480),
    requiredTerminal: assess("requiredTerminal", (sample, prior) => sample.p95 <= prior.p95 + prRequiredToleranceSeconds),
    mainDispatchSeconds: assess("mainDispatchSeconds", (sample, prior) => sample.p95 <= prior.p95 + mainDispatchToleranceSeconds),
  };
  const results = Object.values(targets);
  return { repo, change, minimumSamples, mainDispatchToleranceSeconds, prRequiredToleranceSeconds,
    baseline, trial, gaps: [...gaps], targets,
    runnerMinuteReductionPercent: targets.lifetimeRunnerMinutes === "insufficient" ? null : reduction,
    outcome: results.includes("insufficient") ? "insufficient" : results.includes("missed") ? "missed" : "met",
    limits: "Declared change and cache layer. Observed overlap cannot prove configuration. Dispatch uses each main push's maximum job wait and includes dependencies. Approval delay is unknown. Trial goals only." };
}
