// Real Rust fixtures only. Never persist command output, identifiers or message bodies.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { BACKEND_SUITES, backendCargoArgs, evaluateBackendSuites, runCargo } from "../evals/backend-runner.mjs";
import { sourceIdentity } from "../evals/source-identity.mjs";
import { difference } from "./scenario.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const directory = path.join(root, "target/validation/native-scenarios");
const linked = "node::node::tests::linked_device_catches_up_incoming_dm_after_reconnect";
const paths = [...Object.entries(BACKEND_SUITES).flatMap(([target, names]) =>
  names.map(name => [target, name])), ["lib", linked]];
const milestones = new Set(["setup_ready", "incoming_dm_send_finished", "sibling_join_observation_finished",
  "archive_observation_finished", "erase_recheck_begin", "appearance_delivery_observation_returned",
  "attachments_observation_timeout", "attachments_observation_finished_save_begin",
  "sibling_retirement_finished", "sibling_reopen_finished", "body_finished_runtime_drop_next"]);

export function nativeSelection(id) {
  const parts = paths.find(([, name]) => name === id);
  assert.ok(parts, "Unknown native fixture. Use list for the current inventory.");
  const [target, name] = parts;
  const args = target === "lib"
    ? ["test", "--locked", "--config", "profile.test.package.mesh-talk-core.opt-level=0",
      "-p", "mesh-talk-core", "--lib", "--", "--test-threads=1", "--nocapture"]
    : backendCargoArgs(target, false, true);
  return { parts, command: ["cargo", ...args, "--exact", name] };
}

// The linked-device test emits these fixed markers on stderr. A marker is
// evidence of reaching that line only. A successful libtest result is separate.
export function observePhases(publish) {
  let tail = "";
  const seen = new Set();
  return chunk => {
    const lines = (tail + chunk.toString()).split("\n");
    tail = lines.pop().slice(-160);
    for (const line of lines) {
      const match = /^linked reconnect phase=([a-z_]+) elapsed_ms=(\d{1,12})\r?$/u.exec(line);
      if (!match || !milestones.has(match[1]) || seen.has(match[1])) continue;
      seen.add(match[1]);
      publish(match[1], Number(match[2]));
    }
  };
}

export async function runNative(id, publish, execute = runCargo) {
  const { parts, command } = nativeSelection(id);
  const [target] = parts;
  const env = { ...process.env };
  delete env.MESH_RELAY_IDLE_HOUR_REPORT;
  const report = { id, parts, status: "incomplete", runtime: null, phasesMs: {} };
  publish(report);
  const onStderr = id === linked ? observePhases((name, elapsed) => {
    report.phasesMs[name] = elapsed;
    report.runtime ??= {};
    report.runtime[name] = true;
    publish(report);
  }) : undefined;
  await evaluateBackendSuites(() => execute(target, { command, cwd: root, env, onStderr }), async (_, record) => {
    report.status = record.cleanupUnverified ? "cleanup-unverified" : record.timedOut ? "timed-out" :
      record.cancelled ? "cancelled" : record.passed ? "passed" : "failed";
    report.elapsedMs = record.elapsedMs;
    report.exitCode = record.code ?? null;
    if (record.passed) {
      report.runtime ??= {};
      report.runtime.exactCasePassed = true;
      if (target === "post_office_offline") Object.assign(report.runtime, {
        offlineDmRecovered: true, offlineChannelRecovered: true, relayStoreReopened: true,
      });
      if (target === "persistent_history") report.runtime.historyRecoveredAfterRestart = true;
      if (id === "two_cli_nodes_discover_by_routed_query_and_exchange_a_dm")
        report.runtime.routedDmReceived = true;
    }
    publish(report);
  }, { suites: { [target]: [id] }, allowFiltered: true });
  return report;
}

function readRun(run) {
  assert.match(run, /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/u);
  const row = JSON.parse(readFileSync(path.join(directory, run + ".json"), "utf8"));
  assert.ok(row.run === run && row.schema === 1 && row.native === true && row.mocked === false);
  assert.deepEqual(nativeSelection(row.id).parts, row.parts);
  return row;
}

async function main(args) {
  const [action, id, second] = args;
  if (action === "list" && args.length === 1) return paths.map(([target, id]) => ({ target, id }));
  if (action === "inspect" && args.length === 2) return readRun(id);
  if (action === "diff" && args.length === 3) return difference(readRun(id), readRun(second));
  assert.ok(["run", "replay"].includes(action) && args.length === 2,
    "Expected list | run CASE | replay RUN | inspect RUN | diff RUN RUN");
  const run = randomUUID();
  const metadata = { schema: 1, native: true, mocked: false, candidateReady: false, run,
    source: sourceIdentity({ cwd: root }),
    dirty: !!execFileSync("git", ["status", "--porcelain"], { cwd: root, encoding: "utf8" }).trim() };
  mkdirSync(directory, { recursive: true });
  const file = path.join(directory, run + ".json");
  const result = await runNative(action === "run" ? id : readRun(id).id, report => {
    writeFileSync(file + ".tmp", JSON.stringify({ ...metadata, ...report }), { mode: 0o600 });
    renameSync(file + ".tmp", file);
    if (report.runtime === null && report.status === "incomplete") console.error("Native run", run);
  });
  if (result.status !== "passed") process.exitCode = 1;
  return { ...metadata, ...result };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  console.log(JSON.stringify(await main(process.argv.slice(2)), null, 2));
