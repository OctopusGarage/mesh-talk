import assert from "node:assert/strict";
import test from "node:test";
import { buildStaticChecks, ciPolicyTest, ciDocsPolicyTest, pendingNodeTests, phasePlan } from "../validation/checks.mjs";
import { executeCheapChecks, executePlan, parseOptions } from "../validation/changed.mjs";

const plan = overrides => ({ files: [], rust: [], frontend: [], node: [], blockers: [], ...overrides });
test("test-only mode remains available and checks are explicitly requested", () => {
  assert.equal(parseOptions([]).checks, false);
  assert.equal(parseOptions(["--checks"]).checks, true);
  assert.equal(parseOptions(["--checks"]).run, false);
  assert.equal(parseOptions(["--managed"]).managed, true);
  assert.equal(parseOptions(["--cheap"]).checks, true);
  assert.equal(parseOptions(["--cheap"]).run, false);
  assert.throws(() => parseOptions(["--cheap", "--run"]), /do not combine/);
});
test("cheap spelling checks preserve changed path arguments and configured exclusions", () => {
  const files = ["src-tauri/examples/bluetooth-radio.swift", "docs/two words.md", "--option.swift", "-", "frontend/src/locales/en.json", "removed.swift", "docs/two words.md"];
  const checks = buildStaticChecks(plan({ files, deleted: ["removed.swift"] }));
  const spelling = checks.find(check => check.name === "spelling");
  assert.deepEqual(spelling?.command, ["typos", "--force-exclude", "--", "./src-tauri/examples/bluetooth-radio.swift", "./docs/two words.md", "./--option.swift", "./-", "./frontend/src/locales/en.json"]);
  assert.equal(spelling.cwd, ".");
  assert(phasePlan(plan({ checks }), "static").checks.includes(spelling));
  assert(!checks.some(check => check.command.includes("--isolated")), "implicit repository spelling configuration remains authoritative");
});
test("spelling configuration changes require the existing full default scan", () => {
  for (const deleted of [[], ["_typos.toml"]]) {
    const checks = buildStaticChecks(plan({ files: ["_typos.toml", "README.md"], deleted }));
    assert.deepEqual(checks.find(check => check.name === "spelling")?.command, ["typos"]);
  }
  assert(!buildStaticChecks(plan({ files: ["removed.swift"], deleted: ["removed.swift"] })).some(check => check.name === "spelling"));
});
test("cheap spelling failure rejects publication before any application suite", async () => {
  const selected = plan({ files: ["src-tauri/examples/bluetooth-radio.swift"], node: ["never-run.test.mjs"] });
  selected.checks = buildStaticChecks(selected);
  const calls = [];
  await assert.rejects(executeCheapChecks(selected, { log() {}, run: async (_program, args) => {
    calls.push(args[1]);
    return args[1] === "spelling" ? { code: 1, output: "spelling failure" } : { code: 0, output: "pass" };
  } }), /spelling failure/);
  assert.deepEqual(calls, ["spelling"]);
});
test("documentation-only checks do not start compilers or browsers", () => {
  const checks = buildStaticChecks(plan({ files: ["docs/ARCHITECTURE.md"] }));
  assert.deepEqual(checks.map(check => check.name), ["spelling"]);
  assert.deepEqual(checks[0].command, ["typos", "--force-exclude", "--", "./docs/ARCHITECTURE.md"]);
});
test("workflow and shell edits add their existing static checks but removed scripts are not executed", () => {
  assert.deepEqual(buildStaticChecks(plan({ files: ["scripts/removed.sh"], deleted: ["scripts/removed.sh"] })), []);
  const checks = buildStaticChecks(plan({ files: [".github/workflows/ci.yml", "scripts/changed.sh"] }));
  assert.deepEqual(checks.map(check => check.name), ["changed-syntax", "spelling", "ci-policy", "ci-docs-policy", "shell-lint"]);
  assert.deepEqual(checks[0].command, ["node", "scripts/validation/syntax.mjs", "--files", ".github/workflows/ci.yml", "scripts/changed.sh"]);
  assert.deepEqual(checks[1].command, ["typos", "--force-exclude", "--", "./.github/workflows/ci.yml", "./scripts/changed.sh"]);
  assert.deepEqual(checks[2].command, ["node", "--test", "scripts/diagnostics/ci-latency.test.mjs"]);
  assert.equal(checks[2].kind, "policy");
  assert.deepEqual(checks[3].command, ["node", "--test", ciDocsPolicyTest]);
  assert.deepEqual(checks[4].command, ["shellcheck", "--severity=warning", "--", "scripts/changed.sh"]);
});
test("ShellCheck follows scripts across directories and includes extensionless hooks", () => {
  const files = ["services/native-post-office/install-post-office-macos.sh", "scripts/e2e/channel-scale-rehearsal.sh", "hooks/pre-commit"];
  const checks = buildStaticChecks(plan({ files: [...files, "removed.sh", "hooks/fixtures/example.txt"], deleted: ["removed.sh"] }));
  assert.deepEqual(checks.find(check => check.name === "shell-lint")?.command, ["shellcheck", "--severity=warning", "--", ...files]);
});
test("cheap workflow policy failures reject publication without admitting application suites", async () => {
  const selected = plan({ files: [".github/workflows/ci.yml"], node: ["never-run.test.mjs"] });
  selected.checks = buildStaticChecks(selected);
  const calls = [];
  await assert.rejects(executeCheapChecks(selected, { log() {}, run: async (_program, args) => {
    calls.push(args[1]);
    return args[1] === "ci-policy" ? { code: 1, output: "stale workflow policy" } : { code: 0, output: "syntax pass" };
  } }), /stale workflow policy/);
  assert.deepEqual(calls, ["changed-syntax", "spelling", "ci-policy"]);
  const removed = buildStaticChecks(plan({ files: [".github/workflows/removed.yml"], deleted: [".github/workflows/removed.yml"] }));
  assert.deepEqual(removed.map(check => check.name), ["ci-policy", "ci-docs-policy"]);
});
test("policy checks execute once while test-only plans retain the same assertions", async () => {
  const selected = plan({ files: [".github/workflows/ci.yml"], node: [ciPolicyTest] });
  assert.deepEqual(pendingNodeTests(selected), [ciPolicyTest]);
  selected.checks = buildStaticChecks(selected);
  assert.deepEqual(pendingNodeTests(selected), []);
  for (const replacement of [
    { name: "ci-policy", kind: "policy", cwd: ".", command: ["node", "--test", ciPolicyTest, "--test-name-pattern=partial"] },
    { name: "ci-policy", kind: "policy", cwd: "frontend", command: ["node", "--test", ciPolicyTest] },
    { name: "ci-policy", kind: "policy", resource: "heavy", cwd: ".", command: ["node", "--test", ciPolicyTest] },
    { name: "ci-policy", cwd: ".", command: ["node", "--test", ciPolicyTest] },
  ]) assert.deepEqual(pendingNodeTests({ ...selected, checks: [replacement] }), [ciPolicyTest], "a name alone cannot remove a test obligation");
  assert.deepEqual(phasePlan(selected, "tests").node, []);
  assert.deepEqual(selected.node, [ciPolicyTest], "selection remains visible in the original plan");
  const calls = [];
  await executePlan(selected, { log() {}, run: async (_program, args) => {
    calls.push(args);
    return { code: 0, output: "policy pass" };
  } });
  assert.deepEqual(calls.map(args => args[1]), ["changed-syntax", "spelling", "ci-policy", "ci-docs-policy"]);
});
test("scope source, composite actions and scope tests run policy locally exactly once", () => {
  for (const file of ["scripts/ci/docs-scope.mjs", "scripts/release/version.mjs", ciDocsPolicyTest, ".github/actions/ci-scope/action.yml"]) {
    const selected = plan({ files: [file], node: [ciPolicyTest, ciDocsPolicyTest] });
    selected.checks = buildStaticChecks(selected);
    assert.ok(selected.checks.some(check => check.name === "ci-docs-policy"));
    assert.deepEqual(pendingNodeTests(selected), []);
    for (const altered of [
      { name: "ci-docs-policy", kind: "policy", cwd: "frontend", command: ["node", "--test", ciDocsPolicyTest] },
      { name: "ci-docs-policy", kind: "policy", cwd: ".", command: ["node", "--test", ciDocsPolicyTest, "--test-name-pattern=partial"] },
      { name: "ci-docs-policy", cwd: ".", command: ["node", "--test", ciDocsPolicyTest] },
    ]) {
      const checks = selected.checks.map(check => check.name === "ci-docs-policy" ? altered : check);
      assert.deepEqual(pendingNodeTests({ ...selected, checks }), [ciDocsPolicyTest]);
    }
  }
});
test("Rust static checks lint actual affected packages with CI target coverage", () => {
  const checks = buildStaticChecks(plan({ rust: [{ package: "mesh-talk-core" }] }));
  assert.deepEqual(checks.map(check => check.name), ["rust-format", "rust-clippy"]);
  assert.deepEqual(checks[1].command, ["cargo", "clippy", "--locked", "-p", "mesh-talk-core", "--all-targets", "--", "-D", "warnings"]);
});
test("desktop checks prepare frontend assets before Tauri compilation", () => {
  const checks = buildStaticChecks(plan({ rust: [{ package: "mesh-talk" }] }));
  assert(checks.findIndex(check => check.name === "frontend-build") < checks.findIndex(check => check.name === "rust-clippy"));
  assert.equal(checks.find(check => check.name === "frontend-build").cwd, "frontend");
  assert.deepEqual(checks.find(check => check.name === "frontend-build").artifacts, ["dist"]);
});

