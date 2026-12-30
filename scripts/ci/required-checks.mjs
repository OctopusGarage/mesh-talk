// Direct execution checks shared by release acceptance and the one-time protection
// migration. PR-only and main-only policies deliberately remain separate.
import assert from "node:assert/strict";

import { windowsPartitions as nativePartitions } from "./windows-coverage.mjs";

const windowsPartitions = nativePartitions.map(shard => `windows / Windows workspace tests (${shard}/${nativePartitions.length})`);
const windows = ["windows / Windows workspace build", ...windowsPartitions];
const workspace = [...["ubuntu-latest", "macos-latest"].map(os => `checks (${os})`), ...windows];
const HEALTH_LANES = Object.freeze({
  "ubuntu-latest": "portable-a",
});
const BACKEND_LANES = Object.freeze({
  "windows-2022": "backend-a",
  "macos-26-intel": "backend-b",
});
const NATIVE_LANES = Object.freeze({
  "ubuntu-24.04": "native-a",
  "windows-2022": "native-b",
  "macos-latest": "native-c",
});
const portableHealthName = lane => `health / Portable checks (${lane})`;
const backendCoreName = lane => `Backend core (${lane})`;
const nativeUiName = lane => `native-core / Native UI checks (${lane})`;
const healthPortable = Object.freeze(Object.values(HEALTH_LANES).map(portableHealthName));
const health = ["health / Source and supply-chain checks", ...healthPortable];
export const uiPrerequisites = Object.freeze(["scope", ...health, "Frontend unit coverage"]);
const backend = Object.freeze(Object.values(BACKEND_LANES).map(backendCoreName));
const native = Object.values(NATIVE_LANES).map(nativeUiName);

// Top-level workflow ownership: reusable jobs belong to their caller's suite.
export const releaseSourceWorkflows = Object.freeze({
  ...Object.fromEntries(workspace.map(name => [name, ".github/workflows/ci.yml"])),
  scan: ".github/workflows/gitleaks.yml",
  ...Object.fromEntries(["rust", "actions", "javascript-typescript"].map(language => [`Analyze (${language})`, ".github/workflows/codeql.yml"])),
});

export const releaseSourceChecks = Object.freeze(Object.keys(releaseSourceWorkflows));

export function pendingSuccessfulChecks(
  checks,
  names,
  appSlug = "github-actions",
  { allowUnsuccessful = false } = {},
) {
  assert.ok(Array.isArray(checks), "source checks must be an array");
  return names.filter(name => {
    const latest = checks.filter(check => check.name === name && check.app?.slug === appSlug).sort((a, b) => b.id - a.id)[0];
    if (!latest || latest.status !== "completed") return true;
    if (latest.conclusion === "success") return false;
    if (allowUnsuccessful) return true;
    assert.equal(latest.conclusion, "success", `required source check not successful: ${name}`);
    return false;
  });
}

export function requireSuccessfulChecks(checks, names, appSlug) {
  const pending = pendingSuccessfulChecks(checks, names, appSlug);
  assert.equal(pending.length, 0, `required source check not successful: ${pending.join(", ")}`);
}

const replacements = new Map([
  ["verify", workspace],
  ["checks (windows-latest)", windows],
  ...[1, 2].map(shard => [`windows / Windows workspace tests (${shard}/2)`, windowsPartitions]),
  ...[1, 2, 3, 4].map(shard => [`windows / Windows workspace tests (${shard}/4)`, windowsPartitions]),
  ["health / Portable checks (ubuntu-latest)", [portableHealthName(HEALTH_LANES["ubuntu-latest"])]],
  ["Backend core (windows-2022)", [backendCoreName(BACKEND_LANES["windows-2022"])]],
  ["Backend core (macos-latest)", [backendCoreName(BACKEND_LANES["macos-26-intel"])]],
  ["Backend core (macos-26-intel)", [backendCoreName(BACKEND_LANES["macos-26-intel"])]],
  ["Backend core (macos-26-intel via ubuntu-latest)", [backendCoreName(BACKEND_LANES["macos-26-intel"])]],
  ["native-core / Real native UI (ubuntu-24.04)", [nativeUiName(NATIVE_LANES["ubuntu-24.04"])]],
  ["native-core / Native UI checks (ubuntu-24.04)", [nativeUiName(NATIVE_LANES["ubuntu-24.04"])]],
  ["native-core / Real native UI (windows-2022)", [nativeUiName(NATIVE_LANES["windows-2022"])]],
  ["native-core / Native UI checks (windows-2022)", [nativeUiName(NATIVE_LANES["windows-2022"])]],
  ["native-core / Real native UI (macos-latest)", [nativeUiName(NATIVE_LANES["macos-latest"])]],
  ["native-core / Real native UI (macos-latest via ubuntu-24.04)", [nativeUiName(NATIVE_LANES["macos-latest"])]],
  ["native-core / Native UI checks (macos-latest via ubuntu-24.04)", [nativeUiName(NATIVE_LANES["macos-latest"])]],
  ["Backend core (ubuntu-24.04)", ["checks (ubuntu-latest)"]],
  ["Multi-process E2E", ["checks (ubuntu-latest)", ...backend, ...native]],
  ...["ubuntu-latest", "macos-latest", "windows-latest"].map(os => [`Code Quality and Health Check (${os})`, health]),
  ...["ubuntu-24.04", "windows-2022", "macos-latest"].map(os => [`native-core / Runner multicast diagnostic (${os})`, [nativeUiName(NATIVE_LANES[os])]]),
  ...["ubuntu-24.04", "windows-2022", "macos-latest"].map(os => [`Portable UI (${os}, chromium)`, ["Chromium portable evidence"]]),
]);

