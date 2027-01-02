import assert from "node:assert/strict";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { candidateEvidence, githubReader, requireJob } from "./verified-main-results.mjs";

const nativeJobName = os => {
  const lanes = { "ubuntu-24.04": "native-a", "windows-2022": "native-b", "macos-latest": "native-c" };
  return `native-core / Native UI checks (${lanes[os]})`;
};
const healthJobName = os => {
  const lanes = { "ubuntu-latest": "portable-a" };
  return `health / Portable checks (${lanes[os]})`;
};

const native = {
  file: "e2e-backend.yml", gate: "Full backend candidate", label: "backend",
  platforms: ["ubuntu-24.04", "windows-2022", "macos-latest"],
  job: nativeJobName,
  steps: os => [
    ...(os === "ubuntu-24.04" ? ["Verify source-pinned Linux native build"] :
      ["Require shared frontend proof", "Restore shared frontend", "Build production app, CLI and native driver with verified frontend"]),
    os === "ubuntu-24.04" ? "Run native evaluation (Linux desktop session)" : "Run native evaluation (Windows and macOS desktop)",
    "Upload native evidence even on failure",
  ],
  artifact: os => `native-core-${os}-1`,
};

const health = {
  file: "e2e-ui.yml", gate: "Playwright UI E2E", label: "desktop UI",
  platforms: [],
  job: healthJobName,
  steps: () => [
    "Diagnostic and release gate regressions (all platforms)",
    "Preserve diagnostic execution evidence", "Build retention safeguards (all platforms)",
  ],
  artifact: os => `health-diagnostics-${os}-1`,
};

export async function platformSources(profile, evidence, read, report) {
  assert.equal(evidence.run.run_attempt, 1, "PR workflow required a retry");
  const policy = { native, health }[profile];
  const sources = {};
  for (const os of policy.platforms) {
    try {
      if (policy === native) {
        for (const step of ["Verify fail-closed evidence validator", "Build native frontend once",
          "Bind native frontend to source", "Upload native frontend"])
          assert.equal(requireJob(evidence.jobs, "native-core / Shared native frontend", step).run_attempt, 1, "retried frontend");
      }
      if (policy === native && os === "ubuntu-24.04") {
        for (const step of ["Require shared frontend proof", "Restore shared frontend", "Build production app, CLI and native driver with verified frontend", "Bind native build manifest", "Upload Linux native build"]) {
          assert.equal(requireJob(evidence.jobs, "native-core / Linux native build", step).run_attempt, 1, "retried native build");
        }
      }
      for (const step of policy.steps(os)) {
        assert.equal(requireJob(evidence.jobs, policy.job(os), step).run_attempt, 1, "retried platform");
      }
      const name = policy.artifact(os);
      const page = await read(`actions/runs/${evidence.run.id}/artifacts?name=${name}`);
      assert.ok(page.total_count === 1 && page.artifacts.length === 1 &&
        page.artifacts[0].name === name && page.artifacts[0].expired === false, `missing ${name}`);
      const artifact = page.artifacts[0];
      assert.ok(Number.isSafeInteger(artifact.id) && artifact.id > 0 &&
        /^sha256:[0-9a-f]{64}$/u.test(artifact.digest) && artifact.size_in_bytes > 0 &&
        artifact.workflow_run?.id === evidence.run.id && artifact.workflow_run.head_sha === evidence.run.head_sha,
        `unverified platform report: ${name}`);
      requireJob(evidence.jobs, policy.job(os), `Verified platform artifact ${artifact.id} at ${artifact.digest.slice(7)}`);
      sources[os] = evidence.url;
    } catch (error) {
      report(`${os}: fresh (${error.message})`);
    }
  }
  return sources;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_REPOSITORY: repo, PUSH_BEFORE: before, GITHUB_SHA: after, GH_TOKEN, REUSE_MODE } = process.env;
  const profile = process.argv[2];
  const policy = { native, health }[profile];
  const read = githubReader(repo, GH_TOKEN);
  let sources = {};
  const decisions = [];
  try {
    assert.ok(["", "enabled", "observe"].includes(REUSE_MODE ?? ""), "reuse disabled");
    const evidence = await candidateEvidence({ repo, before, after, read }, policy);
    const eligible = await platformSources(profile, evidence, read, message => decisions.push(message));
    if (REUSE_MODE !== "observe") sources = eligible;
    for (const [os, url] of Object.entries(eligible)) decisions.push(`${os}: ${REUSE_MODE === "observe" ? "observe" : "reuse"} ${url}`);
  } catch (error) {
    decisions.push(`Fresh ${profile} execution: ${error.message}`);
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `sources=${JSON.stringify(sources)}\n`);
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, decisions.join("\n\n") + "\n");
}
