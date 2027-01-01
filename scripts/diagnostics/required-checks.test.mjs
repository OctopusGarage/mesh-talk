import assert from "node:assert/strict";
import test from "node:test";
const nativeWindowsChecks = [1, 2, 3, 4, 5, 6, 7, 8].map(shard => `windows / Windows workspace tests (${shard}/8)`);

import { migrateRequiredChecks, requireSuccessfulChecks, releaseSourceChecks, releaseSourceWorkflows } from "../ci/required-checks.mjs";

test("gate migration preserves strictness, app binding and unrelated protection", () => {
  const current = { strict: true, checks: [
    { context: "verify", app_id: 15368 },
    { context: "Code Quality and Health Check (windows-latest)", app_id: 15368 },
    { context: "codecov/patch", app_id: 254 },
    { context: "review", app_id: 42 },
  ] };
  const next = migrateRequiredChecks(current);
  assert.equal(next.strict, true);
  assert.deepEqual(next.checks.find(x => x.context === "codecov/patch"), current.checks[2]);
  assert.deepEqual(next.checks.find(x => x.context === "review"), current.checks[3]);
  for (const name of ["checks (ubuntu-latest)", "checks (macos-latest)", "windows / Windows workspace build", ...nativeWindowsChecks, "health / Source and supply-chain checks", "health / Portable checks (portable-a)"]) {
    assert.deepEqual(next.checks.find(x => x.context === name), { context: name, app_id: 15368 });
  }
  assert.ok(!next.checks.some(x => x.context === "verify"));
  assert.deepEqual(migrateRequiredChecks(next), next);
  assert.throws(() => migrateRequiredChecks({ strict: true, checks: [current.checks[0], { context: "checks (ubuntu-latest)", app_id: 666 }] }), /app/);
});

test("direct release acceptance rejects every missing, skipped, failed or spoofed source check", () => {
  const checks = releaseSourceChecks.map((name, id) => ({ name, id, app: { slug: "github-actions" }, status: "completed", conclusion: "success" }));
  requireSuccessfulChecks(checks, releaseSourceChecks);
  for (const name of releaseSourceChecks) assert.throws(() => requireSuccessfulChecks(checks.filter(x => x.name !== name), releaseSourceChecks), /check/);
  for (const conclusion of ["failure", "skipped", "neutral", "cancelled", null]) assert.throws(() => requireSuccessfulChecks([{ ...checks[0], id: 999, conclusion }, ...checks], releaseSourceChecks), /check/);
  assert.throws(() => requireSuccessfulChecks([{ ...checks[0], app: { slug: "other" } }, ...checks.slice(1)], releaseSourceChecks), /check/);
  assert.ok(!releaseSourceChecks.includes("verify"));
  for (const name of ["windows / Windows workspace build", ...nativeWindowsChecks]) assert.ok(releaseSourceChecks.includes(name));
  assert.ok(!releaseSourceChecks.includes("native-core / Native UI checks (native-b)"));
});

test("protection migration requires current-source successful checks from their bound app", async () => {
  const { requireProtectionEvidence } = await import("../ci/required-checks.mjs");
  const policy = { checks: [{ context: "native", app_id: 15368 }, { context: "codecov/patch", app_id: 254 }] };
  const checks = policy.checks.map((entry, id) => ({ name: entry.context, app: { id: entry.app_id }, id, status: "completed", conclusion: "success" }));
  requireProtectionEvidence(policy, checks);
  for (const alter of [c => c.pop(), c => { c[0].status = "queued"; }, c => { c[0].conclusion = "skipped"; }, c => { c[1].app.id = 15368; }, c => c.push({ ...c[0], id: 99, conclusion: "failure" })]) {
    const bad = structuredClone(checks); alter(bad);
    assert.throws(() => requireProtectionEvidence(policy, bad), /check/);
  }
});

test("migrating the backend aggregate alone preserves Linux execution acceptance", () => {
  const next = migrateRequiredChecks({ strict: true, checks: [{ context: "Multi-process E2E", app_id: 15368 }] });
  assert.ok(next.checks.some(check => check.context === "checks (ubuntu-latest)"));
  assert.equal(next.checks.length, 6);
});

test("the former Windows matrix check requires build and every executable archive partition", () => {
  const policy = migrateRequiredChecks({ strict: true, checks: [{ context: "checks (windows-latest)", app_id: 15368 }] });
  assert.deepEqual(policy.checks.map(check => check.context), ["windows / Windows workspace build", ...nativeWindowsChecks]);
  assert.ok(policy.checks.every(check => check.app_id === 15368));
});

