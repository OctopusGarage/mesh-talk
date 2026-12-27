import { syntaxKind } from "./syntax.mjs";
export const ciPolicyTest = "scripts/diagnostics/ci-latency.test.mjs";
export const ciDocsPolicyTest = "scripts/diagnostics/ci-docs-scope.test.mjs";
const policyTests = new Map([["ci-policy", ciPolicyTest], ["ci-docs-policy", ciDocsPolicyTest]]);

/** Policy checks supply these same files; test-only plans retain their assertions. */
export function pendingNodeTests(plan) {
  const supplied = new Set([...policyTests.values()].filter(file =>
    plan.checks?.some(check => check.kind === "policy" && check.resource !== "heavy" && check.cwd === "." &&
      JSON.stringify(check.command) === JSON.stringify(["node", "--test", file]))));
  return (plan.node ?? []).filter(file => !supplied.has(file));
}
/** Static obligations for a development plan; browser/native proof stays explicit. */
export function buildStaticChecks(plan) {
  const checks = [];
  const add = (name, command, cwd = ".", inputs) => checks.push({ name, command, cwd, ...(inputs ? { inputs } : {}) });
  const packages = [...new Set(plan.rust.map(item => item.package))].sort();
  const syntax = plan.files.filter(file => !plan.deleted?.includes(file) && syntaxKind(file));
  if (syntax.length) add("changed-syntax", ["node", "scripts/validation/syntax.mjs", "--files", ...syntax]);
  const spellingFiles = [...new Set(plan.files.filter(file => !plan.deleted?.includes(file)))];
  if (plan.files.includes("_typos.toml")) add("spelling", ["typos"]);
  else if (spellingFiles.length) {
    // Explicit paths otherwise bypass configured exclusions; ./ also keeps a
    // filename of "-" distinct from typos' standard-input selector.
    add("spelling", ["typos", "--force-exclude", "--", ...spellingFiles.map(file => `./${file}`)]);
  }
  if (plan.files.some(file => /^\.github\/(?:workflows|actions)\/.*\.ya?ml$/u.test(file) ||
    [...policyTests.values(), "scripts/ci/docs-scope.mjs", "scripts/release/version.mjs", "scripts/validation/checks.mjs"].includes(file))) {
    // Configuration assertions and runner inventory listing only: no suites,
    // compilers, browser processes, installs or heavy-resource admission.
    for (const [name, file] of policyTests) {
      add(name, ["node", "--test", file]);
      checks.at(-1).kind = "policy";
    }
  }
  const shells = plan.files.filter(file => !plan.deleted?.includes(file) && /^(?:scripts\/.*\.sh|hooks\/[^/]+)$/u.test(file));
  if (shells.length) add("shell-lint", ["shellcheck", "--severity=warning", "--", ...shells]);
  if (plan.files.some(file => ["scripts/limit-rustc.py", "scripts/build-retention.py", "scripts/test_build_retention.py"].includes(file))) {
    add("build-retention-tests", ["python3", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_build_retention.py", "-v"]);
    checks.at(-1).kind = "test";
  }
  if (packages.length) add("rust-format", ["cargo", "fmt", "--all", "--", "--check"]);
  const frontend = plan.frontend.length > 0 || plan.files.some(file =>
    /^(frontend\/|tools\/help\/|docs\/help\/|site\/market\/)/u.test(file));
  if (frontend) {
    add("frontend-format", ["npm", "run", "format:check"], "frontend", "frontend");
    add("frontend-lint", ["npm", "run", "lint"], "frontend", "frontend");
    add("frontend-types", ["npm", "run", "typecheck"], "frontend", "frontend");
  }
  // generate_context! reads frontendDist even for lint/test compilation.
  if (frontend || packages.includes("mesh-talk")) {
    add("frontend-build", ["npm", "run", "build"], "frontend", "frontend");
    checks.at(-1).artifacts = ["dist"];
    checks.at(-1).resource = "heavy";
  }
  if (packages.length) {
    add("rust-clippy", ["cargo", "clippy", "--locked",
      ...packages.flatMap(name => ["-p", name]), "--all-targets", "--", "-D", "warnings"]);
    checks.at(-1).resource = "heavy";
  }
  return checks;
}

// These metadata-only diagnostics use no Cargo, package installation or GUI.
// Retain the normal TAP inventory checks when moving them before a heavy lease.
const earlyDiagnostics = new Set([
  "scripts/diagnostics/ci-timing-report.test.mjs",
  "scripts/diagnostics/pr-first-failure.test.mjs",
  "scripts/diagnostics/validation-feedback.test.mjs",
]);

export function phasePlan(plan, phase) {
  if (!["static", "tests"].includes(phase)) throw Error(`Unknown validation phase: ${phase}`);
  const checks = (plan.checks ?? []).filter(check => (check.resource === "heavy") === (phase === "tests"));
  const split = plan.checks?.some(check => check.resource === "heavy") &&
    plan.checks.some(check => check.resource !== "heavy");
  const node = pendingNodeTests(plan).filter(file =>
    (phase === "static") === Boolean(split && earlyDiagnostics.has(file)));
  return phase === "static" ? { ...plan, checks, rust: [], node, frontend: [] } : { ...plan, checks, node };
}
