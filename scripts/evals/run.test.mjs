import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import {
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import test from "node:test";
import {
  fixtureFrame,
  foregroundPaintMs,
  initialCases,
  registryDigest,
  runtimeRegistry,
} from "./pwa-runtime.mjs";
import { runProduct } from "./run.mjs";

const registry = runtimeRegistry();
const source = { commit: "a".repeat(40), dirty: false };
const base = { commit: "b".repeat(40), dirty: false };

test("PWA diagnostics accept only known fixture locations with line and column", () => {
  assert.match("scripts/e2e/pwa-enrollment.mjs:12:8", fixtureFrame);
  assert.match("scripts/validation/pwa-capture.mjs:5:2", fixtureFrame);
  assert.doesNotMatch("scripts/e2e/other.mjs:12:8", fixtureFrame);
  assert.doesNotMatch("/private/scripts/e2e/pwa-enrollment.mjs:12:8", fixtureFrame);
});

function report(engine, stamp) {
  const profile = {
    engine,
    office: true,
    nativeOffice: true,
    gatewayOutage: "offline",
  };
  const cases = initialCases(registry, profile);
  for (const row of Object.values(cases)) {
    for (const key of Object.keys(row))
      if (row[key] === "not_run") row[key] = "passed";
  }
  return {
    ...profile,
    source: stamp,
    version: 2,
    cases,
    registry: registryDigest(registry),
    runId: randomUUID(),
    settingsDigest: "f".repeat(64),
    outcome: "completed",
  };
}

function fixture(t, mutate = () => ({})) {
  const dir = mkdtempSync(join(tmpdir(), "mesh-evals-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const out = join(dir, "out");
  const baseline = join(dir, "baseline");
  mkdirSync(baseline);
  for (const engine of ["chromium", "webkit"]) {
    writeFileSync(
      join(baseline, engine + ".json"),
      JSON.stringify(report(engine, base)),
    );
  }
  const calls = [];
  const deps = {
    log: () => {},
    source: () => source,
    native: async () => {
      calls.push("native");
      return { source, passed: [{ id: "fixture" }] };
    },
    run: async (program, args, { env }) => {
      assert.equal(program, process.execPath);
      assert.deepEqual(args, ["scripts/e2e/pwa-enrollment.mjs"]);
      assert.equal(env.PWA_TEST_OFFICE, "1");
      assert.equal(env.PWA_TEST_NATIVE_OFFICE, "1");
      assert.equal(env.AI_EVAL_COMMAND, undefined);
      const engine = env.PWA_TEST_BROWSER_CHANNEL ?? "chromium";
      calls.push(engine);
      const row = report(engine, source);
      const result = mutate(row, env);
      if (!result.missing)
        writeFileSync(env.PWA_RUNTIME_REPORT, JSON.stringify(row));
      return { code: 0, ...result };
    },
  };
  return {
    baseline,
    out,
    deps,
    calls,
    execute: (options = {}) => runProduct({ out, baseline, ...options }, deps),
  };
}

test("two engines and native checks use fresh output and report clean revision changes", async (t) => {
  const f = fixture(t, (_, env) => {
    writeFileSync(env.PWA_A11Y_REPORT, '{"violations":[],"incomplete":[{}]}\n');
    return {
      stdout:
        'Lab launch and controls browser {"event":157,"other":"private-canary"}\n',
    };
  });
  const result = await f.execute({ capture: true, baselineSha: base.commit });
  assert.equal(result.passed, true);
  assert.equal(result.browsers.chromium.comparison.status, "compared");
  assert.equal(result.browsers.webkit.review.counts.skipped, 2);
  assert.equal(result.browsers.webkit.audit.needsReview, 1);
  assert.deepEqual(result.browsers.chromium.interactionMs, { browser: 157 });
  assert.doesNotMatch(
    readFileSync(join(f.out, "summary.json"), "utf8"),
    /private-canary/,
  );
  await assert.rejects(f.execute(), { code: "EEXIST" });
  assert.deepEqual(f.calls, ["chromium", "webkit", "native"]);
});

test("a real failure and lost evidence remain visible when later probes pass", async (t) => {
  const f = fixture(t, (row) => {
    if (row.engine === "webkit") return {};
    row.outcome = "failed";
    row.cases["MT-PWA-018"].backend_runtime = "failed";
    row.cases["MT-PWA-023"].browser_runtime = "not_run";
    return { code: 1 };
  });
  const result = await f.execute();
  assert.equal(result.passed, false);
  assert.deepEqual(f.calls, ["chromium", "webkit", "native"]);
  assert.deepEqual(result.browsers.chromium.comparison.regressions, [
    "MT-PWA-018.backend_runtime",
  ]);
  assert.deepEqual(result.browsers.chromium.comparison.lostEvidence, [
    "MT-PWA-023.browser_runtime",
  ]);
  assert.match(
    readFileSync(join(f.out, "summary.md"), "utf8"),
    /duplicate-after-reconnect/,
  );
});

test("no baseline, repeats and mismatched settings cannot claim a cross-version comparison", async (t) => {
  const first = await fixture(t).execute({ baseline: undefined });
  assert.equal(first.browsers.chromium.comparison.status, "missing");
  assert.equal(first.passed, true);
  const repeat = await fixture(t, (row) => {
    row.settingsDigest = "d".repeat(64);
    return {};
  }).execute();
  assert.deepEqual(repeat.browsers.webkit.comparison, {
    status: "incompatible",
  });
  const f = fixture(t);
  writeFileSync(
    join(f.baseline, "chromium.json"),
    JSON.stringify(report("chromium", source)),
  );
  assert.equal(
    (await f.execute()).browsers.chromium.comparison.status,
    "diagnostic",
  );
});

test("pinned baseline and candidate stamps must match, even when all assertions pass", async (t) => {
  const mismatch = await fixture(t).execute({ baselineSha: source.commit });
  assert.equal(mismatch.passed, false);
  assert.equal(mismatch.browsers.chromium.comparison.status, "invalid");
  const f = fixture(t);
  f.deps.source = () => (f.calls.length ? base : source);
  assert.equal((await f.execute()).passed, false);
});

test("a supplied but interrupted baseline fails without erasing the other evidence", async (t) => {
  const f = fixture(t);
  writeFileSync(join(f.baseline, "chromium.json"), "{");
  const summary = await f.execute();
  assert.equal(summary.passed, false);
  assert.equal(summary.browsers.chromium.comparison.status, "invalid");
  assert.equal(summary.browsers.chromium.outcome, "completed");
  assert.equal(summary.browsers.webkit.comparison.status, "compared");
  assert.equal(summary.native.passed.length, 1);
});

test("a missing report, nonzero exit and a failed native probe each fail independently", async (t) => {
  for (const result of [{ missing: true }, { code: 1 }, { timedOut: true }]) {
    const f = fixture(t, () => result);
    assert.equal((await f.execute()).passed, false);
  }
  const f = fixture(t);
  f.deps.native = async () => ({ source, outcome: "failed" });
  assert.equal((await f.execute()).passed, false);
});

test("cancellation or unverified cleanup stops later fixtures", async (t) => {
  for (const result of [{ cancelled: true }, { cleanupUnverified: true }]) {
    const f = fixture(t, () => result);
    const summary = await f.execute();
    assert.deepEqual(f.calls, ["chromium"]);
    assert.equal(summary.passed, false);
    assert.equal(summary.browsers.webkit.outcome, "not_run");
    assert.equal(summary.native.outcome, "not_run");
  }
});

test("foreground paint keeps both frames, the layout check and the strict budget", async () => {
  const { verifyForegroundPaint } = await import("../validation/pwa-shell.mjs");
  async function sample(total, { hidden = false, missing = false, refresh = true } = {}) {
    const events = [];
    const ticks = [100, 105, 122, 139, 100 + total];
    const document = Object.create({ hidden });
    document.dispatchEvent = (event) => events.push([event.type, document.hidden]);
    document.getElementById = (id) => id === "refresh"
      ? { disabled: refresh }
      : { getClientRects: () => missing ? [] : [{}] };
    const page = {
      evaluate: (probe) => probe({
        document, Event,
        performance: { now: () => ticks.shift() },
        requestAnimationFrame: (callback) => queueMicrotask(callback),
      }),
    };
    const timing = await verifyForegroundPaint(page);
    assert.deepEqual(events, [["visibilitychange", true], ["visibilitychange", false]]);
    assert.equal(Object.hasOwn(document, "hidden"), false);
    assert.deepEqual(ticks, []);
    return timing;
  }
  assert.deepEqual(await sample(299.5), [5, 22, 39, 299.5]);
  assert.throws(() => foregroundPaintMs(Array(4)), /measurement/);
  await assert.rejects(sample(300), /300 ms/);
  await assert.rejects(sample(51, { hidden: true }), /foreground/);
  await assert.rejects(sample(51, { missing: true }), /Composer/);
  await assert.rejects(sample(51, { refresh: false }), /refresh/);
});

test("a slow foreground paint survives failure without exporting fixture text", async (t) => {
  const f = fixture(t, (row) => {
    if (row.engine === "chromium") return {};
    row.outcome = "failed";
    row.foregroundPaintMs = [4, 305, 320, 320.5];
    row.failure = { phase: "enrollment", frame: "scripts/validation/pwa-shell.mjs:8:2" };
    return { code: 1, stdout: "sensitive-canary" };
  });
  const result = await f.execute();
  assert.equal(result.passed, false);
  const summary = readFileSync(join(f.out, "summary.md"), "utf8");
  assert.match(summary, /webkit foreground.*4.*305.*320.*320\.5 ms/);
  assert.doesNotMatch(summary, /sensitive-canary/);
  for (const value of [[0, 1, 2, 300], [0, 8, 3, 4], [0, 1, "sensitive-canary", 3], [1, 2, 3], null]) {
    const invalid = fixture(t, (row) => {
      row.foregroundPaintMs = value;
      return {};
    });
    assert.equal((await invalid.execute()).passed, false);
    assert.doesNotMatch(readFileSync(join(invalid.out, "summary.json"), "utf8"), /sensitive-canary/);
  }
});
