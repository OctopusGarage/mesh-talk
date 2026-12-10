import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import test from "node:test";

test("default macOS icon packaging rejects incomplete kits and recovers failed preparation", () => {
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-B", "src-tauri/macos/default-icons/test_package.py"], {
    cwd: new URL("../../", import.meta.url), stdio: "pipe", timeout: 120_000,
  });
});

test("the common bundle hook is harmless on other platforms without Python or native tools", () => {
  const hook = new URL("../release/macos-icon-hook.mjs", import.meta.url);
  const directory = mkdtempSync(join(tmpdir(), "mesh icon hook "));
  try {
    const filename = join(directory, "hook.mjs");
    copyFileSync(hook, filename);
    const output = execFileSync(process.execPath, [fileURLToPath(pathToFileURL(filename))], {
      env: { ...process.env, TAURI_ENV_PLATFORM: "windows", PATH: "" }, encoding: "utf8", timeout: 10_000,
    });
    assert.equal(output, "");
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("the shared Stable and Nightly workflow prepares the macOS image renderer", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  assert.match(workflow, /brew install[^\n]*librsvg/);
});

test("macOS Health installs the icon renderer before exercising real packaging", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/check-health.yml", import.meta.url), "utf8");
  const steps = workflow.split(/^      - /m);
  const install = steps.findIndex(step => step.includes("brew install librsvg"));
  const diagnostics = steps.findIndex(step => step.includes("scripts/diagnostics/*.test.mjs"));
  assert.ok(install >= 0 && diagnostics > install);
  assert.match(steps[install], /if: .*steps\.scope\.outputs\.full == 'true' && env\.VERIFIED_SOURCE == '' && runner\.os == 'macOS'/);
  assert.match(workflow, /name: Portable checks \(\$\{\{ matrix\.os \}\}\)/);
  assert.match(workflow, /runs-on: \$\{\{ .*matrix\.runner \|\| matrix\.os.*\}\}/);
  assert.match(workflow, /VERIFIED_SOURCE: .*\[matrix\.os\]/);
  assert.match(workflow, /name: health-diagnostics-\$\{\{ matrix\.os \}\}-\$\{\{ github\.run_attempt \}\}/);
  assert.match(workflow, /- os: macos-26-intel\n\s+runner: macos-26-intel/);
});
