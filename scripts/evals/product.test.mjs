import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { blindReview, calibrate, review, compare } from "./product.mjs";
import {
  runtimeRegistry,
  registryDigest,
  initialCases,
} from "./pwa-runtime.mjs";

const registry = runtimeRegistry();
const suite = JSON.parse(
  readFileSync(
    new URL("../../docs/evals/product-regression-suite.json", import.meta.url),
  ),
);
const controls = suite.cases.flatMap((item) =>
  item.controls.map(({ id, pass }) => ({ id, pass })),
);

function report(engine = "chromium", office = true, nativeOffice = true) {
  const profile = { engine, office, nativeOffice, gatewayOutage: "offline" };
  const cases = initialCases(registry, profile);
  for (const row of Object.values(cases)) {
    for (const layer of Object.keys(row))
      if (row[layer] === "not_run") row[layer] = "passed";
  }
  return {
    version: 2,
    settingsDigest: "a".repeat(64),
    registry: registryDigest(registry),
    runId: randomUUID(),
    source: { commit: "b".repeat(40), dirty: false },
    ...profile,
    cases,
    outcome: "completed",
  };
}

test("case coverage distinguishes optional fixtures and never endorses unsupported checks", () => {
  const webkit = report("webkit");
  assert.equal(webkit.cases["MT-PWA-031"].browser_runtime, "skipped");
  assert.equal(webkit.cases["MT-PWA-030"].browser_runtime, "skipped");
  assert.equal(webkit.cases["MT-PWA-022"].backend_runtime, "passed");
  assert.equal(review(webkit).counts.skipped, 2);
  webkit.cases["MT-PWA-031"].browser_runtime = "passed";
  assert.throws(() => review(webkit), /Unexpected evidence/);
  const noNative = report("chromium", true, false);
  assert.equal(noNative.cases["MT-PWA-019"].backend_runtime, "passed");
  assert.equal(noNative.cases["MT-PWA-021"].browser_runtime, "skipped");
  assert.equal(noNative.cases["MT-PWA-022"].backend_runtime, "skipped");
  const invalid = structuredClone(registry);
  invalid.cases[0].browser_runtime.requires = "misspelled";
  assert.throws(() => initialCases(invalid, noNative), /Unknown requirement/);
});

test("comparison separates lost evidence, regressions, recovery and a failure outside assertions", () => {
  const base = report(),
    next = report();
  next.outcome = "failed";
  next.cases["MT-PWA-018"].backend_runtime = "failed";
  next.cases["MT-PWA-023"].backend_runtime = "not_run";
  next.secret = "private-canary";
  const diff = compare(base, next);
  assert.deepEqual(diff.regressions, ["MT-PWA-018.backend_runtime"]);
  assert.deepEqual(diff.lostEvidence, ["MT-PWA-023.backend_runtime"]);
  assert.equal(diff.failures[0].regression, "duplicate-after-reconnect");
  assert.doesNotMatch(JSON.stringify(diff), /private-canary/);
  const repaired = compare(next, base);
  assert.deepEqual(repaired.recoveries, diff.regressions);
  assert.deepEqual(repaired.newlyObserved, diff.lostEvidence);
  assert.equal(
    compare(base, { ...report(), outcome: "failed" }).outcome,
    "failed",
  );
});

test("reports reject silent coverage loss, mismatched profiles and invalid provenance", () => {
  const base = report();
  assert.throws(() => compare(base, base), /Same run/);
  assert.throws(
    () => compare(base, { ...report(), settingsDigest: "d".repeat(64) }),
    /Different run profiles/,
  );
  assert.throws(
    () => compare(base, report("webkit")),
    /Different run profiles/,
  );
  assert.throws(
    () => compare(base, report("chromium", false, false)),
    /Different run profiles/,
  );
  assert.throws(
    () => review({ ...base, registry: "older" }),
    /Registry changed/,
  );
  assert.throws(() => review({ ...base, cases: {} }), /inventory mismatch/);
  const row = base.cases["MT-PWA-018"];
  for (const state of [
    "failed",
    "not_run",
    "skipped",
    "passed_without_evidence",
  ]) {
    row.browser_runtime = state;
    assert.throws(() => review(base));
  }
  delete row.browser_runtime;
  assert.throws(() => review(base), /layers differ/);
});

