import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { nativeSelection, linuxCoverage } from "../ci/native-workspace.mjs";

const row = (id, ignored = false) => ({ id, eventName: "event$" + id.slice(id.indexOf("::") + 2), ignored, selected: !ignored });
test("native Host discovery, execution and the notification control share the Core-only test override", async () => {
  const { macHostBuildArgs } = await import("../ci/native-workspace.mjs");
  const host = ["--locked", "-p", "mesh-talk"];
  assert.deepEqual(macHostBuildArgs(false), [...host, "--config", "profile.test.package.mesh-talk-core.opt-level=0"]);
  assert.deepEqual(macHostBuildArgs(true), host, "manual timing keeps the workspace-coverage profile");
  const source = file => readFileSync(new URL("../ci/" + file, import.meta.url), "utf8");
  const native = source("native-workspace.mjs");
  assert.match(native, /host \? macHostBuildArgs\(false\) : profile.buildArgs/u);
  for (const command of ["list", "run"])
    assert.ok(native.includes(`["nextest", "${command}", ...options`));
  assert.match(source("notification-native.mjs"), /"list", \.\.\.macHostBuildArgs\(env\.MESH_TALK_TEST_TIMING === "1"\), "--lib"/u);
});

const cases = [
  "mesh-talk-protocol::account::tests::canonical_bytes",
  "mesh-talk-core::node::account_documents::tests::merge_versions",
  "mesh-talk-core::node::account_sync::selection_tests::socket_reset",
  "mesh-talk-core::node::delivery_runtime_tests::file_enqueue_progress_never_waits_for_stalled_contact_tcp",
  "mesh-talk-core::node::account_group::tests::messages::an_existing_live_send_copy_requires_writable_storage_before_terminal_adoption",
  "mesh-talk-core::node::account_group::tests::optional_custody_latency::external_custody_reaches_sibling_while_authenticated_history_is_held",
  "mesh-talk-core::node::favorites::recovery_tests::recovery_many_retained_files_uses_bounded_file_handles",
  "mesh-talk-core::node::account_documents::tests::windows_acl",
  "mesh-talk-core::node::account_documents_extra::tests::unknown",
  "mesh-talk-core::node::new_domain::case",
  "mesh-talk-core::discovery::interface_events::tests::native_routing",
  "mesh-talk-core::storage::tests::locked_replace",
  "mesh-talk-core::bin/mesh-talk-node::node::account_documents::test",
  "mesh-talk-integrations::service::tests::real_local_client_checks_grants_and_shutdown_closes_incomplete_frames",
  "mesh-talk::updates::native::tests::signed_catalog",
].map(id => row(id));

test("only matched portable unit families transfer to the required Linux union", () => {
  const all = [...cases, row("mesh-talk-core::node::account_documents::manual", true)];
  const { rows, args } = nativeSelection(all, all);
  assert.deepEqual(rows.filter(r => r.selected), cases.slice(2));
  assert.equal(args[0], "-E");
  assert.deepEqual(nativeSelection(all, all.slice(2)).rows, all);
  assert.deepEqual(nativeSelection(all, [row(cases[1].id, true)]).rows, all);
  const different = { ...cases[1], eventName: "other" };
  assert.deepEqual(nativeSelection(all, [different]).rows, all);
  assert.throws(() => nativeSelection(all, [...cases, cases[0]]), /duplicate/i);
  assert.throws(() => nativeSelection(all, [{ ...cases[0], selected: false }]), /filter/i);
  assert.throws(() => nativeSelection([cases[0]], cases), /empty/i);
});

