import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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
  assert.ok(releaseSourceChecks.includes("native-core / Native UI checks (native-b)"));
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
  for (const name of ["health / Portable checks (portable-a)", "Backend core (backend-b)", "native-core / Native UI checks (native-c)", ...armNames]) assert.ok(releaseSourceChecks.includes(name));
  assert.deepEqual(migrateRequiredChecks(policy), policy);
});


test("release acceptance retains sanitizer and mutation checks required on main", async () => {
  const { requireSourceChecks } = await import("../release/check-source-checks.mjs");
  const names = ["ASan + LeakSanitizer (core)", "mutants"];
  const paths = [...new Set(Object.values(releaseSourceWorkflows))];
  const provenance = { repo: "owner/repo", sha: "a".repeat(40), runs: paths.map((path, i) => ({ path, id: i + 1, run_attempt: 1, check_suite_id: i + 1, repository: { full_name: "owner/repo" }, head_repository: { full_name: "owner/repo" }, head_sha: "a".repeat(40), head_branch: "main", event: "push", status: "completed", conclusion: "success" })) };
  const complete = [...new Set([...releaseSourceChecks, ...names])].map((name, id) => ({ name, id: id + 1, check_suite: { id: paths.indexOf(releaseSourceWorkflows[name]) + 1 }, app: { slug: "github-actions" }, status: "completed", conclusion: "success" }));
  requireSourceChecks(complete, [], provenance);
  for (const name of names) {
    assert.throws(() => requireSourceChecks(complete.filter(check => check.name !== name), [], provenance), /check/, `${name}: absent`);
    for (const change of [{ status: "queued", conclusion: null }, { status: "in_progress", conclusion: null }, { conclusion: "failure" }, { conclusion: "cancelled" }]) {
      assert.throws(() => requireSourceChecks([...complete, { ...complete.find(check => check.name === name), id: 999, ...change }], [], provenance), /check/, `${name}: ${JSON.stringify(change)}`);
    }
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
  assert.equal(releaseSourceWorkflows["health / Portable checks (portable-a)"], ".github/workflows/e2e-ui.yml");
  assert.equal(releaseSourceWorkflows["native-core / Native UI checks (native-b)"], ".github/workflows/e2e-backend.yml");
});

test("each release evidence owner runs on every main push", () => {
  for (const path of new Set(Object.values(releaseSourceWorkflows))) {
    const workflow = readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
    const push = workflow.match(/^  push:\n((?:    [^\n]+\n)+)/mu)?.[1] ?? "";
    const branches = push.match(/^    branches: \[(.+)\]$/mu)?.[1].split(",").map(name => name.trim());
    assert.ok(branches?.includes("main"), `${path} must produce trusted main push evidence`);
    assert.doesNotMatch(push, /(?:paths|paths-ignore|branches-ignore):/u, path);
  }
});