test("build stages forward required output artifacts to the evidence runner", async () => {
  const calls = [];
  await executePlan(plan({ checks: [{ name: "frontend-build", cwd: "frontend", command: ["npm", "run", "build"], inputs: "frontend", artifacts: ["dist"] }] }), {
    run: async (program, args) => { calls.push(args); return { code: 0, output: "built" }; }, log: () => {},
  });
  assert.deepEqual(calls[0].slice(calls[0].indexOf("--artifact"), calls[0].indexOf("--artifact") + 2), ["--artifact", "dist"]);
});
test("frontend validation composes formatting, lint, source/E2E types and production build", () => {
  const checks = buildStaticChecks(plan({ files: ["frontend/src/store/chat.ts"] }));
  assert.deepEqual(checks.map(check => check.name), ["spelling", "frontend-format", "frontend-lint", "frontend-types", "frontend-build"]);
  assert(checks.slice(1).every(check => check.inputs === "frontend" && check.cwd === "frontend"));
  assert(!JSON.stringify(checks).includes("playwright"));
  assert.deepEqual(checks.find(check => check.name === "frontend-format").command, ["npm", "run", "format:check"]);
  assert(!checks.some(check => check.command[0] === "npx"), "cheap checks must not auto-install missing tools");
});
test("static failures stop test compilation and execution", async () => {
  const calls = [];
  await assert.rejects(executePlan(plan({
    checks: [{ name: "frontend-types", cwd: "frontend", command: ["npm", "run", "typecheck"], inputs: "frontend" }],
    rust: [{ package: "core", filters: ["node::"] }],
  }), { run: async (program, args) => { calls.push([program, args]); return { code: 1, output: "type failure" }; }, log: () => {} }), /type failure/);
  assert.equal(calls.length, 1);
  assert(calls[0][1].includes("frontend-types"));
});