test("Host and integration cases keep their binary boundaries and native controls", () => {
  const named = (binary, name) => ({ ...row(binary + "::" + name), eventName: "pkg::lib$" + name });
  const portable = [
    named("mesh-talk", "owner_commands::group_operations::tests::control_adapter_rejects_unprepared_messages_and_unrelated_payloads"),
    named("mesh-talk-protocol::compatibility_profile", "stable_profile"),
    named("mesh-talk-core", "node::favorites::recovery_tests::recovery_streams_large_favorite"),
    named("mesh-talk", "translation::tests::history_requires_direct_primary_relay_permission_and_bounded_text"),
    named("mesh-talk-mcp", "protocol_tests::rejects_unknown_tool"),
    named("mesh-talk::example/delta-artifact", "encode"),
  ];
  const native = [
    named("mesh-talk-protocol::new_target", "stable_profile"),
    named("mesh-talk", "translation::tests::linked_bridge_matches_system_availability"),
    named("mesh-talk", "owner_commands::tests::registered_camera_video_stages_binary_under_the_recorded_name"),
    named("mesh-talk", "contact_policy::tests::non_not_found_read_failure_is_not_an_empty_policy"),
    named("mesh-talk", "contact_policy::batch_tests::linked_batch_rejects_a_stale_crypto_account_for_the_same_local_owner"),
    named("mesh-talk", "shared_account_login::tests::actual_totp_identity_retry_and_confirm"),
    named("mesh-talk", "shared_account_login::tests::discovery_fixture_reports_peer_cache_failure_before_its_deadline"),
    named("mesh-talk-core", "node::node::participant_storage_tests::bare_filename_profile_preserves_source_semantics"),
    named("mesh-talk", "updates::native::tests::signed_catalog"),
    named("mesh-talk", "chat_commands::platform::tests::send"),
    named("mesh-talk-integrations", "ipc::tests::client"),
    named("mesh-talk-core::bin/mesh-talk-node", "node::favorites::new_target"),
  ];
  const all = [...portable, ...native];
  assert.deepEqual(nativeSelection(all, all).rows.filter(r => r.selected), native);
  assert.throws(() => nativeSelection([{ ...portable[0], eventName: "other$unrelated" }], all), /identity/u);
});

test("a native-only case inside a portable family retains the family on every partition", () => {
  const extra = row("mesh-talk-core::node::account_documents::tests::extra");
  const all = [...cases, extra];
  const plan = nativeSelection(all, cases);
  assert.deepEqual(plan.rows.filter(r => r.selected), all.slice(1));
  assert.deepEqual(nativeSelection(all, cases, all.map((r,i) => ({ ...r, selected: i % 2 === 0 }))).rows.filter(r => r.selected),
    all.filter((_,i) => i > 0 && i % 2 === 0));
});

test("the portable inventory must come from this run's Linux producer and exact merge", t => {
  const dir = mkdtempSync(join(tmpdir(), "native-pr-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const hash = bytes => createHash("sha256").update(bytes).digest("hex");
  const expected = { GITHUB_SHA: "a".repeat(40), GITHUB_RUN_ID: "13", LINUX_PRODUCER_ATTEMPT: "2" };
  const body = JSON.stringify(cases);
  const identity = { sourceSha: expected.GITHUB_SHA, runId: "13", runAttempt: "2", platform: "linux", archiveProfile: "linux-workspace" };
  const save = (overrides = {}) => {
    const text = JSON.stringify({ schema: 2, identity: { ...identity, ...overrides }, inventoryFiles: { "inventory-0.json": hash(body) } });
    writeFileSync(join(dir, "manifest.json"), text);
    return hash(text);
  };
  writeFileSync(join(dir, "inventory-0.json"), body);
  assert.deepEqual(linuxCoverage(dir, save(), expected), cases);
  assert.throws(() => linuxCoverage(dir, "0".repeat(64), expected), /digest/i);
  for (const key of Object.keys(identity))
    assert.throws(() => linuxCoverage(dir, save({ [key]: "wrong" }), expected), /producer/i);
  const reused = { GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/main", VERIFIED_LINUX_INVENTORY_SHA: hash(body) };
  assert.deepEqual(linuxCoverage(dir, "", reused), cases);
  assert.throws(() => linuxCoverage(dir, save(), reused), /ambiguous/u);
  for (const invalid of [{ GITHUB_EVENT_NAME: "pull_request" }, { GITHUB_REF: "refs/heads/other" },
    { VERIFIED_LINUX_INVENTORY_SHA: "0".repeat(64) }])
    assert.throws(() => linuxCoverage(dir, "", { ...reused, ...invalid }));
  writeFileSync(join(dir, "inventory-0.json"), "[]");
  assert.throws(() => linuxCoverage(dir, save(), expected), /digest/i);
});

test("Nextest cases with dedicated platform or scheduling controls remain native", () => {
  const config = readFileSync(new URL("../../.config/nextest.toml", import.meta.url), "utf8");
  const controls = [...config.matchAll(/package\(=mesh-talk-core\) & test\(=([\w:]+)\)/gu)]
    .map(([,name]) => row("mesh-talk-core::" + name));
  assert.ok(controls.length > 0);
  const all = [...controls, cases[1]];
  assert.deepEqual(nativeSelection(all, all).rows.filter(r => r.selected), controls);
});
