import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { execFileSync } from "node:child_process";
import { sourceIdentity } from "./source-identity.mjs";
import { closeSync, openSync, readFileSync, writeFileSync } from "node:fs";

export const runtimeStatuses = {
  browser_runtime: ["planned", "mapped"],
  backend_runtime: ["planned", "mapped", "unmapped", "not_applicable"],
};

export const requirements = ["chromium", "office", "native_office"];

export function runtimeRegistry() {
  return JSON.parse(
    readFileSync(
      new URL(
        "../../docs/evals/mobile-pwa-evidence-coverage.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
}

export function registryDigest(registry) {
  return createHash("sha256").update(JSON.stringify(registry)).digest("hex");
}

export function runSource() {
  const cwd = new URL("../../", import.meta.url);
  const commit = sourceIdentity({ cwd });
  const dirty =
    !process.env.MESH_PR_ARCHIVE &&
    Boolean(
      execFileSync(
        "git",
        ["status", "--porcelain", "--untracked-files=normal"],
        { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
      ).trim(),
    );
  return { commit, dirty };
}

// Only enrollment opts in. Other callers share the office fixtures.
let run;

export function initialCases(registry, { office, nativeOffice, engine }) {
  const flags = {
    office,
    native_office: nativeOffice,
    chromium: engine === "chromium",
  };
  const cases = Object.create(null);
  for (const item of registry.cases) {
    if (!item.id || cases[item.id])
      throw Error("Invalid or duplicate PWA case");
    const row = {};
    cases[item.id] = row;
    for (const [layer, allowed] of Object.entries(runtimeStatuses)) {
      const status = item[layer].status;
      if (!allowed.includes(status))
        throw Error(`Invalid ${item.id} ${layer} status`);
      if (status !== "mapped") {
        row[layer] = status;
        continue;
      }
      const requirement = item[layer].requires;
      if (requirement !== undefined && !requirements.includes(requirement))
        throw Error(`Unknown requirement for ${item.id} ${layer}`);
      row[layer] =
        requirement === undefined || flags[requirement] ? "not_run" : "skipped";
    }
  }
  return cases;
}

export function startReport() {
  const path = process.env.PWA_RUNTIME_REPORT;
  if (!path) return;
  const registry = runtimeRegistry();
  const office = process.env.PWA_TEST_OFFICE === "1";
  const nativeOffice = office && process.env.PWA_TEST_NATIVE_OFFICE === "1";
  const engine =
    process.env.PWA_TEST_BROWSER_CHANNEL === "webkit" ? "webkit" : "chromium";
  const cases = initialCases(registry, { office, nativeOffice, engine });
  const source = runSource();
  // Compare the same enrollment options without storing paths or unrelated environment data.
  const settingsDigest = registryDigest({
    platform: process.platform,
    captures: Boolean(process.env.PWA_EVAL_DIR),
    accessibility: Boolean(process.env.PWA_A11Y_REPORT),
    options: Object.entries(process.env)
      .filter(([key]) => key.startsWith("PWA_TEST_"))
      .sort(),
  });
  // Reserve a fresh artifact before starting any browser work.
  run = {
    fd: openSync(path, "wx", 0o600),
    report: {
      version: 2,
      settingsDigest,
      runId: randomUUID(),
      registry: registryDigest(registry),
      source,
      gatewayOutage:
        process.env.PWA_TEST_GATEWAY_OUTAGE === "http-only"
          ? "http-only"
          : "offline",
      startedAt: new Date().toISOString(),
      engine,
      office,
      nativeOffice,
      cases,
    },
  };
}

// Elapsed milliseconds from the visible transition. Accept only four
// monotone offsets, including in reports from a failed browser process.
export const paintBudgetMs = 300;

export function foregroundPaintMs(value) {
  assert.ok(
    Array.isArray(value) && value.length === 4 &&
      [...value].every((ms, i) => Number.isFinite(ms) && ms >= (i ? value[i - 1] : 0)),
    "Invalid foreground paint measurement",
  );
  return value;
}

export function recordForegroundPaint(value) {
  foregroundPaintMs(value);
  if (!run) return;
  assert.equal(run.report.foregroundPaintMs, undefined, "Duplicate foreground paint");
  run.report.foregroundPaintMs = value;
}

export async function checkRuntime(id, layer, assertion) {
  if (!run) return assertion();
  const row = run.report.cases[id];
  if (row?.[layer] !== "not_run")
    throw Error(`Unexpected PWA assertion: ${id} ${layer}`);
  row[layer] = "running";
  try {
    await assertion();
    row[layer] = "passed";
  } catch (error) {
    row[layer] = "failed";
    throw error;
  }
}

// Keep the first fixture frame only. Playwright messages, user data and full
// paths can occur anywhere in a stack or an assertion error.
export const fixtureFrame =
  /^scripts\/(?:e2e\/pwa-enrollment|validation\/pwa-[a-z-]+)\.mjs:\d+:\d+$/;

export function recordFailure(error, phase) {
  if (!run) return;
  const prefix = new URL("../../", import.meta.url).href;
  const lines = typeof error?.stack === "string" ? error.stack.split("\n") : [];
  const frame = lines
    .filter((line) => /^\s+at /.test(line) && line.includes(prefix))
    .map((line) =>
      line.slice(line.indexOf(prefix) + prefix.length).replace(/\)$/, ""),
    )
    .find((value) => fixtureFrame.test(value));
  run.report.failure ??= { phase, frame: frame ?? null };
}

export function finishReport(complete) {
  if (!run) return;
  const { fd, report } = run;
  run = undefined;
  try {
    const states = Object.values(report.cases).flatMap(Object.values);
    report.outcome =
      !complete || states.includes("failed")
        ? "failed"
        : states.includes("not_run") || states.includes("running")
          ? "incomplete"
          : "completed";
    writeFileSync(fd, JSON.stringify(report, null, 2) + "\n");
  } finally {
    closeSync(fd);
  }
}