test("judge controls are blinded and class errors use separate denominators", () => {
  const { digest, examples } = blindReview();
  assert.ok(
    examples.every(
      (row) => !Object.hasOwn(row, "pass") && !Object.hasOwn(row, "failure"),
    ),
  );
  const changed = structuredClone(controls);
  const negative = changed.find((row) => !row.pass);
  negative.pass = true;
  const actual = calibrate(changed);
  assert.deepEqual(actual.falseAccepts, [negative.id]);
  assert.equal(actual.falseAcceptRate, 1 / actual.negatives);
  assert.equal(actual.falseRejectRate, 0);
  const supplied = calibrate(controls, { digest, verdicts: changed });
  assert.deepEqual(supplied.falseRejects, [negative.id]);
  assert.equal(supplied.falseRejectRate, 1 / supplied.positives);
  assert.equal(supplied.reference, "supplied");
  assert.throws(
    () => calibrate(controls, { digest: "other", verdicts: controls }),
    /inputs changed/,
  );
  assert.throws(() => calibrate(controls.slice(1)), /Missing/);
  assert.throws(() => calibrate([...controls, controls[0]]), /duplicate/);
  assert.throws(
    () =>
      calibrate(controls, {
        digest,
        verdicts: controls.map((row) => ({ ...row, pass: true })),
      }),
    /both positive/,
  );
});

test("calibration only sends blind observations and propagates provider failure", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "judge-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const evaluator = join(dir, "stub.mjs");
  writeFileSync(
    evaluator,
    `import {readFileSync} from "node:fs";
const input=readFileSync(0,"utf8");
if (input.includes('"pass":false') || input.includes("node::") || input.includes("duplicate-after-reconnect")) process.exit(9);
console.log(process.env.VERDICTS);`,
  );
  function run(file, data) {
    return spawnSync(
      process.execPath,
      ["scripts/evals/product.mjs", "calibrate", join(dir, file)],
      {
        cwd: new URL("../../", import.meta.url),
        encoding: "utf8",
        env: {
          ...process.env,
          AI_EVAL_COMMAND: '"' + process.execPath + '" "' + evaluator + '"',
          VERDICTS: data,
        },
      },
    );
  }
  const ok = run("first", JSON.stringify({ verdicts: controls }));
  assert.equal(ok.status, 0, ok.stderr);
  const labels = join(dir, "labels.json");
  writeFileSync(
    labels,
    JSON.stringify({ digest: blindReview().digest, verdicts: controls }),
  );
  const score = spawnSync(
    process.execPath,
    ["scripts/evals/product.mjs", "score", join(dir, "first"), labels],
    {
      cwd: new URL("../../", import.meta.url),
      encoding: "utf8",
      env: { ...process.env, AI_EVAL_COMMAND: "exit 3" },
    },
  );
  assert.equal(score.status, 0, score.stderr);
  assert.equal(JSON.parse(score.stdout).reference, "supplied");
  assert.equal(JSON.parse(readFileSync(join(dir, "first"))).agreement, 1);
  assert.equal(
    run(
      "second",
      JSON.stringify({
        verdicts: controls.map((row) => ({ ...row, pass: true })),
      }),
    ).status,
    1,
  );
  const bad = run("third", "sensitive-provider-echo");
  assert.equal(bad.status, 2);
  assert.doesNotMatch(bad.stderr, /sensitive-provider-echo/);
});

test("an error outside a checkpoint exposes only the fixture phase and source location", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fixture-location-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, "report.json");
  const result = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      `
    import { startReport,recordFailure,finishReport } from "./scripts/evals/pwa-runtime.mjs";
    startReport();
    const frame = new URL("./scripts/validation/pwa-shell.mjs",import.meta.url).href;
    recordFailure({stack:"private-canary\\n    at verifyShell ("+frame+":302:38)"},"enrollment");
    finishReport(false);
  `,
    ],
    {
      cwd: new URL("../../", import.meta.url),
      encoding: "utf8",
      env: { ...process.env, PWA_RUNTIME_REPORT: file },
    },
  );
  assert.equal(result.status, 0, result.stderr);
  const raw = readFileSync(file, "utf8");
  assert.doesNotMatch(raw, /private-canary|file:\/\//);
  const report = JSON.parse(raw);
  assert.deepEqual(review(report).fixtureFailure, {
    phase: "enrollment",
    frame: "scripts/validation/pwa-shell.mjs:302:38",
  });
  report.failure.frame = "file:///private/sensitive";
  assert.throws(() => review(report), /Invalid fixture/);
});
