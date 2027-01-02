#!/usr/bin/env node
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { symlinkSync, copyFileSync, readdirSync, mkdirSync, mkdtempSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import test from "node:test";
import { buildPrompt, localPrompt } from "./ai-eval.mjs";
import { previewNotes } from "./release/preview-notes.mjs";

const ROOT = new URL("..", import.meta.url);

test("mobile PWA coverage registry matches the maintained suite", () => {
  const result = spawnSync(process.execPath, ["scripts/evals/validate-pwa-coverage.mjs"], {
    cwd: ROOT,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
});

function runEval(args = [], env = {}) {
  return spawnSync(process.execPath, ["scripts/ai-eval.mjs", ...args], {
    cwd: ROOT,
    env: {
      ...process.env,
      OPENAI_API_KEY: "",
      ANTHROPIC_API_KEY: "",
      AI_EVAL_COMMAND: "",
      ...env,
    },
    encoding: "utf8",
  });
}

test("ai eval fails loudly when no model provider is configured", () => {
  const result = runEval([], { CI: "", PATH: "" });

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /AI_EVAL_COMMAND|OPENAI_API_KEY|ANTHROPIC_API_KEY/);
});

test("local eval resolves the latest installed CLI and a fresh model without invoking a shell", (t) => {
  const tmp = mkdtempSync(join(tmpdir(), "mesh talk-codex-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  const report = join(tmp, "report.json");
  const calls = join(tmp, "calls");
  const folders = ["0.9.9", "0.10.0", "0.11.0-beta.1", "broken"].map((version) => {
    const folder = join(tmp, version);
    const path = process.platform === "win32"
      ? join(folder, "node_modules", "@openai", "codex", "bin", "codex.js")
      : join(folder, "codex");
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, `#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);
const version = ${JSON.stringify(version)};
if (args[0] === "--version") {
  console.log("codex-cli " + version);
} else if (args.join(" ") === "debug models") {
  fs.appendFileSync(process.env.CALLS, "catalog\\n");
  console.log(process.env.MODELS);
} else {
  const prompt = fs.readFileSync(0, "utf8");
  const id = prompt.match(/Case ID: (MT-AI-\\d+)/)[1];
  fs.appendFileSync(process.env.CALLS, version + " " + args.join(" ") + "\\n");
  if (process.env.REJECT_MODEL) {
    console.error("private prompt echo");
    console.error('ERROR: {"subreason":"model_not_in_accessible_catalog"}');
    process.exit(1);
  }
  console.log(JSON.stringify({case_id:id, pass:true, score:1, findings:[], evidence:["checked source"], required_improvements:[]}));
}
`, { mode: 0o755 });
    return folder;
  });
  // An isolated PATH keeps deterministic tests away from real logins.
  const bin = join(tmp, "bin");
  mkdirSync(bin);
  if (process.platform !== "win32") symlinkSync(process.execPath, join(bin, "node"));
  const env = {
    CI: "",
    PATH: [...folders, bin].join(delimiter),
    CALLS: calls,
    MODELS: JSON.stringify({ models: [
      { slug: "hidden", visibility: "hide", priority: 0 },
      { slug: "unsupported", visibility: "list", priority: 1, supported_in_api: false },
      { slug: "old", visibility: "list", priority: 10 },
      { slug: "next", visibility: "list", priority: 2 },
    ] }),
  };
  const args = ["--case", "MT-AI-001", "--case", "MT-AI-002", "--report", report];
  const result = runEval(args, env);
  assert.equal(result.status, 0, result.stderr);
  const { summary } = JSON.parse(readFileSync(report, "utf8"));
  assert.equal(summary.provider, "codex");
  assert.equal(summary.cli_version, "0.10.0");
  assert.equal(summary.model, "next");
  const expected = "0.10.0 exec --ignore-user-config --ephemeral --sandbox read-only --disable multi_agent --model next -";
  assert.deepEqual(readFileSync(calls, "utf8").trim().split("\n"), ["catalog", expected, expected]);

  const changed = runEval(args, { ...env, MODELS: env.MODELS.replace("next", "successor"), REJECT_MODEL: "1" });
  assert.equal(changed.status, 1);
  assert.match(changed.stderr, /model unavailable/);
  assert.doesNotMatch(changed.stderr, /private prompt echo/);
  const failed = JSON.parse(readFileSync(report, "utf8"));
  assert.equal(failed.summary.model, "successor");
  assert.equal(failed.cases[0].score, null);
  const invalid = runEval(args, { ...env, MODELS: "private malformed output" });
  assert.match(invalid.stderr, /no usable model catalog/);
  assert.doesNotMatch(invalid.stderr, /private malformed/);
  const ci = runEval(args, { ...env, CI: "true" });
  assert.match(ci.stderr, /CI requires an explicit AI_EVAL_COMMAND/);
});

test("ai eval command provider runs every stable case and writes a report", (t) => {
  const tmp = mkdtempSync(join(tmpdir(), "mesh talk-ai-eval-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  const reportPath = join(tmp, "report.json");
  const evaluatorPath = join(tmp, "fake-evaluator.mjs");

  writeFileSync(
    evaluatorPath,
    `#!/usr/bin/env node
let input = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => input += chunk);
process.stdin.on("end", () => {
  const caseId = (input.match(/Case ID: ([A-Z0-9-]+)/) || [])[1] || "UNKNOWN";
  if (caseId === process.env.TEST_FAIL_CASE) {
    console.error("private prompt echo");
    process.exit(2);
  }
  console.log(JSON.stringify({
    case_id: caseId,
    pass: true,
    score: 1,
    findings: [],
    evidence: ["found required instructions"],
    required_improvements: []
  }));
});
`,
  );

  const result = runEval(["--report", reportPath], {
    AI_EVAL_COMMAND: `"${process.execPath}" "${evaluatorPath}"`,
  });

  assert.equal(result.status, 0, result.stderr || result.stdout);
  const report = JSON.parse(readFileSync(reportPath, "utf8"));
  assert.ok(report.cases.length >= 5);
  assert.equal(report.summary.failed, 0);
  assert.equal(report.summary.provider, "command");

  const failed = runEval(["--report", reportPath], {
    AI_EVAL_COMMAND: `"${process.execPath}" "${evaluatorPath}"`,
    TEST_FAIL_CASE: report.cases[0].id,
  });
  assert.equal(failed.status, 1);
  assert.doesNotMatch(failed.stderr, /private prompt echo/);
  const failedReport = JSON.parse(readFileSync(reportPath, "utf8"));
  assert.equal(failedReport.summary.total, report.summary.total);
  assert.equal(failedReport.summary.failed, 1);
  assert.deepEqual(failedReport.cases[0].errors, ["AI_EVAL_COMMAND exited with 2"]);
});

test("ai eval rejects passing verdicts with empty evidence or out-of-range scores", (t) => {
  const tmp = mkdtempSync(join(tmpdir(), "mesh-eval-verdict-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  const provider = join(tmp, "provider.mjs");
  const report = join(tmp, "report.json");
  writeFileSync(provider, 'process.stdin.resume(); process.stdin.on("end", () => console.log(process.env.TEST_VERDICT));');
  const valid = {
    case_id: "MT-AI-001",
    pass: true,
    score: 1,
    findings: [],
    evidence: ["source observation"],
    required_improvements: [],
  };
  for (const [override, expected] of [
    [{ score: 2 }, /score/],
    [{ evidence: [] }, /evidence/],
    [{ evidence: ["  "] }, /evidence/],
  ]) {
    const result = runEval(["--case", valid.case_id, "--report", report], {
      AI_EVAL_COMMAND: `"${process.execPath}" "${provider}"`,
      TEST_VERDICT: JSON.stringify({ ...valid, ...override }),
    });
    assert.equal(result.status, 1);
    const [entry] = JSON.parse(readFileSync(report, "utf8")).cases;
    assert.match(entry.errors.join(" "), expected);
  }
});

test("ai eval resolves its suite from checkout paths containing spaces", (t) => {
  const checkout = mkdtempSync(join(tmpdir(), "mesh talk-checkout-"));
  t.after(() => rmSync(checkout, { recursive: true, force: true }));
  mkdirSync(join(checkout, "scripts"));
  mkdirSync(join(checkout, "docs", "evals"), { recursive: true });
  copyFileSync(new URL("ai-eval.mjs", import.meta.url), join(checkout, "scripts", "ai-eval.mjs"));
  copyFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), join(checkout, "docs", "evals", "ai-eval-suite.json"));
  const result = spawnSync(process.execPath, [join(checkout, "scripts", "ai-eval.mjs"), "--list"], { encoding: "utf8", cwd: tmpdir() });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /MT-AI-001/);
});

test("module coverage manifest includes every core module advertised in AGENTS.md", () => {
  const manifest = JSON.parse(
    readFileSync(new URL("../docs/evals/module-coverage.json", import.meta.url), "utf8"),
  );
  const modules = new Set(manifest.core_modules.map((module) => module.name));

  for (const expected of [
    "node",
    "identity",
    "transport",
    "discovery",
    "eventlog",
    "ratchet",
    "channel",
    "dm",
    "file",
    "postoffice",
    "storage",
  ]) {
    assert.ok(modules.has(expected), `missing module coverage: ${expected}`);
  }
});

test("relay privacy eval is registered against the current design document", () => {
  const suite = JSON.parse(
    readFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), "utf8"),
  );
  const privacy = suite.cases.find((entry) => entry.id === "MT-AI-006");
  assert.equal(privacy?.subject_file, "docs/network/post-office-metadata-privacy.md");
  assert.ok(privacy.rubric.some((item) => item.includes("authenticated connections")));
  assert.ok(privacy.rubric.some((item) => item.includes("forward secrecy")));
});

test("macOS post-office runbook eval covers credentials and delivery", () => {
  const suite = JSON.parse(
    readFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), "utf8"),
  );
  const service = suite.cases.find((entry) => entry.id === "MT-AI-007");
  assert.equal(service?.subject_file, "docs/operations/post-office-macos-service.md");
  assert.ok(service.rubric.some((item) => item.includes("password")));
  assert.ok(service.rubric.some((item) => item.includes("sender")));
  assert.ok(service.rubric.some((item) => item.includes("encrypted file bytes")));
});

