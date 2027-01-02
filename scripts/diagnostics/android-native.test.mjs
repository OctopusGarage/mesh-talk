import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";

const root = new URL("../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");

test("Android SDK, NDK and packaging checks follow the application build", () => {
  const workflow = read(".github/workflows/android-native.yml");
  const project = read("android-native/app/build.gradle.kts");
  const verifier = read("android-native/verify_apk.py");
  const sdk = project.match(/compileSdk = (\d+)/)[1];
  const ndk = project.match(/ndkVersion = "([^"]+)"/)[1];
  const tools = verifier.match(/build-tools\/([\d.]+)/)[1];
  for (const input of [
    `platforms;android-${sdk}`,
    `ndk;${ndk}`,
    `cmake;${project.match(/externalNativeBuild\.cmake\s*\{[^}]*version = "([^"]+)"/)[1]}`,
    `build-tools;${tools}`,
    "rustup target add aarch64-linux-android",
    ":app:assembleDebugAndroidTest",
    ":app:testDebugUnitTest",
    ":app:assembleDebug",
    ":app:assembleRelease",
    "--variant debug",
    "--variant release",
  ]) {
    assert.ok(workflow.includes(input), input);
  }
  assert.ok(verifier.includes(`ndk/${ndk}/`));
  assert.match(workflow, /permissions:\s+contents: read\s/);
  assert.doesNotMatch(workflow, /\bsecrets(?:\.|\[)|pull_request_target|: write\b|\bgh release\b/);
  assert.match(workflow, /persist-credentials: false/);
  assert.match(workflow, /if: github\.event_name == 'workflow_dispatch'[\s\S]+:app:assembleRelease/);
  assert.doesNotMatch(workflow, /uses: actions\/upload-artifact/);
});

test("Android package and resource fixtures run without the SDK", () => {
  execFileSync(
    process.platform === "win32" ? "python" : "python3",
    ["-B", "-m", "unittest", "discover", "-s", "android-native", "-p", "test_*.py"],
    { cwd: root, stdio: "pipe" },
  );
});
