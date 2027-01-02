// Linux must independently pass its complete default and ignored union.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, mkdirSync, appendFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import {
  archiveProfile, command, consume, inventory, validateMacEnvironment, verifyExecution, verifyTargets,
} from "./windows-coverage.mjs";

// A runnable entry with the same identity in Ubuntu's required suite is
// necessary, but platform code paths still need their own OS. A new owner
// or binary remains native until reviewed here.
const groups = text => text.trim().split(/\s+/u).map(name => name + "::");
const rules = [
  ["mesh-talk-protocol", [""]],
  ...["compatibility_profile", "legacy_round", "mailbox_client", "mailbox_spool"].map(name =>
    ["mesh-talk-protocol::" + name, [""]]),
  ["mesh-talk-mcp", groups("adapter_tests protocol_tests tests")],
  ["mesh-talk-integrations", groups("model policy http")],
  ["mesh-talk-core", [
    ...groups(`browser_gateway channel dm eventlog::sync eventlog::repository eventlog::store
      eventlog::persist expiry file identity postoffice::election postoffice::storage postoffice::tests
      postoffice::federation postoffice::maintenance postoffice::indexed postoffice::public_custody
      postoffice::plain_custody postoffice::drive postoffice::diagnostics discovery::roster
      discovery::announce discovery::visibility storage::work_summary storage::serialization util`),
    ...groups(`account_access account_devices account_documents account_file_proofs account_file_repository
      account_group account_preferences account_profile account_profile_data account_profile_io account_session
      account_suppression account_sync account_sync_policy account_sync_wire account_transition_runtime
      account_transition_store attachment_consent bridge_client bridge_directory browser_access call catalog
      channel channel_account_authority channel_account_bootstrap channel_account_controls
      channel_account_maintenance channel_custody channel_senders channels content content_flights conversation
      delivery_observation delivery_receipt delivery_retry delivery_runtime delivery_runtime_tests delivery_store
      direct_service discovery_origin dm_envelope dm_ratchet enrollment expiry_policy feature_registry favorites
      file_completion file_consent file_consent_store file_consent_tests file_message_identity filebook forum
      forum_store forwarding group_chain_tests group_file_delivery group_file_delivery_tests group_metadata
      host_reception join_history lifecycle linking message message_actions name_directory node opaque_receive_cache
      opaque_relay outgoing_message pairing participant_runtime participant_runtime_tests peer_directory peer_mailbox
      postbox privacy_routing privacy_runtime privacy_sync profile profile_io profile_store public_mailbox
      ratchet_sessions reaction reaction_store reactions recall reception_effects recovered_sent_ids recovery
      relay_call remote_history resource_access route_timing runtime runtime_delivery runtime_work search
      service_router serving session session_pool sticker_media sticker_media_tests temporary timeline
      transcript_repository trust_card ui_state unrestricted_messages_tests wire work_observation`)
      .map(name => "node::" + name),
  ]],
  ...["decoder_smoke", "forward_secrecy_boundaries", "browser_ratchet", "recovery_key"].map(name =>
    ["mesh-talk-core::" + name, [""]]),
  ["mesh-talk", groups(`account_documents account_profile account_security announcement_reminders avatars
    channel_reception chat_commands commands contact_policy customization_packs device_enrollment drafts drive
    events favorites google_drive lan_review marketplace message_visibility owner_commands perf privacy_commands
    recovery routed_discovery runtime_admission services settings shared_account_login state trust
    reception_host runtime_bootstrap translation::google translation::tests updates::channel updates::delta_catalog updates::delta_codec updates::notes updates::tests`)],
  ["mesh-talk::example/delta-artifact", [""]],
];

