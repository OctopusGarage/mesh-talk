import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

test("scheduled fuzz and glib probes reject incomplete inventories", () => {
  execFileSync(
    process.platform === "win32" ? "python" : "python3",
    ["-B", "scripts/ci/test_inventory_probes.py", "-v"],
    {
      cwd: new URL("../../", import.meta.url),
      stdio: "pipe",
    },
  );
});

test("Ubuntu source policy and full local health catch a stale detached lock before the weekly job", () => {
  const health = readFileSync(new URL("../../.github/workflows/check-health.yml", import.meta.url), "utf8");
  const local = readFileSync(new URL("../check-health.sh", import.meta.url), "utf8");
  const command = "python3 -B scripts/ci/fuzz-targets.py --check-lock";
  assert.equal(health.split(command).length, 2);
  assert.ok(health.includes("if: steps.scope.outputs.full == 'true' || steps.scope.outputs.profile == 'version-only'\n        run: " + command));
  assert.ok(local.includes(command));
});

const fuzz = readFileSync(new URL("../../.github/workflows/fuzz.yml", import.meta.url), "utf8");
test("the cold weekly sweep fits the job with every manifest target at the dispatch default", () => {
  const seconds = fuzz.match(/^        default: "(\d+)"$/mu)?.[1];
  assert.equal(seconds, "120");
  const minutes = Number(fuzz.match(/^    timeout-minutes: (\d+)$/mu)?.[1]);
  const inventory = execFileSync(
    process.platform === "win32" ? "python" : "python3",
    ["-B", "scripts/ci/fuzz-targets.py", "--validate"],
    { cwd: new URL("../../", import.meta.url), env: { ...process.env, FUZZ_MAX_TOTAL_TIME: seconds }, encoding: "utf8" },
  );
  const targets = Number(inventory.match(/^Validated (\d+) fuzz targets /u)?.[1]);
  assert.ok(targets > 0);
  // Reserve 25 minutes for a cold build and five for setup, linking and teardown.
  assert.ok(minutes * 60 >= 30 * 60 + targets * Number(seconds), "job cannot fit the cold sweep");
  assert.equal(minutes, 60, "review the hosted job limit when the inventory grows");
});

function requireFuzzCommands(source) {
  const lines = source.split(/\r?\n/u);
  const commands = [
    "        run: python3 -B scripts/ci/fuzz-targets.py --validate",
    "        uses: dtolnay/rust-toolchain@nightly",
    "          tool: cargo-fuzz",
    "        run: python3 -B scripts/ci/fuzz-targets.py",
  ];
  let previous = -1;
  for (const command of commands) {
    const current = lines.indexOf(command);
    assert.ok(current >= 0 && current === lines.lastIndexOf(command), "expected exactly one " + command.trim());
    assert.ok(current > previous, "out of order " + command.trim());
    previous = current;
  }
}
test("fuzz validation and actual execution are both necessary and cannot be duplicated", () => {
  for (const suffix of [" --validate", ""]) {
    const run = "        run: python3 -B scripts/ci/fuzz-targets.py" + suffix + "\n";
    assert.ok(fuzz.includes(run));
    assert.throws(() => requireFuzzCommands(fuzz.replace(run, "        run: true\n")));
    assert.throws(() => requireFuzzCommands(fuzz.replace(run, run + run)));
  }
});

test("scheduled workflows invoke checked owners and pass dispatch input through the environment", () => {
  const glib = readFileSync(
    new URL("../../.github/workflows/glib-0.20-watch.yml", import.meta.url),
    "utf8",
  );
  assert.match(
    fuzz,
    /FUZZ_MAX_TOTAL_TIME: \$\{\{ github\.event\.inputs\.max_total_time \|\| '120' \}\}/,
  );
  requireFuzzCommands(fuzz);
  assert.match(fuzz, /^  schedule:\n    - cron: ["']\d+ \d+ \* \* 2["']/mu);
  assert.match(fuzz, /^  workflow_dispatch:$/mu);
  assert.equal((fuzz.match(/FUZZ_MAX_TOTAL_TIME:/g) ?? []).length, 1);
  assert.doesNotMatch(fuzz, /for target in \$\(/);
  assert.match(fuzz, /name: Upload crash artifacts\s+if: failure\(\)/);
  assert.match(
    glib,
    /cargo update -p tauri\s+python3 -B scripts\/ci\/glib-migration\.py/,
  );
  assert.doesNotMatch(glib, /maxglib|sort -V/);
  for (const workflow of [fuzz, glib])
    assert.match(workflow, /python-version: "3\.12"/);
});
