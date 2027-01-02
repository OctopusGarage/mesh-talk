import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = name => readFileSync(new URL(`../../.github/workflows/${name}.yml`, import.meta.url), "utf8");

test("weekly assurance retains Monday frequency and daily UI starts well before Nightly", () => {
  const start = (name, day) => {
    const cron = [...read(name).matchAll(/^    - cron: ["'](\d+) (\d+) \* \* (\*|\d)["']/gmu)];
    assert.equal(cron.length, 1, name);
    const [, minute, hour, weekday] = cron[0];
    assert.equal(weekday, day, name);
    return Number(hour) * 60 + Number(minute);
  };
  const monday = ["ci", "sanitizers", "check-health", "scorecard"].map(name => start(name, "1"));
  assert.equal(monday[1], 7 * 60 + 17);
  for (const [index, minutes] of monday.entries()) {
    if (index) assert.ok(minutes - monday[index - 1] >= 45, "stagger weekly workers");
  }
  assert.ok(start("release", "*") - start("e2e-ui", "*") >= 120);
});

for (const [name, expectsPush] of [
  ["ci", true],
  ["e2e-backend", false],
  ["e2e-ui", true],
  ["sanitizers", false],
  ["codeql", true],
  ["gitleaks", true],
  ["dependency-review", false],
  ["mutants", false],
]) {
  test(`${name} reports required checks for merge candidates`, () => {
    const workflow = read(name);
    assert.match(workflow, /^  merge_group:\n    types: \[checks_requested\]/m);
    assert.match(workflow, /^  pull_request:/m);
    if (expectsPush) assert.match(workflow, /^  push:/m);
    else assert.doesNotMatch(workflow, /^  push:/m);
  });
}

for (const name of ["sanitizers", "codeql", "gitleaks", "dependency-review"]) {
  test(`${name} cancels superseded candidates without canceling publication runs`, () => {
    const workflow = read(name);
    assert.match(workflow, /group: \$\{\{ github.workflow \}\}-\$\{\{ github.event_name \}\}-\$\{\{ github.event.pull_request.number \|\| github.ref \}\}/);
    assert.match(workflow, /cancel-in-progress: \$\{\{ github.event_name == 'pull_request' \|\| github.event_name == 'merge_group' \}\}/);
  });
}

test("AI eval replaces only older runs for the same PR", () => {
  const workflow = read("ai-eval");
  assert.ok(workflow.includes("group: ai-eval-${{ github.event_name }}-${{ github.event.pull_request.number || github.run_id }}"));
  assert.ok(workflow.includes("cancel-in-progress: ${{ github.event_name == 'pull_request' }}"));
});

test("dependency review compares merge-group base and head without requiring a PR payload", () => {
  const workflow = read("dependency-review");
  assert.match(workflow, /base-ref: \$\{\{ github.event.merge_group.base_sha \|\| github.event.pull_request.base.sha \}\}/);
  assert.match(workflow, /head-ref: \$\{\{ github.event.merge_group.head_sha \|\| github.event.pull_request.head.sha \}\}/);
  assert.match(workflow, /comment-summary-in-pr: \$\{\{ github.event_name == 'pull_request' && 'on-failure' \|\| 'never' \}\}/);
  assert.doesNotMatch(workflow, /warn-only: true|if:.*pull_request/);
});

// Health inherits the caller's exact source/event/run, avoiding a second coverage producer.
test("Health checks are called by the merge-candidate UI orchestrator", () => {
  assert.match(read("check-health"), /^  workflow_call:$/m);
  assert.match(read("e2e-ui"), /uses: \.\/\.github\/workflows\/check-health\.yml/);
});

for (const name of ["ci", "check-health", "e2e-ui", "codeql", "gitleaks"]) {
  test(`${name} isolates push runs while cancelling superseded candidates`, () => {
    const workflow = read(name);
    assert.match(workflow, /group: .*github.event_name == 'push' && github.run_id/);
    assert.match(workflow, /cancel-in-progress: \$\{\{ github.event_name == 'pull_request' \|\| github.event_name == 'merge_group' \}\}/);
  });
}

const draft = "github.event_name == 'pull_request' && github.base_ref == 'main' && github.event.pull_request.draft";
const admitted = "!cancelled() && !(" + draft + ")";
const job = (workflow, id) => read(workflow).split("  " + id + ":\n")[1]?.split(/^  [a-z][\w-]*:\n/m)[0];
const condition = block => block.match(/^    if: \$\{\{ (.+) \}\}$/m)?.[1];

for (const [workflow, names] of [["ci", ["checks-linux", "checks-macos"]], ["sanitizers", ["asan"]], ["mutants", ["mutation-gate"]], ["e2e-ui", ["coverage", "portable-evidence", "portable", "ui-gate"]]]) {
  test(`${workflow} collectors reject upstream failure without blocking cancelled runs`, () => {
    const source = read(workflow);
    for (const name of names) {
      const job = source.split(`  ${name}:\n`)[1]?.split(/^  [a-z][\w-]*:\n/m)[0];
      assert.ok(job, `${workflow}/${name}`);
      const expression = job.match(/^    if: \$\{\{ (.+) \}\}$/m)?.[1];
      const candidateOnly = workflow === "e2e-ui" && name !== "coverage";
      const standard = workflow === "mutants" ? "!cancelled()" : admitted;
      assert.equal(expression, candidateOnly
        ? standard + " && (github.event_name != 'push' || github.ref != 'refs/heads/main')"
        : standard);
      const eligible = Function("cancelled", "github", `return (${expression})`);
      for (const event_name of ["pull_request", "merge_group", "push", "schedule", "workflow_dispatch"]) {
        for (const ref of ["refs/heads/main", "refs/heads/dev"]) {
          for (const base_ref of ["main", "dev"]) for (const isDraft of [false, true]) {
            const context = { event_name, ref, base_ref, event: { pull_request: { draft: isDraft } } };
            const preview = event_name === "pull_request" && base_ref === "main" && isDraft && workflow !== "mutants";
            assert.equal(eligible(() => false, context), !preview && !(candidateOnly && event_name === "push" && ref === "refs/heads/main"));
            assert.equal(eligible(() => true, context), false);
          }
        }
      }
    }
  });
}

test("draft transitions start fresh candidates and never emit skipped required contexts", () => {
  for (const [workflow, names] of Object.entries({
    ci: { "checks-linux": "checks (ubuntu-latest)", "checks-macos": "checks (macos-latest)" },
    "e2e-backend": { "backend-platform": "Backend core (${{ matrix.lane }})" },
    "e2e-ui": { coverage: "Full Linux UI regression", "portable-evidence": "Chromium portable evidence",
      portable: "WebKit portable evidence", "ui-gate": "Playwright UI E2E" },
    sanitizers: { asan: "ASan + LeakSanitizer (core)" },
  })) {
    assert.match(read(workflow), /^  pull_request:\n    types: \[opened, synchronize, reopened, ready_for_review, converted_to_draft\]$/m);
    assert.doesNotMatch(read(workflow), /pull_request_target|secrets: inherit|statuses: write|checks: write|self-hosted/);
    if (workflow !== "e2e-ui") assert.equal(condition(job(workflow, "scope")), "!(" + draft + ")");
    for (const [id, name] of Object.entries(names)) {
      const block = job(workflow, id);
      assert.equal(block.match(/^    name: (.*)$/m)?.[1], name + "${{ " + draft + " && ' (draft)' || '' }}");
      assert.ok(condition(block).startsWith(admitted));
    }
  }
  assert.equal(condition(job("ci", "frontend")), "!(" + draft + ")");
  for (const [file, id] of [["ci", "checks"], ["ci", "windows-build"], ["e2e-backend", "native-core"]])
    assert.equal(condition(job(file, id)), admitted);
  assert.equal(condition(job("ci", "windows")),
    "!cancelled() && needs.windows-build.result == 'success' && needs.checks.result == 'success' && !(" + draft + ")");
  assert.doesNotMatch(job("ci", "windows-build"), /secrets:/);
  assert.match(job("ci", "windows"), /secrets:\n      CODECOV_TOKEN: \x24\{\{ secrets.CODECOV_TOKEN \}\}/);
  assert.doesNotMatch(job("e2e-ui", "health"), /secrets|\.draft/);
  assert.doesNotMatch(job("e2e-ui", "scope").split("    steps:")[0], /    if:/);
  for (const workflow of ["codeql", "dependency-review", "gitleaks", "mutants"])
    assert.doesNotMatch(read(workflow), /pull_request_target|\.draft\b|ready_for_review/);
});

test("a full browser PR requires passing quick checks, including for forks and after a rerun", () => {
  const unit = job("e2e-ui", "unit-coverage");
  assert.match(unit, /run: npm run test:coverage/);
  assert.ok(unit.includes("&& !(" + draft + " && needs.scope.outputs.draft_prose == 'true')"));
  assert.ok(unit.includes("Publish frontend coverage\n        if: ${{ !(" + draft + ") && steps.scope.outputs.full == 'true'"));
  for (const [id, source] of [["linux", "linux"], ["packs", "core"], ["portable-shards", "core"], ["firefox-extended", "firefox"]]) {
    const block = job("e2e-ui", id);
    assert.match(block, /needs: \[scope, health, unit-coverage\]/);
    const expected = "!cancelled() && needs.scope.result == 'success' && !(" + draft +
      ") && needs.scope.outputs.full == 'true' && needs.scope.outputs." + source + "_source == ''" +
      (id === "linux" ? "" : " && (github.event_name != 'push' || github.ref != 'refs/heads/main')") +
      " && (github.event_name != 'pull_request' || (needs.health.result == 'success' && needs.unit-coverage.result == 'success'))";
    assert.equal(condition(block), expected);
  }
});

test("matrix pressure affects width only and never changes partition identity or publication", () => {
  const action = readFileSync(new URL("../../.github/actions/ci-scope/action.yml", import.meta.url), "utf8");
  assert.ok(action.includes("inputs.capacity == 'true' && inputs.full == 'auto' && steps.scope.outputs.full == 'true' && github.event_name == 'pull_request'"));
  assert.ok(action.includes("github.event.pull_request.head.repo.full_name == github.repository && github.token || ''"));
  assert.ok(action.includes("PUBLIC_FORK: ${{ github.event.repository.visibility == 'public' && github.event.pull_request.head.repo.full_name != '' && github.event.pull_request.head.repo.full_name != github.repository }}"));
  assert.doesNotMatch(action, /secrets\.|checks: write|statuses: write/);
  assert.ok(action.includes("UI_LINUX_MAX_PARALLEL: ${{ inputs.ui_limit }}"));
  assert.ok(job("e2e-ui", "scope").includes("ui_limit: ${{ vars.UI_LINUX_MAX_PARALLEL }}"));
  for (const [file, id, pool, normal] of [["ci", "macos-remaining-tests", "macos", "4"],
    ["ci", "windows", "windows", "8"], ["sanitizers", "shards", "asan", "8"],
    ["e2e-ui", "linux", "chromium", "vars.UI_LINUX_MAX_PARALLEL != '' && fromJSON(vars.UI_LINUX_MAX_PARALLEL) || 5"]]) {
    const root = job(file, "scope");
    assert.ok(root.includes("full: auto\n          capacity: true"));
    assert.ok(root.includes("limits: ${{ steps.scope.outputs.limits }}"));
    const fanout = job(file, id);
    const field = ["windows", "linux"].includes(id) ? "max_parallel" : "max-parallel";
    assert.ok(fanout.includes(field + ": ${{ fromJSON(needs.scope.outputs.limits || '{}')." + pool + " || " + normal + " }}"));
    assert.equal(fanout.match(/scope.outputs.limits/g)?.length, 1);
  }
  for (const [file, id, shards] of [["windows-workspace", "tests", "3, 8, 5, 1, 4, 6, 2, 7"],
    ["ci", "macos-remaining-tests", "1, 2, 3, 4"], ["sanitizers", "shards", "1, 2, 3, 4, 5, 6, 7, 8"]]) {
    assert.ok(job(file, id).includes("shard: [" + shards + "]"));
    assert.match(job(file, id), /fail-fast: false/);
  }
  for (const file of ["release", "release-maintenance", "prepare-stable"])
    assert.doesNotMatch(read(file), /pr-capacity|scope.outputs.limits|cancel-in-progress: true/);
});

test("three PR revisions only replace the same caller and cannot cancel sibling PRs, queue or main", () => {
  const workflows = ["ci", "e2e-ui", "e2e-backend", "check-health", "codeql", "dependency-review", "mutants", "gitleaks", "sanitizers"];
  const seen = new Set();
  for (const name of workflows) {
    const yaml = read(name);
    const caller = name === "check-health" ? read("e2e-ui") : yaml;
    const workflow = caller.match(/^name: (.+)$/m)[1];
    const expression = yaml.match(/^concurrency:\n  group: (.+)$/m)?.[1];
    assert.match(yaml, /^  cancel-in-progress: \$\{\{ github.event_name == 'pull_request' \|\| github.event_name == 'merge_group' \}\}$/m);
    const group = (event, ref, id) => {
      const value = expression.replace("${{ github.workflow }}", workflow)
        .replace("${{ github.event_name }}", event)
        .replace("${{ github.event.pull_request.number || github.ref }}", ref)
        .replace("${{ github.event_name == 'push' && github.run_id || 'candidate' }}", event === "push" ? id : "candidate");
      assert.ok(!value.includes("${{"));
      return value.toLowerCase();
    };
    const revisions = [101, 102, 103].map(id => group("pull_request", "41", id));
    assert.equal(new Set(revisions).size, 1);
    for (const key of [revisions[0], group("pull_request", "42", 104),
      group("merge_group", "refs/heads/gh-readonly-queue/main/pr-41", 105),
      group("push", "refs/heads/main", 106), group("push", "refs/heads/main", 107)]) {
      assert.ok(!seen.has(key), name + " shared another run's cancellation key");
      seen.add(key);
    }
  }
});