test("Mac capacity allocation migrates Intel work while preserving ARM acceptance", () => {
  const oldNames = ["Backend core (macos-latest)", "native-core / Real native UI (macos-latest)"];
  const armNames = ["checks (macos-latest)"];
  const migrated = new Map([
    ["Backend core (macos-latest)", "Backend core (backend-b)"],
    ["native-core / Real native UI (macos-latest)", "native-core / Native UI checks (native-c)"],
  ]);
  const policy = migrateRequiredChecks({ strict: true, checks: [...oldNames, ...armNames, "WebKit portable evidence"].map(context => ({ context, app_id: 15368 })) });
  const names = policy.checks.map(check => check.context);
  for (const name of oldNames) {
    assert.ok(!names.includes(name));
    assert.ok(names.includes(migrated.get(name)));
  }
  for (const name of armNames) assert.ok(names.includes(name));
  assert.ok(names.includes("WebKit portable evidence"));
  assert.deepEqual(migrateRequiredChecks(policy), policy);
});


test("release preflight consumes only the workspace and security suites on main", () => {
  assert.deepEqual(new Set(Object.values(releaseSourceWorkflows)), new Set([
    ".github/workflows/ci.yml", ".github/workflows/gitleaks.yml", ".github/workflows/codeql.yml",
  ]));
  for (const name of ["scan", "Analyze (actions)", "Analyze (rust)", "Analyze (javascript-typescript)",
    "checks (ubuntu-latest)", "checks (macos-latest)", "windows / Windows workspace build", ...nativeWindowsChecks]) {
    assert.ok(releaseSourceChecks.includes(name), name);
  }
});

test("two-shard protection migrates to all eight app-bound checks without relaxing other gates", () => {
  const current = { strict: true, checks: [
    { context: "windows / Windows workspace build", app_id: 15368 },
    { context: "windows / Windows workspace tests (1/2)", app_id: 15368 },
    { context: "windows / Windows workspace tests (2/2)", app_id: 15368 },
    { context: "codecov/patch", app_id: 254 },
  ] };
  const next = migrateRequiredChecks(current);
  assert.equal(next.strict, true);
  for (const name of nativeWindowsChecks) assert.deepEqual(next.checks.find(check => check.context === name), { context: name, app_id: 15368 });
  assert.ok(next.checks.some(check => check.context === "windows / Windows workspace build"));
  assert.deepEqual(next.checks.find(check => check.context === "codecov/patch"), current.checks[3]);
  assert.ok(!next.checks.some(check => /\([12]\/2\)/u.test(check.context)));
  assert.deepEqual(migrateRequiredChecks(next), next);
  assert.throws(() => migrateRequiredChecks({ ...current, checks: [...current.checks, { context: "windows / Windows workspace tests (3/4)", app_id: 999 }] }), /app/);
});

test("four oversized Windows checks migrate only to eight directly app-bound native checks", async () => {
  const { requireProtectionEvidence } = await import("../ci/required-checks.mjs");
  const current = { strict: true, checks: [...[1, 2, 3, 4].map(shard => ({ context: `windows / Windows workspace tests (${shard}/4)`, app_id: 15368 })), { context: "review", app_id: 42 }] };
  const next = migrateRequiredChecks(current);
  assert.equal(next.strict, true);
  assert.deepEqual(next.checks.filter(check => check.context !== "review"), nativeWindowsChecks.map(context => ({ context, app_id: 15368 })));
  assert.deepEqual(next.checks.find(check => check.context === "review"), { context: "review", app_id: 42 });
  assert.deepEqual(migrateRequiredChecks(next), next);
  const checks = next.checks.map((entry, id) => ({ name: entry.context, app: { id: entry.app_id }, id, status: "completed", conclusion: "success" }));
  requireProtectionEvidence(next, checks);
  for (const name of nativeWindowsChecks) assert.throws(() => requireProtectionEvidence(next, checks.filter(check => check.name !== name)), /successful current-source app-bound evidence/);
});


test("every unchanged release check has one authoritative top-level workflow owner", () => {
  assert.deepEqual(Object.keys(releaseSourceWorkflows).sort(), [...releaseSourceChecks].sort());
  assert.equal(releaseSourceWorkflows["windows / Windows workspace build"], ".github/workflows/ci.yml");
  assert.equal(releaseSourceWorkflows.scan, ".github/workflows/gitleaks.yml");
  assert.equal(releaseSourceWorkflows["Analyze (rust)"], ".github/workflows/codeql.yml");
});