// Cross-platform names can still select different filesystem, IPC, socket,
// WebView, updater or scheduler behavior. Keep these controls in both runs.
const nativePattern = [
  "windows", "win32", "unix", "darwin", "macos", "native", "symlink", "permissions", "file_mode", "private_mode",
  "writable_storage", "account_sync::selection_tests::", "_latency::", "large_manifest",
  "failed_private_send_copy", "account_group::tests::files::", "held_peer", "peer_sync_is_held",
  "socket", "loopback", "multicast", "tcp", "udp", "reconnect", "noise",
  "shutdown", "filesystem", "rename", "fsync", "file_lock", "path_",
  "retained_duplicate_files", "bounded_file_handles", "redirected", "parent_alias", "receive_history_write_failure", "failed_durable_intent",
  "attachment_payload::", "file::directory::", "keystore", "raw_file::", "non_utf8",
  // Registered commands exercise different Tauri origins on Windows. The
  // account controls include OS-specific identity and path error handling.
  "::registered_", "_ipc", "^commands::tests::", "google_drive::command_tests::",
  "contact_policy::.*(queued_contact_|linked_batch_rejects|non_not_found_read_failure)",
  "actual_totp_identity_retry", "discovery_fixture", "discovery_reservation", "endpoint_probe",
  "participant_storage_tests::", "directory_sync", "atomic_replacement", "keychain",
  "linked_bridge_matches_system_availability", "preferences_reopen_and_isolate_peers",
  "phone_tls", "registered_channel_metadata", "ipc_tests::", "downloads::", "dropped_image::",
  "chat_commands::(files|platform|whiteboard)::", "settings::startup::", "webview",
].join("|");
const staysNative = new RegExp(nativePattern, "u");

function binaryId({ id, eventName }) {
  const name = eventName.slice(eventName.indexOf("$") + 1);
  assert.ok(eventName.includes("$") && name && id.endsWith("::" + name), "invalid native test identity");
  return id.slice(0, -name.length - 2);
}

export function nativeSelection(all, linux, partition = all) {
  assert.ok(all.every(row => row.selected === !row.ignored), "hidden native inventory filters");
  const portable = new Map();
  for (const entry of linux) {
    assert.ok(entry.id && entry.eventName && typeof entry.ignored === "boolean" &&
      entry.selected === !entry.ignored, "invalid or filtered Linux inventory");
    assert.ok(!portable.has(entry.id), "duplicate Linux inventory entry");
    portable.set(entry.id, entry);
  }
  assert.ok(portable.size > 0, "empty Linux inventory");
  const byBinary = new Map();
  for (const row of all.filter(r => r.selected)) {
    const id = binaryId(row);
    if (!byBinary.has(id)) byBinary.set(id, []);
    byBinary.get(id).push(row);
  }
  const omitted = new Set();
  const filters = [];
  for (const [binary, prefixes] of rules) {
    const active = [];
    for (const prefix of prefixes) {
      const candidates = (byBinary.get(binary) ?? []).filter(row => row.id.startsWith(binary + "::" + prefix) &&
        !staysNative.test(row.id.slice(binary.length + 2)));
      // If cfg, features or ignored flags differ, retain this entire family.
      if (!candidates.length || !candidates.every(({ id, eventName }) =>
        portable.get(id)?.selected && portable.get(id).eventName === eventName)) continue;
      for (const entry of candidates) omitted.add(entry.id);
      active.push(prefix);
    }
    if (active.length) {
      const names = active[0] ? " & test(/^(" + active.join("|") + ")/)" : "";
      filters.push("(binary_id(=" + binary + ")" + names + ")");
    }
  }
  const rows = partition.map(row => ({ ...row, selected: row.selected && !omitted.has(row.id) }));
  assert.ok(rows.some(row => row.selected), "empty native selection");
  // Only repository constants enter the expression. Check exact started and
  // passed events against the independent per-ID plan after Nextest returns.
  const args = filters.length ? ["-E", "not ((" + filters.join(" | ") + ") & not test(/" + nativePattern + "/))"] : [];
  return { rows, args };
}

export function linuxCoverage(directory, manifestSha, env = process.env) {
  const read = (name, expected) => {
    const data = readFileSync(join(directory, name));
    assert.equal(createHash("sha256").update(data).digest("hex"), expected, "Linux " + name + " digest mismatch");
    return JSON.parse(data);
  };
  if (env.VERIFIED_LINUX_INVENTORY_SHA) {
    // On a verified main push the existing coverage importer has already
    // checked the PR tree, both first-pass executions and the artifact digest.
    assert.equal(env.GITHUB_EVENT_NAME, "push");
    assert.equal(env.GITHUB_REF, "refs/heads/main");
    assert.ok(!manifestSha, "ambiguous Linux inventory source");
    return read("inventory-0.json", env.VERIFIED_LINUX_INVENTORY_SHA);
  }
  const { identity, inventoryFiles, schema } = read("manifest.json", manifestSha);
  assert.ok(schema === 2 && identity.archiveProfile === "linux-workspace" && identity.platform === "linux" &&
    /^[a-f0-9]{40}$/u.test(env.GITHUB_SHA) && identity.sourceSha === env.GITHUB_SHA &&
    /^[1-9]\d*$/u.test(env.GITHUB_RUN_ID) && identity.runId === env.GITHUB_RUN_ID &&
    /^[1-9]\d*$/u.test(env.LINUX_PRODUCER_ATTEMPT) && identity.runAttempt === env.LINUX_PRODUCER_ATTEMPT,
  "wrong Linux producer source or attempt");
  return read("inventory-0.json", inventoryFiles["inventory-0.json"]);
}

