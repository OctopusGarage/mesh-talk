#!/usr/bin/env node
import assert from "node:assert/strict";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
  realpathSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs, isDeepStrictEqual } from "node:util";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runCommand } from "../pr-platform/guest.mjs";
import { compare, review, runNative } from "./product.mjs";
import { runSource } from "./pwa-runtime.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const engines = ["chromium", "webkit"];
const read = (file) => JSON.parse(readFileSync(file, "utf8"));
const save = (file, value) =>
  writeFileSync(file, JSON.stringify(value, null, 2) + "\n", {
    flag: "wx",
    mode: 0o600,
  });

function comparison(baseline, report, profile, expectedSha) {
  if (!baseline) return { status: "missing" };
  const previous = read(join(baseline, report.engine + ".json"));
  if (expectedSha) {
    assert.deepEqual(previous.source, { commit: expectedSha, dirty: false });
    assert.equal(previous.outcome, "completed");
  }
  assert.equal(previous.version, report.version);
  assert.match(previous.registry, /^[0-9a-f]{64}$/);
  assert.match(previous.settingsDigest, /^[0-9a-f]{64}$/);
  assert.equal(previous.engine, report.engine);
  if (previous.registry !== report.registry) {
    // The next scheduled run can use today's checks as a new baseline.
    return { status: "incompatible" };
  }
  const checked = review(previous);
  if (!isDeepStrictEqual(checked.profile, profile))
    return { status: "incompatible" };
  const delta = compare(previous, report);
  const diagnostic =
    delta.baseline.dirty ||
    delta.candidate.dirty ||
    delta.baseline.commit === delta.candidate.commit;
  return { status: diagnostic ? "diagnostic" : "compared", ...delta };
}

// Keep only numerical launch measurements. Browser logs can contain account data.
function launchTimes(stdout) {
  const times = {};
  for (const match of stdout.matchAll(
    /^Lab launch and controls (installed simulation|browser) (.+)$/gm,
  )) {
    try {
      const { event } = JSON.parse(match[2]);
      if (Number.isFinite(event) && event >= 0) times[match[1]] = event;
    } catch {
      // A partial diagnostic line cannot certify the performance check.
    }
  }
  return times;
}

function auditCounts(file) {
  const rows = readFileSync(file, "utf8").trim().split("\n").map(JSON.parse);
  return {
    screens: rows.length,
    withFindings: rows.filter((row) => row.violations.length).length,
    needsReview: rows.filter((row) => row.incomplete.length).length,
  };
}

function render(summary) {
  const lines = [
    "## Mesh Talk product checks",
    "",
    "Source `" +
      summary.source.commit +
      "`" +
      (summary.source.dirty ? " (dirty)" : ""),
    "",
    "| Engine | Run | Passed | Failed | Skipped | Not run | Comparison |",
    "| --- | --- | ---: | ---: | ---: | ---: | --- |",
  ];
  const details = [];
  for (const engine of engines) {
    const item = summary.browsers[engine];
    const counts = item.review?.counts;
    const delta = item.comparison;
    if (item.audit)
      details.push(
        "- " +
          engine +
          " accessibility — " +
          item.audit.screens +
          " screens, " +
          item.audit.withFindings +
          " with findings, " +
          item.audit.needsReview +
          " needing review",
      );
    for (const [mode, ms] of Object.entries(item.interactionMs ?? {}))
      details.push("- " + engine + " " + mode + " interaction — " + ms + " ms");
    if (delta.baseline)
      details.push(
        "- " + engine + " baseline — `" + delta.baseline.commit + "`",
      );
    lines.push(
      "| " +
        [
          engine,
          item.outcome,
          ...["passed", "failed", "skipped", "not_run"].map((key) =>
            counts ? (counts[key] ?? 0) : "—",
          ),
          delta.status,
        ].join(" | ") +
        " |",
    );
    for (const failure of item.review?.failures ?? []) {
      details.push(
        "- " +
          engine +
          " failed `" +
          failure.key +
          "` (" +
          (failure.regression ?? "needs triage") +
          ")",
      );
    }
    if (item.review?.foregroundPaintMs)
      details.push(
        "- " + engine + " foreground dispatch / first frame / second frame / composer — " +
          item.review.foregroundPaintMs.join(" / ") + " ms from resume",
      );
    if (item.review?.fixtureFailure) {
      const { phase, frame } = item.review.fixtureFailure;
      details.push(
        "- " +
          engine +
          " " +
          phase +
          " failed at " +
          (frame ?? "unknown location"),
      );
    }
    for (const key of [
      "regressions",
      "recoveries",
      "lostEvidence",
      "newlyObserved",
    ]) {
      if (delta[key]?.length)
        details.push("- " + engine + " " + key + " — " + delta[key].join(", "));
    }
  }
  lines.push(
    "",
    ...details,
    "",
    "Native checks — " +
      (summary.native.passed
        ? summary.native.passed.length + " passed"
        : summary.native.outcome),
    summary.sourceChanged
      ? "Source changed during the run. Discard this evidence."
      : "",
    "Product checks — " + (summary.passed ? "passed" : "failed or incomplete"),
    "",
    "Only compared runs measure changes between clean revisions. Model, human and physical-device evidence are separate.",
    "",
  );
  return lines.join("\n");
}