test("queue qualification needs the protected apps and successful queue suites at one SHA", async () => {
  const { requireMergeGroupEvidence } = await import("../ci/required-checks.mjs");
  const head = "a".repeat(40);
  const names = [
    ...releaseSourceChecks, "ASan + LeakSanitizer (core)", "Full Linux UI regression",
    "Playwright UI E2E", "Chromium portable evidence", "WebKit portable evidence", "mutants", "review",
    "health / Source and supply-chain checks", "health / Portable checks (portable-a)",
    "Backend core (backend-a)", "Backend core (backend-b)",
    ...["native-a", "native-b", "native-c"].map(lane => "native-core / Native UI checks (" + lane + ")"),
  ];
  const policy = { strict: true, checks: [
    ...names.map(context => ({ context, app_id: 15368 })),
    { context: "codecov/patch", app_id: 254 }, { context: "CodeQL", app_id: 57789 },
  ] };
  assert.equal(policy.checks.length, 31);
  const checks = policy.checks.map(({ context, app_id }, i) => ({
    head_sha: head, id: i + 1, name: context, app: { id: app_id }, status: "completed", conclusion: "success",
    check_suite: { id: /^checks |^windows /u.test(context) ? 1
      : /^(Backend core|native-core)/u.test(context) ? 2
      : /^Analyze /u.test(context) ? 4
      : ({ review: 5, scan: 6, mutants: 7, "ASan + LeakSanitizer (core)": 8 })[context] ?? 3 },
  }));
  const runs = ["ci", "e2e-backend", "e2e-ui", "codeql", "dependency-review", "gitleaks", "mutants", "sanitizers"]
    .map((workflow, i) => ({ id: i + 1, check_suite_id: i + 1, event: "merge_group", head_sha: head, head_branch: "gh-readonly-queue/main/pr-3",
      path: ".github/workflows/" + workflow + ".yml", status: "completed", conclusion: "success" }));
  const verify = overrides => requireMergeGroupEvidence({ head, policy, runs, checks, ...overrides });
  verify({});
  for (const bad of [
    { ...policy, strict: false }, { ...policy, checks: policy.checks.slice(1) },
    { ...policy, checks: [...policy.checks, { context: "new gate", app_id: 15368 }] },
    { ...policy, checks: policy.checks.map(entry => ({ ...entry, app_id: 15368 })) },
  ]) assert.throws(() => verify({ policy: bad }));
  for (const delta of [{ event: "pull_request" }, { check_suite_id: 202 }, { head_sha: "b".repeat(40) }, { head_branch: "main" },
    { status: "in_progress" }, { conclusion: "cancelled" }, { path: "unknown" }])
    assert.throws(() => verify({ runs: [{ ...runs[0], ...delta }, ...runs.slice(1)] }));
  assert.throws(() => verify({ runs: [...runs, { ...runs[0], id: 100, conclusion: "failure" }] }));
  for (const patch of [{ status: "in_progress" }, { conclusion: "skipped" }, { conclusion: "neutral" },
    { conclusion: "failure" }, { head_sha: "b".repeat(40) }, { app: { id: 15368 } }])
    assert.throws(() => verify({ checks: [...checks.slice(0, -1), { ...checks.at(-1), ...patch }] }));
  assert.throws(() => verify({ checks: [...checks, { ...checks.at(-2), id: 101, conclusion: "failure" }] }));
  assert.throws(() => verify({ runs: [{ ...runs[0], head_branch: "gh-readonly-queue/main/pr-4" }, ...runs.slice(1)] }));

  const { verifyLiveGroup } = await import("../ci/verify-merge-group.mjs");
  const main = "b".repeat(40), next = "c".repeat(40), replacement = "d".repeat(40);
  const replay = (sha, { branch = "pr-3", tip = sha, base = main, lateBase = base,
    lateTip = tip, conclusion = "success", gate = true, included = base, latePolicy = policy } = {}) => {
    const ref = "gh-readonly-queue/main/" + branch;
    let mainReads = 0, groupReads = 0, policyReads = 0;
    const group = runs.map(row => ({ ...row, head_branch: ref, head_sha: sha, conclusion }));
    const statuses = checks.map(row => ({ ...row, head_sha: sha }));
    if (!gate) statuses.pop();
    return verifyLiveGroup(sha, endpoint => {
      if (endpoint === "branches/main/protection/required_status_checks") return ++policyReads === 1 ? policy : latePolicy;
      if (endpoint === "git/ref/heads/main") return { object: { sha: ++mainReads === 1 ? base : lateBase } };
      if (endpoint === "git/ref/heads/" + ref) return { object: { sha: ++groupReads === 1 ? tip : lateTip } };
      if (endpoint === "compare/" + base + "..." + sha + "?per_page=1")
        return { status: "ahead", merge_base_commit: { sha: included } };
      if (endpoint.startsWith("actions/runs?event=merge_group&head_sha=" + sha + "&"))
        return { total_count: group.length, workflow_runs: group };
      if (endpoint.startsWith("commits/" + sha + "/check-runs?filter=latest&"))
        return { total_count: statuses.length, check_runs: statuses };
      throw Error("unexpected read " + endpoint);
    });
  };
  assert.equal(replay(head), 31);
  assert.equal(replay(next, { branch: "pr-4" }), 31);
  for (const change of [{ conclusion: "failure" }, { conclusion: "cancelled" }, { gate: false },
    { tip: replacement }, { lateTip: replacement }, { lateBase: replacement }, { included: next },
    { latePolicy: { ...policy, strict: false } }]) assert.throws(() => replay(head, change));
  // A failed front entry invalidates the second speculative revision. Only
  // the fresh group on the new main can qualify after re-enqueueing.
  assert.throws(() => replay(next, { branch: "pr-4", tip: replacement }));
  assert.equal(replay(replacement, { branch: "pr-4", base: next }), 31);
});