test("Windows post-office runbook eval covers task recovery and delivery", () => {
  const suite = JSON.parse(
    readFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), "utf8"),
  );
  const service = suite.cases.find((entry) => entry.id === "MT-AI-008");
  assert.equal(service?.subject_file, "docs/operations/post-office-windows-service.md");
  assert.ok(service.rubric.some((item) => item.includes("password")));
  assert.ok(service.rubric.some((item) => item.includes("stale lock")));
  assert.ok(service.rubric.some((item) => item.includes("encrypted file bytes")));
});

test("routed discovery eval covers the opt-in bridge and its limits", () => {
  const suite = JSON.parse(
    readFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), "utf8"),
  );
  const bridge = suite.cases.find((entry) => entry.id === "MT-AI-009");
  assert.equal(bridge?.subject_file, "docs/network/routed-network-discovery.md");
  assert.ok(bridge.rubric.some((item) => item.includes("A/B do not need Tailscale")));
  assert.ok(bridge.rubric.some((item) => item.includes("Noise identity")));
  assert.ok(bridge.rubric.some((item) => item.includes("WebRTC")));
});


test("ai eval includes declared supporting sources and records their provenance", (t) => {
  const tmp = mkdtempSync(join(tmpdir(), "mesh-context-eval-"));
  t.after(() => rmSync(tmp, { recursive: true, force: true }));
  const primary = join(tmp, "primary.rs");
  const support = join(tmp, "validator.rs");
  const translations = join(tmp, "translations.json");
  const prompt = join(tmp, "prompt.md");
  const suite = join(tmp, "suite.json");
  const report = join(tmp, "report.json");
  const provider = join(tmp, "provider.mjs");
  writeFileSync(primary, "PRIMARY_SOURCE");
  writeFileSync(support, [
    "DELEGATED_VALIDATION",
    "#[cfg(test)]", "mod earlier_tests {", "    fn exercise() {}", "}",
    "PRODUCTION_AFTER_TESTS",
    "#[cfg(test)]", "mod routed_tests {", "    fn omitted_route() {}", "}",
    "", "#[cfg(test)]", "mod tests {", "    fn omitted_unit() {}", "}", "",
  ].join("\r\n"));
  writeFileSync(translations, JSON.stringify({ message: "STATUS_COPY", settings: "UNRELATED_COPY" }));
  writeFileSync(prompt, "Evaluate the supplied production sources.");
  writeFileSync(suite, JSON.stringify({ evaluator_prompt: prompt, cases: [{
    id: "MT-CONTEXT-001", name: "delegated validation", subject_file: primary,
    context_files: [support, translations],
    context_skip_test_modules: [support],
    context_json_sections: { [translations]: ["message"] },
    min_score: 0.85, scenario: "Check the validator.", rubric: ["Validation exists."],
  }] }));
  writeFileSync(provider, `let input=""; process.stdin.setEncoding("utf8");
process.stdin.on("data", chunk => input += chunk);
process.stdin.on("end", () => {
  if (!input.includes("PRIMARY_SOURCE") || !input.includes("DELEGATED_VALIDATION")) throw Error("Missing production context");
  if (!input.includes("PRODUCTION_AFTER_TESTS") || input.includes("omitted_")) throw Error("Incorrect Rust source context");
  if (!input.includes("STATUS_COPY") || input.includes("UNRELATED_COPY")) throw Error("Incorrect translation context");
  console.log(JSON.stringify({case_id:"MT-CONTEXT-001",pass:true,score:1,findings:[],evidence:["DELEGATED_VALIDATION"],required_improvements:[]}));
});`);
  const result = runEval(["--suite", suite, "--report", report], {
    AI_EVAL_COMMAND: `"${process.execPath}" "${provider}"`,
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  const [entry] = JSON.parse(readFileSync(report, "utf8")).cases;
  assert.deepEqual(entry.context_files, [support, translations]);
  assert.deepEqual(entry.context_skip_test_modules, [support]);
  assert.deepEqual(entry.context_json_sections, { [translations]: ["message"] });
});

test("source rubric cases include the owners of delegated guarantees", () => {
  const contracts = [
    ["linked-device-sync", "MT-SYNC-AI-005", ["crates/mesh-talk-core/src/node/account_profile.rs", "crates/mesh-talk-core/src/node/profile_store.rs"]],
    ["group-reception", "MT-GROUP-UX-001", ["crates/mesh-talk-core/src/eventlog/order.rs"]],
    ["group-reception", "MT-GROUP-UX-003", ["frontend/src/store/conversationHistory.ts", "frontend/src/lib/receptionSnapshot.ts", "frontend/src/store/receptionDelivery.ts"]],
    ["validation-velocity", "MT-VALIDATION-001", ["scripts/validation/frontend-graph.mjs"]],
  ];
  contracts.push(
    ["base", "MT-AI-007", ["services/native-post-office/install-post-office-macos.sh", "scripts/e2e/post-office-lan.py", "scripts/e2e/four-machine-tailnet.py", "scripts/e2e/federation-recovery.py", "crates/mesh-talk-core/src/node/delivery_runtime_tests.rs", "crates/mesh-talk-core/src/node/files.rs", "crates/mesh-talk-core/examples/network-acceptance.rs"]],
    ["base", "MT-AI-008", ["services/native-post-office/install-post-office-windows.ps1", "crates/mesh-talk-core/src/bin/mesh-talk-node.rs", "scripts/e2e/post-office-lan.py", "scripts/e2e/four-machine-tailnet.py", "crates/mesh-talk-core/src/node/delivery_runtime_tests.rs"]],
    ["base", "MT-AI-010", ["crates/mesh-talk-protocol/src/discovery/announce.rs", "crates/mesh-talk-protocol/src/mailbox/mod.rs", "docs/network-design-reference.md", "docs/network/post-office-federation.md", "scripts/e2e/four-machine-tailnet.py", "scripts/e2e/federation-recovery.py", "crates/mesh-talk-core/src/node/postbox.rs", "crates/mesh-talk-core/src/node/bridge_directory.rs", "crates/mesh-talk-core/src/postoffice/mod.rs", "crates/mesh-talk-core/src/postoffice/network.rs", "crates/mesh-talk-core/src/discovery/roster.rs", "crates/mesh-talk-core/src/discovery/announce.rs"]],
    ["group-reception", "MT-GROUP-UX-004", ["frontend/src/store/chat.ts", "frontend/src/store/reception.ts", "frontend/src/store/conversationHistory.ts", "frontend/src/store/conversationState.ts"]],
    ["group-reception", "MT-GROUP-UX-005", ["frontend/src/locales/en.json", "frontend/src/features/chat/ReceiveProgress.tsx", "frontend/src/features/chat/TransferBar.tsx", "frontend/src/store/conversationHistory.ts", "frontend/src/store/ownership.ts", "src-tauri/src/chat_commands/files.rs", "crates/mesh-talk-core/src/node/files.rs"]],
    ["group-reception", "MT-GROUP-UX-006", ["crates/mesh-talk-core/src/storage/record_log.rs", "crates/mesh-talk-core/src/node/expiry_policy.rs", "crates/mesh-talk-core/src/expiry.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-002", ["crates/mesh-talk-core/src/identity/account.rs", "crates/mesh-talk-core/src/identity/device.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-003", ["crates/mesh-talk-core/src/identity/account.rs", "crates/mesh-talk-core/src/identity/device.rs", "crates/mesh-talk-core/src/storage/record_log.rs", "crates/mesh-talk-core/src/storage/encryption.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-004", ["crates/mesh-talk-core/src/node/account_suppression.rs", "crates/mesh-talk-core/src/storage/record_log.rs", "crates/mesh-talk-core/src/storage/encryption.rs"]],
    ["person-presence", "MT-PRESENCE-002", ["crates/mesh-talk-core/src/discovery/roster.rs"]],
  );
  contracts.push(
    ["linked-device-sync", "MT-SYNC-AI-001", ["crates/mesh-talk-core/src/identity/account.rs", "crates/mesh-talk-core/src/node/account_devices.rs", "crates/mesh-talk-core/src/node/dm_envelope.rs", "crates/mesh-talk-core/src/node/account_sync_policy.rs"]],
    ["group-reception", "MT-GROUP-UX-002", ["src-tauri/src/chat_commands/state.rs", "src-tauri/src/desktop_session.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-005", ["crates/mesh-talk-core/src/node/profile.rs", "crates/mesh-talk-core/src/node/privacy_routing.rs", "crates/mesh-talk-core/src/node/peer_directory.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-006", ["frontend/src/lib/api/contacts.ts", "src-tauri/src/avatars.rs", "src-tauri/src/chat_commands/account.rs", "frontend/src/store/ownership.ts"]],
    ["linked-device-sync", "MT-SYNC-AI-007", ["crates/mesh-talk-core/src/node/privacy_routing.rs", "crates/mesh-talk-core/src/discovery/roster.rs", "crates/mesh-talk-core/src/identity/account.rs", "crates/mesh-talk-core/src/channel/model.rs", "crates/mesh-talk-core/src/node/channel.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-008", ["crates/mesh-talk-core/src/node/received_log.rs", "crates/mesh-talk-core/src/storage/record_log.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-009", ["crates/mesh-talk-core/src/storage/record_log.rs", "crates/mesh-talk-core/src/storage/encryption.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-010", ["crates/mesh-talk-core/src/node/media_store.rs", "crates/mesh-talk-core/src/storage/encryption.rs"]],
    ["linked-device-sync", "MT-SYNC-AI-011", ["frontend/src/lib/linkedDevices/preferencePublisher.ts", "frontend/src/features/chat/LinkDeviceDialog.tsx", "frontend/src/features/chat/ChatApp.tsx"]],
    ["linked-device-sync", "MT-SYNC-AI-012", ["crates/mesh-talk-core/src/node/delivery_runtime.rs", "crates/mesh-talk-core/src/node/peer_directory.rs", "crates/mesh-talk-core/src/storage/record_log.rs"]],
    ["person-presence", "MT-PRESENCE-003", ["frontend/src/store/ownership.ts", "frontend/src/store/auth.ts", "frontend/src/features/chat/ChatApp.tsx"]],
    ["person-presence", "MT-PRESENCE-004", ["crates/mesh-talk-core/src/node/bridge_client.rs", "crates/mesh-talk-core/src/discovery/roster.rs", "crates/mesh-talk-core/src/discovery/announce.rs", "crates/mesh-talk-core/src/node/postbox.rs"]],
    ["scheduled-work", "MT-SCHEDULE-001", ["src-tauri/src/chat_commands/state.rs", "src-tauri/src/events.rs", "crates/mesh-talk-core/src/node/host_reception.rs", "crates/mesh-talk-core/src/node/participant_runtime.rs"]],
    ["scheduled-work", "MT-SCHEDULE-002", ["frontend/src/features/chat/useSerialPoll.ts", "frontend/src/lib/readDeadline.ts"]],
    ["scheduled-work", "MT-SCHEDULE-003", ["frontend/src/lib/recoveryRefresh.ts", "frontend/src/lib/readDeadline.ts", "frontend/src/lib/api/notifications.ts", "src-tauri/src/notifications.rs"]],
    ["scheduled-work", "MT-SCHEDULE-004", ["AGENTS.md", "docs/architecture/event-driven-design.md", "docs/performance-requirements.md"]],
    ["personal-calls", "MT-CALL-001", ["frontend/src/store/calls.test.ts", "crates/mesh-talk-core/src/node/call.rs", "crates/mesh-talk-core/src/node/call/relayed.rs"]],
    ["personal-calls", "MT-CALL-002", ["crates/mesh-talk-core/src/node/call/relayed.rs", "frontend/e2e/call-media-turn.spec.ts", "frontend/e2e/helpers/call-signaling-host.ts", "crates/mesh-talk-core/src/postoffice/federation/indexed/tests/call_fixture.rs"]],
    ["tray-menu", "MT-TRAY-001", ["docs/development/platform-validation.md", "src-tauri/src/window_visibility.rs", "frontend/src/features/chat/sidebar/SidebarUtilities.tsx", "frontend/src/features/auth/LoginScreen.tsx", "src-tauri/src/lib.rs"]],
    ["validation-velocity", "MT-VALIDATION-001", ["scripts/validation/contracts.mjs", "crates/mesh-talk-core/validation.json", "scripts/validation/validation.json", "scripts/validation/stage.mjs", "scripts/validation/stage-inputs.mjs", "scripts/validation/feedback.mjs"]],
    ["validation-velocity", "MT-VALIDATION-003", ["scripts/ci/collect-ui-coverage.mjs", ".github/workflows/gitleaks.yml"]],
    ["validation-velocity", "MT-VALIDATION-004", ["scripts/validation/changed.mjs", "scripts/validation/selectors.mjs"]],
    ["validation-velocity", "MT-VALIDATION-005", ["scripts/validation/frontend-graph.mjs"]],
  );
  contracts.push(
    ["local-agent-access", "MT-LOCAL-AGENT-001", ["crates/mesh-talk-integrations/src/model.rs", "crates/mesh-talk-integrations/src/service.rs", "crates/mesh-talk-core/src/node/outgoing_message.rs", "crates/mesh-talk-core/src/node/delivery_store.rs", "crates/mesh-talk-core/src/storage/record_log.rs"]],
    ["local-agent-access", "MT-LOCAL-AGENT-002", ["src-tauri/src/integrations.rs", "crates/mesh-talk-core/src/node/participant_runtime.rs", "crates/mesh-talk-core/src/node/dm.rs"]],
    ["local-agent-access", "MT-LOCAL-AGENT-003", ["src-tauri/src/desktop_session.rs", "src-tauri/src/app_lock.rs", "src-tauri/src/chat_commands/state.rs", "crates/mesh-talk-core/src/node/participant_runtime.rs", "crates/mesh-talk-integrations/src/ipc.rs", "crates/mesh-talk-core/src/node/delivery_store.rs"]],
    ["local-agent-access", "MT-LOCAL-AGENT-004", ["src-tauri/src/integrations/local_access.rs"]],
    ["local-agent-access", "MT-LOCAL-AGENT-005", ["frontend/src/features/chat/settings/useSettingsController.ts", "frontend/src/features/chat/settingsDialogSession.ts", "frontend/src/features/chat/settingSaveQueue.ts", "src-tauri/src/integrations/instructions.rs", "frontend/src/lib/contactVisibility.ts", "frontend/src/store/contactPolicy.ts"]],
  );
  for (const [name, id, owners] of contracts) {
    const suite = JSON.parse(readFileSync(new URL(`../docs/evals/${name === "base" ? "ai-eval-suite" : `${name}-ai-eval-suite`}.json`, import.meta.url), "utf8"));
    const entry = suite.cases.find(entry => entry.id === id);
    for (const owner of owners) assert.ok(entry?.context_files?.includes(owner), `${id} cannot verify delegated guarantees without ${owner}`);
  }
});

test("federation prompt keeps production owners within the model input budget", () => {
  const suite = JSON.parse(readFileSync(new URL("../docs/evals/ai-eval-suite.json", import.meta.url), "utf8"));
  const entry = suite.cases.find(entry => entry.id === "MT-AI-010");
  const prompt = buildPrompt(suite, entry);
  for (const file of entry.context_files) {
    const source = readFileSync(new URL(file, ROOT), "utf8");
    // Test-only imports and helpers can precede production code.
    const prefix = entry.context_skip_test_modules.includes(file)
      ? source.split(/^#\[cfg\(test\)\]\r?\nmod (?:tests|\w+_tests) \{/m)[0] : source;
    assert.ok(prefix && prompt.includes(prefix), `missing source for ${file}`);
  }
  for (const owner of ["file_consent", "file_completion"])
    assert.ok(entry.context_files.includes(`crates/mesh-talk-core/src/node/${owner}.rs`));
  const bytes = Buffer.byteLength(prompt);
  assert.ok(bytes < 1024 * 1024, `MT-AI-010 prompt exceeds 1 MiB: ${bytes} bytes`);
});

test("desktop UX scenarios include every production view and resolve their evidence", () => {
  const suite = JSON.parse(readFileSync(new URL("docs/evals/desktop-ux-ai-eval-suite.json", ROOT), "utf8"));
  const ids = new Set();
  const reviewed = new Set();
  assert.ok(readFileSync(new URL(suite.evaluator_prompt, ROOT), "utf8").trim());
  for (const entry of suite.cases) {
    assert.ok(!ids.has(entry.id), entry.id);
    ids.add(entry.id);
    assert.ok(entry.scenario.trim() && entry.rubric.some((rule) => rule.trim()), entry.id);
    for (const file of [entry.subject_file, ...(entry.context_files ?? [])]) {
      assert.ok(readFileSync(new URL(file, ROOT), "utf8").trim(), file);
      reviewed.add(file);
    }
  }
  const views = readdirSync(new URL("frontend/src/", ROOT), { recursive: true })
    .filter((file) => file.endsWith(".tsx") && !/\.(test|spec|stories)\.tsx$/.test(file))
    .map((file) => "frontend/src/" + file.replaceAll("\\", "/"));
  assert.deepEqual(views.filter((file) => !reviewed.has(file)), []);
});

test("PWA registry rejects misleading coverage declarations", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "pwa-coverage-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const suitePath = join(directory, "suite.json");
  const registryPath = join(directory, "registry.json");
  const suite = JSON.parse(
    readFileSync(new URL("docs/evals/mobile-pwa-ai-eval-suite.json", ROOT)),
  );
  const registry = JSON.parse(
    readFileSync(new URL("docs/evals/mobile-pwa-evidence-coverage.json", ROOT)),
  );
  function reject(change, expected) {
    const input = structuredClone({ suite, registry });
    change(input);
    writeFileSync(suitePath, JSON.stringify(input.suite));
    writeFileSync(registryPath, JSON.stringify(input.registry));
    const result = spawnSync(
      process.execPath,
      ["scripts/evals/validate-pwa-coverage.mjs", suitePath, registryPath],
      { cwd: ROOT, encoding: "utf8" },
    );
    assert.equal(result.status, 1);
    assert.match(result.stderr, expected);
  }
  reject(
    ({ registry }) => registry.cases.push(registry.cases[0]),
    /duplicate coverage.*MT-PWA-001/,
  );
  reject(
    ({ suite }) => suite.cases.push(suite.cases[0]),
    /duplicate suite.*MT-PWA-001/,
  );
  reject(({ registry }) => {
    registry.cases[0].browser_runtime.status = "mapped";
    delete registry.cases[0].browser_runtime.assertion;
  }, /missing browser_runtime.assertion/);
  reject(({ registry }) => {
    registry.cases[0].backend_runtime = {
      status: "not_applicable",
      reason: " ",
    };
  }, /requires a reason/);
  reject(({ registry }) => registry.evidence_types.pop(), /evidence_types/);
  reject(({ registry }) => registry.cases.pop(), /missing coverage entry/);
  reject(
    ({ registry }) => registry.cases[0].screenshot_review.captures.pop(),
    /captures differ/,
  );
  reject(({ registry }) => {
    registry.cases[0].native_device.status = "passed_without_evidence";
  }, /native_device.status/);
  reject(({ registry }) => {
    registry.cases[0].browser_runtime.evidence_owner = "scripts/missing.mjs";
  }, /browser_runtime.evidence_owner/);
  reject(({ registry }) => {
    registry.cases[0].source_review.runner = "../outside.mjs";
  }, /source_review.runner/);
});

// Release copy is generated on demand. The offline inventory must work
// before a preview exists and must never consume an editor's stale output.
function releasePreviewFixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "mesh-eval-release-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const previews = previewNotes(
    readFileSync(new URL(".github/release-notes.md", ROOT), "utf8"),
    "## 0.1.6\n\n### Fixes\n\n- Retrying a message leaves one copy.",
    "0.1.6",
  );
  const paths = new Map();
  for (const [name, text] of Object.entries(previews)) {
    const path = join(dir, name);
    writeFileSync(path, text);
    paths.set(`target/release-copy/${name}`, path);
  }
  return (file) => {
    if (!file.startsWith("target/release-copy/")) return file;
    assert.ok(paths.has(file), `Unknown release preview: ${file}`);
    return paths.get(file);
  };
}

test("offline suite inventory identifies the default selection and all specialist cases", (t) => {
  const result = runEval(["--list-suites"], { PATH: "" });
  assert.equal(result.status, 0, result.stderr);
  const inventory = JSON.parse(result.stdout);
  const files = readdirSync(new URL("docs/evals/", ROOT))
    .filter((name) => /(^|-)ai-eval-suite\.json$/.test(name))
    .sort();
  assert.deepEqual(
    inventory.map((row) => row.suite),
    files.map((name) => "docs/evals/" + name),
  );
  assert.deepEqual(
    inventory.filter((row) => row.default).map((row) => row.suite),
    ["docs/evals/ai-eval-suite.json"],
  );
  const resolveInput = releasePreviewFixture(t);
  for (const row of inventory) {
    const suite = JSON.parse(readFileSync(new URL(row.suite, ROOT)));
    for (const original of suite.cases) {
      const entry = {
        ...original,
        subject_file: resolveInput(original.subject_file),
        context_files: original.context_files?.map(resolveInput),
      };
      const full = buildPrompt(suite, entry);
      const { prompt, localFiles } = localPrompt(suite, entry);
      assert.ok(Buffer.byteLength(prompt) < 1024 * 1024, entry.id);
      if (Buffer.byteLength(full) < 1024 * 1024) assert.equal(prompt, full, entry.id);
      else {
        assert.ok(localFiles.length > 0, entry.id);
        assert.ok(prompt.includes(readFileSync(new URL(entry.subject_file, ROOT), "utf8")), entry.id);
        for (const item of entry.rubric) assert.ok(prompt.includes(item), entry.id);
        for (const file of localFiles) {
          assert.ok(entry.context_files.includes(file));
          assert.ok(!entry.context_skip_test_modules?.includes(file) && !entry.context_json_sections?.[file]);
          assert.ok(prompt.includes(`Supporting production file: ${file}\nSupplied on disk`));
        }
      }
    }
    assert.deepEqual(
      row.cases,
      suite.cases.map((entry) => entry.id),
    );
  }
});

test("PWA runtime reports distinguish skipped, failed and unreached assertions", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "pwa-runtime-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const report = join(dir, "report.json");
  function simulate(path, office, native, body) {
    return spawnSync(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        `
      import { startReport, checkRuntime, finishReport } from "./scripts/evals/pwa-runtime.mjs";
      startReport();
      let complete = false;
      try {
        ${body}
        complete = true;
      } finally {
        finishReport(complete);
      }
    `,
      ],
      {
        cwd: ROOT,
        encoding: "utf8",
        env: {
          PATH: process.env.PATH,
          PWA_RUNTIME_REPORT: path,
          PWA_TEST_OFFICE: office,
          PWA_TEST_NATIVE_OFFICE: native,
        },
      },
    );
  }
  const fail = `
    await checkRuntime("MT-PWA-018", "browser_runtime", async () => {});
    await checkRuntime("MT-PWA-018", "backend_runtime", async () => { throw Error("private-canary"); });
  `;
  const result = simulate(report, "0", "0", fail);
  assert.match(result.stderr, /private-canary/);
  assert.notEqual(result.status, 0);
  const data = readFileSync(report, "utf8");
  assert.doesNotMatch(data, /private-canary/);
  const { cases, outcome } = JSON.parse(data);
  assert.equal(outcome, "failed");
  assert.equal(cases["MT-PWA-018"].browser_runtime, "passed");
  assert.equal(cases["MT-PWA-018"].backend_runtime, "failed");
  assert.equal(cases["MT-PWA-021"].browser_runtime, "skipped");
  assert.equal(cases["MT-PWA-019"].browser_runtime, "skipped");
  assert.equal(cases["MT-PWA-030"].browser_runtime, "not_run");
  assert.equal(cases["MT-PWA-027"].browser_runtime, "not_run");
  assert.equal(cases["MT-PWA-027"].backend_runtime, "not_applicable");
  assert.equal(cases["MT-PWA-011"].backend_runtime, "not_run");
  assert.notEqual(simulate(report, "1", "1", "").status, 0);
  assert.equal(readFileSync(report, "utf8"), data);
  const partial = join(dir, "partial.json");
  const incomplete = simulate(partial, "1", "0", "");
  assert.equal(incomplete.status, 0, incomplete.stderr);
  const observed = JSON.parse(readFileSync(partial));
  assert.equal(observed.outcome, "incomplete");
  assert.equal(observed.cases["MT-PWA-022"].browser_runtime, "not_run");
  assert.equal(observed.cases["MT-PWA-022"].backend_runtime, "skipped");
  const disabled = simulate("", "0", "0", fail);
  assert.notEqual(disabled.status, 0);
  assert.match(disabled.stderr, /private-canary/);

  const registry = JSON.parse(
    readFileSync(new URL("docs/evals/mobile-pwa-evidence-coverage.json", ROOT)),
  );
  const checks = [];
  for (const entry of registry.cases) {
    for (const layer of ["browser_runtime", "backend_runtime"]) {
      const mapping = entry[layer];
      if (mapping.status !== "mapped") continue;
      const source = readFileSync(
        new URL(mapping.evidence_owner, ROOT),
        "utf8",
      );
      const call = `checkRuntime(${JSON.stringify(entry.id)}, "${layer}",`;
      assert.equal(source.split(call).length, 2, call);
      checks.push(`await ${call} async () => {});`);
    }
  }
  const full = join(dir, "full.json");
  const success = simulate(full, "1", "1", checks.join("\n"));
  assert.equal(success.status, 0, success.stderr);
  const completed = JSON.parse(readFileSync(full));
  assert.equal(completed.outcome, "completed");
  assert.equal(
    Object.values(completed.cases)
      .flatMap(Object.values)
      .filter((value) => value === "passed").length,
    checks.length,
  );
  const duplicate = simulate(
    join(dir, "duplicate.json"),
    "1",
    "1",
    checks.concat(checks[0]).join("\n"),
  );
  assert.notEqual(duplicate.status, 0);
  assert.match(duplicate.stderr, /Unexpected PWA assertion/);
});
