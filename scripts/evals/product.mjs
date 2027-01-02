#!/usr/bin/env node
import assert from "node:assert/strict";
import {
  existsSync,
  readFileSync,
  realpathSync,
  writeFileSync,
  mkdtempSync,
  rmSync,
} from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath, pathToFileURL } from "node:url";
import { configuredProvider, commandProvider } from "../ai-eval.mjs";
import {
  fixtureFrame,
  foregroundPaintMs,
  paintBudgetMs,
  initialCases,
  registryDigest,
  runtimeRegistry,
  runSource,
} from "./pwa-runtime.mjs";

function read(file) {
  const json = readFileSync(file, "utf8");
  try {
    return JSON.parse(json);
  } catch {
    throw Error("Invalid or interrupted JSON input");
  }
}
const root = fileURLToPath(new URL("../../", import.meta.url));
const coverage = runtimeRegistry();
const suite = read(join(root, "docs/evals/product-regression-suite.json"));
const registry = registryDigest(coverage);
const linked = new Map();
const native = new Map();
const controls = new Map();

assert.equal(suite.version, 1);
const ids = new Set();
for (const item of suite.cases) {
  assert.ok(
    item.id &&
      !ids.has(item.id) &&
      item.failure?.trim() &&
      item.criterion?.trim(),
    "Invalid regression case",
  );
  ids.add(item.id);
  if (item.rust) {
    assert.match(item.rust, /^node::node::tests::\w+$/);
    assert.ok(!item.pwa && !native.has(item.rust), "Ambiguous native check");
    native.set(item.rust, item);
  } else {
    const target = coverage.cases.find((c) => c.id === item.pwa);
    assert.equal(
      target?.[item.layer]?.status,
      "mapped",
      "Regression needs a mapped runtime check",
    );
    const key = item.pwa + "." + item.layer;
    assert.ok(!linked.has(key), "Duplicate regression target");
    linked.set(key, item);
  }
  for (const label of [true, false]) {
    assert.ok(
      item.controls.some((c) => c.pass === label),
      "Missing contrasting control",
    );
  }
  for (const example of item.controls) {
    assert.ok(
      /^R\d+$/.test(example.id) &&
        !controls.has(example.id) &&
        typeof example.pass === "boolean" &&
        example.observation?.trim(),
      "Invalid or duplicate control",
    );
    controls.set(example.id, { ...example, criterion: item.criterion });
  }
}

export function blindReview() {
  const examples = [...controls.values()]
    .sort((a, b) => a.id.localeCompare(b.id))
    .map(({ id, criterion, observation }) => ({ id, criterion, observation }));
  return { digest: registryDigest(examples), examples };
}

function decisions(rows) {
  const result = new Map();
  assert.ok(Array.isArray(rows), "Expected a verdict list");
  for (const row of rows) {
    assert.ok(
      controls.has(row?.id) &&
        !result.has(row.id) &&
        typeof row.pass === "boolean",
      "Invalid or duplicate verdict",
    );
    result.set(row.id, row.pass);
  }
  assert.equal(result.size, controls.size, "Missing verdicts");
  return result;
}

export function calibrate(predictions, labels) {
  const { digest } = blindReview();
  const predicted = decisions(predictions);
  if (labels !== undefined)
    assert.equal(labels?.digest, digest, "Review inputs changed");
  const expected = decisions(
    labels === undefined ? [...controls.values()] : labels.verdicts,
  );
  const falseAccepts = [],
    falseRejects = [];
  let positives = 0;
  for (const [id, pass] of expected) {
    if (pass) positives++;
    if (predicted.get(id) !== pass)
      (pass ? falseRejects : falseAccepts).push(id);
  }
  const negatives = expected.size - positives;
  assert.ok(
    positives && negatives,
    "Review requires both positive and negative labels",
  );
  return {
    digest,
    reference: labels === undefined ? "synthetic" : "supplied",
    positives,
    negatives,
    falseAccepts,
    falseRejects,
    falseAcceptRate: falseAccepts.length / negatives,
    falseRejectRate: falseRejects.length / positives,
    agreement: 1 - (falseAccepts.length + falseRejects.length) / expected.size,
  };
}