// Keep the other engine and native evidence after an ordinary assertion failure.
// Cancellation or unverified process cleanup stops admission of further work.
export async function runProduct(
  { out, baseline, capture = false, baselineSha },
  {
    run = runCommand,
    native = runNative,
    source = runSource,
    log = console.log,
  } = {},
) {
  if (baselineSha) {
    assert.match(baselineSha, /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/);
    assert.ok(baseline, "Expected a downloaded baseline");
  }
  const initial = source();
  mkdirSync(dirname(out), { recursive: true });
  mkdirSync(out, { mode: 0o700 });
  const summary = {
    source: initial,
    browsers: {},
    native: { outcome: "not_run" },
  };
  let stopped = false;
  for (const engine of engines) {
    const file = join(out, engine + ".json");
    const item = (summary.browsers[engine] = {
      outcome: "not_run",
      comparison: { status: "not_run" },
    });
    if (stopped) continue;
    const env = {
      ...process.env,
      PWA_RUNTIME_REPORT: file,
      PWA_TEST_OFFICE: "1",
      PWA_TEST_NATIVE_OFFICE: "1",
    };
    delete env.AI_EVAL_COMMAND;
    delete env.PWA_TEST_BROWSER_CHANNEL;
    delete env.PWA_A11Y_REPORT;
    delete env.PWA_EVAL_DIR;
    if (engine === "webkit") env.PWA_TEST_BROWSER_CHANNEL = engine;
    if (capture) {
      env.PWA_EVAL_DIR = join(out, engine);
      mkdirSync(env.PWA_EVAL_DIR);
      env.PWA_A11Y_REPORT = join(out, engine + "-audit.jsonl");
    }
    log("Running " + engine + " with both office fixtures");
    const processResult = await run(
      process.execPath,
      ["scripts/e2e/pwa-enrollment.mjs"],
      {
        cwd: root,
        env,
        timeoutMs: 20 * 60_000,
        maxOutputBytes: 4 * 1024 * 1024,
        outputLimitIsFailure: true,
      },
    );
    stopped = Boolean(
      processResult.cancelled || processResult.cleanupUnverified,
    );
    item.interactionMs = launchTimes(processResult.stdout ?? "");
    const failed =
      stopped ||
      processResult.code !== 0 ||
      processResult.error ||
      processResult.timedOut;
    try {
      const report = read(file);
      const checked = review(report);
      assert.deepEqual(checked.source, initial);
      assert.equal(report.engine, engine);
      assert.ok(report.office && report.nativeOffice);
      if (
        capture &&
        (existsSync(env.PWA_A11Y_REPORT) || report.outcome === "completed")
      )
        item.audit = auditCounts(env.PWA_A11Y_REPORT);
      item.review = checked;
      item.outcome = failed ? "failed" : checked.outcome;
      item.comparison = comparison(
        baseline,
        report,
        checked.profile,
        baselineSha,
      );
    } catch {
      if (item.review) item.comparison.status = "invalid";
      else item.outcome = "invalid";
    }
    if (stopped) item.outcome = "interrupted";
    else if (processResult.timedOut) item.outcome = "timeout";
  }
  if (!stopped) {
    log("Running native regressions");
    summary.native = await native();
    if (!isDeepStrictEqual(summary.native.source, initial))
      summary.native = { outcome: "source_changed" };
  }
  summary.sourceChanged = !isDeepStrictEqual(source(), initial);
  summary.passed =
    !summary.sourceChanged &&
    Boolean(summary.native.passed?.length) &&
    Object.values(summary.browsers).every(
      (item) =>
        item.outcome === "completed" && item.comparison.status !== "invalid",
    );
  save(join(out, "summary.json"), summary);
  const markdown = render(summary);
  writeFileSync(join(out, "summary.md"), markdown, { flag: "wx", mode: 0o600 });
  log(markdown);
  return summary;
}

async function main() {
  const { values } = parseArgs({
    options: {
      out: { type: "string" },
      baseline: { type: "string" },
      capture: { type: "boolean" },
      help: { type: "boolean" },
    },
  });
  if (values.help || !values.out) {
    console.log(
      "Usage: node scripts/evals/run.mjs --out NEW_DIR [--baseline PREVIOUS_DIR] [--capture]",
    );
    if (!values.help) process.exitCode = 2;
    return;
  }
  const result = await runProduct({
    out: resolve(values.out),
    baseline: values.baseline && resolve(values.baseline),
    capture: values.capture,
    baselineSha: process.env.EVAL_BASE_SHA,
  });
  if (!result.passed) process.exitCode = 1;
}

if (
  import.meta.main ??
  (process.argv[1] &&
    import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)
)
  main().catch((error) => {
    console.error(error.message);
    process.exitCode = 2;
  });