function plan(directory, all, linux, partition) {
  const { rows, args } = nativeSelection(all, linux, partition);
  const selected = rows.filter(row => row.selected).length;
  const transferred = partition.filter(row => row.selected).length - selected;
  const summary = { source: process.env.GITHUB_SHA, platform: process.platform,
    linuxManifestSha256: process.env.LINUX_MANIFEST_SHA,
    verifiedLinuxInventorySha256: process.env.VERIFIED_LINUX_INVENTORY_SHA, selected, transferred, args };
  writeFileSync(join(directory, "native-plan.json"), JSON.stringify(summary) + "\n");
  appendFileSync(process.env.GITHUB_STEP_SUMMARY,
    `Native tests on ${process.platform}: ${selected} required here, ${transferred} assigned to the required Ubuntu suite.\n`);
  return { rows, args };
}

// The notification pass must rediscover the same instrumented Host library.
// Manual timing uses workspace-coverage.sh with the ordinary Cargo profile.
export function macHostBuildArgs(diagnosticTiming) {
  const host = ["--locked", "-p", "mesh-talk"];
  return diagnosticTiming ? host : [...host, "--config", "profile.test.package.mesh-talk-core.opt-level=0"];
}

async function runMac(linux, output, host) {
  assert.equal(process.platform, "darwin");
  if (host) {
    const target = resolve("../target/llvm-cov-target");
    assert.equal(process.env.CARGO_LLVM_COV_TARGET_DIR, target);
    assert.equal(process.env.CARGO_TARGET_DIR, target);
    assert.ok(process.env.LLVM_PROFILE_FILE?.startsWith(target + "/"));
  } else {
    validateMacEnvironment(process.env, process.cwd());
  }
  mkdirSync(output, { recursive: true });
  const profile = archiveProfile("macos-remaining");
  const build = host ? macHostBuildArgs(false) : profile.buildArgs;
  const options = ["--profile", "default", "--user-config-file", "none", ...build];
  const listing = JSON.parse(await command(["nextest", "list", ...options, "--message-format", "json"]));
  const all = inventory(listing);
  if (host) {
    assert.ok(all.some(row => row.selected && row.id.startsWith("mesh-talk::updates::native::")),
      "missing native updater controls");
  } else {
    verifyTargets(listing, JSON.parse(await command(["metadata", "--locked", "--format-version", "1"])), profile.name);
    assert.ok(all.some(row => row.selected && row.id.endsWith("::interface_events_open_the_native_routing_socket")),
      "missing macOS routing socket control");
  }
  const { rows, args } = plan(output, all, linux, all);
  writeFileSync(join(output, "selected-inventory.json"), JSON.stringify(rows));
  const events = await command(["nextest", "run", ...options, ...args,
    "--test-threads", String(profile.testThreads), "--no-tests", "fail", "--no-fail-fast", "--retries", "0",
    "--message-format", "libtest-json-plus", "--message-format-version", "0.1"], {
    env: { ...process.env, NEXTEST_EXPERIMENTAL_LIBTEST_JSON: "1" },
    receipt: join(output, "execution"), phase: "execution", liveStdout: true,
  });
  verifyExecution(events, rows);
}

async function main([platform, metadata, destination, archive, shard, ...rest]) {
  assert.ok(["pull_request", "merge_group", "push", "schedule", "workflow_dispatch"].includes(process.env.GITHUB_EVENT_NAME));
  assert.equal(rest.length, 0);
  const output = resolve(destination);
  const linux = linuxCoverage(metadata, process.env.LINUX_MANIFEST_SHA);
  if (["macos", "macos-host"].includes(platform) && !archive && !shard)
    return runMac(linux, output, platform === "macos-host");
  assert.equal(platform, "windows");
  assert.equal(process.platform, "win32");
  await consume(Number(shard), resolve(archive), output, {
    selectNative: (all, partition) => plan(output, all, linux, partition),
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await main(process.argv.slice(2));