function judge(labels) {
  const input = blindReview();
  if (labels !== undefined) calibrate(labels?.verdicts, labels);
  const provider = configuredProvider();
  const cwd = mkdtempSync(join(tmpdir(), "mesh-eval-controls-"));
  try {
    const prompt =
      'Use only these synthetic observations. Do not use tools. Decide if each observation proves its criterion. Insufficient evidence fails. Return only JSON {"verdicts":[{"id":"...","pass":true}]} with each ID once.\n' +
      JSON.stringify(input.examples);
    const output = commandProvider(provider, prompt, cwd);
    let verdicts;
    try {
      verdicts = JSON.parse(output).verdicts;
    } catch {
      throw Error("Invalid judge response");
    }
    return {
      ...provider.summary,
      ...calibrate(verdicts, labels),
      verdicts: verdicts.map(({ id, pass }) => ({ id, pass })),
    };
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

export async function runNative() {
  const { runCargo, evaluateBackendSuites } =
    await import("./backend-runner.mjs");
  const tests = [...native.keys()];
  assert.ok(tests.length, "No native cases");
  const source = runSource();
  const suites = { product: tests };
  const failures = await evaluateBackendSuites(
    (name) =>
      runCargo(name, {
        cwd: root,
        command: [
          "cargo",
          "test",
          "--locked",
          "-p",
          "mesh-talk-core",
          "--lib",
          "--",
          "--exact",
          ...tests,
        ],
      }),
    async () => {},
    { suites, allowFiltered: true },
  );
  if (failures.length) {
    return {
      source,
      outcome: "failed",
      unverified: tests,
      reason: "Cargo execution or exact test summary verification failed.",
    };
  }
  return {
    source,
    passed: tests.map((test) => ({ id: native.get(test).id, test })),
  };
}

export function review(report) {
  assert.equal(report.version, 2, "Unsupported PWA report");
  assert.equal(report.registry, registry, "Registry changed");
  assert.match(
    report.runId,
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
  );
  assert.match(report.settingsDigest, /^[0-9a-f]{64}$/);
  assert.match(report.source?.commit, /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/);
  assert.equal(typeof report.source.dirty, "boolean");
  const { office, nativeOffice, engine, gatewayOutage } = report;
  assert.ok(
    typeof office === "boolean" &&
      typeof nativeOffice === "boolean" &&
      (!nativeOffice || office) &&
      ["chromium", "webkit"].includes(engine) &&
      ["offline", "http-only"].includes(gatewayOutage),
    "Invalid run profile",
  );
  const expected = initialCases(coverage, report);
  assert.deepEqual(
    Object.keys(report.cases).sort(),
    Object.keys(expected).sort(),
    "Case inventory mismatch",
  );
  const counts = {},
    checks = {},
    failures = [];
  for (const [id, row] of Object.entries(expected)) {
    const actual = report.cases[id];
    assert.deepEqual(
      Object.keys(actual).sort(),
      Object.keys(row).sort(),
      "Runtime layers differ",
    );
    for (const [layer, initial] of Object.entries(row)) {
      const state = actual[layer];
      const key = id + "." + layer;
      if (initial === "not_run") {
        assert.ok(
          ["passed", "failed", "not_run"].includes(state),
          "Invalid result for " + key,
        );
        checks[key] = state;
        if (state === "failed") {
          const definition = coverage.cases.find((item) => item.id === id)[
            layer
          ];
          failures.push({
            key,
            regression: linked.get(key)?.id ?? null,
            assertion: definition.assertion,
            owner: definition.evidence_owner,
          });
        }
      } else assert.equal(state, initial, "Unexpected evidence for " + key);
      counts[state] = (counts[state] ?? 0) + 1;
    }
  }
  const outcome = report.outcome;
  const paint = report.foregroundPaintMs === undefined
    ? null
    : foregroundPaintMs(report.foregroundPaintMs);
  assert.ok(!paint || paint[3] < paintBudgetMs || outcome === "failed",
    "Over-budget foreground paint requires a failed run");
  if (report.failure !== undefined) {
    const { phase, frame } = report.failure;
    assert.ok(
      outcome === "failed" &&
        ["enrollment", "cleanup"].includes(phase) &&
        (frame === null ||
          (typeof frame === "string" && fixtureFrame.test(frame))),
      "Invalid fixture failure",
    );
  }
  assert.ok(
    outcome === "failed" ||
      (!counts.failed &&
        outcome === (counts.not_run ? "incomplete" : "completed")),
    "Contradictory run outcome",
  );
  return {
    source: { commit: report.source.commit, dirty: report.source.dirty },
    profile: {
      office,
      nativeOffice,
      engine,
      gatewayOutage,
      settingsDigest: report.settingsDigest,
    },
    outcome,
    counts,
    foregroundPaintMs: paint,
    fixtureFailure: report.failure
      ? { phase: report.failure.phase, frame: report.failure.frame }
      : null,
    failures,
    checks,
  };
}

export function compare(before, after) {
  const base = review(before),
    current = review(after);
  assert.notEqual(before.runId, after.runId, "Same run supplied twice");
  assert.deepEqual(base.profile, current.profile, "Different run profiles");
  const regressions = [],
    recoveries = [],
    lostEvidence = [],
    newlyObserved = [];
  for (const [key, previous] of Object.entries(base.checks)) {
    const state = current.checks[key];
    if (state === previous) continue;
    if (state === "not_run") lostEvidence.push(key);
    else if (previous === "not_run") newlyObserved.push(key);
    else if (state === "failed") regressions.push(key);
    else recoveries.push(key);
  }
  return {
    baseline: base.source,
    candidate: current.source,
    profile: current.profile,
    baselineOutcome: base.outcome,
    outcome: current.outcome,
    regressions,
    recoveries,
    lostEvidence,
    newlyObserved,
    failures: current.failures,
    fixtureFailure: current.fixtureFailure,
  };
}

async function main([command, ...args]) {
  let result;
  if (command === "review" && args.length === 1) result = review(read(args[0]));
  else if (command === "compare" && args.length === 2)
    result = compare(read(args[0]), read(args[1]));
  else if (command === "native" && args.length === 0)
    result = await runNative();
  else if (command === "blind" && args.length === 0) result = blindReview();
  else if (command === "score" && args.length === 2) {
    const response = read(args[0]);
    assert.equal(response.digest, blindReview().digest, "Judge inputs changed");
    result = calibrate(response.verdicts, read(args[1]));
  } else if (command === "calibrate" && [1, 2].includes(args.length)) {
    const [output, labels] = args;
    assert.ok(!existsSync(output), "Choose a new calibration output path");
    result = judge(labels ? read(labels) : undefined);
    writeFileSync(output, JSON.stringify(result, null, 2) + "\n", {
      flag: "wx",
      mode: 0o600,
    });
  } else
    throw Error(
      "Usage: product.mjs review REPORT | compare BASE CANDIDATE | native | blind | calibrate OUTPUT [LABELS] | score RESPONSE LABELS",
    );
  console.log(JSON.stringify(result, null, 2));
  if (
    (result.outcome && result.outcome !== "completed") ||
    result.agreement < 1
  )
    process.exitCode = 1;
}

if (
  import.meta.main ??
  (process.argv[1] &&
    import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)
)
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exitCode = 2;
  });