export function migrateRequiredChecks(current) {
  assert.equal(typeof current.strict, "boolean", "protection strictness is required");
  assert.ok(Array.isArray(current.checks) && current.checks.length, "app-bound required checks are required");
  const migrated = new Map();
  for (const check of current.checks) {
    assert.ok(typeof check.context === "string" && Number.isInteger(check.app_id), "invalid required check app binding");
    for (const context of replacements.get(check.context) ?? [check.context]) {
      const prior = migrated.get(context);
      assert.ok(!prior || prior.app_id === check.app_id, `conflicting check app binding: ${context}`);
      migrated.set(context, { context, app_id: check.app_id });
    }
  }
  return { strict: current.strict, checks: [...migrated.values()].sort((a, b) => a.context.localeCompare(b.context, "en")) };
}

export function requireProtectionEvidence(policy, checks) {
  for (const { context, app_id: appId } of policy.checks) {
    const latest = checks.filter(check => check.name === context && check.app?.id === appId).sort((a, b) => b.id - a.id)[0];
    assert.ok(latest?.status === "completed" && latest.conclusion === "success", `required replacement check has no successful current-source app-bound evidence: ${context}`);
  }
}

// Read-only rollout audit. A green PR or a successful run on a similarly
// named push cannot establish that an integration reported on a merge group.
export function requireMergeGroupEvidence({ head, policy, runs, checks }) {
  assert.match(head, /^[a-f0-9]{40}$/u);
  assert.equal(policy.strict, true, "keep strict main protection during qualification");
  const owners = {
    ...releaseSourceWorkflows,
    ...Object.fromEntries([...backend, ...native].map(name => [name, ".github/workflows/e2e-backend.yml"])),
    ...Object.fromEntries([...health, "Full Linux UI regression", "Playwright UI E2E",
      "Chromium portable evidence", "WebKit portable evidence"].map(name => [name, ".github/workflows/e2e-ui.yml"])),
    "ASan + LeakSanitizer (core)": ".github/workflows/sanitizers.yml",
    mutants: ".github/workflows/mutants.yml",
    review: ".github/workflows/dependency-review.yml",
  };
  const bound = new Map(policy.checks.map(({ context, app_id }) => [context, app_id]));
  assert.equal(bound.size, policy.checks.length, "ambiguous protection");
  for (const name of Object.keys(owners)) assert.equal(bound.get(name), 15368, name);
  assert.equal(bound.get("codecov/patch"), 254, "Codecov app required");
  assert.equal(bound.get("CodeQL"), 57789, "CodeQL app required");
  const suites = new Map();
  const refs = new Set();
  for (const path of new Set(Object.values(owners))) {
    const run = runs.filter(item => item.path === path && item.head_sha === head && item.event === "merge_group")
      .sort((a, b) => b.id - a.id)[0];
    assert.ok(run?.head_branch?.startsWith("gh-readonly-queue/main/") && run.status === "completed" &&
      run.conclusion === "success" && Number.isSafeInteger(run.check_suite_id), "missing successful main queue run for " + path);
    suites.set(path, run.check_suite_id);
    refs.add(run.head_branch);
  }
  assert.equal(refs.size, 1, "queue workflow refs disagree");
  const current = checks.filter(check => check.head_sha === head);
  requireProtectionEvidence(policy, current);
  for (const [name, path] of Object.entries(owners)) {
    const latest = current.filter(check => check.name === name && check.app?.id === bound.get(name))
      .sort((a, b) => b.id - a.id)[0];
    assert.equal(latest.check_suite?.id, suites.get(path), "wrong queue suite for " + name);
  }
  return [...refs][0];
}