test("cheap static feedback runs separately from heavy builds and test execution", async () => {
  const original = plan({ files: ["frontend/src/store/chat.ts"], node: ["scripts/a.test.mjs"] });
  original.checks = buildStaticChecks(original);
  const fast = phasePlan(original, "static");
  const heavy = phasePlan(original, "tests");
  assert.deepEqual(fast.checks.map(check => check.name), ["spelling", "frontend-format", "frontend-lint", "frontend-types"]);
  assert.deepEqual(fast.node, []);
  assert.deepEqual(fast.frontend, []);
  assert.deepEqual(fast.rust, []);
  assert.deepEqual(heavy.checks.map(check => check.name), ["frontend-build"]);
  assert.deepEqual(heavy.node, original.node);
  assert.deepEqual([...fast.checks, ...heavy.checks], original.checks);
  assert.throws(() => phasePlan(original, "unknown"), /phase/);
});


test("retention guard edits run its real subprocess and filesystem regressions before heavy work", () => {
  const checks = buildStaticChecks(plan({ files: ["scripts/build-retention.py"] }));
  assert.deepEqual(checks.map(check => check.command), [["node", "scripts/validation/syntax.mjs", "--files", "scripts/build-retention.py"], ["typos", "--force-exclude", "--", "./scripts/build-retention.py"], ["python3", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_build_retention.py", "-v"]]);
  assert.deepEqual(phasePlan(plan({ checks }), "static").checks, checks);
});

test("metadata diagnostics precede the heavy lease exactly once without entering cheap PR preparation", async () => {
  const file = "scripts/diagnostics/ci-timing-report.test.mjs";
  const other = "scripts/ci/asan-cli.test.mjs";
  const selected = plan({ files: ["frontend/src/a.ts"], node: [file, other] });
  selected.checks = buildStaticChecks(selected);
  assert.deepEqual(phasePlan(selected, "static").node, [file]);
  assert.deepEqual(phasePlan(selected, "tests").node, [other]);
  assert.deepEqual(phasePlan({ ...selected, checks: [] }, "tests").node, selected.node);
  const calls = [];
  await executeCheapChecks(selected, {
    cwd: process.cwd(), log() {},
    run: async (program, args) => { calls.push(args); return { code: 0, output: "" }; },
  });
  assert.ok(calls.length);
  assert.ok(calls.every(args => !args.includes("--test") && !args.includes(file)));
});
